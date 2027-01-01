//! Offset mode (Class 2 adapters): shapes re-read at another level (`(- f d)`, `offset-shape`,
//! `shell`), level-set leaves, `at-step`, `warp`, and the exact `loft-z` / sweep helpers.

use super::*;

/// Ink rewrites a shared max only if every path to it preserves sign. STEP
/// replays a tree without Ink's node identities, so it cannot prove that
/// rounded and raw polygon reads in one distance operation are disjoint.
#[derive(Default)]
pub(super) struct PolygonReads {
    raw: bool,
    rounded: bool,
}

/// Only axis-aligned loops can become rounded rectangle unions. Use
/// Ink's polygon allowance because cancellation near zero can move a
/// computed coordinate many ulps while barely moving the edge.
fn may_rebuild(vertices: &[[f64; 3]]) -> bool {
    if !(4..=96).contains(&vertices.len()) {
        return false;
    }
    let span = |k: usize| {
        let (lo, hi) = vertices.iter().map(|p| p[k]).fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
        hi - lo
    };
    let eps = 1e-9 * span(0).hypot(span(1)).max(1e-300);
    vertices.iter().zip(vertices.iter().cycle().skip(1)).all(|(a, b)| (a[0] - b[0]).abs() <= eps || (a[1] - b[1]).abs() <= eps)
}

pub(super) fn circle_consumed(radius: f64) -> bool {
    radius <= 1e-9
}

/// At negative levels the extrusion is just max(profile, slab). Growing
/// its rounded ends also needs an exact exterior distance up to the level.
pub(super) fn offset_extrusion(head: &str, lo: f64, hi: f64, lvl: f64, mut read: impl FnMut(f64) -> Result<Val, EvalError>) -> Result<Val, EvalError> {
    let plain = |v| match v {
        Val::Profile(p) if p.deferred_blend.is_none() && p.threads.is_empty() => Ok(p),
        Val::Opaque(r) => Err(Val::Opaque(r)),
        _ => Err(offset_refusal(head, "offsetting an extrusion of anything but a plain 2D profile is not replayed")),
    };
    if lvl > 0. {
        let p = match plain(read(0.)?) {
            Ok(p) => p,
            Err(v) => return Ok(v),
        };
        if !p.exact.0 {
            return Ok(offset_refusal(
                head,
                "growing an extrusion needs a profile whose field is the true distance outside it; Ink's polygon mitres its corners (a bound, not the distance) and overlapping 2D booleans under-measure, so that level set is not an analytic offset",
            ));
        }
        if p.grow_limit <= lvl {
            return Ok(offset_refusal(
                head,
                format!(
                    "growing this extrusion by {lvl} mm closes a gap or hole in its profile (or the profile is a union whose pieces may merge), where Ink's grown top dips; its exact offset is not replayed"
                ),
            ));
        }
    }
    let mut p = match plain(read(lvl)?) {
        Ok(p) => p,
        Err(v) => return Ok(v),
    };
    if hi - lo + 2. * lvl <= 1e-9 {
        return Ok(offset_refusal(head, format!("an offset of {lvl} mm consumes the whole extrusion")));
    }
    let ax = head.chars().last().unwrap();
    let b = if lvl < 0. {
        ops::extrude_regions(&p.regions, ax, lo - lvl, hi + lvl).map_err(EvalError::Runtime)?
    } else {
        match class2::extrude_rounded(&p.regions, ax, lo - lvl, hi + lvl, lvl) {
            Ok(b) => b,
            Err(e) => return Ok(offset_refusal(head, e)),
        }
    };
    p.provenance.push(format!("{head}@offset"));
    Ok(Val::Solid(SolidVal::single(b, p.provenance, vec![])))
}

impl InkEvaluator {
    // Only needed for a possible rectangle rebuild. Follow a literal
    // through an alias or function argument, but no arithmetic or branches.
    fn plain_vertices(&mut self, points: &SExpr, env: &Env) -> bool {
        match points {
            SExpr::Num(..) => true,
            SExpr::Sym(s) => env.recipe(s).is_some_and(|r| self.plain_vertices(&r.expr, &r.env)),
            SExpr::List(xs) => match xs.as_slice() {
                [SExpr::Sym(op), SExpr::Str(_)] if op == "read-json" => !self.has_closure(env, op),
                [SExpr::Sym(op), object, SExpr::Str(_)] if op == "get" => !self.has_closure(env, op) && self.plain_vertices(object, env),
                [SExpr::Sym(op), values @ ..] if op == "vec" => !self.has_closure(env, op) && values.iter().all(|v| self.plain_vertices(v, env)),
                _ => false,
            },
            _ => false,
        }
    }

    /// Read a subexpression at its level with only the rewrites that reach it.
    fn in_context<T>(&mut self, (lvl, axis, exact): Made, f: impl FnOnce(&mut Self) -> T) -> T {
        let prev = (LEVEL.replace(lvl), OFF_AXIS.replace(axis), EXACT_CTX.replace(exact));
        let out = f(self);
        LEVEL.set(prev.0);
        OFF_AXIS.set(prev.1);
        EXACT_CTX.set(prev.2);
        out
    }

    /// Binary + and - can be scalar arithmetic all the way down a recursive
    /// call. Keep the larger geometry adapters off the stack while reading
    /// their operands. Only a field and a constant need a shifted level.
    #[inline(never)]
    pub(super) fn eval_shift(
        &mut self,
        head: &str,
        items: &[SExpr],
        env: &Rc<Env>,
        cur_file: &Path,
        inst: &HashMap<String, (Mat4, HashMap<String, Mat4>)>,
    ) -> Result<Val, EvalError> {
        let (lvl, axis, exact) = made_in();
        let read = |this: &mut Self, e: &SExpr, ctx: Made| this.in_context(ctx, |t| t.eval_expr_with_insts(e, env, cur_file, inst));
        let raw = |this: &mut Self, e: &SExpr, at| read(this, e, (at, Skip, Skip));
        // Classify at the original surface. A provisional offset can consume
        // a profile before we know the shift and whether its axis is a wall.
        let a = raw(self, &items[1], 0.0)?;
        let b = raw(self, &items[2], 0.0)?;
        match (head, &a, &b) {
            ("-", Val::DistPolyline2D { paths, cap }, Val::Num(d, _)) => {
                return paths::capped_offset(paths, *cap, *d);
            }
            ("+", Val::DistPolyline2D { paths, cap }, Val::Num(d, _)) | ("+", Val::Num(d, _), Val::DistPolyline2D { paths, cap }) => {
                return paths::capped_offset(paths, *cap, -*d);
            }
            _ => {}
        }
        let shiftable = |v: &Val| level_dependent(v) && !matches!(v, Val::Profile(p) if p.thread_base.is_some());
        let (field, by, d) = match (head, &a, &b) {
            ("-", f, Val::Num(d, _)) if shiftable(f) => (1, 2, *d),
            ("+", f, Val::Num(d, _)) if shiftable(f) => (1, 2, -*d),
            ("+", Val::Num(d, _), f) if shiftable(f) => (2, 1, -*d),
            _ => return self.eval_builtin(head, vec![a, b], cur_file),
        };
        let v = if d == 0.0 && (axis != Skip || exact != Skip) {
            let folded = self.folded_identity(head, &items[by], env);
            read(self, &items[field], (lvl, axis.through(folded), exact.through(folded)))?
        } else {
            // A shift back to level zero can reuse a cached shape
            // without visiting its leaves. Sharing is then unknown.
            if lvl != 0.0 && lvl + d == 0.0 {
                self.polygon_reads.raw = true;
            }
            raw(self, &items[field], lvl + d)?
        };
        Ok(tag_offset(v, "offset"))
    }

    /// Class 2 forms that read their operands at another level (Ink's offsets, shells and
    /// complements), and level-dependent forms in offset mode. `None`: not one of them.
    pub(super) fn eval_class2_form(
        &mut self,
        head: &str,
        items: &[SExpr],
        env: &Rc<Env>,
        cur_file: &Path,
        inst: &HashMap<String, (Mat4, HashMap<String, Mat4>)>,
    ) -> Result<Option<Val>, EvalError> {
        let (lvl, axis, exact) = made_in();
        let read = |this: &mut Self, e: &SExpr, ctx: Made| this.in_context(ctx, |t| t.eval_expr_with_insts(e, env, cur_file, inst));
        let ev = |this: &mut Self, e: &SExpr, at| read(this, e, (at, axis, exact));
        // A shift or abs reads the field's magnitude. Neither revolve's axis removal
        // nor distance::exact may cross it. An inner offset starts its own rewrite.
        let raw = |this: &mut Self, e: &SExpr, at| read(this, e, (at, Skip, Skip));
        // Each distance rewrite has its own root. Keep the reads of all its
        // branches, even one that disappears at the requested level.
        let distance = |this: &mut Self, at, off_axis| {
            let previous = std::mem::take(&mut this.polygon_reads);
            let value = read(this, &items[1], (at, off_axis, WORLD));
            let reads = std::mem::replace(&mut this.polygon_reads, previous);
            // A nested rewrite owns its new emaxes, but a max it left under
            // arithmetic is still reachable from every enclosing rewrite.
            // At level zero a binding can return cached geometry (or an
            // empty field) without visiting the arithmetic that made it.
            this.polygon_reads.raw |= reads.raw || (lvl != 0.0 && at == 0.0);
            if reads.raw && reads.rounded {
                return Ok(offset_refusal(head, "a polygon may be shared with arithmetic that prevents Ink from rounding its corners"));
            }
            value
        };
        let threaded = |v: &Val| matches!(v, Val::Profile(p) if p.thread_base.is_some());
        let refuse_non_shape = |op: &str, v: Val, usage: &str| match v {
            Val::Opaque(r) => Val::Opaque(r),
            _ => offset_refusal(op, usage),
        };
        Ok(match head {
            // (shell f t) = f <= t/2 less f < -t/2 (std: offset-shape both ways).
            "shell" => {
                let usage = "`shell` takes a shape and a wall thickness: (shell shape thickness)";
                if items.len() != 3 {
                    return Ok(Some(offset_refusal("shell", usage)));
                }
                let t = match ev(self, &items[2], 0.0)? {
                    Val::Num(t, _) if t > 0.0 => t,
                    other => return Ok(Some(refuse_non_shape("shell", other, usage))),
                };
                let h = 0.5 * t + lvl;
                if h <= 0.0 {
                    return Ok(Some(offset_refusal("shell", "the wall vanishes at this level")));
                }
                let outer = distance(self, h, Skip)?;
                if !is_geometry(&outer) || threaded(&outer) {
                    return Ok(Some(refuse_non_shape("shell", outer, usage)));
                }
                let inner = distance(self, -h, Skip)?;
                if let Val::Opaque(r) = inner {
                    return Ok(Some(Val::Opaque(r)));
                }
                let mut out = eval_subtract(vec![outer, inner])?;
                if let Val::Solid(sv) = &mut out {
                    sv.provenance.push("shell".into());
                }
                Some(out)
            }
            // (offset-shape f d) = f <= d.
            "offset-shape" => {
                let usage = "`offset-shape` takes a shape and a distance: (offset-shape shape d)";
                if items.len() != 3 {
                    return Ok(Some(offset_refusal("offset-shape", usage)));
                }
                let Val::Num(d, _) = ev(self, &items[2], 0.0)? else {
                    return Ok(Some(offset_refusal("offset-shape", usage)));
                };
                let keep_axis = if axis != Skip && d == 0.0 { axis.through(self.folded_identity(head, &items[2], env)) } else { Skip };
                let v = distance(self, lvl + d, keep_axis)?;
                Some(if is_geometry(&v) && !threaded(&v) { tag_offset(v, "offset-shape") } else { refuse_non_shape("offset-shape", v, usage) })
            }
            // A rod, (- (polyline-distance pts) r), is std's (tube pts r) less its path check:
            // the same field, built (and certified) as the tube.
            "-" if items.len() == 3
                && matches!(&items[1], SExpr::List(c) if c.len() == 2 && matches!(&c[0], SExpr::Sym(s) if s == "polyline-distance"))
                && !self.has_closure(env, "polyline-distance")
                && !self.has_closure(env, "tube")
                && matches!(ev(self, &items[2], 0.0)?, Val::Num(..)) =>
            {
                let SExpr::List(call) = &items[1] else { unreachable!() };
                let tube = SExpr::List(vec![SExpr::Sym("tube".into()), call[1].clone(), items[2].clone()]);
                Some(ev(self, &tube, lvl)?)
            }
            // A stroke in another plane is the same capsule union with
            // its two coordinates supplied by the caller (e.g. a bent lead).
            "-" | "+"
                if items.len() == 3
                    && let SExpr::List(call) = &items[1]
                    && matches!(call.as_slice(), [SExpr::Sym(s), _, _] if s == "polyline-distance-at")
                    && !self.has_closure(env, "polyline-distance-at")
                    && let Val::Vec(uv) = raw(self, &call[1], 0.)?
                    && let [Val::Linear(u), Val::Linear(v)] = uv.as_slice()
                    && let Val::Num(d, _) = raw(self, &items[2], 0.)? =>
            {
                let pts = raw(self, &call[2], 0.)?;
                let profile = paths::polyline_2d_offset(&pts, if head == "-" { lvl + d } else { lvl - d })?;
                Some(match profile {
                    Val::Profile(p) => warp_profile_2d(p, u, v)?,
                    other => other,
                })
            }
            // A 2D polyline offset, (- (polyline-distance-2d pts) r): union of 2D capsules at radius r + lvl.
            "-" | "+"
                if items.len() == 3
                    && matches!(&items[1], SExpr::List(c) if c.len() == 2 && matches!(&c[0], SExpr::Sym(s) if s == "polyline-distance-2d"))
                    && !self.has_closure(env, "polyline-distance-2d")
                    && matches!(ev(self, &items[2], 0.0)?, Val::Num(..)) =>
            {
                let SExpr::List(call) = &items[1] else { unreachable!() };
                let pts = ev(self, &call[1], 0.0)?;
                let Val::Num(d, _) = ev(self, &items[2], 0.0)? else { unreachable!() };
                let r = if head == "-" { d + lvl } else { lvl - d };
                Some(paths::polyline_2d_offset(&pts, r)?)
            }
            // (neg f) <= l  <=>  f >= -l: the complement of f read at -l.
            "neg" if lvl != 0.0 && items.len() == 2 => Some(eval_neg(vec![ev(self, &items[1], -lvl)?])?),
            "-" if lvl != 0.0 && items.len() == 2 => Some(eval_neg(vec![ev(self, &items[1], -lvl)?])?),
            // subtract = max(a, neg b ...): its tools are read at -l.
            "subtract" if lvl != 0.0 && items.len() >= 3 => {
                let mut args = vec![ev(self, &items[1], lvl)?];
                for t in &items[2..] {
                    args.push(ev(self, t, -lvl)?);
                }
                if exact != Skip && independent_axes_max(&args) {
                    return Ok(Some(offset_refusal("subtract", "offset-shape reads this subtract (a max of terms on independent axes) as emax, whose grown corners round")));
                }
                Some(eval_subtract(args)?)
            }
            // |f| <= l: the wall within l of f's surface (a manual shell, `(- (abs f) t)`).
            "abs" if items.len() == 2 => {
                let v = raw(self, &items[1], lvl)?;
                if !is_geometry(&v) {
                    Some(eval_abs(vec![v])?)
                } else if lvl > 0.0 {
                    let inner = raw(self, &items[1], -lvl)?;
                    Some(eval_subtract(vec![v, inner])?)
                } else {
                    Some(Val::Opaque(Refusal::new(
                        "abs",
                        "class-2-manual-shell",
                        "`abs` of a shape is a zero-thickness wall; give it a thickness, `(- (abs f) half-wall)`, or use `(shell f wall)`.",
                        "Use `(shell f wall)` or export mesh via `ink mesh`.",
                    )))
                }
            }
            // A placement can mix coordinates before Ink tests the independence
            // of a max's terms. Preserve the operation, not just its final matrix.
            "rotate-x" | "rotate-y" | "rotate-z" | "place" | "at-frames" if exact != Skip && items.len() == 3 => {
                let arg = raw(self, &items[2], 0.0)?;
                let axes = if head == "at-frames" && !matches!(&arg, Val::Vec(v) if v.len() == 1) {
                    // A single B-rep cannot stand in for differently rounded copies.
                    Unknown
                } else {
                    self.placed_distance(exact, head, &items[2..], env)
                };
                let shape = read(self, &items[1], (lvl, axis, axes))?;
                Some(self.eval_builtin(head, vec![shape, arg], cur_file)?)
            }
            // (scale f s) = |s| f(p / s): read f at l / |s|.
            "scale" if lvl != 0.0 && items.len() == 3 => {
                let Val::Num(sc, d) = ev(self, &items[2], 0.0)? else {
                    return Ok(None);
                };
                if sc.abs() < 1e-12 {
                    return Ok(None);
                }
                // The positive multiplier preserves the axis rule, but blocks
                // distance::exact unless the kernel folds it away.
                let keep_exact = if exact != Skip && sc.abs() == 1.0 { exact.through(self.folded_identity(head, &items[2], env)) } else { Skip };
                let v = read(self, &items[1], (lvl / sc.abs(), axis, keep_exact))?;
                Some(self.eval_builtin("scale", vec![v, Val::Num(sc, d)], cur_file)?)
            }
            "extrude-x" | "extrude-y" | "extrude-z" if lvl != 0.0 && items.len() == 4 => {
                let (Val::Num(a0, _), Val::Num(a1, _)) = (ev(self, &items[2], 0.0)?, ev(self, &items[3], 0.0)?) else {
                    return Ok(None);
                };
                if head == "extrude-z"
                    && lvl > 0.
                    && exact == Skip
                    && axis == Skip
                    && a0 < a1
                    && let SExpr::List(poly) = &items[1]
                    && let [SExpr::Sym(name), pts] = poly.as_slice()
                    && name == "polygon"
                    && !self.has_closure(env, name)
                    && let Val::Vec(vs) = ev(self, pts, 0.)?
                {
                    self.check_polygon_input().map_err(EvalError::Runtime)?;
                    self.polygon_reads.raw = true;
                    let mut vertices = Vec::new();
                    for v in vs {
                        let Val::Vec(c) = v else { return Ok(Some(offset_refusal(head, "invalid polygon vertex"))) };
                        if !(2..=4).contains(&c.len()) || c.iter().skip(2).any(|a| !matches!(as_num(a), Ok(0.0))) {
                            return Ok(Some(offset_refusal(head, "only straight-edged polygons can grow with their extrusion")));
                        }
                        vertices.push([as_num(&c[0])?, as_num(&c[1])?, 0.]);
                    }
                    if may_rebuild(&vertices) && !self.plain_vertices(pts, env) {
                        return Ok(Some(offset_refusal(head, "Rounding computed polygon coordinates could switch between square and round corners. Use literal vertices.")));
                    }
                    return Ok(Some(match class2::growth::grow_polygon(&vertices, a0, a1, lvl) {
                        Ok(b) => Val::Solid(SolidVal::single(b, vec!["polygon@offset".into(), POLYGON_LEVEL.into()], vec![])),
                        Err(e) => offset_refusal(head, e),
                    }));
                }
                Some(offset_extrusion(head, a0.min(a1), a0.max(a1), lvl, |at| ev(self, &items[1], at))?)
            }
            "loft-z" if self.freeform && lvl != 0.0 && exact == Skip => {
                let args = items[1..].iter().map(|a| raw(self, a, 0.0)).collect::<Result<Vec<_>, _>>()?;
                Some(sections::loft(&args, lvl)?)
            }
            // Ink's revolve-z reads g at (radius, z): its level set is g's, revolved.
            "revolve-z" if lvl != 0.0 && items.len() == 2 => {
                let profile_axes = self.placed_distance(exact, head, &[], env);
                let g = read(self, &items[1], (lvl, Apply(()), profile_axes))?;
                match g {
                    Val::Profile(p) if p.deferred_blend.is_none() && p.threads.is_empty() => {
                        let half = class2::clip_right(&p.regions).map_err(EvalError::Runtime)?;
                        if half.is_empty() {
                            return Ok(Some(offset_refusal(head, format!("an offset of {lvl} mm consumes the whole revolved profile"))));
                        }
                        let b = ops::revolve_z_regions(&half).map_err(EvalError::Runtime)?;
                        let mut prov = p.provenance;
                        prov.push("revolve-z@offset".into());
                        Some(Val::Solid(SolidVal::single(b, prov, vec![])))
                    }
                    other => Some(refuse_non_shape(head, other, "offsetting a revolve of anything but a plain 2D profile is not replayed")),
                }
            }
            _ => None,
        })
    }

    /// The level-`lvl` set of a leaf whose Ink field is an exact distance (or a plane, slab or
    /// Ink polygon), or a refusal for a leaf with no exact offset adapter. `None`: not a leaf.
    pub(super) fn level_leaf(&mut self, name: &str, args: &[Val], lvl: f64) -> Result<Option<Val>, EvalError> {
        const LEAVES: &[&str] = &[
            "box",
            "box-bounds",
            "rounded-box",
            "sphere",
            "cylinder-x",
            "cylinder-y",
            "cylinder-z",
            "cone-z",
            "torus-z",
            "capsule-z",
            "slab-x",
            "slab-y",
            "slab-z",
            "half-space",
            "circle-2d",
            "rect-2d",
            "rounded-rect-2d",
            "ring-2d",
            "hexagon-2d",
            "polygon",
            "tube",
            "thread-iso",
            "extrude-z-chamfer",
            "extrude-z-chamfer-ends",
            "extrude-z-round",
            "fillet-union",
            "chamfer-union",
            "fillet-intersect",
            "chamfer-intersect",
            "loft-z",
            "sweep",
            "revolve-z",
            "extrude-x",
            "extrude-y",
            "extrude-z",
            "shape-of",
        ];
        if !LEAVES.contains(&name) {
            return Ok(None);
        }
        if let Some(r) = args.iter().find_map(|v| match v {
            Val::Opaque(r) => Some(r.clone()),
            _ => None,
        }) {
            return Ok(Some(Val::Opaque(r)));
        }
        let num = |i: usize| args.get(i).map(as_num).transpose().map(|v| v.unwrap_or(0.0));
        let solid = |r: Result<Body, String>, prov: &str| match r {
            Ok(b) => Val::Solid(SolidVal::single(b, vec![format!("{prov}@offset")], vec![])),
            Err(e) => offset_refusal(prov, e),
        };
        let profile = |r: Result<Vec<Region2>, String>, prov: &str, exact: (bool, bool), radial: Option<Radial>| match r {
            Ok(regions) => Val::Profile(Profile2D { regions, provenance: vec![format!("{prov}@offset")], exact, radial, ..Default::default() }),
            Err(e) => offset_refusal(prov, e),
        };
        // A leaf an offset consumes is empty (see `OFFSET_GONE`).
        let gone = |what: &str| Val::Opaque(Refusal::new(what, OFFSET_GONE, format!("an offset of {lvl} mm consumes the whole {what}"), OFFSET_ROUTE));
        let convex_distance = |pts: &[[f64; 2]]| match class2::convex_level(pts, lvl) {
            Some(v) => profile(class2::regions_of(&v), name, (true, true), None),
            None => gone(name),
        };
        Ok(Some(match name {
            "box" => solid(class2::box_level([num(0)?, num(1)?, num(2)?], lvl), name),
            "box-bounds" => {
                let mut lo = [0.0; 3];
                let mut hi = [0.0; 3];
                for k in 0..3 {
                    let (a, b) = (num(2 * k)?, num(2 * k + 1)?);
                    lo[k] = a.min(b);
                    hi[k] = a.max(b);
                }
                let r = class2::box_level([hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]], lvl).and_then(|b| {
                    let c = ops::mat_translate(0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), 0.5 * (lo[2] + hi[2]));
                    b.transform(&c).map_err(|e| e.to_string())?;
                    Ok(b)
                });
                solid(r, name)
            }
            "rounded-box" => solid(class2::rounded_box_level([num(0)?, num(1)?, num(2)?], num(3)?, lvl), name),
            "sphere" => solid(class2::sphere_level(num(0)?, lvl), name),
            "cylinder-x" | "cylinder-y" | "cylinder-z" => solid(class2::cylinder_level(name.chars().last().unwrap_or('z'), num(0)?, num(1)?, lvl), name),
            "cone-z" => solid(class2::cone_level(num(0)?, num(1)?, num(2)?, num(3)?, lvl), name),
            "torus-z" => solid(class2::torus_level(num(0)?, num(1)?, lvl), name),
            "capsule-z" => {
                if num(1)? + lvl <= 1e-9 {
                    gone(name)
                } else {
                    solid(class2::capsule_z(num(0)?, num(1)? + lvl), name)
                }
            }
            "slab-x" | "slab-y" | "slab-z" => {
                let (lo, hi) = (num(0)? - lvl, num(1)? + lvl);
                if hi <= lo { gone(name) } else { Val::Slab(SlabVal { axis: ["slab-x", "slab-y", "slab-z"].iter().position(|n| *n == name).unwrap_or(2), lo, hi }) }
            }
            "half-space" => Val::HalfSpace(HalfSpaceVal { normal: [num(0)?, num(1)?, num(2)?], offset: num(3)? + lvl }),
            "circle-2d" => {
                let r = num(0)? + lvl;
                if circle_consumed(r) { gone(name) } else { profile(ops::circle_2d(r), name, (true, true), Some(Radial::Circle { c: [0.0, 0.0], r })) }
            }
            "rect-2d" | "rounded-rect-2d" => {
                let (sx, sy) = (num(0)?, num(1)?);
                let r0 = if name == "rect-2d" { 0.0 } else { num(2)? };
                let (gx, gy, r) = (sx + 2.0 * lvl, sy + 2.0 * lvl, r0 + lvl);
                if gx <= 1e-9 || gy <= 1e-9 {
                    gone(name)
                } else if r > 1e-9 {
                    profile(ops::rounded_rect_2d(gx, gy, r), name, (true, true), None)
                } else {
                    profile(ops::rect_2d(gx, gy), name, (true, true), None)
                }
            }
            "ring-2d" => {
                let (ri, ro) = (num(0)? - lvl, num(1)? + lvl);
                if ro <= 1e-9 || ro - ri <= 1e-9 {
                    gone(name)
                } else if ri <= 1e-9 {
                    profile(ops::circle_2d(ro), name, (true, true), Some(Radial::Circle { c: [0.0, 0.0], r: ro }))
                } else {
                    profile(ops::ring_2d(ri, ro), name, (true, true), Some(Radial::Ring { c: [0.0, 0.0], ri, ro }))
                }
            }
            "hexagon-2d" => convex_distance(&ops::hexagon_corners(num(0)?)),
            "polygon" => {
                self.polygon_reads.raw |= EXACT_CTX.get() == Skip;
                let Some(Val::Vec(vs)) = args.first() else {
                    return Ok(Some(offset_refusal(name, "polygon expects a vec of points")));
                };
                if args.len() != 1 {
                    return Ok(Some(offset_refusal(name, "offsetting a drafted polygon is not replayed")));
                }
                // A moving bulge can evaluate to zero at this pose.
                // Validate the source before picking either lowering.
                if let Err(e) = self.check_polygon_input() {
                    return Ok(Some(offset_refusal(name, e)));
                }
                let mut vertices = Vec::with_capacity(vs.len());
                for v in vs {
                    let Val::Vec(c) = v else {
                        return Ok(Some(offset_refusal(name, "polygon vertex must be a vec")));
                    };
                    if !(2..=4).contains(&c.len()) || c.get(3).map(as_num).transpose()?.unwrap_or(0.0) != 0.0 {
                        return Ok(Some(offset_refusal(name, "offsetting rounded polygon corners is not replayed")));
                    }
                    vertices.push([as_num(&c[0])?, as_num(&c[1])?, c.get(2).map(as_num).transpose()?.unwrap_or(0.0)]);
                }
                if vertices.iter().any(|v| v[2] != 0.0) {
                    if EXACT_CTX.get() != Skip || OFF_AXIS.get() != Skip {
                        return Ok(Some(offset_refusal(name, "only a raw shift of a bulge polygon is replayed")));
                    }
                    // An inset of a mixed-curvature loop shrinks some discs
                    // while growing others. Their contacts can split the loop.
                    if !(self.freeform && self.certified) && lvl < 0.0 && vertices.iter().any(|v| v[2] < 0.0) && vertices.iter().any(|v| v[2] > 0.0) {
                        return Ok(Some(offset_refusal(name, "insetting arcs of opposing curvature is not replayed")));
                    }
                    let mut result = profile(class2::arc_level(&vertices, lvl), "arc-polygon", (false, false), None);
                    if let Val::Profile(p) = &mut result {
                        p.provenance.push(POLYGON_LEVEL.into());
                    }
                    return Ok(Some(result));
                }
                let pts: Vec<_> = vertices.iter().map(|v| [v[0], v[1]]).collect();
                let pts = class2::ccw(&pts);
                if lvl > 0.0 && !class2::is_convex(&pts) {
                    return Ok(Some(offset_refusal(
                        name,
                        "growing a non-convex polygon is not replayed: Ink's half-plane tree for it bounds (rather than mitres) some convex corners, so its grown corners are not analytic",
                    )));
                }
                let n = pts.len();
                // A convex axis-aligned polygon is a rectangle. In offset-shape and shell
                // Ink combines its independent slabs with emax, so outer corners round.
                // A raw field shift keeps the mitres. Shrinking still needs the axis rule below.
                // Match the kernel's exact-loop limit before simplification.
                if lvl > 0.0
                    && (4..=96).contains(&n)
                    && n == vs.len()
                    && (0..n).all(|i| {
                        let (a, b) = (pts[i], pts[(i + 1) % n]);
                        a[0] == b[0] || a[1] == b[1]
                    })
                {
                    match self.independent_profile_axes(EXACT_CTX.get()) {
                        Ok(true) => {
                            self.polygon_reads.rounded = true;
                            return Ok(Some(convex_distance(&pts)));
                        }
                        Ok(false) => {}
                        Err(why) => return Ok(Some(offset_refusal(name, why))),
                    }
                }
                let mut drop = vec![false; n];
                for i in 0..n {
                    if pts[i][0] <= 1e-9 && pts[(i + 1) % n][0] <= 1e-9 {
                        drop[i] = match OFF_AXIS.get() {
                            Apply(()) => true,
                            Unknown if lvl < 0.0 => return Ok(Some(offset_refusal(name, "cannot resolve whether Ink retains the radial wall"))),
                            _ => false,
                        };
                    }
                }
                if lvl < 0.0 && !class2::is_convex(&pts) {
                    return Ok(Some(match class2::nonconvex_inset(&vertices, lvl, OFF_AXIS.get() == Apply(()), EXACT_CTX.get() != Skip) {
                        Ok(Some(regs)) => profile(Ok(regs), name, (false, false), None),
                        Ok(None) => gone(name),
                        Err(e) => offset_refusal(name, e),
                    }));
                }
                match class2::mitred_level(&pts, lvl, &drop) {
                    Ok(Some(q)) => {
                        let v: Vec<class2::PolyV> = q.iter().map(|p| (p[0], p[1], 0.0)).collect();
                        let convex = class2::is_convex(&pts);
                        profile(class2::regions_of(&v), name, (false, convex), None)
                    }
                    Ok(None) => gone(name),
                    Err(e) => offset_refusal(name, e),
                }
            }
            "tube" => {
                let r = num(1)? + lvl;
                if r <= 1e-9 {
                    gone(name)
                } else {
                    let pts = path_points(args.first())?;
                    solid(class2::tube(&pts, r), name)
                }
            }
            "thread-iso"
            | "extrude-z-chamfer"
            | "extrude-z-chamfer-ends"
            | "extrude-z-round"
            | "fillet-union"
            | "chamfer-union"
            | "fillet-intersect"
            | "chamfer-intersect"
            | "loft-z"
            | "sweep"
            | "revolve-z"
            | "extrude-x"
            | "extrude-y"
            | "extrude-z"
            | "shape-of" => offset_refusal(name, format!("`{name}` has no exact offset adapter: its field is not a distance Ink offsets analytically")),
            _ => return Ok(None),
        }))
    }

    pub(super) fn eval_at_step(&mut self, step: &SExpr, env: &Rc<Env>, cur_file: &Path, inst_frames: &HashMap<String, (Mat4, HashMap<String, Mat4>)>) -> Result<Mat4, EvalError> {
        if let SExpr::List(items) = step {
            if let Some(SExpr::Sym(h)) = items.first() {
                match h.as_str() {
                    "move" if items.len() == 4 => {
                        let x = as_num(&self.eval_expr_with_insts(&items[1], env, cur_file, inst_frames)?)?;
                        let y = as_num(&self.eval_expr_with_insts(&items[2], env, cur_file, inst_frames)?)?;
                        let z = as_num(&self.eval_expr_with_insts(&items[3], env, cur_file, inst_frames)?)?;
                        return Ok(ops::mat_translate(x, y, z));
                    }
                    "rot-x" | "rot-y" | "rot-z" if items.len() == 2 => {
                        let d = as_num(&self.eval_expr_with_insts(&items[1], env, cur_file, inst_frames)?)?;
                        return ops::mat_rotate_axis(Axis::suffix(h).unit(), d).map_err(EvalError::Runtime);
                    }
                    "mirror-x" | "mirror-y" | "mirror-z" => {
                        if items.len() != 1 {
                            return Err(EvalError::Runtime(format!("the step '{h}' takes no arguments, got {}", items.len() - 1)));
                        }
                        return ops::mat_mirror_axis(Axis::suffix(h) as usize).map_err(EvalError::Runtime);
                    }
                    "rot" if items.len() == 5 => {
                        let ax = as_num(&self.eval_expr_with_insts(&items[1], env, cur_file, inst_frames)?)?;
                        let ay = as_num(&self.eval_expr_with_insts(&items[2], env, cur_file, inst_frames)?)?;
                        let az = as_num(&self.eval_expr_with_insts(&items[3], env, cur_file, inst_frames)?)?;
                        let d = as_num(&self.eval_expr_with_insts(&items[4], env, cur_file, inst_frames)?)?;
                        return ops::mat_rotate_axis([ax, ay, az], d).map_err(EvalError::Runtime);
                    }
                    _ => {}
                }
            }
        }
        let v = self.eval_expr_with_insts(step, env, cur_file, inst_frames)?;
        match v {
            Val::Frame(m) => Ok(m),
            _ => Err(EvalError::Runtime(format!("invalid (at ...) step: {step:?}"))),
        }
    }

    pub(super) fn eval_warp(&mut self, args: &[SExpr], env: &Rc<Env>, cur_file: &Path, inst_frames: &HashMap<String, (Mat4, HashMap<String, Mat4>)>) -> Result<Val, EvalError> {
        if args.len() != 4 {
            return Ok(Val::Opaque(Refusal::new("warp", "class-3-nonlinear-warp", "warp requires (warp shape wx wy wz)", "Export mesh via `ink mesh`.")));
        }
        let (lvl, axis, exact) = made_in();
        let axes = self.placed_distance(exact, "warp", &args[1..], env);
        let shape = self.in_context((lvl, axis, axes), |this| this.eval_expr_with_insts(&args[0], env, cur_file, inst_frames))?;
        if let Val::Opaque(r) = &shape
            && r.category != builtins::DEFERRED
        {
            return Ok(shape);
        }
        // Coordinate expressions are evaluated at level 0 (shape itself was evaluated at the active level).
        let (wx, wy, wz) = self.in_context((0.0, Skip, Skip), |this| {
            let wx = this.eval_expr_with_insts(&args[1], env, cur_file, inst_frames)?;
            let wy = this.eval_expr_with_insts(&args[2], env, cur_file, inst_frames)?;
            let wz = this.eval_expr_with_insts(&args[3], env, cur_file, inst_frames)?;
            Ok::<_, EvalError>((wx, wy, wz))
        })?;
        for w in [&wx, &wy, &wz] {
            if let Val::Opaque(r) = w {
                return Ok(Val::Opaque(r.clone()));
            }
        }
        if self.counting() && matches!(shape, Val::Opaque(_)) {
            // A constant coordinate can place a profile or slice a solid.
            // Only real replay knows which one the deferred shape is.
            if [&wx, &wy, &wz].iter().any(|w| matches!(w, Val::Stepped(_) | Val::Num(..))) {
                return Ok(shape);
            }
            return warp_val(shape, wx, wy, wz);
        }
        if self.freeform
            && self.certified
            && lvl == 0.
            && let Val::Solid(solid) = &shape
            && let Some(p) = &solid.prism
            && let [region] = p.0.as_slice()
            && region.holes.is_empty()
            && let Some(r) = angular::circle(&region.outer)
            && let [Val::Linear(x), Val::Linear(y), Val::Linear(z)] = [&wx, &wy, &wz]
            && x.a == [x.a[0], 0., 0.]
            && y.a == [0., y.a[1], 0.]
            && z.a == [0., 0., 1.]
            && x.a[0].abs() != y.a[1].abs()
            && x.a[0] * y.a[1] != 0.
        {
            let point = |a: f64, t: f64| Ok([(r * a.cos() - x.c) / x.a[0], (r * a.sin() - y.c) / y.a[1], p.1 + t * (p.2 - p.1) - z.c]);
            return skin::skin(point, true)
                .map(|b| SolidVal::prim(b, "freeform"))
                .map_err(|e| EvalError::Refused(Refusal::new("warp", "freeform-ellipse", e, "Check the elliptical cylinder axes.")));
        }
        if let Some(k) = [&wx, &wy, &wz].iter().position(|w| matches!(w, Val::Stepped(_))) {
            return self.warp_cells(shape, [wx, wy, wz], k, cur_file);
        }
        if self.freeform && [&wx, &wy, &wz].iter().any(|v| matches!(v, Val::Free(_))) {
            return freeform::warp(&shape, [&wx, &wy, &wz]);
        }
        warp_val(shape, wx, wy, wz)
    }
}

#[derive(Clone, Copy, Debug)]
enum AxisStep {
    /// `p_ax + c` => shift by `-c`
    Shift(f64),
    /// `|p_ax - m| - h` => shift `+h`, mirror across `0`, shift `+m`
    Fold { shift: f64, fold: f64 },
    /// `max(c, |p_ax - m| - h)` with `d = h + c > 0`:
    /// `p_ax >= m + d` reads `S ∩ {a >= c}` shifted `+(m + h)`,
    /// `p_ax <= m - d` reads its mirror shifted `+(m - h)`,
    /// `p_ax in [m - d, m + d]` extrudes `S ∩ {a = c}`.
    ClampedFold { c: f64, m: f64, h: f64, d: f64 },
    /// `p_ax - clamp(p_ax, lo, hi)` with `hi > lo`:
    /// `p_ax >= hi` reads `S ∩ {a >= 0}` shifted `+hi`,
    /// `p_ax <= lo` reads `S ∩ {a <= 0}` shifted `+lo`,
    /// `p_ax in [lo, hi]` extrudes `S ∩ {a = 0}`.
    SegStretch { lo: f64, hi: f64 },
}

fn collect_max_atoms(f: &Field, out: &mut Vec<crate::region::Affine>) -> bool {
    match f {
        Field::Atom(a) => {
            out.push(a.clone());
            true
        }
        Field::Max(fs) => fs.iter().all(|g| collect_max_atoms(g, out)),
        _ => false,
    }
}

fn parse_axis_step(w: &Val, ax: usize) -> Option<AxisStep> {
    let only = |a: &[f64; 3]| (a[ax] - 1.0).abs() < 1e-9 && (0..3).all(|k| k == ax || a[k].abs() < 1e-9);
    match w {
        Val::Linear(l) if only(&l.a) => Some(AxisStep::Shift(-l.c)),
        Val::Convex(c) if c.abs_terms.len() == 1 && (c.abs_terms[0].0 - 1.0).abs() < 1e-9 && only(&c.abs_terms[0].1.a) && c.linear.a.iter().all(|v| v.abs() < 1e-9) => {
            Some(AxisStep::Fold { shift: -c.linear.c, fold: -c.abs_terms[0].1.c })
        }
        Val::SegOffset(so) if so.axis == ax && so.lo <= so.hi => {
            if so.hi <= so.lo + 1e-12 {
                Some(AxisStep::Shift(so.hi))
            } else {
                Some(AxisStep::SegStretch { lo: so.lo, hi: so.hi })
            }
        }
        Val::Field(f) => {
            let mut atoms = Vec::new();
            if !collect_max_atoms(f, &mut atoms) {
                return None;
            }
            let (mut c_const, mut hi, mut lo): (Option<f64>, Option<f64>, Option<f64>) = (None, None, None);
            for a in &atoms {
                if a.rho.abs() > 1e-12 {
                    return None;
                }
                let along: Vec<usize> = (0..3).filter(|&k| a.lin.a[k].abs() > 1e-12).collect();
                match along.as_slice() {
                    [] => c_const = Some(c_const.map_or(a.lin.c, |prev| prev.max(a.lin.c))),
                    [k] if *k == ax && (a.lin.a[ax].abs() - 1.0).abs() < 1e-9 => {
                        let slot = if a.lin.a[ax] > 0.0 { &mut hi } else { &mut lo };
                        let val = a.lin.a[ax] * -a.lin.c;
                        if slot.replace(val).is_some() {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            let (c, lo, hi) = (c_const?, lo?, hi?);
            let m = 0.5 * (hi + lo);
            let h = 0.5 * (hi - lo);
            let d = h + c;
            if d <= 1e-12 { Some(AxisStep::Fold { shift: h, fold: m }) } else { Some(AxisStep::ClampedFold { c, m, h, d }) }
        }
        _ => None,
    }
}

fn boundary_intervals_on_line(regs: &[Region2], ax: usize, c: f64) -> Vec<(f64, f64)> {
    use cad_values::Seg2;
    let coord = |p: cad_values::Vec2, k: usize| if k == 0 { p.x } else { p.y };
    let o = 1 - ax;
    let mut ivs: Vec<(f64, f64)> = Vec::new();
    let mut scan = |lp: &cad_values::Loop2| {
        for seg in &lp.segs {
            if let Seg2::Line { a, b } = *seg
                && (coord(a, ax) - c).abs() < 1e-5
                && (coord(b, ax) - c).abs() < 1e-5
            {
                let (u0, u1) = (coord(a, o), coord(b, o));
                let (lo, hi) = (u0.min(u1), u0.max(u1));
                if hi - lo > 1e-8 {
                    ivs.push((lo, hi));
                }
            }
        }
    };
    for r in regs {
        scan(&r.outer);
        for h in &r.holes {
            scan(h);
        }
    }
    ivs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (lo, hi) in ivs {
        if let Some(last) = merged.last_mut()
            && lo <= last.1 + 1e-6
        {
            last.1 = last.1.max(hi);
        } else {
            merged.push((lo, hi));
        }
    }
    merged
}

fn intersect_intervals_1d(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for &(a0, a1) in a {
        for &(b0, b1) in b {
            let lo = a0.max(b0);
            let hi = a1.min(b1);
            if hi - lo > 1e-8 {
                out.push((lo, hi));
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn stretch_regions_2d(regs: &[Region2], ax: usize, c: f64, pos_shift: f64, neg_shift: f64, bridge_lo: f64, bridge_hi: f64, symmetric: bool) -> Result<Vec<Region2>, EvalError> {
    use cad_values::{Loop2, Vec2};
    let reach = profile_2d_bounds(regs).map(|(lo, hi)| lo[0].abs().max(hi[0].abs()).max(lo[1].abs()).max(hi[1].abs())).unwrap_or(100.0) + c.abs() + 100.0;
    let half_pos = ops::halfspace_2d_with_reach(if ax == 0 { -1.0 } else { 0.0 }, if ax == 1 { -1.0 } else { 0.0 }, -c, reach).map_err(EvalError::Runtime)?;
    let half_neg = ops::halfspace_2d_with_reach(if ax == 0 { 1.0 } else { 0.0 }, if ax == 1 { 1.0 } else { 0.0 }, c, reach).map_err(EvalError::Runtime)?;
    let pos = ops::bool_2d(regs, &half_pos, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
    let neg = ops::bool_2d(regs, &half_neg, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
    let pos_iv = boundary_intervals_on_line(&pos, ax, c);
    let neg_iv = boundary_intervals_on_line(&neg, ax, c);
    let bridge_iv = intersect_intervals_1d(&pos_iv, &neg_iv);

    let shift_pt = |p: Vec2, delta: f64| {
        if ax == 0 { Vec2::new(p.x + delta, p.y) } else { Vec2::new(p.x, p.y + delta) }
    };
    let mirror_shift_pt = |p: Vec2, delta: f64| {
        if ax == 0 { Vec2::new(-p.x + delta, p.y) } else { Vec2::new(p.x, -p.y + delta) }
    };

    let mut pieces: Vec<Vec<Region2>> = Vec::new();
    if !pos.is_empty() {
        pieces.push(ops::transform_regions(&pos, |p| shift_pt(p, pos_shift), 0.0, false));
    }
    if symmetric {
        if !pos.is_empty() {
            pieces.push(ops::transform_regions(&pos, |p| mirror_shift_pt(p, neg_shift), 0.0, true));
        }
    } else if !neg.is_empty() {
        pieces.push(ops::transform_regions(&neg, |p| shift_pt(p, neg_shift), 0.0, false));
    }
    for (u0, u1) in bridge_iv {
        let (x0, x1, y0, y1) = if ax == 0 { (bridge_lo, bridge_hi, u0, u1) } else { (u0, u1, bridge_lo, bridge_hi) };
        pieces.push(vec![Region2 { outer: Loop2::polygon(&[Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)]), holes: vec![] }]);
    }
    let mut acc: Vec<Region2> = Vec::new();
    for piece in pieces {
        if acc.is_empty() {
            acc = piece;
        } else {
            acc = ops::bool_2d(&acc, &piece, BooleanOp::Union).map_err(EvalError::Runtime)?;
        }
    }
    Ok(acc)
}

#[allow(clippy::too_many_arguments)]
fn stretch_val(shape: Val, ax: usize, c: f64, pos_shift: f64, neg_shift: f64, bridge_lo: f64, bridge_hi: f64, symmetric: bool) -> Result<Val, EvalError> {
    let refuse = |why: &str| Ok(Val::Opaque(Refusal::new("warp", "class-3-nonlinear-warp", why, "Export mesh via `ink mesh`.")));
    let tag = if symmetric { "warp-clamped-fold" } else { "warp-seg-stretch" };
    match shape {
        Val::Profile(mut prof) => {
            if ax == 2 {
                return Ok(Val::Profile(prof));
            }
            prof.resolve_blend()?;
            let regs = stretch_regions_2d(&prof.regions, ax, c, pos_shift, neg_shift, bridge_lo, bridge_hi, symmetric)?;
            if regs.is_empty() {
                return Ok(Val::Opaque(Refusal::new("warp", OFFSET_GONE, "clamped warp leaves no material", "Check the warp bounds.")));
            }
            prof.regions = regs;
            prof.field = None;
            prof.radial = None;
            prof.exact = (false, false);
            prof.provenance.push(tag.into());
            Ok(Val::Profile(prof))
        }
        Val::Solid(s) if s.prism.is_some() => {
            let p = s.prism.as_ref().unwrap();
            let (regs, z0, z1) = (&p.0, p.1, p.2);
            if ax < 2 {
                let stretched = stretch_regions_2d(regs, ax, c, pos_shift, neg_shift, bridge_lo, bridge_hi, symmetric)?;
                if stretched.is_empty() {
                    return Ok(Val::Opaque(Refusal::new("warp", OFFSET_GONE, "clamped warp leaves no material", "Check the warp bounds.")));
                }
                let body = ops::extrude_regions(&stretched, 'z', z0, z1).map_err(EvalError::Runtime)?;
                let mut prov = s.provenance;
                prov.push(tag.into());
                Ok(Val::Solid(SolidVal { prism: Some(Rc::new((stretched, z0, z1))), ..SolidVal::single(body, prov, s.threads) }))
            } else {
                let mut slabs: Vec<(f64, f64)> = Vec::new();
                if symmetric {
                    if z1 > c + 1e-9 {
                        if z0 < c - 1e-9 {
                            slabs.push((-z1 + neg_shift, z1 + pos_shift));
                        } else {
                            slabs.push((-z1 + neg_shift, -z0 + neg_shift));
                            slabs.push((z0 + pos_shift, z1 + pos_shift));
                        }
                    }
                } else if z0 < c - 1e-9 && z1 > c + 1e-9 {
                    slabs.push((z0 + neg_shift, z1 + pos_shift));
                } else if z0 >= c - 1e-9 {
                    slabs.push((z0 + pos_shift, z1 + pos_shift));
                } else {
                    slabs.push((z0 + neg_shift, z1 + neg_shift));
                }
                if slabs.is_empty() {
                    return Ok(Val::Opaque(Refusal::new("warp", OFFSET_GONE, "clamped warp leaves no material", "Check the warp bounds.")));
                }
                let mut bodies = Vec::with_capacity(slabs.len());
                for &(a0, a1) in &slabs {
                    bodies.push(Rc::new(ops::extrude_regions(regs, 'z', a0, a1).map_err(EvalError::Runtime)?));
                }
                let prism = (slabs.len() == 1).then(|| Rc::new((regs.clone(), slabs[0].0, slabs[0].1)));
                let mut prov = s.provenance;
                prov.push(tag.into());
                Ok(Val::Solid(SolidVal { prism, ..SolidVal::of(bodies, prov, s.threads) }))
            }
        }
        Val::Solid(s) => {
            use cad_values::{Plane, Vec3};
            use solidcore_ops::measure::PointClass;

            let saved_lvl = LEVEL.with(|l| l.replace(0.0));
            let res = (|| -> Result<Val, EvalError> {
                let mut n_pos = [0.0; 3];
                n_pos[ax] = -1.0;
                let mut n_neg = [0.0; 3];
                n_neg[ax] = 1.0;
                let orig = Val::Solid(s.clone());
                let pos = eval_max(vec![orig.clone(), Val::HalfSpace(HalfSpaceVal { normal: n_pos, offset: -c })])?;
                let mut shift_pos_vec = [0.0; 3];
                shift_pos_vec[ax] = pos_shift;
                let mut shift_neg_vec = [0.0; 3];
                shift_neg_vec[ax] = neg_shift;

                let mut parts: Vec<Val> = Vec::new();
                let pos_valid = matches!(&pos, Val::Solid(sv) if !sv.bodies.is_empty());
                if pos_valid {
                    parts.push(transform_val(pos.clone(), &ops::mat_translate(shift_pos_vec[0], shift_pos_vec[1], shift_pos_vec[2]))?);
                }
                if symmetric {
                    if pos_valid {
                        let mir = transform_val(pos, &ops::mat_mirror_axis(ax).map_err(EvalError::Runtime)?)?;
                        parts.push(transform_val(mir, &ops::mat_translate(shift_neg_vec[0], shift_neg_vec[1], shift_neg_vec[2]))?);
                    }
                } else {
                    let neg = eval_max(vec![orig, Val::HalfSpace(HalfSpaceVal { normal: n_neg, offset: c })])?;
                    if matches!(&neg, Val::Solid(sv) if !sv.bodies.is_empty()) {
                        parts.push(transform_val(neg, &ops::mat_translate(shift_neg_vec[0], shift_neg_vec[1], shift_neg_vec[2]))?);
                    }
                }

                // Exact cross-section of each body at plane `p_ax = c`, extruded over `[bridge_lo, bridge_hi]`.
                let (origin_c, u_axis, v_axis, n_axis) = match ax {
                    0 => ([c, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                    1 => ([0.0, c, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
                    _ => ([0.0, 0.0, c], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
                };
                let plane_c = Plane { origin: Vec3::from(origin_c), x: Vec3::from(u_axis), y: Vec3::from(v_axis) };
                let plane_0 = Plane { origin: Vec3::ZERO, x: Vec3::from(u_axis), y: Vec3::from(v_axis) };
                for body in &s.bodies {
                    let Ok(sec_regs) = solidcore_ops::prism::plane_section_regions(body, &plane_c, 1e-6) else {
                        return refuse("Clamped warp cross-section cannot be represented as exact analytic curves.");
                    };
                    let mut kept = Vec::new();
                    for r in sec_regs {
                        // Keep only cross-section regions strictly inside the solid on both sides of `p_ax = c`.
                        let Some((blo, bhi)) = profile_2d_bounds(std::slice::from_ref(&r)) else { continue };
                        let mid = [0.5 * (blo[0] + bhi[0]), 0.5 * (blo[1] + bhi[1])];
                        let pt_on = |dc: f64| {
                            [
                                origin_c[0] + mid[0] * u_axis[0] + mid[1] * v_axis[0] + dc * n_axis[0],
                                origin_c[1] + mid[0] * u_axis[1] + mid[1] * v_axis[1] + dc * n_axis[1],
                                origin_c[2] + mid[0] * u_axis[2] + mid[1] * v_axis[2] + dc * n_axis[2],
                            ]
                        };
                        let in_pos = matches!(body.classify_point(pt_on(1e-4)), Ok(PointClass::Inside));
                        let in_neg = matches!(body.classify_point(pt_on(-1e-4)), Ok(PointClass::Inside));
                        if in_pos && in_neg {
                            kept.push(r);
                        }
                    }
                    if !kept.is_empty() {
                        let ext = ops::extrude_on(&plane_0, &kept, bridge_lo, bridge_hi).map_err(|e| EvalError::Runtime(format!("clamped warp extrude: {e}")))?;
                        parts.push(SolidVal::prim(ext, tag));
                    }
                }
                if parts.is_empty() {
                    return Ok(Val::Opaque(Refusal::new("warp", OFFSET_GONE, "clamped warp leaves no material", "Check the warp bounds.")));
                }
                let mut out = if parts.len() == 1 { parts.remove(0) } else { eval_min(parts)? };
                if let Val::Solid(sv) = &mut out {
                    sv.provenance.push(tag.into());
                }
                Ok(out)
            })();
            LEVEL.with(|l| l.set(saved_lvl));
            res
        }
        Val::Neg(inner) => Ok(Val::Neg(Box::new(stretch_val(*inner, ax, c, pos_shift, neg_shift, bridge_lo, bridge_hi, symmetric)?))),
        _ => refuse("Nonlinear coordinate warp cannot be represented as exact analytic B-rep."),
    }
}

/// `(warp shape wx wy wz)` of evaluated coordinates.
pub(super) fn warp_val(shape: Val, wx: Val, wy: Val, wz: Val) -> Result<Val, EvalError> {
    // An affine change of coordinates leaves a constant field unchanged.
    if matches!(shape, Val::Num(..)) && [&wx, &wy, &wz].iter().all(|v| matches!(v, Val::Linear(_))) {
        return Ok(shape);
    }
    // 1. Axis-wise (optionally permuted/signed) shift / symmetric fold / clamped-fold /
    // segment-stretch warp: each local axis `k` reads a distinct world axis `src[k]` as
    // `±p + c`, `|p - m| - h`, `max(c, |p - m| - h)`, or `p - clamp(p, lo, hi)`.
    let ws = [&wx, &wy, &wz];
    let parsed_any = |w: &Val| -> Option<(usize, f64, AxisStep)> {
        for wax in 0..3 {
            if let Some(step) = parse_axis_step(w, wax) {
                return Some((wax, 1.0, step));
            }
            if let Val::Linear(l) = w
                && (l.a[wax] + 1.0).abs() < 1e-9
                && (0..3).all(|k| k == wax || l.a[k].abs() < 1e-9)
            {
                // `-p_wax + c = -(p_wax - c)`: shift local axis by `-c`, then negate `wax`.
                return Some((wax, -1.0, AxisStep::Shift(-l.c)));
            }
        }
        None
    };
    let parsed: Option<Vec<(usize, f64, AxisStep)>> = if matches!(shape, Val::Profile(_)) && parsed_any(&wz).is_none() {
        match (parsed_any(&wx), parsed_any(&wy)) {
            (Some((w0, s0, st0)), Some((w1, s1, st1))) if w0 != w1 => {
                let w2 = 3 - w0 - w1;
                Some(vec![(w0, s0, st0), (w1, s1, st1), (w2, 1.0, AxisStep::Shift(0.0))])
            }
            _ => None,
        }
    } else {
        ws.iter().map(|w| parsed_any(w)).collect()
    };
    if let Some(steps) = parsed
        && steps.iter().any(|(_, _, s)| !matches!(s, AxisStep::Shift(_)))
        && {
            let mut seen = [false; 3];
            steps.iter().all(|&(wax, _, _)| !std::mem::replace(&mut seen[wax], true))
        }
    {
        let mut shape = shape;
        let mut perm = [[0.0; 4]; 4];
        perm[3][3] = 1.0;
        let mut is_identity = true;
        for (ax, (wax, sign, step)) in steps.into_iter().enumerate() {
            perm[ax][wax] = sign;
            if wax != ax || sign != 1.0 {
                is_identity = false;
            }
            shape = match step {
                AxisStep::Shift(shift) => {
                    if shift.abs() > 1e-12 {
                        let mut d = [0.0; 3];
                        d[ax] = shift;
                        transform_val(shape, &ops::mat_translate(d[0], d[1], d[2]))?
                    } else {
                        shape
                    }
                }
                AxisStep::Fold { shift, fold } => {
                    let mut s = if shift.abs() > 1e-12 {
                        let mut d = [0.0; 3];
                        d[ax] = shift;
                        transform_val(shape, &ops::mat_translate(d[0], d[1], d[2]))?
                    } else {
                        shape
                    };
                    s = symmetric_val(s, ax)?;
                    if fold != 0.0 && !matches!(s, Val::Opaque(_)) {
                        let mut d = [0.0; 3];
                        d[ax] = fold;
                        s = transform_val(s, &ops::mat_translate(d[0], d[1], d[2]))?;
                    }
                    s
                }
                AxisStep::ClampedFold { c, m, h, d } => stretch_val(shape, ax, c, m + h, m - h, m - d, m + d, true)?,
                AxisStep::SegStretch { lo, hi } => stretch_val(shape, ax, 0.0, hi, lo, lo, hi, false)?,
            };
            if let Val::Opaque(_) = shape {
                return Ok(shape);
            }
        }
        if !is_identity {
            shape = transform_val(shape, &perm)?;
        }
        return Ok(shape);
    }

    // 2. General affine warp `w(p) = A p + c` (must be rigid or uniform-scale similarity).
    let as_affine = |v: &Val| -> Option<LinearExpr> {
        match v {
            Val::Linear(l) => Some(l.clone()),
            Val::Num(c, _) => Some(LinearExpr { a: [0.0; 3], c: *c }),
            _ => None,
        }
    };
    let (Some(lx), Some(ly), Some(lz)) = (as_affine(&wx), as_affine(&wy), as_affine(&wz)) else {
        return Ok(Val::Opaque(Refusal::new(
            "warp",
            "class-3-nonlinear-warp",
            "Nonlinear coordinate warp cannot be represented as exact analytic B-rep.",
            "Export mesh via `ink mesh`.",
        )));
    };

    let refuse_affine = |why: &str| {
        Ok(Val::Opaque(Refusal::new("warp", "class-2-affine-warp", why, "Use an orthogonal rigid or uniform-scale warp, or place with rotate-x/y/z, move and extrude-x/y/z.")))
    };

    match shape {
        Val::Profile(prof) => warp_profile_2d(prof, &lx, &ly),
        Val::PlacedProfile { profile, frame } => {
            // Compose `q = A p + c` with `u = (q - p0) . eu`, `v = (q - p0) . ev`.
            let eu = [frame[0][0], frame[0][1], frame[0][2]];
            let ev = [frame[1][0], frame[1][1], frame[1][2]];
            let p0 = [frame[3][0], frame[3][1], frame[3][2]];
            let ls = [&lx, &ly, &lz];
            let compose = |e: [f64; 3]| -> LinearExpr {
                let mut a = [0.0; 3];
                let mut c = -(p0[0] * e[0] + p0[1] * e[1] + p0[2] * e[2]);
                for row in 0..3 {
                    for col in 0..3 {
                        a[col] += e[row] * ls[row].a[col];
                    }
                    c += e[row] * ls[row].c;
                }
                LinearExpr { a, c }
            };
            warp_profile_2d(profile, &compose(eu), &compose(ev))
        }
        Val::Solid(_)
        | Val::Opaque(_)
        | Val::Slab(_)
        | Val::HalfSpace(_)
        | Val::Clip(_)
        | Val::Field(_)
        | Val::Linear(_)
        | Val::Convex(_)
        | Val::Region(_)
        | Val::Neg(_)
        | Val::DistCircle2D { .. } => {
            let rows = [lx.a, ly.a, lz.a];
            let norms = [norm3(rows[0]), norm3(rows[1]), norm3(rows[2])];
            // Rank-2 planar slice of a 3D solid: one coordinate is held constant (`c_k`) while the
            // other two are orthogonal equal-scale linear functions of `(x, y, z)`, e.g.
            // `(warp pcb-field x y (- bt 0.04))` in `catalog-board.ink`. The exact field equals the
            // 2D cross-section of `solid` on plane `w_k = c_k`, extruded infinitely along the
            // collapsed axis and placed by `(l_u, l_v)`.
            if let Val::Solid(solid) = &shape {
                let zero_rows: Vec<usize> = (0..3).filter(|&k| norms[k] <= 1e-12).collect();
                if zero_rows.len() == 1 {
                    let k = zero_rows[0];
                    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                    let (si, sj) = (norms[i], norms[j]);
                    let s_max = si.max(sj);
                    if si > 1e-12 && sj > 1e-12 && (si - sj).abs() <= 1e-7 * s_max && dot3(rows[i], rows[j]).abs() <= 1e-7 * si * sj {
                        let cs = [lx.c, ly.c, lz.c];
                        let c_k = cs[k];
                        let (plane, l_u, l_v) = match k {
                            2 => (cad_values::Plane { origin: cad_values::Vec3::new(0.0, 0.0, c_k), x: cad_values::Vec3::X, y: cad_values::Vec3::Y }, &lx, &ly),
                            0 => (cad_values::Plane { origin: cad_values::Vec3::new(c_k, 0.0, 0.0), x: cad_values::Vec3::Y, y: cad_values::Vec3::Z }, &ly, &lz),
                            _ => (cad_values::Plane { origin: cad_values::Vec3::new(0.0, c_k, 0.0), x: cad_values::Vec3::Z, y: cad_values::Vec3::X }, &lz, &lx),
                        };
                        let mut regions: Option<Vec<Region2>> = None;
                        if k == 2
                            && let Some(prism) = &solid.prism
                        {
                            if c_k > prism.1 + 1e-9 && c_k < prism.2 - 1e-9 {
                                regions = Some(prism.0.clone());
                            } else if c_k < prism.1 - 1e-9 || c_k > prism.2 + 1e-9 {
                                regions = Some(Vec::new());
                            }
                        }
                        let regions = match regions {
                            Some(r) => r,
                            None => {
                                let mut acc: Option<Vec<Region2>> = None;
                                for body in &solid.bodies {
                                    if let Ok((lo, hi)) = body.bounds()
                                        && (c_k < lo[k] - 1e-7 || c_k > hi[k] + 1e-7)
                                    {
                                        continue;
                                    }
                                    let sliced = solidcore_ops::prism::plane_section_regions(body, &plane, 1e-6).map_err(|e| {
                                        EvalError::Refused(Refusal::new(
                                            "warp",
                                            "class-2-affine-warp",
                                            format!("Planar slice of 3D solid at axis {k} = {c_k} failed: {e}"),
                                            "Use an interior slice plane or export mesh via `ink mesh`.",
                                        ))
                                    })?;
                                    if sliced.is_empty() {
                                        continue;
                                    }
                                    acc = Some(match acc {
                                        None => sliced,
                                        Some(prev) => ops::bool_2d(&prev, &sliced, BooleanOp::Union).map_err(EvalError::Runtime)?,
                                    });
                                }
                                acc.unwrap_or_default()
                            }
                        };
                        if regions.is_empty() {
                            return Ok(Val::Opaque(Refusal::new("warp", OFFSET_GONE, "Planar slice of 3D solid is empty.", "Slice through the solid's interior.")));
                        }
                        let mut prov = solid.provenance.clone();
                        prov.push("warp-slice".into());
                        let prof = Profile2D { regions, provenance: prov, threads: solid.threads.clone(), ..Default::default() };
                        return warp_profile_2d(prof, l_u, l_v);
                    }
                }
            }
            let s_max = norms[0].max(norms[1]).max(norms[2]);
            let s_min = norms[0].min(norms[1]).min(norms[2]);
            if !(s_min > 1e-12 && (s_max - s_min) <= 1e-7 * s_max) {
                return refuse_affine("Non-uniformly scaled or singular 3D affine warp is not replayed.");
            }
            let s = (norms[0] + norms[1] + norms[2]) / 3.0;
            if dot3(rows[0], rows[1]).abs() > 1e-7 * s * s || dot3(rows[0], rows[2]).abs() > 1e-7 * s * s || dot3(rows[1], rows[2]).abs() > 1e-7 * s * s {
                return refuse_affine("Sheared (non-orthogonal) 3D affine warp is not replayed.");
            }
            // `w = A p + c` with `A = s Q` (Q orthogonal) => `p = w * ((1/s^2) A) - c * ((1/s^2) A)`.
            let inv_s2 = 1.0 / (s * s);
            let r0 = scale3(rows[0], inv_s2);
            let r1 = scale3(rows[1], inv_s2);
            let r2 = scale3(rows[2], inv_s2);
            let cs = [lx.c, ly.c, lz.c];
            let t = [-(cs[0] * r0[0] + cs[1] * r1[0] + cs[2] * r2[0]), -(cs[0] * r0[1] + cs[1] * r1[1] + cs[2] * r2[1]), -(cs[0] * r0[2] + cs[1] * r1[2] + cs[2] * r2[2])];
            let m: Mat4 = [[r0[0], r0[1], r0[2], 0.0], [r1[0], r1[1], r1[2], 0.0], [r2[0], r2[1], r2[2], 0.0], [t[0], t[1], t[2], 1.0]];
            transform_val(shape, &m)
        }
        _ => refuse_affine("STEP export cannot move this kind of value by a `warp`."),
    }
}

/// Adds `what` to a shape's provenance.
pub(super) fn tag_offset(mut v: Val, what: &str) -> Val {
    match &mut v {
        Val::Solid(s) => s.provenance.push(what.into()),
        Val::Profile(p) => p.provenance.push(what.into()),
        _ => {}
    }
    v
}

/// A path's points: a vec of (vec x y z) or (vec x y) (z = 0).
pub(super) fn path_points(v: Option<&Val>) -> Result<Vec<[f64; 3]>, EvalError> {
    let Some(Val::Vec(items)) = v else {
        return Err(EvalError::Runtime("a path is a vec of points".into()));
    };
    items
        .iter()
        .map(|p| match p {
            Val::Vec(c) if (2..=3).contains(&c.len()) => Ok([as_num(&c[0])?, as_num(&c[1])?, c.get(2).map(as_num).transpose()?.unwrap_or(0.0)]),
            _ => Err(EvalError::Runtime("a path point is (vec x y z) or (vec x y)".into())),
        })
        .collect()
}

/// A straight-edged convex polygon: Ink's half-plane max, the true distance inside it.
pub(super) fn polygon_convex_straight(verts: &[(f64, f64, f64)]) -> bool {
    if verts.iter().any(|v| v.2.abs() > 1e-12) || verts.len() < 3 {
        return false;
    }
    let pts: Vec<[f64; 2]> = verts.iter().map(|v| [v.0, v.1]).collect();
    class2::is_convex(&class2::ccw(&pts))
}

/// Exactness of `max(a, neg b, ...)` in 2D: inside where a is and every hole is outside; outside
/// where a is, every hole is inside, the holes lie within a and apart from each other (then the
/// nearest boundary from a hole is that hole's wall, and from outside a it is a's).
pub(super) fn subtract_exactness(a: &Profile2D, holes: &[&Profile2D]) -> (bool, bool) {
    let inn = a.exact.1 && holes.iter().all(|h| h.exact.0);
    let mut out = a.exact.0 && holes.iter().all(|h| h.exact.1) && holes.len() <= 32;
    let empty = |r: Result<Vec<Region2>, String>| r.is_ok_and(|v| v.is_empty());
    for (i, h) in holes.iter().enumerate() {
        if !out {
            break;
        }
        out = empty(ops::bool_2d(&h.regions, &a.regions, BooleanOp::Subtract)) && holes[..i].iter().all(|g| empty(ops::bool_2d(&h.regions, &g.regions, BooleanOp::Intersect)));
    }
    (out, inn)
}

/// The axes (bits x=1, y=2, z=4) a term reads, as Ink's `distance::square_maxes` sees it.
pub(super) fn axis_mask(v: &Val) -> u8 {
    fn bits(a: [f64; 3]) -> u8 {
        (0..3).filter(|&k| a[k].abs() > 1e-12).fold(0u8, |m, k| m | (1 << k))
    }
    fn plane_axes(h: &HalfSpaceVal) -> u8 {
        (0..3).filter(|&k| h.normal[k] != 0.0).fold(0, |m, k| m | (1 << k))
    }
    fn placed(local: u8, frame: &Mat4) -> u8 {
        (0..3).filter(|&k| local & (1 << k) != 0).fold(0, |mask, k| mask | bits([frame[k][0], frame[k][1], frame[k][2]]))
    }
    fn item(c: &ClipItem) -> u8 {
        match c {
            ClipItem::Slab(s) => 1u8 << s.axis,
            ClipItem::HalfSpace(h) => plane_axes(h),
            ClipItem::Convex(c) => c.abs_terms.iter().fold(bits(c.linear.a), |m, (_, t)| m | bits(t.a)),
        }
    }
    // A shift may stop distance conversion at a child while its parent still
    // rounds against an independent slab. Preserve the child’s dependencies.
    fn region(r: &Region) -> u8 {
        match r {
            Region::Profile(_) | Region::Periodic { .. } | Region::HalfStadium { .. } => 0b011,
            Region::PeriodicSlab { axis, .. } => 1u8 << axis,
            Region::Twisted { .. } | Region::CappedCylZ { .. } => 0b111,
            Region::Solid(_) => 0b111,
            Region::Cone(c) => {
                if c.az == 0.0 {
                    0b011
                } else {
                    0b111
                }
            }
            Region::Clip(c) => item(c),
            Region::Max(rs) | Region::Min(rs) => rs.iter().fold(0, |mask, r| mask | region(r)),
            Region::Neg(r) => region(r),
            Region::Placed(r, frame) => placed(region(r), frame),
        }
    }
    fn field(f: &Field) -> u8 {
        match f {
            Field::Atom(a) => bits(a.lin.a) | if a.rho == 0.0 { 0 } else { 0b011 },
            Field::Max(fs) | Field::Min(fs) => fs.iter().fold(0, |mask, f| mask | field(f)),
            Field::Placed(f, frame) => placed(field(f), frame),
            Field::Outline { az, .. } => 0b011 | if *az == 0.0 { 0 } else { 0b100 },
        }
    }
    match v {
        Val::Num(..) | Val::Bool(_) | Val::Nil => 0,
        Val::Neg(v) => axis_mask(v),
        Val::Profile(_) | Val::DistCircle2D { .. } => 0b011,
        Val::DistSeg2D { axes: [i, j], .. } => (1 << i) | (1 << j),
        Val::PlacedProfile { frame, .. } => placed(0b011, frame),
        Val::Region(r) => region(r),
        Val::Field(f) => field(f),
        Val::Clamped(c) => 1 << c.axis,
        Val::SegOffset(s) => 1 << s.axis,
        Val::Stepped(s) => bits(s.lin.a) | (1 << s.axis),
        Val::Slab(s) => 1 << s.axis,
        Val::HalfSpace(h) => plane_axes(h),
        Val::Linear(l) => bits(l.a),
        Val::Convex(c) => item(&ClipItem::Convex(c.clone())),
        Val::Clip(cs) => cs.iter().fold(0, |m, c| m | item(c)),
        _ => 0b111,
    }
}

/// Whether Ink's `distance::exact` (applied inside `offset-shape` / `shell`) would turn this
/// max into an emax: its terms fall into more than one group reading disjoint axes. Its grown
/// corners then round, which a max replay would mitre.
pub(super) fn independent_axes_max(args: &[Val]) -> bool {
    let mut groups: Vec<u8> = Vec::new();
    for m in args.iter().map(axis_mask).filter(|&m| m != 0) {
        let (joined, mut rest): (Vec<u8>, Vec<u8>) = groups.into_iter().partition(|g| g & m != 0);
        rest.push(joined.into_iter().fold(m, |a, b| a | b));
        groups = rest;
    }
    groups.len() > 1
}

/// `(loft-z g0 g1 z0 z1)`: replayed where Ink's linear blend of the two fields is analytic —
/// concentric circles and rings (cone frusta and hollow frusta), or the same profile at both
/// ends (an extrusion). Anything else is refused.
pub(super) fn eval_loft_z(args: &[Val], probe: bool) -> Result<Val, EvalError> {
    let refuse =
        |why: String| Ok(Val::Opaque(Refusal::new("loft-z", "class-2-loft", why, "Loft concentric circles or rings (a cone or hollow cone), or export mesh via `ink mesh`.")));
    if level() != 0.0 {
        return refuse("loft-z blends two fields linearly, which is not a distance; it has no exact offset".into());
    }
    let (Some(Val::Profile(g0)), Some(Val::Profile(g1)), Some(z0), Some(z1)) = (args.first(), args.get(1), args.get(2), args.get(3)) else {
        return refuse("loft-z takes (loft-z g0 g1 z0 z1) with two 2D profiles".into());
    };
    let (z0, z1) = (as_num(z0)?, as_num(z1)?);
    if z1 <= z0 {
        return refuse(format!("loft-z needs z0 < z1 (Ink's slab-z {z0} {z1} is empty)"));
    }
    if [g0, g1].iter().any(|g| g.deferred_blend.is_some() || !g.threads.is_empty()) {
        return refuse("lofting a blended or threaded profile is not replayed".into());
    }
    let body = if let (Some(a), Some(b)) = (g0.radial, g1.radial) {
        if probe {
            return Ok(builtins::deferred());
        }
        match class2::loft_radial(a, b, z0, z1) {
            Ok(b) => b,
            Err(e) => return refuse(e),
        }
    } else if format!("{:?}", g0.regions) == format!("{:?}", g1.regions) {
        if probe {
            return Ok(builtins::deferred());
        }
        // The same field at both ends: max(g, slab), a plain extrusion.
        ops::extrude_regions(&g0.regions, 'z', z0, z1).map_err(EvalError::Runtime)?
    } else {
        return refuse(
            "loft-z between different non-concentric-circle sections blends their fields into a surface that is not plane, cylinder, cone, sphere or torus (rect corners, polygons and off-centre circles all curve)".into(),
        );
    };
    let mut prov = g0.provenance.clone();
    prov.extend(g1.provenance.iter().cloned());
    prov.push("loft-z".into());
    Ok(Val::Solid(SolidVal::single(body, prov, vec![])))
}
