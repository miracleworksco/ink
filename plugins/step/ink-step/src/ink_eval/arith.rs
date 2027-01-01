//! Arithmetic on values: `+ - * /`, `neg`, `abs`, `clamp` and `len2` over numbers, symbolic
//! linear fields, slabs, half-spaces and profiles.

use super::*;

/// What to do about a surface with no exact form.
const REDRAW: &str = "Draw this feature from boxes, cylinders, cones, extrusions, revolves, cuts and chamfers, or export a mesh with `ink mesh`.";

/// What a value is, for a refusal's message.
fn kind(v: &Val) -> String {
    let name = super::minmax::kinds(std::slice::from_ref(v));
    let article = if name.starts_with(['a', 'e', 'i', 'o', 'u']) && !name.starts_with("un") || name.starts_with("unb") { "an" } else { "a" };
    format!("{article} {name}")
}

/// Element-wise `+` / `-` of vectors. A vector may hold spatial fields (std's `here` is
/// `(vec x y z)`), so `(- here a)` is a vector of linear fields, combined element by element.
fn vec_combine(args: &[Val], sign: f64, err_msg: &str) -> Result<Val, EvalError> {
    let Val::Vec(v0) = &args[0] else { unreachable!() };
    let mut acc = v0.clone();
    for a in &args[1..] {
        let Val::Vec(v) = a else {
            return Err(EvalError::Runtime(err_msg.into()));
        };
        if v.len() != acc.len() {
            return Err(EvalError::Runtime(format!("{err_msg}: vectors of {} and {} fields", acc.len(), v.len())));
        }
        for (x, y) in acc.iter_mut().zip(v) {
            let x0 = std::mem::replace(x, Val::Nil);
            *x = match (x0, y) {
                (Val::Num(p, _), Val::Num(q, _)) => Val::Num(p + sign * q, false),
                (p, q) if sign > 0.0 => add_two(p, q.clone())?,
                (p, q) => sub_two(p, q.clone())?,
            };
        }
    }
    Ok(Val::Vec(acc))
}

pub(super) fn eval_add(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.is_empty() {
        return Ok(Val::Num(0.0, false));
    }
    if matches!(args[0], Val::Vec(_)) {
        return vec_combine(&args, 1.0, "vector + scalar mismatch");
    }
    let mut acc = args[0].clone();
    for b in args.into_iter().skip(1) {
        acc = add_two(acc, b)?;
    }
    Ok(acc)
}

fn add_two(a: Val, b: Val) -> Result<Val, EvalError> {
    match (a, b) {
        (Val::Opaque(r), _) | (_, Val::Opaque(r)) => Ok(Val::Opaque(r.read_as_field())),
        (Val::Num(x, dx), Val::Num(y, dy)) => Ok(Val::Num(x + y, dx || dy)),
        (Val::Linear(l), Val::Num(c, _)) | (Val::Num(c, _), Val::Linear(l)) => Ok(Val::Linear(LinearExpr { a: l.a, c: l.c + c })),
        (Val::Linear(l1), Val::Linear(l2)) => Ok(Val::Linear(LinearExpr { a: [l1.a[0] + l2.a[0], l1.a[1] + l2.a[1], l1.a[2] + l2.a[2]], c: l1.c + l2.c })),
        (Val::Convex(mut cv), Val::Num(c, _)) | (Val::Num(c, _), Val::Convex(mut cv)) => {
            cv.linear.c += c;
            Ok(Val::Convex(cv))
        }
        (Val::Stepped(st), Val::Num(c, _)) | (Val::Num(c, _), Val::Stepped(st)) => Ok(st.plus(&LinearExpr { a: [0.0; 3], c }, 1.0)),
        (Val::PeriodicAbs(st), Val::Num(c, _)) | (Val::Num(c, _), Val::PeriodicAbs(st)) => periodic_abs_le(st, level() - c),
        (Val::Stepped(st), Val::Linear(l)) | (Val::Linear(l), Val::Stepped(st)) => Ok(st.plus(&l, 1.0)),
        (Val::Convex(mut cv), Val::Linear(l)) | (Val::Linear(l), Val::Convex(mut cv)) => {
            for k in 0..3 {
                cv.linear.a[k] += l.a[k];
            }
            cv.linear.c += l.c;
            Ok(Val::Convex(cv))
        }
        (Val::Convex(mut c1), Val::Convex(c2)) => {
            c1.abs_terms.extend(c2.abs_terms);
            for k in 0..3 {
                c1.linear.a[k] += c2.linear.a[k];
            }
            c1.linear.c += c2.linear.c;
            Ok(Val::Convex(c1))
        }
        (Val::DistPolyline2D { .. }, _) | (_, Val::DistPolyline2D { .. }) => Ok(polyline_2d_refusal()),
        (a, b) => Ok(field_sum(&a, &b, 1.0).unwrap_or_else(|| {
            Val::Opaque(Refusal::new(
                "+",
                "class-2-field-math",
                format!("`+` here adds {} to {}, and the surface that makes is not one STEP export can work out exactly", kind(&b), kind(&a)),
                REDRAW,
            ))
        })),
    }
}

pub(super) fn eval_sub(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.len() == 1 {
        return eval_neg(args);
    }
    if matches!(args[0], Val::Vec(_)) {
        return vec_combine(&args, -1.0, "vector - mismatch");
    }
    let mut acc = args[0].clone();
    for b in args.into_iter().skip(1) {
        acc = sub_two(acc, b)?;
    }
    Ok(acc)
}

fn polyline_2d_refusal() -> Val {
    Val::Opaque(Refusal::new(
        "polyline-distance-2d",
        "class-2-field-math",
        "std `polyline-distance-2d` is not replayed with field-varying or scaled offsets (the distance to a segment or polyline is not an analytic B-rep leaf).",
        "Use a constant radius `(- (polyline-distance-2d pts) r)` or export mesh via `ink mesh`.",
    ))
}

fn sub_two(a: Val, b: Val) -> Result<Val, EvalError> {
    match (a, b) {
        (Val::Opaque(r), _) | (_, Val::Opaque(r)) => Ok(Val::Opaque(r.read_as_field())),
        (Val::Num(x, dx), Val::Num(y, dy)) => Ok(Val::Num(x - y, dx || dy)),
        // 2D polyline distance offset: `(- (min (polyline-distance-2d ...) ...) r)`
        (Val::DistPolyline2D { paths, cap }, Val::Num(r, _)) => paths::capped_offset(&paths, cap, r),
        (Val::DistPolyline2D { .. }, _) | (_, Val::DistPolyline2D { .. }) => Ok(polyline_2d_refusal()),
        // 2D circle: `(- (len2 x y) r)`
        (Val::DistCircle2D { cx, cy }, Val::Num(r, _)) => {
            let r_num = r;
            let r = r + level();
            if r <= 1e-9 {
                // Unoffset, no circle is drawn: the distance to the axis less a number is a
                // cone field's term, exact (std's `corner-distance-at` at a corner on the
                // axis: the point of `drill-hole`).
                if level() == 0.0
                    && let Some(f) = field_sum(&Val::DistCircle2D { cx, cy }, &Val::Num(r_num, false), -1.0)
                {
                    return Ok(f);
                }
                return Ok(offset_refusal("len2", "an offset consumes the whole circle"));
            }
            Ok(Val::Profile(Profile2D::circle([cx, cy], r)?))
        }
        // 2D stadium: `(- (len2 x (- y (clamp y lo hi))) r)`
        (Val::DistSeg2D { axes, x0, y0, x1, y1 }, Val::Num(r, _)) => {
            let r = r + level();
            if r <= 1e-9 {
                return Ok(offset_refusal("len2", "an offset consumes the whole stadium"));
            }
            let regs = ops::stadium_2d(x0, y0, x1, y1, r).map_err(EvalError::Runtime)?;
            let profile = Profile2D { exact: (true, true), grow_limit: f64::INFINITY, regions: regs, provenance: vec!["stadium-2d".into()], ..Default::default() };
            if axes == [0, 1] {
                return Ok(Val::Profile(profile));
            }
            // A shaft keyseat is open past its floor. Keep the transverse
            // prism unbounded until the shaft itself bounds the subtraction.
            let [u, v] = axes.map(|k| std::array::from_fn(|j| if j == k { 1.0 } else { 0.0 }));
            let frame = class2::frame_matrix([0.0; 3], u, v, cross3(u, v));
            Ok(Val::Region(Region::Placed(Box::new(Region::Profile(profile)), frame)))
        }
        // 2D half-stadium: `(- (len2 x (min 0 (- (+ y end) r))) r)`
        (Val::DistRay2D { origin, dir }, Val::Num(r, _)) => {
            let r = r + level();
            if r <= 1e-9 {
                return Ok(offset_refusal("len2", "an offset consumes the whole half-stadium"));
            }
            Ok(if level() == 0.0 { Val::Field(Field::outline(Outline::HalfStadium { origin, dir, r })) } else { Val::Region(Region::HalfStadium { origin, dir, r }) })
        }
        // 3D rounded disc (filled torus): `(- (len2 (max 0 (- (len2 x y) R)) (- z z0)) h)`
        (Val::DistDiscZ { cx, cy, cz, radius }, Val::Num(h, _)) => {
            let minor = h + level();
            if minor <= 1e-9 {
                return Ok(offset_refusal("len2", "an offset consumes the whole rounded disc"));
            }
            let body = ops::prim_rounded_disc_z([cx, cy, cz], radius, minor).map_err(EvalError::Runtime)?;
            let mut sv = SolidVal::single(body, vec!["rounded-disc".into()], vec![]);
            sv.disc_z = Some(([cx, cy, cz], radius, minor, cz - minor, cz + minor));
            Ok(Val::Solid(sv))
        }
        // 3D rounded-top/bottom cylinder: `(- (len2 (max 0 (- (len2 x y) R)) (max 0 (- z H))) f)`
        (Val::DistCapCylZ { cx, cy, r_flat, z_shoulder, z_dir }, Val::Num(f, _)) => {
            let fillet = f + level();
            if fillet <= 1e-9 {
                return Ok(offset_refusal("len2", "an offset consumes the whole capped cylinder"));
            }
            Ok(Val::Region(Region::CappedCylZ { cx, cy, r_flat, z_shoulder, fillet, z_dir }))
        }
        // A thread's axial taper changes its radius, not its pitch or phase.
        (Val::Profile(p), Val::Linear(l))
            if level() == 0.0
                && l.a[0] == 0.0
                && l.a[1] == 0.0
                && let Some(ref tr) = p.thread_base
                && tr.op == "pipe-profile"
                && let Some(Radial::Circle { c, r }) = p.radial
                && r == tr.exported_diameter_mm * 0.5 =>
        {
            Ok(Val::Region(Region::Cone(crate::region::Cone { c, w: 1.0, az: -l.a[2], k: -r - l.c, thread: p.thread_base.map(Box::new) })))
        }
        // Segment offset: `(- y (clamp y lo hi))`
        (Val::Linear(l), Val::Clamped(cl)) if (l.a[cl.axis] - 1.0).abs() < 1e-9 && (0..3).all(|k| k == cl.axis || l.a[k].abs() < 1e-9) && l.c.abs() < 1e-9 => {
            Ok(Val::SegOffset(SegOffset { axis: cl.axis, lo: cl.lo, hi: cl.hi }))
        }
        // Radial clearance on a thread-iso bore: `(- (thread-iso d p) clearance)`
        (Val::Profile(prof), Val::Num(off, _)) if prof.thread_base.is_some() => {
            let mut tb = prof.thread_base.unwrap();
            tb.radial_offset_mm += off;
            tb.exported_diameter_mm += 2.0 * off;
            let regs = ops::circle_2d(tb.exported_diameter_mm * 0.5).map_err(EvalError::Runtime)?;
            Ok(Val::Profile(Profile2D { regions: regs, provenance: prof.provenance, threads: vec![tb.clone()], deferred_blend: None, thread_base: Some(tb), ..Default::default() }))
        }
        (Val::Stepped(st), Val::Num(c, _)) => Ok(st.plus(&LinearExpr { a: [0.0; 3], c }, -1.0)),
        (Val::PeriodicAbs(st), Val::Num(c, _)) => periodic_abs_le(st, c + level()),
        (Val::Stepped(st), Val::Linear(l)) => Ok(st.plus(&l, -1.0)),
        (Val::Num(c, _), Val::Stepped(st)) => match st.scaled(-1.0) {
            Val::Stepped(st) => Ok(st.plus(&LinearExpr { a: [0.0; 3], c }, 1.0)),
            v => Ok(v),
        },
        (Val::Linear(l), Val::Stepped(st)) => match st.scaled(-1.0) {
            Val::Stepped(st) => Ok(st.plus(&l, 1.0)),
            v => Ok(v),
        },
        (Val::Linear(l), Val::Num(c, _)) => Ok(Val::Linear(LinearExpr { a: l.a, c: l.c - c })),
        (Val::Num(c, _), Val::Linear(l)) => Ok(Val::Linear(LinearExpr { a: [-l.a[0], -l.a[1], -l.a[2]], c: c - l.c })),
        (Val::Linear(l1), Val::Linear(l2)) => Ok(Val::Linear(LinearExpr { a: [l1.a[0] - l2.a[0], l1.a[1] - l2.a[1], l1.a[2] - l2.a[2]], c: l1.c - l2.c })),
        (Val::Convex(mut cv), Val::Num(c, _)) => {
            cv.linear.c -= c;
            Ok(Val::Convex(cv))
        }
        (Val::Convex(mut cv), Val::Linear(l)) => {
            for k in 0..3 {
                cv.linear.a[k] -= l.a[k];
            }
            cv.linear.c -= l.c;
            Ok(Val::Convex(cv))
        }
        (a, b) if field_sum(&a, &b, -1.0).is_some() => Ok(field_sum(&a, &b, -1.0).unwrap_or(Val::Nil)),
        // Off-axis (or shifted-level) complement of a 2D circle: `(- r (len2 (- x cx) (- y cy)))`.
        // Kept after `field_sum` so origin-centered `(- r (len2 x y))` remains a `Val::Field` for
        // exact cone/bevel arithmetic (`bevel-intersection`, bearing rings).
        (Val::Num(r, _), Val::DistCircle2D { cx, cy }) => {
            let r = r - level();
            if r <= 1e-9 {
                return Ok(offset_refusal("len2", "an offset consumes the whole circle"));
            }
            Ok(Val::Neg(Box::new(Val::Profile(Profile2D::circle([cx, cy], r)?))))
        }
        (a, b) => Ok(Val::Opaque(Refusal::new(
            "-",
            "class-2-sdf-offset",
            format!("`-` here takes {} from {}, and the surface that leaves is not one STEP export can work out exactly", kind(&b), kind(&a)),
            "Write the size into the shape itself (its radius, width or height), or export a mesh with `ink mesh`.",
        ))),
    }
}

pub(super) fn eval_mul(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.is_empty() {
        return Ok(Val::Num(1.0, false));
    }
    let mut acc = args[0].clone();
    for b in args.into_iter().skip(1) {
        acc = match (acc, b) {
            (Val::Opaque(r), _) | (_, Val::Opaque(r)) => Val::Opaque(r.read_as_field()),
            (Val::Num(x, dx), Val::Num(y, dy)) => Val::Num(x * y, dx || dy),
            (Val::Num(s, _), Val::Vec(v)) | (Val::Vec(v), Val::Num(s, _)) => {
                let nv: Vec<Val> = v
                    .into_iter()
                    .map(|x| match x {
                        Val::Num(n, _) => Ok(Val::Num(n * s, false)),
                        other => eval_mul(vec![Val::Num(s, false), other]),
                    })
                    .collect::<Result<_, EvalError>>()?;
                Val::Vec(nv)
            }
            // Vecs multiply element by element (std's `dot` is `(reduce + (* a b))`).
            (Val::Vec(a), Val::Vec(b)) if a.len() == b.len() => Val::Vec(a.into_iter().zip(b).map(|(x, y)| eval_mul(vec![x, y])).collect::<Result<_, EvalError>>()?),
            (Val::Num(s, _), Val::Linear(l)) | (Val::Linear(l), Val::Num(s, _)) => Val::Linear(LinearExpr { a: [l.a[0] * s, l.a[1] * s, l.a[2] * s], c: l.c * s }),
            (Val::Num(s, _), Val::Field(f)) | (Val::Field(f), Val::Num(s, _)) => f.scale(s).into_val(),
            (Val::Num(s, _), Val::Stepped(st)) | (Val::Stepped(st), Val::Num(s, _)) => st.scaled(s),
            (Val::Num(s, _), Val::Convex(mut cv)) | (Val::Convex(mut cv), Val::Num(s, _)) if s >= 0.0 => {
                for (w, _) in &mut cv.abs_terms {
                    *w *= s;
                }
                for k in 0..3 {
                    cv.linear.a[k] *= s;
                }
                cv.linear.c *= s;
                Val::Convex(cv)
            }
            // Positive scaling of a zero-level region `{f <= 0}` preserves `{s * f <= 0}` identically.
            (Val::Num(s, _), Val::Region(r)) | (Val::Region(r), Val::Num(s, _)) if level() == 0.0 && s > 0.0 => Val::Region(r),
            // A shape whose field is cone and plane atoms (a circle grown by a chamfer leg),
            // scaled: a chamfer's `(* (cos a) (+ side c))`.
            (Val::Num(s, _), v) | (v, Val::Num(s, _)) if level() == 0.0 && Field::of(&v).is_some() => Field::of(&v).map_or(Val::Nil, |f| f.scale(s).into_val()),
            (Val::DistPolyline2D { .. }, _) | (_, Val::DistPolyline2D { .. }) => polyline_2d_refusal(),
            _ => Val::Opaque(Refusal::new("*", "class-2-field-math", "`*` here scales a shape's field into a surface STEP export cannot work out exactly", REDRAW)),
        };
    }
    Ok(acc)
}

pub(super) fn eval_div(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.len() != 2 {
        return Err(EvalError::Runtime("/ expects 2 args".into()));
    }
    match (&args[0], &args[1]) {
        (Val::Opaque(r), _) | (_, Val::Opaque(r)) => Ok(Val::Opaque(r.clone().read_as_field())),
        (_, Val::Num(0., _)) => Err(EvalError::Runtime("division by zero: expected a finite value".into())),
        (Val::Num(a, da), Val::Num(b, _)) => Ok(Val::Num(a / b, *da)),
        (Val::Vec(v), Val::Num(d, _)) => {
            let nv: Vec<Val> = v.iter().map(|x| eval_div(vec![x.clone(), Val::Num(*d, false)])).collect::<Result<_, EvalError>>()?;
            Ok(Val::Vec(nv))
        }
        (Val::Linear(l), Val::Num(d, _)) => Ok(Val::Linear(LinearExpr { a: [l.a[0] / d, l.a[1] / d, l.a[2] / d], c: l.c / d })),
        (Val::Field(f), Val::Num(d, _)) => Ok(f.clone().scale(1.0 / d).into_val()),
        (Val::Region(r), Val::Num(d, _)) if level() == 0.0 && *d > 0.0 => Ok(Val::Region(r.clone())),
        (Val::Stepped(st), Val::Num(d, _)) => Ok(st.clone().scaled(1.0 / d)),
        (Val::Convex(cv), Val::Num(d, _)) if *d > 0.0 => {
            let mut out = cv.clone();
            for (w, _) in &mut out.abs_terms {
                *w /= d;
            }
            for k in 0..3 {
                out.linear.a[k] /= d;
            }
            out.linear.c /= d;
            Ok(Val::Convex(out))
        }
        _ => Ok(Val::Opaque(Refusal::new("/", "class-2-field-math", "`/` here scales a shape's field into a surface STEP export cannot work out exactly", REDRAW))),
    }
}

pub(super) fn eval_neg(args: Vec<Val>) -> Result<Val, EvalError> {
    match args.into_iter().next() {
        Some(Val::Opaque(r)) => Ok(Val::Opaque(r.read_as_field())),
        Some(Val::Vec(v)) => Ok(Val::Vec(v.into_iter().map(|x| eval_neg(vec![x])).collect::<Result<_, _>>()?)),
        Some(Val::Num(x, d)) => Ok(Val::Num(-x, d)),
        Some(Val::Linear(l)) => Ok(Val::Linear(LinearExpr { a: [-l.a[0], -l.a[1], -l.a[2]], c: -l.c })),
        Some(Val::HalfSpace(h)) => Ok(Val::HalfSpace(HalfSpaceVal { normal: [-h.normal[0], -h.normal[1], -h.normal[2]], offset: -h.offset })),
        Some(other @ (Val::Solid(_) | Val::Profile(_) | Val::PlacedProfile { .. })) => Ok(Val::Neg(Box::new(other))),
        Some(v @ (Val::Slab(_) | Val::Clip(_))) if level() == 0.0 => match Region::of(v) {
            Ok(r) => Region::Neg(Box::new(r)).into_val(),
            Err(v) => Ok(v),
        },
        Some(Val::Field(f)) => Ok(f.scale(-1.0).into_val()),
        Some(Val::Region(r)) => Region::Neg(Box::new(r)).into_val(),
        other => Ok(Val::Opaque(Refusal::new(
            "neg",
            "class-2-field-math",
            format!("`neg` here is of {}, whose outside STEP export cannot work out exactly", other.as_ref().map_or("nothing".into(), kind)),
            REDRAW,
        ))),
    }
}

pub(super) fn eval_abs(args: Vec<Val>) -> Result<Val, EvalError> {
    match args.into_iter().next() {
        Some(Val::Opaque(r)) => Ok(Val::Opaque(r.read_as_field())),
        Some(Val::Num(x, d)) => Ok(Val::Num(x.abs(), d)),
        Some(Val::Free(f)) if level() == 0.0 => Ok(Val::Free(Scalar::Abs(f.into()))),
        Some(Val::Linear(l)) => Ok(Val::Convex(ConvexLinearExpr { abs_terms: vec![(1.0, l)], linear: LinearExpr { a: [0.0; 3], c: 0.0 } })),
        // `abs` of an unclamped 1D periodic stepped coordinate (e.g. `abs(mod(z + 20, 2.5) - 1.25)`).
        Some(Val::Stepped(st))
            if st.lo == f64::NEG_INFINITY
                && st.hi == f64::INFINITY
                && st.lin.a[st.axis].abs() == 1.0
                && (0..3).all(|j| j == st.axis || st.lin.a[j] == 0.0)
                && (st.lin.a[st.axis] / st.a + st.k).abs() < 1e-9
                && st.k.is_finite()
                && st.k != 0.0 =>
        {
            Ok(Val::PeriodicAbs(st))
        }
        // |f| is max(f, -f): of planes about a fold (`(abs (- (abs x) a))`, a pair of lugs or
        // slits either side of the middle), a field of planes still.
        Some(v @ (Val::Convex(_) | Val::Field(_))) if level() == 0.0 => match Field::of(&v) {
            Some(f) if 2 * f.atom_count() <= crate::region::MAX_ATOMS => Ok(Field::Max(vec![f.clone(), f.scale(-1.0)]).into_val()),
            _ => Ok(abs_refusal()),
        },
        _ => Ok(abs_refusal()),
    }
}

fn abs_refusal() -> Val {
    Val::Opaque(Refusal::new(
        "abs",
        "class-2-field-abs",
        "`abs` of a shape makes a wall either side of its surface, which STEP export builds only as `(- (abs shape) thickness)` of a plain shape",
        REDRAW,
    ))
}

/// Convert `|st| <= half_width` for an unclamped 1D periodic stepped coordinate into `Region::PeriodicSlab`.
fn periodic_abs_le(st: Stepped, half_width: f64) -> Result<Val, EvalError> {
    if level() != 0.0 && EXACT_CTX.get() != Skip {
        return Ok(offset_refusal("abs", "a distance offset of a periodic slab can round its clipped rims"));
    }
    let pitch = st.k.abs();
    let center = (0.5 - st.c) / st.a;
    let u0 = -st.lin.c / st.lin.a[st.axis];
    let lo = (u0 - half_width - center).max(-0.5 * pitch);
    let hi = (u0 + half_width - center).min(0.5 * pitch);
    if hi <= lo + 1e-12 {
        return Ok(offset_refusal("abs", "periodic slab is empty"));
    }
    Ok(Val::Region(Region::PeriodicSlab { axis: st.axis, lo, hi, pitch, center }))
}

pub(super) fn eval_clamp(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.len() != 3 {
        return Err(EvalError::Runtime("clamp expects 3 args".into()));
    }
    match (&args[0], &args[1], &args[2]) {
        // std's (min (max v lo) hi), which gives hi when lo > hi (f64::clamp would panic).
        (Val::Num(x, _), Val::Num(lo, _), Val::Num(hi, _)) => return Ok(Val::Num(x.max(*lo).min(*hi), false)),
        // A whole-cell index held to whole-number bounds (nearest-cell repetition's ends).
        (Val::Stepped(st), Val::Num(lo, _), Val::Num(hi, _)) if st.k == 1.0 && st.lin.c == 0.0 && st.lin.a == [0.0; 3] && lo.fract() == 0.0 && hi.fract() == 0.0 && lo <= hi => {
            let mut st = st.clone();
            (st.lo, st.hi) = (st.lo.max(*lo), st.hi.min(*hi));
            return Ok(Val::Stepped(st));
        }
        (Val::Linear(l), Val::Num(lo, _), Val::Num(hi, _)) => {
            for ax in 0..3 {
                if (l.a[ax] - 1.0).abs() < 1e-9 && (0..3).all(|k| k == ax || l.a[k].abs() < 1e-9) && l.c.abs() < 1e-9 {
                    return Ok(Val::Clamped(ClampedAxis { axis: ax, lo: *lo, hi: *hi }));
                }
            }
            if let (Some(fl), Some(flo), Some(fhi)) = (Field::of(&args[0]), Field::of(&args[1]), Field::of(&args[2])) {
                return Ok(Field::Min(vec![Field::Max(vec![fl, flo]), fhi]).into_val());
            }
        }
        _ => {}
    }
    Ok(Val::Opaque(Refusal::new("clamp", "class-2-field-clamp", "`clamp` here holds a shape's field between limits, a surface STEP export cannot work out exactly", REDRAW)))
}

/// Inside a norm the sign of a coordinate is immaterial, so a lone absolute
/// value, as on the cross-drilled pin of a flanged bearing, is its linear term.
fn coordinate(v: &Val) -> Option<&LinearExpr> {
    match v {
        Val::Linear(l) => Some(l),
        Val::Convex(c) if c.linear.a == [0.0; 3] && c.linear.c == 0.0 => match c.abs_terms.as_slice() {
            [(1.0, l)] => Some(l),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn eval_len2(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.len() != 2 {
        return Err(EvalError::Runtime("len2 expects 2 args".into()));
    }
    if let (Some(u), Some(v)) = (coordinate(&args[0]), coordinate(&args[1]))
        && (norm3(u.a) - 1.0).abs() < 1e-12
        && (norm3(v.a) - 1.0).abs() < 1e-12
        && dot3(u.a, v.a).abs() < 1e-12
    {
        let origin = std::array::from_fn(|i| -u.c * u.a[i] - v.c * v.a[i]);
        if u.a[2] == 0.0 && v.a[2] == 0.0 {
            return Ok(Val::DistCircle2D { cx: origin[0], cy: origin[1] });
        }
        let frame = class2::frame_matrix(origin, u.a, v.a, cross3(u.a, v.a));
        let radial = Field::radial([0.0; 2]);
        return Ok(Val::Field(Field::Placed(Box::new(radial), frame)));
    }
    if let (Val::Num(a, _), Val::Num(b, _)) = (&args[0], &args[1]) {
        return Ok(Val::Num(a.hypot(*b), false));
    }
    Ok(stadium(&args[0], &args[1])
        .or_else(|| ray_2d(&args[0], &args[1]))
        .or_else(|| disc_z(&args[0], &args[1]))
        .or_else(|| cap_cyl_z(&args[0], &args[1]))
        .unwrap_or_else(|| Val::Opaque(Refusal::new("len2", "class-2-field-len2", len2_why(&args), REDRAW))))
}

/// Distance to a 2D ray `{ origin + t * dir, t >= 0 }`: `len2(u, min(0, v))` or `len2(u, max(0, v))`
/// where `u` and `v` are orthonormal linear expressions in XY.
fn ray_2d(a: &Val, b: &Val) -> Option<Val> {
    let (u, g) = match (a, b) {
        (Val::Linear(l), g) | (g, Val::Linear(l)) => (l, g),
        _ => return None,
    };
    if u.a[2] != 0.0 || (norm3(u.a) - 1.0).abs() >= 1e-12 {
        return None;
    }
    let Val::Field(f) = g else { return None };
    let (fs, dir_sign) = match f {
        Field::Min(fs) => (fs, 1.0),
        Field::Max(fs) => (fs, -1.0),
        _ => return None,
    };
    let [Field::Atom(a0), Field::Atom(a1)] = fs.as_slice() else { return None };
    let is_zero = |at: &crate::region::Affine| at.rho.abs() <= 1e-12 && at.lin.a == [0.0; 3] && at.lin.c.abs() <= 1e-12;
    let v = if is_zero(a0) && a1.rho.abs() <= 1e-12 {
        &a1.lin
    } else if is_zero(a1) && a0.rho.abs() <= 1e-12 {
        &a0.lin
    } else {
        return None;
    };
    if v.a[2] != 0.0 || (norm3(v.a) - 1.0).abs() >= 1e-12 || dot3(u.a, v.a).abs() >= 1e-12 {
        return None;
    }
    let origin = [-u.c * u.a[0] - v.c * v.a[0], -u.c * u.a[1] - v.c * v.a[1]];
    let dir = [dir_sign * v.a[0], dir_sign * v.a[1]];
    Some(Val::DistRay2D { origin, dir })
}

/// 3D distance to a horizontal disc `{ hypot(x - cx, y - cy) <= R, z = cz }`:
/// `len2(max(0, len2(x - cx, y - cy) - R), z - cz)`.
fn disc_z(a: &Val, b: &Val) -> Option<Val> {
    let (lz, rad) = match (a, b) {
        (Val::Linear(l), g) | (g, Val::Linear(l)) => (l, g),
        _ => return None,
    };
    if lz.a[0] != 0.0 || lz.a[1] != 0.0 || (lz.a[2].abs() - 1.0).abs() >= 1e-12 {
        return None;
    }
    let cz = -lz.c / lz.a[2];
    match rad {
        Val::DistCircle2D { cx, cy } => Some(Val::DistDiscZ { cx: *cx, cy: *cy, cz, radius: 0.0 }),
        Val::Field(Field::Max(fs)) => {
            let [Field::Atom(a0), Field::Atom(a1)] = fs.as_slice() else { return None };
            let is_zero = |at: &crate::region::Affine| at.rho.abs() <= 1e-12 && at.lin.a == [0.0; 3] && at.lin.c.abs() <= 1e-12;
            let cyl = if is_zero(a0) {
                a1
            } else if is_zero(a1) {
                a0
            } else {
                return None;
            };
            if (cyl.rho - 1.0).abs() >= 1e-12 || cyl.lin.a != [0.0; 3] || cyl.lin.c > 1e-12 {
                return None;
            }
            Some(Val::DistDiscZ { cx: cyl.c[0], cy: cyl.c[1], cz, radius: (-cyl.lin.c).max(0.0) })
        }
        _ => None,
    }
}

/// 3D distance to a half-infinite Z cylinder with shoulder at `z = z_shoulder`:
/// `len2(max(0, len2(x - cx, y - cy) - R), max(0, ±(z - z_shoulder)))`.
fn cap_cyl_z(a: &Val, b: &Val) -> Option<Val> {
    fn parse_max_zero(v: &Val) -> Option<&crate::region::Affine> {
        let Val::Field(Field::Max(fs)) = v else { return None };
        let [Field::Atom(a0), Field::Atom(a1)] = fs.as_slice() else { return None };
        let is_zero = |at: &crate::region::Affine| at.rho.abs() <= 1e-12 && at.lin.a == [0.0; 3] && at.lin.c.abs() <= 1e-12;
        if is_zero(a0) {
            Some(a1)
        } else if is_zero(a1) {
            Some(a0)
        } else {
            None
        }
    }
    let parse_pair = |rad_val: &Val, z_val: &Val| -> Option<Val> {
        let z_atom = parse_max_zero(z_val)?;
        if z_atom.rho.abs() >= 1e-12 || z_atom.lin.a[0] != 0.0 || z_atom.lin.a[1] != 0.0 || (z_atom.lin.a[2].abs() - 1.0).abs() >= 1e-12 {
            return None;
        }
        let z_dir = z_atom.lin.a[2].signum();
        let z_shoulder = -z_atom.lin.c / z_atom.lin.a[2];
        let (cx, cy, r_flat) = match rad_val {
            Val::DistCircle2D { cx, cy } => (*cx, *cy, 0.0),
            _ => {
                let cyl = parse_max_zero(rad_val)?;
                if (cyl.rho - 1.0).abs() >= 1e-12 || cyl.lin.a != [0.0; 3] || cyl.lin.c > 1e-12 {
                    return None;
                }
                (cyl.c[0], cyl.c[1], (-cyl.lin.c).max(0.0))
            }
        };
        Some(Val::DistCapCylZ { cx, cy, r_flat, z_shoulder, z_dir })
    };
    parse_pair(a, b).or_else(|| parse_pair(b, a))
}

/// Distance to a segment in a coordinate plane. The two arguments
/// of len2 can appear in either order, but must read different axes.
fn stadium(a: &Val, b: &Val) -> Option<Val> {
    let (l, g) = match (a, b) {
        (Val::Linear(l), g) | (g, Val::Linear(l)) => (l, g),
        _ => return None,
    };
    let (along, lo, hi) = segment_gap(g)?;
    let across = (0..3).find(|&k| l.a[k] == 1.0)?;
    if across == along || hi < lo || (0..3).any(|j| j != across && l.a[j] != 0.0) {
        return None;
    }
    let axes = [along.min(across), along.max(across)];
    let (x0, y0, x1, y1) = if along < across { (lo, -l.c, hi, -l.c) } else { (-l.c, lo, -l.c, hi) };
    Some(if axes == [0, 1] && hi == lo { Val::DistCircle2D { cx: x0, cy: y0 } } else { Val::DistSeg2D { axes, x0, y0, x1, y1 } })
}

/// The gap along one axis to the segment `[lo, hi]` of it, as `(axis, lo, hi)`, where `v` is
/// one, up to sign (all `len2` reads): `x - clamp(x, lo, hi)`, or `max(0, x - hi, lo - x)`,
/// which std's `slot-2d` writes `(max 0 (- (abs x) h))`.
fn segment_gap(v: &Val) -> Option<(usize, f64, f64)> {
    fn atoms(f: &Field, out: &mut Vec<crate::region::Affine>) -> bool {
        match f {
            Field::Atom(a) => {
                out.push(a.clone());
                true
            }
            Field::Max(fs) => fs.iter().all(|g| atoms(g, out)),
            _ => false,
        }
    }
    let f = match v {
        Val::SegOffset(so) => return Some((so.axis, so.lo, so.hi)),
        Val::Field(f) => f,
        _ => return None,
    };
    let mut all = Vec::new();
    if !atoms(f, &mut all) {
        return None;
    }
    // Exactly the atoms 0, x - hi and lo - x (x one axis).
    let (mut zero, mut axis, mut lo, mut hi) = (false, None, None, None);
    for a in &all {
        let along: Vec<usize> = (0..3).filter(|&k| a.lin.a[k].abs() > 1e-12).collect();
        match along.as_slice() {
            _ if a.rho.abs() > 1e-12 => return None,
            [] if a.lin.c.abs() <= 1e-12 && !zero => zero = true,
            [k] if axis.is_none_or(|ax| ax == *k) && (a.lin.a[*k].abs() - 1.0).abs() < 1e-9 => {
                axis = Some(*k);
                let end = if a.lin.a[*k] > 0.0 { &mut hi } else { &mut lo };
                if end.replace(a.lin.a[*k] * -a.lin.c).is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let (axis, lo, hi) = (axis?, lo?, hi?);
    (zero && lo <= hi).then_some((axis, lo, hi))
}

/// Why a `len2` is refused: of two affine terms scaled apart it is an elliptic cylinder (a wing
/// nut's wings), which no analytic STEP surface (plane, cylinder, cone, sphere, torus) is.
fn len2_why(args: &[Val]) -> String {
    let grad = |v: &Val| match v {
        Val::Linear(l) => Some(l.a),
        Val::Convex(c) if c.abs_terms.len() == 1 && c.linear.a.iter().all(|a| a.abs() < 1e-12) => {
            let (w, t) = &c.abs_terms[0];
            Some(t.a.map(|a| w * a))
        }
        _ => None,
    };
    if let (Some(g0), Some(g1)) = (args.first().and_then(grad), args.get(1).and_then(grad)) {
        let (n0, n1) = (norm3(g0), norm3(g1));
        if n0 > 1e-12 && n1 > 1e-12 && dot3(g0, g1).abs() < 1e-9 * n0 * n1 && (n0 - n1).abs() > 1e-9 * n0.max(n1) {
            return format!(
                "`len2` of two terms scaled {:.4} and {:.4} is an elliptic cylinder: STEP's analytic surfaces (plane, cylinder, cone, sphere, torus) have no elliptic cylinder, so it has no exact analytic B-rep",
                n0, n1
            );
        }
    }
    "`len2` here is a distance to something other than a point, a line or a segment, a surface STEP export cannot work out exactly".into()
}
