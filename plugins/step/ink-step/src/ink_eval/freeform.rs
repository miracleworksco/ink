//! Spatial arithmetic that does not reduce to planes and cones. Keep the
//! expression, including its independent axes, until a section can be closed.
use super::*;

type Point = [f64; 3];

#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    Number(f64),
    Linear(LinearExpr),
    Fold(ConvexLinearExpr),
    Min(Vec<Scalar>),
    Max(Vec<Scalar>),
    Sin(Rc<Scalar>),
    Cos(Rc<Scalar>),
    Abs(Rc<Scalar>),
    Sqrt(Rc<Scalar>),
    Ratio(Rc<Scalar>, Rc<Scalar>),
    Sum(Rc<Scalar>, Rc<Scalar>),
    Product(Rc<Scalar>, Rc<Scalar>),
    Angle(Rc<Scalar>, Rc<Scalar>),
    Norm(Rc<Scalar>, Rc<Scalar>),
}

impl Scalar {
    pub(super) fn at(&self, p: Point) -> f64 {
        match self {
            Self::Number(x) => *x,
            Self::Linear(l) => l.eval_at(p),
            Self::Fold(c) => c.eval_at(p),
            Self::Min(xs) => xs.iter().map(|x| x.at(p)).fold(f64::INFINITY, f64::min),
            Self::Max(xs) => xs.iter().map(|x| x.at(p)).fold(f64::NEG_INFINITY, f64::max),
            Self::Sin(x) => x.at(p).sin(),
            Self::Cos(x) => x.at(p).cos(),
            Self::Abs(x) => x.at(p).abs(),
            Self::Sqrt(x) => x.at(p).sqrt(),
            Self::Ratio(x, y) => x.at(p) / y.at(p),
            Self::Sum(x, y) => x.at(p) + y.at(p),
            Self::Product(x, y) => x.at(p) * y.at(p),
            Self::Angle(y, x) => y.at(p).atan2(x.at(p)),
            Self::Norm(x, y) => x.at(p).hypot(y.at(p)),
        }
    }

    fn field(f: &Field) -> Option<Self> {
        Some(match f {
            Field::Atom(a) if a.rho == 1. && a.lin.a == [0.; 3] && a.lin.c == 0. => Self::distance(a.c[0], a.c[1]),
            Field::Atom(a) if a.rho == 0.0 => Self::Linear(a.lin.clone()),
            Field::Min(xs) => Self::Min(xs.iter().map(Self::field).collect::<Option<_>>()?),
            Field::Max(xs) => Self::Max(xs.iter().map(Self::field).collect::<Option<_>>()?),
            _ => return None,
        })
    }

    fn of(v: &Val) -> Option<Self> {
        Some(match v {
            Val::Num(n, _) => Self::Number(*n),
            Val::Linear(l) => Self::Linear(l.clone()),
            Val::Convex(c) => Self::Fold(c.clone()),
            Val::Free(f) => f.clone(),
            Val::Field(f) => Self::field(f)?,
            Val::DistCircle2D { cx, cy } => Self::distance(*cx, *cy),
            Val::Clamped(c) => {
                let x = Self::coord(c.axis, 0.);
                Self::Min(vec![Self::Max(vec![x, Self::Number(c.lo)]), Self::Number(c.hi)])
            }
            _ => return None,
        })
    }

    fn coord(k: usize, origin: f64) -> Self {
        let mut a = [0.; 3];
        a[k] = 1.;
        Self::Linear(LinearExpr { a, c: -origin })
    }

    fn distance(x: f64, y: f64) -> Self {
        Self::Norm(Self::coord(0, x).into(), Self::coord(1, y).into())
    }

    // Isolate the linear coefficient along k. None means nonlinear.
    fn slope(&self, k: usize) -> Option<f64> {
        Some(match self {
            Self::Number(_) => 0.,
            Self::Linear(l) => l.a[k],
            Self::Fold(c) if c.abs_terms.iter().all(|(_, l)| l.a[k] == 0.) => c.linear.a[k],
            Self::Sum(x, y) => x.slope(k)? + y.slope(k)?,
            Self::Product(x, y) if matches!(**x, Self::Number(_)) => x.at([0.; 3]) * y.slope(k)?,
            Self::Product(x, y) if matches!(**y, Self::Number(_)) => y.at([0.; 3]) * x.slope(k)?,
            Self::Product(x, y) | Self::Ratio(x, y) | Self::Angle(x, y) | Self::Norm(x, y) if x.slope(k)? == 0. && y.slope(k)? == 0. => 0.,
            Self::Min(xs) | Self::Max(xs) if xs.iter().all(|x| x.slope(k) == Some(0.)) => 0.,
            Self::Sin(x) | Self::Cos(x) | Self::Sqrt(x) | Self::Abs(x) if x.slope(k)? == 0. => 0.,
            _ => return None,
        })
    }
}

fn minus(a: Scalar, b: Scalar) -> Scalar {
    Scalar::Sum(a.into(), Scalar::Product(Scalar::Number(-1.).into(), b.into()).into())
}

/// Recognize hypot(r - center, phase) - radius. For a single right-handed
/// start the nearest turn is |wrap(k*z - theta)| / k, where theta = atan2(y,x).
/// Check both angle-difference identities and the axial scale structurally.
fn circular_track(f: &Scalar) -> Option<[f64; 3]> {
    use Scalar::*;
    fn shifted(f: &Scalar) -> Option<(&Scalar, f64)> {
        let Sum(base, shift) = f else { return None };
        let Product(sign, amount) = shift.as_ref() else { return None };
        let (Number(-1.), Number(d)) = (sign.as_ref(), amount.as_ref()) else { return None };
        Some((base, *d))
    }

    let (Norm(radial, phase), radius) = shifted(f)? else { return None };
    let (rho, center) = shifted(radial)?;
    let Product(angle, scale) = phase.as_ref() else { return None };
    let (Angle(y, x), Number(scale)) = (angle.as_ref(), scale.as_ref()) else { return None };
    let Sum(first, _) = x.as_ref() else { return None };
    let Product(cz, ca) = first.as_ref() else { return None };
    let (Cos(z), Cos(a)) = (cz.as_ref(), ca.as_ref()) else { return None };
    let Linear(LinearExpr { a: [0., 0., k], c: 0. }) = z.as_ref() else { return None };
    if !(*k > 0. && *scale == k.recip() && *rho == Scalar::distance(0., 0.)) {
        return None;
    }
    let theta = Angle(Scalar::coord(1, 0.).into(), Scalar::coord(0, 0.).into());
    let product = |a: Scalar, b: Scalar| Product(a.into(), b.into());
    if **a != theta && **a != product(Number(1.), theta) {
        return None;
    }
    let (sz, cz) = (Sin(z.clone()), Cos(z.clone()));
    let (sa, ca) = (Sin(a.clone()), Cos(a.clone()));
    let sin_diff = minus(product(sz.clone(), ca.clone()), product(cz.clone(), sa.clone()));
    let cos_diff = Sum(product(cz, ca).into(), product(sz, sa).into());
    (**y == Abs(sin_diff.into()) && **x == cos_diff).then_some([center, radius, 2. * PI / k])
}

pub(super) fn evaluate(name: &str, args: &[Val]) -> Option<Result<Val, EvalError>> {
    use Scalar::*;
    if let ("len2", [Val::Profile(p), Val::Free(phase)]) = (name, args)
        && let Some(Radial::Circle { c: [0., 0.], r }) = p.radial
        && p.exact == (true, true)
        && p.threads.is_empty()
    {
        let radial = minus(Scalar::distance(0., 0.), Number(r));
        return Some(Ok(Val::Free(Norm(radial.into(), phase.clone().into()))));
    }
    if let ("subtract", [Val::Solid(s), Val::Free(f)]) = (name, args)
        && let Some([center, radius, lead]) = circular_track(f)
    {
        return Some(angular::ball_track(s, center, radius, lead));
    }
    if let ("extrude-z", [Val::FreeRing(radii), Val::Num(lo, _), Val::Num(hi, _)]) = (name, args) {
        if !radii.iter().all(|r| r.slope(0) == Some(0.) && r.slope(1) == Some(0.)) {
            return Some(Err(refuse("Ring radii must depend only on z")));
        }
        let revolve = |r: &Scalar| {
            let field = minus(Scalar::distance(0., 0.), r.clone());
            radial_varying(&field, 2, [*lo, *hi])
        };
        return Some(revolve(&radii[1]).and_then(|outer| eval_subtract(vec![outer, revolve(&radii[0])?])));
    }
    if matches!(name, "max" | "emax" | "subtract") {
        if let Some(result) = angular::evaluate(name, args) {
            return Some(result);
        }
        if let [base, Val::FreePrism(f, range)] = args
            && name == "subtract"
        {
            let Val::Solid(s) = base else { return None };
            let k = axis(f)?;
            let mut span = [f64::INFINITY, f64::NEG_INFINITY];
            for body in &s.bodies {
                let (lo, hi) = body.bounds().ok()?;
                span[0] = span[0].min(lo[k] - 1.);
                span[1] = span[1].max(hi[k] + 1.);
            }
            span[0] = span[0].max(range[0]);
            span[1] = span[1].min(range[1]);
            return Some(prism(f, span).and_then(|tool| eval_subtract(vec![base.clone(), tool])));
        }
        if let Some(i) = args.iter().position(|a| matches!(a, Val::Free(_)))
            && name != "subtract"
        {
            let Val::Free(f) = &args[i] else { unreachable!() };
            return Some(bounded(f, args, i));
        }
    }
    let free = args.iter().any(|v| matches!(v, Val::Free(_)));
    if !free {
        if args.iter().all(|v| matches!(v, Val::Num(..))) {
            return None;
        }
        match name {
            "square" if matches!(args, [Val::Field(_) | Val::DistCircle2D { .. }]) => {}
            "sin" | "cos" | "sin-cos-deg" | "atan2" => {}
            "len2" if matches!(eval_len2(args.to_vec()), Ok(Val::Opaque(_))) => {}
            "*" if matches!(eval_mul(args.to_vec()), Ok(Val::Opaque(_))) => {}
            _ => return None,
        }
    }
    let xs = args.iter().map(Scalar::of).collect::<Option<Vec<_>>>()?;
    let f = match (name, xs.as_slice()) {
        ("atan2", [a, b]) => Angle(a.clone().into(), b.clone().into()),
        ("len2", [a, b]) => Norm(a.clone().into(), b.clone().into()),
        ("square", [a]) => Product(a.clone().into(), a.clone().into()),
        ("sqrt", [a]) => Sqrt(a.clone().into()),
        ("sin", [a]) => Sin(a.clone().into()),
        ("cos", [a]) => Cos(a.clone().into()),
        ("sin-cos-deg", [a]) => {
            let rad = Rc::new(Product(Number(1f64.to_radians()).into(), a.clone().into()));
            return Some(Ok(Val::Vec(vec![Val::Free(Sin(rad.clone())), Val::Free(Cos(rad))])));
        }
        ("slab-z", [a, b]) => return Some(Ok(Val::Heights([a.clone(), b.clone()]))),
        ("ring-2d", [inner, outer]) => return Some(Ok(Val::FreeRing([inner.clone(), outer.clone()]))),
        ("circle-2d", [a]) => minus(Scalar::distance(0., 0.), a.clone()),
        ("neg" | "-", [a]) => Product(Number(-1.).into(), a.clone().into()),
        ("/", [a, Number(d)]) if *d != 0. => Product(a.clone().into(), Number(d.recip()).into()),
        ("/", [a, b]) if !matches!(b, Number(_)) => Ratio(a.clone().into(), b.clone().into()),
        ("+" | "-" | "*", _) => xs.into_iter().reduce(|a, b| match name {
            "+" => Sum(a.into(), b.into()),
            "-" => minus(a, b),
            _ => Product(a.into(), b.into()),
        })?,
        _ => return None,
    };
    Some(Ok(Val::Free(f)))
}

fn refuse(msg: impl Into<String>) -> EvalError {
    EvalError::Refused(Refusal::new("freeform", "freeform-fit", msg, "Use a bounded, single-valued section."))
}

fn axis(f: &Scalar) -> Option<usize> {
    (0..3).find(|&k| f.slope(k) == Some(0.))
}

/// Split `Sum(Norm(x, y), shift)` (in either operand order) and return `((x, y), shift, k)`
/// where `x` and `y` resolve to two distinct section axes and `k = 3 - i - j` is the remaining
/// revolution/loft axis.
fn split_radial(f: &Scalar) -> Option<((&Scalar, &Scalar), &Scalar, usize)> {
    let Scalar::Sum(a, b) = f else { return None };
    let ((x, y), shift) = match (a.as_ref(), b.as_ref()) {
        (Scalar::Norm(x, y), s) => ((x.as_ref(), y.as_ref()), s),
        (s, Scalar::Norm(x, y)) => ((x.as_ref(), y.as_ref()), s),
        _ => return None,
    };
    let (i, ..) = coordinate(x)?;
    let (j, ..) = coordinate(y)?;
    if i == j {
        return None;
    }
    Some(((x, y), shift, 3 - i - j))
}

/// A graph z = h(radius) inside a circular rim and a coaxial sphere.
/// Prove symmetry and a single height before fitting the meridian. Keep
/// the back spherical and the rim cylindrical in the same revolution.
fn radial_cap(f: &Scalar, args: &[Val]) -> Option<Result<Val, EvalError>> {
    use solidcore_record::brep::Surface;
    fn axial(f: &Scalar) -> bool {
        use Scalar::*;
        match f {
            Number(_) => true,
            Linear(l) => l.a[0] == 0. && l.a[1] == 0.,
            Norm(..) => *f == Scalar::distance(0., 0.),
            Sum(a, b) | Product(a, b) | Ratio(a, b) => axial(a) && axial(b),
            Sqrt(a) | Abs(a) => axial(a),
            Min(xs) | Max(xs) => xs.iter().all(axial),
            _ => false,
        }
    }
    if args.len() != 3 || !axial(f) {
        return None;
    }
    let m = f.slope(2)?;
    if !m.is_finite() || m >= 0. {
        return None;
    }
    let rim = args.iter().find_map(|a| if let Val::Profile(p) = a { Some(p) } else { None })?;
    let Some(Radial::Circle { c: [0., 0.], r }) = rim.radial else { return None };
    let solid = args.iter().find_map(|a| if let Val::Solid(s) = a { Some(s) } else { None })?;
    let [body] = solid.bodies.as_slice() else { return None };
    let (rec, _) = body.to_record().ok()?;
    let [face] = rec.faces.as_slice() else { return None };
    let Surface::Sphere { frame, radius } = &face.surface else { return None };
    let [0., 0., z] = frame.origin else { return None };
    if !(0. < r && r < *radius && rim.exact == (true, true) && rim.threads.is_empty() && solid.threads.is_empty()) {
        return None;
    }
    Some(revolve_cap(r, z, *radius, |x| -f.at([x, 0., 0.]) / m))
}

fn revolve_cap(r: f64, z: f64, radius: f64, height: impl Fn(f64) -> f64) -> Result<Val, EvalError> {
    use solidcore_ops::sweep::{self, Curve};
    let point = |t: f64| {
        let x = r * t;
        let h = height(x);
        let dz = (radius * radius - x * x).sqrt();
        if !(z - dz < h && h < z + dz) {
            return Err(refuse("Radial graph leaves the sphere"));
        }
        Ok([x, 0., h])
    };
    for n in [8, 16, 32, 64, 128, 256, 512] {
        let pts = (0..=n).map(|j| point(j as f64 / n as f64)).collect::<Result<Vec<_>, _>>()?;
        let (eval, curve) = skin::open_curve(&pts);
        let mut error = 0.0_f64;
        for j in 0..n {
            let t = (j as f64 + 0.5) / n as f64;
            error = error.max(norm3(crate::math::sub3(eval(t), point(t)?)));
        }
        if error > 5e-4 {
            continue;
        }
        let curves = [
            curve,
            Curve::Line { start: pts[n], end: [r, 0., z + (radius * radius - r * r).sqrt()] },
            Curve::Arc { center: [0., 0., z], axis: [0., -1., 0.], reference: [1., 0., 0.], radius, start: (r / radius).acos(), end: PI / 2. },
            Curve::Line { start: [0., 0., z + radius], end: pts[0] },
        ];
        let b = sweep::revolve(&curves, [0.; 3], [0., 0., 1.], 2. * PI, true).map_err(|e| refuse(e.to_string()))?;
        return Ok(SolidVal::prim(b, "freeform"));
    }
    Err(refuse("Radial graph fit exceeds 0.5 um"))
}

fn bounded(f: &Scalar, args: &[Val], i: usize) -> Result<Val, EvalError> {
    if let Some(v) = radial_cap(f, args) {
        return v;
    }
    let constant_axis = axis(f);
    let k = constant_axis.or_else(|| split_radial(f).map(|(_, _, k)| k)).ok_or_else(|| refuse("No constant section axis"))?;
    let mut range = [f64::NEG_INFINITY, f64::INFINITY];
    let mut other = Vec::new();
    for (j, a) in args.iter().enumerate() {
        if i == j {
            continue;
        }
        match a {
            Val::Slab(s) if s.axis == k => {
                range[0] = range[0].max(s.lo);
                range[1] = range[1].min(s.hi);
            }
            Val::Linear(l) if l.a[k] != 0. && (0..3).all(|n| n == k || l.a[n] == 0.) => {
                let t = -l.c / l.a[k];
                if l.a[k] > 0. { range[1] = range[1].min(t) } else { range[0] = range[0].max(t) }
            }
            Val::Convex(c)
                if c.abs_terms.len() == 1 && c.linear.a == [0.; 3] && c.abs_terms[0].0 > 0. && c.abs_terms[0].1.a == std::array::from_fn(|n| if n == k { 1. } else { 0. }) =>
            {
                let (w, l) = &c.abs_terms[0];
                let h = -c.linear.c / w;
                range[0] = range[0].max(-l.c - h);
                range[1] = range[1].min(-l.c + h);
            }
            _ => other.push(a.clone()),
        }
    }
    if !range.iter().all(|x| x.is_finite()) {
        // When `f` is independent of axis `k` and linear in one of the other two axes `v`
        // (e.g. a curved rocker-top cut `z - (4.8 - 0.18*y + 0.008*y^2) <= 0`), and `other`
        // contains a bounded solid, extrude the exact curved half-space over the solid's AABB.
        if constant_axis.is_some()
            && let Some(solid) = graph_halfspace_clip(f, k, &other)?
        {
            other.insert(0, solid);
            return eval_max_inner(other);
        }
        return if other.is_empty() && constant_axis.is_some() { Ok(Val::FreePrism(f.clone(), range)) } else { Err(refuse("Unbounded section")) };
    }
    let solid = if constant_axis.is_some() { prism(f, range)? } else { radial_varying(f, k, range)? };
    if other.is_empty() {
        return Ok(solid);
    }
    other.insert(0, solid);
    eval_max_inner(other)
}

/// Build a bounded freeform radial solid whose radius varies along axis `k`, e.g. an
/// axisymmetric wavy neck `len2(x, y) - (r0 - a*(1 - cos(w*z))) <= 0` for `z in [lo, hi]`.
/// When the cross-section is a pure circle `r(z)` (no angular variation or fold and equal
/// transverse scales), fits the 2D meridian curve to `<= 0.5 µm` and revolves it cleanly in two
/// 180° half-turns (falling back to `skin::skin` if revolve fails or if the section is non-circular).
fn radial_varying(f: &Scalar, k: usize, range: [f64; 2]) -> Result<Val, EvalError> {
    let Some(((x, y), shift, radial_k)) = split_radial(f) else {
        return Err(refuse("Expected a shifted norm"));
    };
    if radial_k != k {
        return Err(refuse("Radial section axis mismatch"));
    }
    let [lo, hi] = range;
    if !(lo.is_finite() && hi.is_finite() && lo < hi) {
        return Err(refuse("Empty section"));
    }
    let mut center = [0.0; 3];
    let mut scale = [0.0; 3];
    let mut folded = None;
    let u = (k + 1) % 3;
    let v = (k + 2) % 3;
    for s in [x, y] {
        let (i, c, r, fold) = coordinate(s).ok_or_else(|| refuse("Unsupported section coordinates"))?;
        if i == k || scale[i] != 0.0 || (fold && folded.replace(i).is_some()) {
            return Err(refuse("Overlapping or degenerate section axes"));
        }
        center[i] = c;
        scale[i] = r;
    }

    // Pure axisymmetric surface of revolution `hypot(p_u - c_u, p_v - c_v) <= r(p_k)`.
    if folded.is_none() && (scale[u] - scale[v]).abs() <= 1e-12 * scale[u].max(1.0) && shift.slope(u) == Some(0.0) && shift.slope(v) == Some(0.0) {
        let r_scale = scale[u];
        let r_of = |z: f64| -> f64 {
            let mut p = center;
            p[k] = z;
            -shift.at(p) * r_scale
        };
        let mut n = 16usize;
        let mut meridian_rs: Vec<f64>;
        loop {
            meridian_rs = (0..=n).map(|idx| r_of(lo + (hi - lo) * (idx as f64) / (n as f64))).collect();
            if meridian_rs.iter().any(|&r| !r.is_finite() || r <= 1e-6) {
                return Err(refuse("Revolution radius must stay strictly positive and finite"));
            }
            let pts: Vec<[f64; 3]> = (0..=n)
                .map(|idx| {
                    let z = lo + (hi - lo) * (idx as f64) / (n as f64);
                    let mut p = center;
                    p[k] = z;
                    p[u] += meridian_rs[idx];
                    p
                })
                .collect();
            let (eval_c, _) = skin::open_curve(&pts);
            let max_err = (0..n)
                .map(|idx| {
                    let t = (idx as f64 + 0.5) / (n as f64);
                    let z = lo + (hi - lo) * t;
                    let r_true = r_of(z);
                    if !r_true.is_finite() || r_true <= 1e-6 {
                        return f64::INFINITY;
                    }
                    let got = eval_c(t);
                    ((got[u] - center[u]) - r_true).abs().hypot(got[k] - z)
                })
                .fold(0.0_f64, f64::max);
            if max_err <= 5e-4 {
                break;
            }
            if n >= 512 {
                return Err(refuse(format!("Revolution meridian fit error {max_err:.4} mm exceeds 0.5 um")));
            }
            n *= 2;
        }
        let mut ax_dir = [0.0; 3];
        ax_dir[k] = 1.0;
        let mut axis_lo = center;
        axis_lo[k] = lo;
        let mut axis_hi = center;
        axis_hi[k] = hi;
        let build_half = |side: f64| -> Result<Body, String> {
            let pts: Vec<[f64; 3]> = (0..=n)
                .map(|idx| {
                    let z = lo + (hi - lo) * (idx as f64) / (n as f64);
                    let mut p = center;
                    p[k] = z;
                    p[u] += side * meridian_rs[idx];
                    p
                })
                .collect();
            let (_, meridian_curve) = skin::open_curve(&pts);
            let curves = vec![
                solidcore_ops::sweep::Curve::Line { start: axis_lo, end: pts[0] },
                meridian_curve,
                solidcore_ops::sweep::Curve::Line { start: pts[n], end: axis_hi },
                solidcore_ops::sweep::Curve::Line { start: axis_hi, end: axis_lo },
            ];
            solidcore_ops::sweep::revolve(&curves, axis_lo, ax_dir, PI, true).map_err(|e| format!("freeform revolve: {e}"))
        };
        if let (Ok(h0), Ok(h1)) = (build_half(1.0), build_half(-1.0))
            && let Ok(body) = solidcore_ops::boolean::union_all(vec![h0, h1])
            && let Ok(rep) = body.check(solidcore_ops::check::CheckLevel::All)
            && rep.failures == 0
        {
            return Ok(SolidVal::prim(body, "freeform"));
        }
    }

    // General varying-radius radial skin (angular variation, elliptical scale, or revolve fallback).
    let limit = if let Some(b) = shift.bound() {
        b
    } else if shift.slope(u) == Some(0.0) && shift.slope(v) == Some(0.0) {
        (0..=128)
            .map(|idx| {
                let mut p = center;
                p[k] = lo + (hi - lo) * (idx as f64) / 128.0;
                shift.at(p).abs()
            })
            .fold(0.0_f64, f64::max)
            * 1.05
    } else {
        return Err(refuse("Unbounded radius"));
    };
    if !(0.0 < limit && limit.is_finite()) {
        return Err(refuse("Empty section"));
    }
    if let Some(i) = folded
        && center[i] <= scale[i] * limit
    {
        return Err(refuse("Folded section reaches symmetry plane"));
    }
    let point = |a: f64, t: f64| {
        let mut p = center;
        p[k] = lo + t * (hi - lo);
        let ray = |r: f64| {
            let mut q = p;
            q[u] += r * scale[u] * a.cos();
            q[v] += r * scale[v] * a.sin();
            q
        };
        sections::root(|r| f.at(ray(r)), limit * 1.01).map(ray)
    };
    let solid = SolidVal::prim(skin::skin(point, false).map_err(refuse)?, "freeform");
    if let Some(i) = folded {
        let mirror = transform_val(solid.clone(), &ops::mat_mirror_axis(i).map_err(refuse)?)?;
        eval_min(vec![solid, mirror])
    } else {
        Ok(solid)
    }
}

// A norm's two coordinates define a local section frame. Affine scales
// condition the root solve. A folded coordinate has two disjoint charts
// only if neither can reach the fold.
fn coordinate(s: &Scalar) -> Option<(usize, f64, f64, bool)> {
    let (l, w, c, fold) = match s {
        Scalar::Linear(l) => (l, 1., 0., false),
        Scalar::Fold(v) if v.linear.a == [0.; 3] && v.abs_terms.len() == 1 => {
            let (w, l) = &v.abs_terms[0];
            (l, *w, v.linear.c, true)
        }
        _ => return None,
    };
    let i = l.a.iter().position(|&x| x != 0.)?;
    if l.a.iter().filter(|&&x| x != 0.).count() != 1 || w <= 0. || (fold && l.c != 0.) {
        return None;
    }
    let scale = 1. / (w * l.a[i]);
    Some((i, -(l.c * w + c) * scale, scale.abs(), fold))
}

fn prism(f: &Scalar, range: [f64; 2]) -> Result<Val, EvalError> {
    use Scalar::*;
    let Sum(norm, shift) = f else { return Err(refuse("Expected a shifted norm")) };
    let Norm(x, y) = norm.as_ref() else { return Err(refuse("Expected a radial section")) };
    let k = axis(f).ok_or_else(|| refuse("No section axis"))?;
    let mut center = [0.; 3];
    let mut scale = [0.; 3];
    let mut folded = None;
    let limit = shift.bound().ok_or_else(|| refuse("Unbounded radius"))?;
    for s in [x, y] {
        let (i, c, r, fold) = coordinate(s).ok_or_else(|| refuse("Unsupported section coordinates"))?;
        if i == k || scale[i] != 0. || (fold && (c <= r * limit || folded.replace(i).is_some())) {
            return Err(refuse("Overlapping or degenerate section axes"));
        }
        center[i] = c;
        scale[i] = r;
    }
    let [lo, hi] = range;
    if !(0. < limit && limit.is_finite() && lo < hi) {
        return Err(refuse("Empty section"));
    }
    let point = |a: f64, t: f64| {
        let mut p = center;
        p[k] = lo + t * (hi - lo);
        let u = (k + 1) % 3;
        let v = (k + 2) % 3;
        let ray = |r: f64| {
            let mut q = p;
            q[u] += r * scale[u] * a.cos();
            q[v] += r * scale[v] * a.sin();
            q
        };
        sections::root(|r| f.at(ray(r)), limit * 1.01).map(ray)
    };
    let solid = SolidVal::prim(skin::skin(point, true).map_err(refuse)?, "freeform");
    if let Some(i) = folded {
        let mirror = transform_val(solid.clone(), &ops::mat_mirror_axis(i).map_err(refuse)?)?;
        eval_min(vec![solid, mirror])
    } else {
        Ok(solid)
    }
}

/// Build an exact freeform B-spline extruded half-space for `{ f(u, v) <= 0 }` where `f` is
/// independent of axis `k` (`f.slope(k) == Some(0)`) and strictly linear in axis `v`
/// (`f.slope(v) == Some(sv)`, `sv != 0`), bounded by the solids in `other`.
fn graph_halfspace_clip(f: &Scalar, k: usize, other: &[Val]) -> Result<Option<Val>, EvalError> {
    let u = (k + 1) % 3;
    let v = (k + 2) % 3;
    let (u, v, sv) = if let Some(s) = f.slope(v).filter(|s| s.abs() > 1e-12) {
        (u, v, s)
    } else if let Some(s) = f.slope(u).filter(|s| s.abs() > 1e-12) {
        (v, u, s)
    } else {
        return Ok(None);
    };
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for val in other {
        if let Val::Solid(s) = val {
            for b in &s.bodies {
                if let Ok((bl, bh)) = b.bounds() {
                    for ax in 0..3 {
                        lo[ax] = lo[ax].min(bl[ax]);
                        hi[ax] = hi[ax].max(bh[ax]);
                    }
                }
            }
        }
    }
    if !lo.iter().chain(&hi).all(|x| x.is_finite()) {
        return Ok(None);
    }
    let diag = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    let pad = 2.0 + 0.1 * diag;
    let (u0, u1) = (lo[u] - pad, hi[u] + pad);
    let (k0, k1) = (lo[k] - pad, hi[k] + pad);
    // Solve `f(u, v) = sv * v + g(u) = 0` -> `v_of(u) = -f(u, 0) / sv`.
    let v_of = |uu: f64| -> f64 {
        let mut p = [0.0; 3];
        p[u] = uu;
        -f.at(p) / sv
    };
    // Sample `n` stations along `[u0, u1]`, doubling until midpoint error <= 0.5 um.
    let mut n = 16usize;
    let mut curve_pts: Vec<[f64; 3]>;
    let mut spline_curve;
    loop {
        curve_pts = (0..=n)
            .map(|i| {
                let uu = u0 + (u1 - u0) * (i as f64) / (n as f64);
                let mut p = [0.0; 3];
                p[k] = k0;
                p[u] = uu;
                p[v] = v_of(uu);
                p
            })
            .collect();
        if curve_pts.iter().any(|p| !p[v].is_finite()) {
            return Err(refuse("Non-finite graph half-space curve"));
        }
        let sec = skin::open_curve(&curve_pts);
        let max_err = (0..n)
            .map(|i| {
                let t = (i as f64 + 0.5) / (n as f64);
                let uu = u0 + (u1 - u0) * t;
                let got = sec.0(t);
                (got[v] - v_of(uu)).abs()
            })
            .fold(0.0_f64, f64::max);
        spline_curve = sec.1;
        if max_err <= 5e-4 || n >= 256 {
            if max_err > 5e-4 {
                return Err(refuse(format!("Graph half-space curve fit error {max_err:.4} mm exceeds 0.5 um")));
            }
            break;
        }
        n *= 2;
    }
    let v_min_c = curve_pts.iter().map(|p| p[v]).fold(f64::INFINITY, f64::min);
    let v_max_c = curve_pts.iter().map(|p| p[v]).fold(f64::NEG_INFINITY, f64::max);
    // sv > 0 => keep v <= v_of(u) (close loop downward to v_far < lo[v]);
    // sv < 0 => keep v >= v_of(u) (close loop upward to v_far > hi[v]).
    let v_far = if sv > 0.0 { lo[v].min(v_min_c) - pad } else { hi[v].max(v_max_c) + pad };
    let p_start = curve_pts[0];
    let p_end = *curve_pts.last().unwrap();
    let mut q_start = p_start;
    q_start[v] = v_far;
    let mut q_end = p_end;
    q_end[v] = v_far;
    let curves = vec![
        spline_curve,
        solidcore_ops::sweep::Curve::Line { start: p_end, end: q_end },
        solidcore_ops::sweep::Curve::Line { start: q_end, end: q_start },
        solidcore_ops::sweep::Curve::Line { start: q_start, end: p_start },
    ];
    let mut dir = [0.0; 3];
    dir[k] = 1.0;
    let body =
        solidcore_ops::sweep::extrude(&curves, dir, k1 - k0, 0.0, solidcore_ops::sweep::DraftCorner::Round, true).map_err(|e| refuse(format!("graph half-space extrude: {e}")))?;
    Ok(Some(SolidVal::prim(body, "freeform")))
}

impl Scalar {
    fn bound(&self) -> Option<f64> {
        Some(match self {
            Self::Number(n) => n.abs(),
            Self::Sum(a, b) => a.bound()? + b.bound()?,
            Self::Product(a, b) => a.bound()? * b.bound()?,
            Self::Angle(..) => PI,
            Self::Sin(_) | Self::Cos(_) => 1.,
            Self::Abs(x) => x.bound()?,
            _ => return None,
        })
    }
}

// Min/max of affine station fields can change branch only where two
// terms agree. Keep those stations as real section boundaries.
impl Scalar {
    fn breaks(&self, k: usize, out: &mut Vec<f64>) {
        fn lines(x: &Scalar, k: usize, v: &mut Vec<(f64, f64)>) {
            match x {
                Scalar::Linear(l) => v.push((l.a[k], l.c)),
                Scalar::Number(c) => v.push((0., *c)),
                Scalar::Min(xs) | Scalar::Max(xs) => xs.iter().for_each(|x| lines(x, k, v)),
                _ => {}
            }
        }
        match self {
            Self::Sum(a, b) | Self::Product(a, b) | Self::Ratio(a, b) | Self::Norm(a, b) | Self::Angle(a, b) => {
                a.breaks(k, out);
                b.breaks(k, out);
            }
            Self::Sin(x) | Self::Cos(x) | Self::Sqrt(x) | Self::Abs(x) => x.breaks(k, out),
            Self::Fold(c) => {
                for (_, line) in &c.abs_terms {
                    if line.a[k] != 0. {
                        out.push(-line.c / line.a[k]);
                    }
                }
            }
            Self::Min(_) | Self::Max(_) => {
                let mut v = vec![];
                lines(self, k, &mut v);
                for (i, &(m, b)) in v.iter().enumerate() {
                    for &(n, c) in &v[..i] {
                        if m != n {
                            out.push((c - b) / (m - n))
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

// Invert a section translation exactly. The independent variable is an
// axial coordinate. Both transverse coordinates have identity Jacobian
// in the section plane, so their zero gives the moving spine.
pub(super) fn warp(shape: &Val, coords: [&Val; 3]) -> Result<Val, EvalError> {
    let Val::Solid(s) = shape else { return Err(refuse("Expected a bounded sweep profile")) };
    let [kind] = s.provenance.as_slice() else { return Err(refuse("Unsupported sweep profile")) };
    let k = match kind.as_str() {
        "cylinder-x" => 0,
        "cylinder-y" => 1,
        "cylinder-z" => 2,
        _ => return Err(refuse("Expected a circular section")),
    };
    let Val::Linear(l) = coords[k] else { return Err(refuse("Expected an axial translation")) };
    if l.a != std::array::from_fn(|i| if i == k { 1. } else { 0. }) {
        return Err(refuse("Nonlinear station"));
    }
    let u = (k + 1) % 3;
    let v = (k + 2) % 3;
    let transverse = |i| -> Result<Scalar, EvalError> {
        let f = Scalar::of(coords[i]).ok_or_else(|| refuse("Unknown coordinate"))?;
        if f.slope(u) != Some(if u == i { 1. } else { 0. }) || f.slope(v) != Some(if v == i { 1. } else { 0. }) {
            return Err(refuse("Warp distorts the section"));
        }
        Ok(f)
    };
    let (x, y) = (transverse(u)?, transverse(v)?);
    let [body] = s.bodies.as_slice() else { return Err(refuse("Expected one sweep body")) };
    let (lo, hi) = body.bounds().map_err(|e| refuse(e.to_string()))?;
    let (record, _) = body.to_record().map_err(|e| refuse(e.to_string()))?;
    let (centre, r) = record
        .faces
        .iter()
        .find_map(|face| match &face.surface {
            solidcore_record::brep::Surface::Cylinder { frame, radius } if frame.x_axis[k].abs() < 1e-12 && frame.y_axis[k].abs() < 1e-12 => Some((frame.origin, *radius)),
            _ => None,
        })
        .ok_or_else(|| refuse("Expected a cylinder parallel to the sweep axis"))?;
    let (start, end) = (lo[k] - l.c, hi[k] - l.c);
    let mut stops = vec![];
    x.breaks(k, &mut stops);
    y.breaks(k, &mut stops);
    stops.retain(|&z| z > start && z < end);
    stops.extend([start, end]);
    stops.sort_by(f64::total_cmp);
    stops.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let mut pieces = vec![];
    for pair in stops.windows(2) {
        let point = |a: f64, t: f64| {
            let mut p = [0.; 3];
            p[k] = pair[0] + t * (pair[1] - pair[0]);
            let (cx, cy) = (centre[u] - x.at(p), centre[v] - y.at(p));
            p[u] = cx + r * a.cos();
            p[v] = cy + r * a.sin();
            Ok(p)
        };
        pieces.push(SolidVal::prim(skin::skin(point, false).map_err(refuse)?, "freeform"));
    }
    eval_min(pieces)
}

/// Invert std's unskewed elliptical section on each cylinder. The two
/// coordinates in the section plane are arc length r*atan2(y,x) and z.
pub(super) fn blade(args: &[Val]) -> Result<Val, String> {
    let [Val::Vec(rows), Val::Num(root, _), Val::Num(tip, _), Val::Num(hub, _), Val::Free(transverse), Val::Num(hand, _), Val::Num(0., _)] = args else {
        return Err("Expected cylindrical stations without section skew".into());
    };
    let angle = Scalar::Angle(Scalar::coord(1, 0.).into(), Scalar::coord(0, 0.).into());
    if *transverse != Scalar::Product(Scalar::distance(0., 0.).into(), angle.into()) {
        return Err("Blade transverse coordinate must be r*atan2(y,x)".into());
    }
    let (root, tip, hub, hand) = (*root, *tip, *hub, *hand);
    if !((2..=64).contains(&rows.len()) && 0. < root && root < tip && tip.is_finite() && hub.is_finite() && hand.abs() == 1.) {
        return Err("Invalid blade span or hand".into());
    }
    let mut data = vec![];
    for row in rows {
        let Val::Vec(values) = row else { return Err("Expected station vectors".into()) };
        let mut a = [0.; 7];
        if values.len() != 7 {
            return Err("Expected seven columns including camber".into());
        }
        for (v, x) in values.iter().zip(&mut a) {
            let Val::Num(value, _) = v else { return Err("Expected constant blade stations".into()) };
            *x = *value;
        }
        if !a.iter().all(|v| v.is_finite()) || a[1] < 0.0001 || a[5] < 0.0001 {
            return Err("Invalid blade chord, thickness or station".into());
        }
        a[2] *= hand;
        a[4] += hub;
        data.push(a);
    }
    let rows = &data;
    let last = rows[rows.len() - 1];
    if rows.windows(2).any(|w| w[0][0] >= w[1][0]) || root >= rows[0][0] || tip <= last[0] {
        return Err("Blade stations must increase strictly between root and tip".into());
    }
    // Enclose the transverse section over each interval. The whole measured
    // span must clear the root plane and stay on atan2's front half.
    for w in rows.windows(2) {
        let r = w[0][0];
        let ch = w[0][1].max(w[1][1]);
        let le = w[0][3].min(w[1][3]);
        let hi = w[0][3].max(w[1][3]);
        let q = w[0][6].abs().max(w[1][6].abs()) + 0.5 * w[0][5].max(w[1][5]);
        let reach = (ch - le).max(hi) + q;
        if w.iter().any(|a| a[2].abs() > std::f64::consts::FRAC_PI_2) || reach >= r * (root / r).acos() || (r == rows[0][0] && reach >= root * std::f64::consts::FRAC_PI_2) {
            return Err("Blade root plane may cross a measured station".into());
        }
    }
    let section = |t: f64, r: f64| {
        let mut row = rows[0];
        for w in rows.windows(2) {
            let [a, b] = w else { unreachable!() };
            if r < a[0] {
                break;
            }
            let u = ((r - a[0]) / (b[0] - a[0])).clamp(0., 1.);
            row = std::array::from_fn(|i| a[i] + u * (b[i] - a[i]));
        }
        let [_, ch, angle, le, rake, thick, camber] = row;
        let (s, c) = angle.sin_cos();
        let (sn, cs) = t.sin_cos();
        let u = ch * 0.5 * cs;
        let q = camber * sn * sn + 0.5 * thick * sn;
        let phase = (le - ch * 0.5 * c + c * u - s * q) / r;
        [r * phase.cos(), r * phase.sin(), rake + s * u + c * q]
    };
    // End the loft on planes. In the constant extensions, x=r*cos(v/r)
    // increases once |v/r|<pi/2. Only that branch is in the front half.
    // The outer cap is discarded by the true cylindrical tip cut.
    let spans = rows.len() + 2;
    let point = |a: f64, s: f64| {
        let end = |x: f64, mut h: f64| {
            let mut l = x;
            for _ in 0..52 {
                let m = (l + h) / 2.;
                if section(a, m)[0] < x { l = m } else { h = m }
            }
            h
        };
        let radius = |i: usize| match i {
            0 => end(root, rows[0][0]),
            j if j == spans => end(tip + (tip - last[0]), 3. * tip),
            j if j == spans - 1 => tip,
            j => rows[j - 1][0],
        };
        let t = s * spans as f64;
        let i = (t as usize).min(spans - 1);
        let r = radius(i);
        Ok(section(a, r + (radius(i + 1) - r) * (t - i as f64)))
    };
    let wall = skin::ruled(point, spans)?;
    let height = rows.iter().map(|a| a[4].abs() + a[1] * 0.5 + a[5] * 0.5 + a[6].abs()).fold(0., f64::max);
    let cyl = crate::brep_ops::prim_cylinder('z', tip, 2. * (height + tip))?;
    let trimmed = crate::brep_ops::boolean_past_rims(&wall, &cyl, solidcore_ops::boolean::BooleanOp::Intersect)?.ok_or("empty blade")?;
    skin::checked(trimmed).map(|b| SolidVal::prim(b, "freeform"))
}
