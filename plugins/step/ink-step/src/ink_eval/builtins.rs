//! Builtin dispatch: refusal propagation, collections and JSON, paint, arithmetic and math,
//! then (after `primitives`) placements, patterns, sweeps, catalog outlines, booleans and blends.

use super::*;

fn straight_polygon(args: &[Val]) -> bool {
    let [Val::Vec(pts)] = args else { return false };
    pts.iter().all(|p| {
        let Val::Vec(c) = p else { return false };
        (2..=4).contains(&c.len()) && c[2..].iter().all(|v| matches!(v, Val::Num(0.0, _)))
    })
}

/// A spatial choice can be ignored only when both arms replay the same
/// field. Compare the evaluated values, including the entire profile (a
/// deferred blend, for instance, can have no regions yet). Never infer
/// identity from a common outline, from samples or from the tags' syntax.
fn same_field(a: &Val, b: &Val) -> bool {
    use Val::*;
    match (a, b) {
        (Num(x, dx), Num(y, dy)) => x.to_bits() == y.to_bits() && dx == dy,
        (Linear(x), Linear(y)) => x == y,
        (Convex(x), Convex(y)) => x == y,
        (Clamped(x), Clamped(y)) => x == y,
        (SegOffset(x), SegOffset(y)) => x == y,
        (Stepped(x), Stepped(y)) => x == y,
        (PeriodicAbs(x), PeriodicAbs(y)) => x == y,
        (DistCircle2D { cx, cy }, DistCircle2D { cx: x, cy: y }) => (cx, cy) == (x, y),
        (DistSeg2D { axes, x0, y0, x1, y1 }, DistSeg2D { axes: other, x0: u, y0: v, x1: s, y1: t }) => (axes, x0, y0, x1, y1) == (other, u, v, s, t),
        (DistRay2D { origin, dir }, DistRay2D { origin: o2, dir: d2 }) => (origin, dir) == (o2, d2),
        (DistDiscZ { cx, cy, cz, radius }, DistDiscZ { cx: x, cy: y, cz: z, radius: r }) => (cx, cy, cz, radius) == (x, y, z, r),
        (Slab(x), Slab(y)) => x == y,
        (HalfSpace(x), HalfSpace(y)) => x == y,
        (Clip(x), Clip(y)) => x == y,
        (Profile(x), Profile(y)) => x == y,
        (PlacedProfile { profile: x, frame: f }, PlacedProfile { profile: y, frame: g }) => x == y && f == g,
        (Field(x), Field(y)) => x == y,
        (Neg(x), Neg(y)) => same_field(x, y),
        (Vec(x), Vec(y)) => x.len() == y.len() && x.iter().zip(y).all(|(u, v)| same_field(u, v)),
        (Region(x), Region(y)) => x == y,
        (Solid(x), Solid(y)) => x == y,
        _ => false,
    }
}

fn invalid_count(name: &str, n: f64) -> Option<Val> {
    if n.is_finite() && n >= 1.0 && n <= (usize::MAX as f64) && (n - n.round()).abs() <= 1e-12 {
        return None;
    }
    Some(Val::Opaque(Refusal::new(
        name,
        "class-2-cell-repeat",
        format!("{name} count must be a positive integer, got {n}"),
        "Use a whole-number repeat count, or export mesh via `ink mesh`.",
    )))
}

// The counting evaluator needs the scalar arguments and the selected
// branches, but no geometry. A deferred value only schedules work. It
// can never decide a refusal or enter a product.
pub(super) const DEFERRED: &str = "deferred";
pub(super) fn deferred() -> Val {
    Val::Opaque(Refusal::new("", DEFERRED, "", ""))
}

fn probe_call(name: &str, args: &[Val]) -> Result<Option<Val>, EvalError> {
    if matches!(name, "repeat-linear" | "repeat-polar" | "pattern-linear" | "pattern-polar")
        && let Some(Val::Num(n, _)) = args.get(1)
        && let Some(r) = invalid_count(name, *n)
    {
        return Ok(Some(r));
    }
    match name {
        "min" | "max" | "emax" | "subtract" if args.iter().all(|v| matches!(v, Val::Num(..))) => return Ok(None),
        "box" | "box-bounds" | "rounded-box" | "sphere" | "cylinder-x" | "cylinder-y" | "cylinder-z" | "capsule-z" | "cone-z" | "torus-z" => {
            for v in args {
                if !as_num(v)?.is_finite() {
                    return Err(EvalError::Runtime(format!("non-finite {name} dimension")));
                }
            }
        }
        "extrude-x" | "extrude-y" | "extrude-z" | "extrude-z-chamfer" | "extrude-z-chamfer-ends" | "extrude-z-round" | "revolve-z" | "polygon" => {}
        "min" | "max" | "emax" | "subtract" | "fillet-union" | "fillet-intersect" | "chamfer-union" | "chamfer-intersect" => {}
        "sweep" | "pipe" | "tube" | "path-sweep" | "sheet-folded" | "timing-tooth-2d" | "timing-teeth-2d" | "belt-along-pieces" | "belt-parts" => {}
        "repeat-linear" | "repeat-polar" | "pattern-linear" | "pattern-polar" | "at-frames" | "twist-z" => {}
        _ => return Ok(None),
    }
    let refused = args.iter().find(|v| matches!(v, Val::Opaque(r) if r.category != DEFERRED));
    Ok(Some(refused.cloned().unwrap_or_else(deferred)))
}

impl InkEvaluator {
    pub(super) fn eval_builtin(&mut self, name: &str, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        if self.counting()
            && let Some(v) = probe_call(name, &args)?
        {
            return Ok(v);
        }
        let result =
            if bounds::live() && args.iter().any(bounds::has_bounds) { self.eval_bounded(name, args, cur_file) } else { self.eval_builtin_unbounded(name, args, cur_file) }?;
        // Catch undefined math before a surrounding min/max can discard it.
        // Infinity itself is valid, e.g. the length of an untrimmed cable.
        if matches!(result, Val::Num(x, _) if x.is_nan()) {
            return Err(EvalError::Runtime(format!("undefined result of {name}")));
        }
        Ok(result)
    }

    pub(super) fn eval_builtin_unbounded(&mut self, name: &str, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        let lvl = level();
        if lvl == 0.0 {
            // Restores the std flag so a std helper run here does not mark an enclosing builtin.
            let saved = RAN_STD.with(|r| r.replace(false));
            let v = self.eval_builtin_core(name, args, cur_file);
            RAN_STD.with(|r| r.set(saved));
            return v;
        }
        // Offset mode: leaves read their own level set; min, max and placements distribute.
        if name == "emax" && lvl > 0.0 {
            return Ok(offset_refusal(name, "an emax grows round its corners (a rolling ball), not as a max: write the shape as a box or extrusion"));
        }
        if matches!(name, "max" | "emax") && EXACT_CTX.get() != Skip && independent_axes_max(&args) {
            return Ok(offset_refusal(
                name,
                "offset-shape reads a max of terms on independent axes (a 2D profile and a z slab, or slabs) as emax, whose grown corners round; write it as (extrude-z profile z0 z1) or a box",
            ));
        }
        if let Some(v) = self.level_leaf(name, &args, lvl)? {
            return Ok(v);
        }
        let saved = RAN_STD.with(|r| r.replace(false));
        let v = self.eval_builtin_core(name, args, cur_file);
        // A std helper run from source (`mirror-union-x`: a min and a mirror) is exact at the
        // level when each builtin it calls is; those answered for themselves.
        let from_std = RAN_STD.with(|r| r.replace(saved));
        let v = v?;
        if !LEVEL_DISTRIBUTIVE.contains(&name) && !from_std && is_geometry(&v) {
            return Ok(offset_refusal(name, format!("`{name}` has no exact offset adapter")));
        }
        Ok(v)
    }

    fn eval_builtin_core(&mut self, name: &str, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        // Propagate any Opaque refusal cleanly for most ops
        let first_opaque = |vs: &[Val]| -> Option<Refusal> {
            vs.iter().find_map(|v| match v {
                Val::Opaque(r) => Some(r.clone()),
                _ => None,
            })
        };

        // A refused argument refuses the result, except where it is data or a function value.
        const TAKES_OPAQUE: &[&str] = &["vec", "map", "reduce", "fold", "apply", "flatten", "concat", "component", "paint-shape", "paint", "select"];
        // `min` and `subtract` read refusals themselves: a consumed leaf is empty to them. Moved
        // or copied it stays empty; read any other way it is refused (see `Refusal::read_as_field`).
        const KEEPS_EMPTY: &[&str] = &[
            "move",
            "rotate-x",
            "rotate-y",
            "rotate-z",
            "mirror-x",
            "mirror-y",
            "mirror-z",
            "place",
            "at-frames",
            "repeat-linear",
            "pattern-linear",
            "repeat-polar",
            "pattern-polar",
            "symmetric-x",
            "symmetric-y",
            "symmetric-z",
            // std's, a union with a mirror image.
            "mirror-union-x",
            "mirror-union-y",
            "mirror-union-z",
        ];
        if !TAKES_OPAQUE.contains(&name) && !matches!(name, "min" | "max" | "subtract") {
            if let Some(mut r) = first_opaque(&args) {
                if KEEPS_EMPTY.contains(&name) {
                    // Rigid placements move the shape, so it is no longer a subset of its unmoved base.
                    r.subset_of = None;
                    return Ok(Val::Opaque(r));
                }
                return Ok(Val::Opaque(r.read_as_field()));
            }
        }
        if level() == 0.0
            && (name == "segment-distance-at" || matches!(args.first(), Some(Val::Wire(_))))
            && let Some(v) = wire::evaluate(name, &args)
        {
            return Ok(v);
        }
        if name == "floor"
            && let [Val::Linear(l)] = args.as_slice()
            && let Some(st) = Stepped::floor(l)
        {
            return Ok(Val::Stepped(st));
        }
        if self.freeform
            && level() == 0.0
            && let Some(v) = freeform::evaluate(name, &args)
        {
            return v;
        }
        if let Some(v) = eval_scalar(name, &args) {
            return v;
        }

        match name {
            // ---------------- Collections & JSON ----------------
            "vec" => Ok(Val::Vec(args)),
            "concat" => {
                let mut out = Vec::new();
                let mut text = String::new();
                for a in args {
                    match a {
                        Val::Vec(vs) => out.extend(vs),
                        Val::Str(t) => text.push_str(&t),
                        Val::Opaque(r) => return Ok(Val::Opaque(r)),
                        other => return Err(EvalError::Runtime(format!("concat expects vecs or strings, got {other:?}"))),
                    }
                }
                Ok(if text.is_empty() || !out.is_empty() { Val::Vec(out) } else { Val::Str(text) })
            }
            "slice" => {
                let Some(Val::Vec(vs)) = args.first() else {
                    return Err(EvalError::Runtime("slice expects (slice vec start [end])".into()));
                };
                // Negative indices count from the end, as Ink's do.
                let n = vs.len() as i64;
                let idx = |v: f64| -> usize {
                    let v = v as i64;
                    (if v < 0 { n + v } else { v }).clamp(0, n) as usize
                };
                let start = idx(args.get(1).map(as_num).transpose()?.unwrap_or(0.0));
                let end = args.get(2).map(as_num).transpose()?.map_or(n as usize, idx);
                Ok(Val::Vec(vs.get(start.min(end)..end).unwrap_or_default().to_vec()))
            }
            "fold" => {
                let [f, init, Val::Vec(vs)] = args.as_slice() else {
                    if let Some(r) = first_opaque(args.get(1..).unwrap_or_default()) {
                        return Ok(Val::Opaque(r));
                    }
                    return Err(EvalError::Runtime("fold expects (fold fn init vec)".into()));
                };
                let mut acc = init.clone();
                for item in vs {
                    acc = self.call_value(f, vec![acc, item.clone()], cur_file)?;
                }
                Ok(acc)
            }
            "apply" => {
                let [f, Val::Vec(vs)] = args.as_slice() else {
                    if let Some(r) = first_opaque(args.get(1..).unwrap_or_default()) {
                        return Ok(Val::Opaque(r));
                    }
                    return Err(EvalError::Runtime("apply expects (apply fn vec)".into()));
                };
                self.call_value(f, vs.clone(), cur_file)
            }
            "range" => {
                let nums = args.iter().map(as_num).collect::<Result<Vec<_>, _>>()?;
                let (from, step, n) = match nums[..] {
                    [end] => (0.0, 1.0, end),
                    [from, end] => (from, 1.0, end - from),
                    [from, end, step] if step != 0.0 => (from, step, ((end - from) / step).ceil()),
                    _ => return Err(EvalError::Runtime("range takes (range end), (range start end) or (range start end step), step not 0".into())),
                };
                Ok(Val::Vec((0..n as usize).map(|i| Val::Num(from + step * i as f64, false)).collect()))
            }
            "char-codes" => match args.first() {
                Some(Val::Str(t)) => Ok(Val::Vec(t.chars().map(|c| Val::Num(c as u32 as f64, false)).collect())),
                _ => Err(EvalError::Runtime("char-codes takes a string".into())),
            },
            "len" => match args.first() {
                Some(Val::Vec(v)) => Ok(Val::Num(v.len() as f64, false)),
                Some(Val::Str(s)) => Ok(Val::Num(s.len() as f64, false)),
                _ => Err(EvalError::Runtime("len expects vec or string".into())),
            },
            "nth" => {
                if args.len() != 2 {
                    return Err(EvalError::Runtime("nth expects (nth vec idx)".into()));
                }
                let i = as_num(&args[1])?;
                match &args[0] {
                    // A negative index counts from the end, as Ink's does.
                    Val::Vec(v) => (if i < 0.0 { v.len() as f64 + i } else { i })
                        .ge(&0.0)
                        .then(|| v.get((if i < 0.0 { v.len() as f64 + i } else { i }) as usize).cloned())
                        .flatten()
                        .ok_or_else(|| EvalError::Runtime(format!("nth index {i} out of bounds for a vec of {}", v.len()))),
                    Val::Opaque(r) => Ok(Val::Opaque(r.clone())),
                    _ => Err(EvalError::Runtime("nth expects a vec".into())),
                }
            }
            "get" => {
                if args.len() < 2 {
                    return Err(EvalError::Runtime("get expects (get map key [default])".into()));
                }
                // Blocker 3: never silently leak default when target record is Opaque!
                if let Val::Opaque(r) = &args[0] {
                    return Ok(Val::Opaque(r.clone()));
                }
                let Val::Str(key) = &args[1] else {
                    return Err(EvalError::Runtime("get key must be string".into()));
                };
                match &args[0] {
                    Val::Map(m) => {
                        if let Some(v) = m.get(key) {
                            Ok(v.clone())
                        } else if let Some(def) = args.get(2) {
                            Ok(def.clone())
                        } else {
                            Err(EvalError::Runtime(format!("key '{key}' not found in map")))
                        }
                    }
                    Val::Frame(m) if matches!(key.as_str(), "origin" | "x" | "y" | "z") => {
                        let r = match key.as_str() {
                            "x" => 0,
                            "y" => 1,
                            "z" => 2,
                            _ => 3,
                        };
                        Ok(Val::Vec(vec![Val::Num(m[r][0], false), Val::Num(m[r][1], false), Val::Num(m[r][2], false)]))
                    }
                    _ => Err(EvalError::Runtime(format!("get: cannot index {:?}", args[0]))),
                }
            }
            "read-json" => {
                let Some(Val::Str(rel)) = args.first() else {
                    return Err(EvalError::Runtime("read-json expects string path".into()));
                };
                self.read_json(rel, cur_file).map(|(_, value)| value)
            }
            "flatten" => {
                // One level, as Ink's: a list of point lists is a list of points.
                let [Val::Vec(items)] = args.as_slice() else {
                    return match args.as_slice() {
                        [Val::Opaque(r)] => Ok(Val::Opaque(r.clone())),
                        _ => Err(EvalError::Runtime("usage: (flatten list-of-lists)".into())),
                    };
                };
                let mut out = Vec::new();
                for item in items {
                    match item {
                        Val::Vec(vs) => out.extend(vs.iter().cloned()),
                        other => out.push(other.clone()),
                    }
                }
                Ok(Val::Vec(out))
            }
            "map" => self.eval_map(&args, cur_file, None),
            "reduce" => {
                if args.len() != 2 {
                    return Err(EvalError::Runtime("reduce expects (reduce fn vec)".into()));
                }
                let vs = match &args[1] {
                    Val::Vec(vs) => vs,
                    Val::Opaque(r) => return Ok(Val::Opaque(r.clone())),
                    _ => return Err(EvalError::Runtime("reduce expects vec".into())),
                };
                if vs.is_empty() {
                    return Err(EvalError::Runtime("reduce on empty vec".into()));
                }
                // Batch min/max, but still let call_value distinguish a bare
                // symbol from a refused call that happens to have the same name.
                match &args[0] {
                    f @ Val::Opaque(r) if matches!(r.op.as_str(), "min" | "max") => self.call_value(f, vs.clone(), cur_file),
                    f => {
                        let mut acc = vs[0].clone();
                        for item in &vs[1..] {
                            acc = self.call_value(f, vec![acc, item.clone()], cur_file)?;
                        }
                        Ok(acc)
                    }
                }
            }

            // ---------------- Painting / Components ----------------
            "paint-shape" => {
                // Let std build each component as a vector so callers can append density.
                // Only its first item, the shape, contributes to the union.
                let mut solids = Vec::new();
                fn collect(v: Val, out: &mut Vec<Val>) -> Result<(), EvalError> {
                    match v {
                        Val::Vec(vs) if matches!(vs.first(), Some(Val::Vec(_))) => {
                            for x in vs {
                                collect(x, out)?;
                            }
                            Ok(())
                        }
                        Val::Vec(vs) => match vs.into_iter().next() {
                            Some(Val::Opaque(r)) if r.subset_of.is_some() || matches!(r.category.as_str(), OFFSET_GONE | DEFERRED) || r.bounds.is_some() => {
                                out.push(Val::Opaque(r));
                                Ok(())
                            }
                            Some(Val::Opaque(r)) => Err(EvalError::Refused(r)),
                            Some(shape) => {
                                out.push(shape);
                                Ok(())
                            }
                            None => Err(EvalError::Runtime("paint-shape of an empty component".into())),
                        },
                        Val::Opaque(r) if r.subset_of.is_some() || matches!(r.category.as_str(), OFFSET_GONE | DEFERRED) || r.bounds.is_some() => {
                            out.push(Val::Opaque(r));
                            Ok(())
                        }
                        Val::Opaque(r) => Err(EvalError::Refused(r)),
                        other => {
                            out.push(other);
                            Ok(())
                        }
                    }
                }
                for a in args {
                    collect(a, &mut solids)?;
                }
                if solids.len() == 1 {
                    return Ok(solids.pop().unwrap_or(Val::Nil));
                }
                self.eval_builtin("min", solids, cur_file)
            }
            "paint" => {
                // `(paint components 1)` extracts color; return nil/vec gracefully
                Ok(Val::Nil)
            }
            "select" => match args.as_slice() {
                [Val::Num(c, _), a, b] => Ok(if *c < 0.0 { a } else { b }.clone()),
                [_, a, b] if same_field(a, b) => Ok(a.clone()),
                // An empty condition says nothing about the selected shape.
                [Val::Opaque(r), ..] => Ok(Val::Opaque(r.clone().read_as_field())),
                // At level zero a negative fallback admits everything outside
                // the slab. Inside it only the profile survives (e.g. a thread
                // on one end of a turned blank). Keep the region, not a distance.
                [span @ Val::Slab(s), profile @ (Val::Profile(_) | Val::PlacedProfile { .. }), Val::Num(c, _)] if level() == 0.0 && s.lo < s.hi && *c < 0.0 => {
                    eval_min(vec![eval_neg(vec![span.clone()])?, profile.clone()])
                }
                // Even numbers and vectors can feed a cutter downstream.
                // Leave the choice opaque. Paint can ignore it, geometry cannot.
                _ => Ok(Val::Opaque(Refusal::new(
                    name,
                    "class-2-field-branch",
                    "A spatial select can change the shape.",
                    "Select face tags on the same solid, or use a Boolean operation.",
                ))),
            },

            // ---------------- Arithmetic, Math & Symbolic Field Ops ----------------
            "+" => eval_add(args),
            "-" => eval_sub(args),
            "*" => eval_mul(args),
            "/" => eval_div(args),
            "neg" => eval_neg(args),
            "abs" => eval_abs(args),
            "sqrt" => Ok(Val::Num(as_num(&args[0])?.sqrt(), false)),
            // A sine or cosine of a coordinate (a twisted wire pair, a helix) is no plane, cone,
            // sphere or torus, and no rational surface: it has no exact B-rep.
            "sin" | "cos" | "tan" | "sin-cos-deg" if args.first().is_some_and(|a| !matches!(a, Val::Num(..) | Val::Opaque(_))) => Ok(Val::Opaque(Refusal::new(
                name,
                "class-3-field-math",
                format!("`{name}` of a spatial field (a twist or helix about an axis): the surface it bounds is not rational, so it has no exact B-rep"),
                "Export mesh via `ink mesh`, or model the feature without a twist.",
            ))),
            "sin-cos-deg" => {
                let a = as_num(&args[0])?.to_radians();
                Ok(Val::Vec(vec![Val::Num(a.sin(), false), Val::Num(a.cos(), false)]))
            }
            "sin" | "cos" | "tan" => {
                let (v, deg) = as_num_deg(&args[0])?;
                let rad = if deg { v.to_radians() } else { v };
                let out = match name {
                    "sin" => rad.sin(),
                    "cos" => rad.cos(),
                    _ => rad.tan(),
                };
                Ok(Val::Num(out, false))
            }
            "clamp" => eval_clamp(args),
            "len2" => eval_len2(args),
            "==" | "!=" | "<" | "<=" | ">" | ">=" => eval_cmp(name, &args),
            "not" => match args.first() {
                Some(Val::Bool(b)) => Ok(Val::Bool(!b)),
                Some(Val::Num(c, _)) => Ok(Val::Num(if *c == 0.0 { 1.0 } else { 0.0 }, false)),
                Some(Val::Opaque(r)) => Ok(Val::Opaque(r.clone())),
                _ => Ok(Val::Opaque(Refusal::new("not", "class-2-field-bool", "Boolean `not` on non-boolean/field value", "Export mesh via `ink mesh`."))),
            },
            _ => self.eval_primitive(name, args, cur_file),
        }
    }

    /// Placements, patterns, Class 2 sweeps, catalog outlines, booleans and blends, then std
    /// helpers; any other name is refused.
    pub(super) fn eval_shape_op(&mut self, name: &str, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        match name {
            // ---------------- Transforms & Patterns ----------------
            "move" => {
                let dx = as_num(&args[1])?;
                let dy = as_num(&args[2])?;
                let dz = args.get(3).map(as_num).transpose()?.unwrap_or(0.0);
                transform_val(args[0].clone(), &ops::mat_translate(dx, dy, dz))
            }
            "rotate-x" | "rotate-y" | "rotate-z" => {
                let m = ops::mat_rotate_axis(Axis::suffix(name).unit(), as_num(&args[1])?).map_err(EvalError::Runtime)?;
                transform_val(args[0].clone(), &m)
            }
            "mirror-x" | "mirror-y" | "mirror-z" => {
                let m = ops::mat_mirror_axis(Axis::suffix(name) as usize).map_err(EvalError::Runtime)?;
                transform_val(args[0].clone(), &m)
            }
            "symmetric-x" | "symmetric-y" | "symmetric-z" => symmetric_val(args[0].clone(), Axis::suffix(name) as usize),
            "scale" => {
                let s = as_num(&args[1])?;
                let m = ops::mat_scale(s).map_err(EvalError::Runtime)?;
                let placed = transform_val(args[0].clone(), &m)?;
                // Ink's scale is |s| f(p/s). The multiplier matters when a
                // coordinate becomes a distance term inside a larger field.
                match placed {
                    Val::Linear(_) | Val::Num(..) | Val::Vec(_) => eval_mul(vec![Val::Num(s.abs(), false), placed]),
                    v => Ok(v),
                }
            }
            "place" => {
                let Val::Frame(m) = args[1] else {
                    return Err(EvalError::Runtime("place expects a frame".into()));
                };
                transform_val(args[0].clone(), &m)
            }
            "point-frames" => {
                let Val::Vec(pts) = &args[0] else {
                    return Err(EvalError::Runtime("point-frames expects vec of points".into()));
                };
                let mut fs = Vec::with_capacity(pts.len());
                for p in pts {
                    let Val::Vec(c) = p else {
                        return Err(EvalError::Runtime("point-frames entry must be vec".into()));
                    };
                    fs.push(Val::Frame(ops::mat_translate(as_num(&c[0])?, as_num(&c[1])?, as_num(&c[2])?)));
                }
                Ok(Val::Vec(fs))
            }
            "at-frames" => {
                let Val::Vec(frames) = &args[1] else {
                    return Err(EvalError::Runtime("at-frames expects vec of frames".into()));
                };
                let mut items = Vec::with_capacity(frames.len());
                for f in frames {
                    let Val::Frame(m) = f else {
                        return Err(EvalError::Runtime("at-frames element must be frame".into()));
                    };
                    items.push(transform_val(args[0].clone(), m)?);
                }
                self.eval_builtin("min", items, cur_file)
            }
            "repeat-linear" | "pattern-linear" => {
                let count_f = as_num(&args[1])?;
                if let Some(r) = invalid_count(name, count_f) {
                    return Ok(r);
                }
                let count = count_f.round() as usize;
                let (dx, dy, dz) = match args.get(2) {
                    Some(Val::Vec(v)) => (as_num(&v[0])?, as_num(&v[1])?, v.get(2).map(as_num).transpose()?.unwrap_or(0.0)),
                    _ => (as_num(&args[2])?, args.get(3).map(as_num).transpose()?.unwrap_or(0.0), args.get(4).map(as_num).transpose()?.unwrap_or(0.0)),
                };
                // Fast path: if `args[0]` lies strictly inside the base cell `[-|d|/2, |d|/2]`
                // along step `d`, every translated copy lies strictly inside its own cell without
                // recomputing `body.bounds()` O(count * bodies) times in `in_cell`.
                let fits_in_cell = name == "repeat-linear" && super::cells::fits_in_base_cell(&args[0], [dx, dy, dz]);
                let mut items = Vec::with_capacity(count);
                for i in 0..count {
                    let k = i as f64;
                    let copy = transform_val(args[0].clone(), &ops::mat_translate(k * dx, k * dy, k * dz))?;
                    if name == "repeat-linear" && !fits_in_cell {
                        match super::cells::in_cell(copy, [dx, dy, dz], i, count) {
                            Ok(Some(c)) => items.push(c),
                            Ok(None) => {}
                            Err(refusal) => return Ok(refusal),
                        }
                    } else {
                        items.push(copy);
                    }
                }
                if items.is_empty() {
                    return Err(EvalError::Runtime("repeat-linear: no copy lies in its cell".into()));
                }
                self.eval_builtin("min", items, cur_file)
            }
            "repeat-polar" | "pattern-polar" => {
                let count_f = as_num(&args[1])?;
                if let Some(r) = invalid_count(name, count_f) {
                    return Ok(r);
                }
                let count = count_f.round() as usize;
                let step = 360.0 / (count.max(1) as f64);
                let mut items = Vec::with_capacity(count);
                for i in 0..count {
                    let m = ops::mat_rotate_axis([0.0, 0.0, 1.0], (i as f64) * step).map_err(EvalError::Runtime)?;
                    items.push(transform_val(args[0].clone(), &m)?);
                }
                if name == "repeat-polar" && !crate::region::within_wedge(&args[0], count) {
                    items = crate::region::polar_pieces(items)?;
                }
                self.eval_builtin("min", items, cur_file)
            }

            // ---------------- Class 2 adapters: loft-z, sweep, tube ----------------
            "twist-z" if self.freeform && level() == 0.0 => {
                if args.len() != 2 {
                    return Err(EvalError::Runtime("twist-z expects (twist-z shape deg-per-mm)".into()));
                }
                let deg_per_mm = as_num(&args[1])?;
                if deg_per_mm.abs() <= 1e-12 {
                    return Ok(args[0].clone());
                }
                match Region::of(args[0].clone()) {
                    Ok(reg) if reg.planar() => Ok(Val::Region(Region::Twisted { profile: Box::new(reg), deg_per_mm })),
                    Ok(_) => Ok(Val::Opaque(Refusal::new(
                        "twist-z",
                        "class-3-field-math",
                        "`twist-z` under --freeform supports twisting a planar (2D) profile or region about Z only.",
                        "Export mesh via `ink mesh`.",
                    ))),
                    Err(v) => Ok(v),
                }
            }
            // A failed analytic loft is a request for fitting in freeform
            // mode. Leave that work to the parallel build.
            "loft-z" if self.freeform && self.counting() => Ok(deferred()),
            "loft-z" => {
                let exact = eval_loft_z(&args, self.counting())?;
                if self.freeform && matches!(exact, Val::Opaque(_)) { sections::loft(&args, 0.0) } else { Ok(exact) }
            }
            "sweep" => paths::sweep(&args),
            "pipe" if paths::plain_pipe(&args) => paths::pipe(&args),
            "tube" => paths::tube(&args),

            // `(unit v)`: v over its length (a path's up, a tangent).
            "unit" if matches!(args.first(), Some(Val::Vec(xs)) if xs.iter().all(|x| matches!(x, Val::Num(..)))) => {
                let Some(Val::Vec(xs)) = args.first() else { unreachable!() };
                let v: Vec<f64> = xs.iter().filter_map(|x| if let Val::Num(n, _) = x { Some(*n) } else { None }).collect();
                let n = v.iter().map(|c| c * c).sum::<f64>().sqrt();
                if !(n > 0.0) {
                    return Err(EvalError::Runtime("(unit v) of a zero vector".into()));
                }
                Ok(Val::Vec(v.into_iter().map(|c| Val::Num(c / n, false)).collect()))
            }

            // std's polygon-distance selects the polygon inside and the closest
            // segment outside. At level zero both give the same straight boundary.
            // Keep the outline, never polygon's exterior half-plane field.
            "polygon-distance" if level() == 0.0 && straight_polygon(&args) => {
                let mut value = self.eval_primitive("polygon", args, cur_file)?;
                if let Val::Profile(p) = &mut value {
                    p.field = None;
                    p.provenance = vec![name.into()];
                }
                Ok(value)
            }

            // ---------------- std's ISO 53 rack (straight flanks, repeated without end along x) ----------------
            "involute-rack-2d" if level() == 0.0 => Ok(involute_rack(&args)
                .unwrap_or_else(|why| Val::Opaque(Refusal::new(name, "class-2-rack", format!("std `involute-rack-2d` is not replayed: {why}"), "Export mesh via `ink mesh`.")))),

            // ---------------- std's timing pulleys and belts (folded fields, exact outlines) ----------------
            "timing-tooth-2d" | "timing-teeth-2d" | "belt-along-pieces" | "belt-parts" => {
                let refuse = |why: String| Ok(Val::Opaque(Refusal::new(name, "class-2-timing", why, "Export mesh via `ink mesh`.")));
                let res = match name {
                    "timing-tooth-2d" => timing_tooth(&args),
                    "timing-teeth-2d" => timing_teeth(&args),
                    _ => belt_along(&args),
                };
                match res {
                    Ok(v) => Ok(v),
                    Err(why) => refuse(why),
                }
            }
            "path-sweep" => paths::path_sweep(&args),
            "path-piece" => paths::path_piece(&args),

            // ---------------- std's sheet metal, folded (planes and cylinders) ----------------
            "sheet-folded" => self.sheet_folded(&args),

            // ---------------- Booleans ----------------
            "min" => eval_min(args),
            // emax rounds outside its corners: its field is no max of its terms' fields.
            "max" => eval_max(args),
            "emax" => eval_max_inner(args),
            "subtract" => eval_subtract(args),

            // ---------------- 2D & 3D Edge Blends ----------------
            "fillet-union" | "chamfer-union" | "fillet-intersect" | "chamfer-intersect" => eval_edge_blend(name, args),

            other => {
                // A std helper not built in here runs from its own Ink definition.
                if let Some(cl) = std_lib().fns.get(other).cloned() {
                    let v = self.apply_closure(&cl, &args);
                    RAN_STD.with(|r| r.set(true));
                    let own = !args.iter().any(holds_refusal);
                    return Ok(match v {
                        Ok(Val::Opaque(r)) if own => Val::Opaque(std_refusal_hint(other, r)),
                        Ok(v) => v,
                        Err(EvalError::Refused(r)) if own => Val::Opaque(std_refusal_hint(other, r)),
                        Err(EvalError::Refused(r)) => Val::Opaque(r),
                        Err(EvalError::Runtime(msg)) => Val::Opaque(Refusal::new(
                            other,
                            "class-2-unsupported-op",
                            format!("std `{other}` is not replayed: {msg}"),
                            "Draw it from boxes, cylinders, cones, extrusions, revolves, cuts and chamfers, or export a mesh with `ink mesh`.",
                        )),
                    });
                }
                Ok(Val::Opaque(Refusal::new(
                    other,
                    "class-2-unsupported-op",
                    format!("STEP export does not know the operation `{other}`"),
                    "Draw it from boxes, cylinders, cones, extrusions, revolves, cuts and chamfers, or export a mesh with `ink mesh`.",
                )))
            }
        }
    }
}

fn holds_refusal(v: &Val) -> bool {
    match v {
        Val::Opaque(_) => true,
        Val::Vec(vs) => vs.iter().any(holds_refusal),
        _ => false,
    }
}

/// A refusal raised inside std helper `name` (not passed in through its arguments), said in
/// the helper's terms, with what exports instead where that is known. The outermost helper the
/// model called speaks last: `pipe`'s refusal arises in `segment-distance-at`, but `pipe` is
/// what the model wrote. The operation's own message stays, in parentheses.
pub(super) fn std_refusal_hint(name: &str, mut r: Refusal) -> Refusal {
    if r.category == EVAL_ERROR {
        return r;
    }
    let (what, route) = match name {
        // Read in 2D (profiles) and 3D alike: only the 3D entry point knows a rod is a tube.
        "segment-distance-at" | "polyline-distance-at" | "polyline-distance-2d" => {
            ("the distance to a segment or polyline (a projection clamped to each segment) is not an analytic B-rep leaf", None)
        }
        "polyline-distance" => (
            "the distance to a polyline (a projection clamped to each segment) is not an analytic B-rep leaf",
            Some("A round rod, `(- (polyline-distance pts) r)` or `(tube pts r)`, is built as a tube; otherwise export mesh via `ink mesh`."),
        ),
        "pipe" => (
            "a `pipe` is replayed only along a path of plain points with plain radii",
            Some("Give `pipe` plain numbers, or a solid rod `(tube pts r)` is built as a tube (round ends, no bore); otherwise export mesh via `ink mesh`."),
        ),
        _ => ("", None),
    };
    let detail = r.detail.get_or_insert_with(|| r.message.clone()).clone();
    r.message = if what.is_empty() { format!("std `{name}` is not replayed: {detail}") } else { format!("std `{name}` is not replayed: {what} ({detail})") };
    if let Some(route) = route {
        r.route_to = route.into();
    }
    r
}

/// Why a scalar function of a spatial field is refused.
fn field_math_why(name: &str) -> String {
    if name == "atan2" {
        // DIN 127 spring faces rise with the angle; knurls and six-lobe recesses vary their radius with cos(n·angle).
        return "`atan2` of a spatial field is the angle about an axis: a surface that rises with it (a split washer's helicoid spring faces) or whose radius varies with it (a knurl or six-lobe Torx recess, radius modulated by cos(n·angle)) is not a plane, cylinder, cone, sphere or torus, so it has no exact analytic B-rep".into();
    }
    format!("`{name}` here is of a number that varies over the shape, a surface STEP export cannot work out exactly")
}

/// Ink's scalar builtins on numbers (load-time math); `None` for any other name.
fn eval_scalar(name: &str, args: &[Val]) -> Option<Result<Val, EvalError>> {
    let f: fn(&[f64]) -> f64 = match name {
        // One zero, as in Ink: the negative x axis is at +180 degrees from either side.
        "atan2" => |a| (a[0] + 0.0).atan2(a[1] + 0.0),
        "pow" => |a| a[0].powf(a[1]),
        "square" => |a| a[0] * a[0],
        "exp" => |a| a[0].exp(),
        "ln" => |a| a[0].ln(),
        "floor" => |a| a[0].floor(),
        "deg->rad" => |a| a[0].to_radians(),
        // An angle supplied with a unit is already stored in degrees. Like Ink,
        // strip the unit here and convert only bare radians.
        "rad->deg" if matches!(args, [Val::Num(_, true)]) => |a| a[0],
        "rad->deg" => |a| a[0].to_degrees(),
        _ => return None,
    };
    let arity = if matches!(name, "atan2" | "pow") { 2 } else { 1 };
    if args.len() != arity {
        return Some(Err(EvalError::Runtime(format!("{name} takes {arity} argument(s)"))));
    }
    let mut xs = Vec::with_capacity(arity);
    for a in args {
        match a {
            Val::Num(v, _) => xs.push(*v),
            Val::Opaque(r) => return Some(Ok(Val::Opaque(r.clone()))),
            _ => {
                return Some(Ok(Val::Opaque(Refusal::new(name, "class-2-field-math", field_math_why(name), "Export mesh via `ink mesh`."))));
            }
        }
    }
    if name == "ln" && xs[0] == 0.0 {
        return Some(Err(EvalError::Runtime("undefined construction scalar: ln of zero".into())));
    }
    let out = f(&xs);
    if xs.iter().all(|v| v.is_finite()) && !out.is_finite() {
        return Some(Err(EvalError::Runtime(format!("undefined construction scalar: {name} produced non-finite value"))));
    }
    Some(Ok(Val::Num(out, false)))
}

/// std's `(involute-rack-2d mo pa backlash)`, ISO 53's basic rack along x, teeth facing +y: its
/// region `<= 0` is the fill below the roots, `y <= -1.25 mo`, and one straight-flanked tooth
/// about each multiple of the pitch `pi mo` (`u <= p/4 - backlash/2 - y tan pa` for `u` the
/// distance to it, under the tip `y <= mo`). So it is a tooth repeated without end along x (the
/// cell carried below its root into the fill, short of its period's walls) united with that
/// half-plane: an unbounded region, built once its stock bounds it in x.
fn involute_rack(args: &[Val]) -> Result<Val, String> {
    let [Val::Num(mo, _), Val::Num(pa, _), Val::Num(backlash, _)] = args else {
        return Err("only of a plain module, pressure angle and backlash".into());
    };
    let (mo, pa, backlash) = (*mo, *pa, *backlash);
    let (p, tan) = (std::f64::consts::PI * mo, pa.to_radians().tan());
    let half = |y: f64| 0.25 * p - 0.5 * backlash - y * tan;
    let (tip, root) = (mo, -1.25 * mo);
    if !(mo > 0.0 && pa > 0.0 && pa < 90.0 && half(tip) > 1e-9 * p && half(root) < 0.5 * p * (1.0 - 1e-9)) {
        return Err(format!("a rack of module {mo}, {pa} degrees and backlash {backlash} has teeth that come to a point below the tip or meet above the root"));
    }
    // Into the fill halfway to where the flanks would reach the period's walls.
    let foot = root - 0.5 * (0.5 * p - half(root)) / tan;
    let verts = [(-half(foot), foot, 0.0), (half(foot), foot, 0.0), (half(tip), tip, 0.0), (-half(tip), tip, 0.0)];
    let cell = Profile2D { regions: ops::polygon_2d(&verts)?, provenance: vec!["involute-rack-2d".into()], ..Default::default() };
    let below = Region::Clip(ClipItem::HalfSpace(HalfSpaceVal { normal: [0.0, 1.0, 0.0], offset: root }));
    Ok(Val::Region(Region::Min(vec![Region::Periodic { cell, periods: [Some((p, 0.0)), None] }, below])))
}
