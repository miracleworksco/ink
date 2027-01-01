//! std's path solids, `sweep`, `pipe` and `tube`, replayed exactly by `crate::sweep`.

use super::*;
use crate::sweep;

/// `(pipe pts outer-r wall)` with a path of plain points and plain numbers; anything else
/// (a radius that reads a field) evaluates std's own definition, which refuses.
pub(super) fn plain_pipe(args: &[Val]) -> bool {
    let plain = |v: &Val| matches!(v, Val::Num(..));
    matches!(args, [Val::Vec(pts), r, w] if plain(r) && plain(w)
        && pts.iter().all(|p| matches!(p, Val::Vec(c) if (2..=3).contains(&c.len()) && c.iter().all(plain))))
}

pub(super) fn pipe(args: &[Val]) -> Result<Val, EvalError> {
    let pts = path_points(args.first())?;
    match sweep::pipe(&pts, as_num(&args[1])?, as_num(&args[2])?) {
        Ok(b) => Ok(SolidVal::prim(b, "pipe")),
        Err(e) => Ok(Val::Opaque(Refusal::new("pipe", "class-2-tube", e, "Use a positive wall and a path that does not double back; otherwise export mesh via `ink mesh`."))),
    }
}

pub(super) fn tube(args: &[Val]) -> Result<Val, EvalError> {
    let pts = path_points(args.first())?;
    let r = args.get(1).map(as_num).transpose()?.unwrap_or(0.0);
    match sweep::tube(&pts, r) {
        Ok(b) => Ok(SolidVal::prim(b, "tube")),
        Err(e) => Ok(Val::Opaque(Refusal::new("tube", "class-2-tube", e, "Export mesh via `ink mesh`."))),
    }
}

pub(super) fn sweep(args: &[Val]) -> Result<Val, EvalError> {
    let refuse = |why: String| {
        Ok(Val::Opaque(Refusal::new("sweep", "class-2-sweep", why, "Sweep a plain 2D profile along an open polyline or a planar loop, or export mesh via `ink mesh`.")))
    };
    let (Some(Val::Profile(p)), Some(up)) = (args.first(), args.get(2)) else {
        return refuse("sweep takes (sweep profile pts up) with a 2D profile".into());
    };
    if p.deferred_blend.is_some() || !p.threads.is_empty() {
        return refuse("sweeping a blended or threaded profile is not replayed".into());
    }
    let pts = path_points(args.get(1))?;
    let up = path_points(Some(&Val::Vec(vec![up.clone()])))?[0];
    let centred = |c: [f64; 2]| c[0].hypot(c[1]) < 1e-12;
    let swept = match p.radial {
        Some(Radial::Circle { c, r }) if centred(c) => sweep::sweep_round(&pts, up, r),
        Some(Radial::Ring { c, .. }) if centred(c) => sweep::sweep_polyline(&p.regions, &pts, up, true),
        _ => sweep::sweep_polyline(&p.regions, &pts, up, false),
    };
    match swept {
        Ok(b) => {
            let mut prov = p.provenance.clone();
            prov.push("sweep".into());
            Ok(Val::Solid(SolidVal::single(b, prov, vec![])))
        }
        Err(e) => refuse(e),
    }
}

/// The kernel's `(path-piece WORD PIECE ...)`, as far as an export reads it: where a piece starts, how far from there it
/// is some way along it, and its tangent there; or how pieces join. (That they meet is a claim, which the kernel checks.)
pub(super) fn path_piece(args: &[Val]) -> Result<Val, EvalError> {
    let wrong = || EvalError::Runtime("no piece of a path that an export reads".into());
    let [Val::Str(word), Val::Vec(of), rest @ ..] = args else { return Err(wrong()) };
    let number = |v: f64| Val::Num(v, false);
    if word == "joints" {
        let mut starts = vec![0.];
        for p in of {
            let Val::Vec(p) = p else { return Err(wrong()) };
            starts.push(starts[starts.len() - 1] + as_num(p.get(1).ok_or_else(wrong)?)?);
        }
        let length = starts.pop().ok_or_else(wrong)?;
        return Ok(Val::Vec(vec![number(0.), number(0.), Val::Vec(starts.into_iter().map(number).collect()), number(length)]));
    }
    let along = rest.first().map(as_num).transpose()?.unwrap_or(0.);
    let point = |v: &Val| match v {
        Val::Vec(v) if v.len() == 3 => Ok([as_num(&v[0])?, as_num(&v[1])?, as_num(&v[2])?]),
        _ => Err(wrong()),
    };
    let sum = |terms: [([f64; 3], f64); 3]| std::array::from_fn::<f64, 3, _>(|i| terms.iter().map(|(v, k)| v[i] * k).sum());
    let none = ([0.; 3], 0.);
    let at = match of.as_slice() {
        [Val::Num(0., _), length, a, b] => {
            let (length, a, b) = (as_num(length)?, point(a)?, point(b)?);
            match word.as_str() {
                "start" => a,
                "move" => sum([(b, along / length), (a, -along / length), none]),
                "tangent" => sum([(b, 1. / length), (a, -1. / length), none]),
                _ => return Err(wrong()),
            }
        }
        [Val::Num(kind, _), length, about, axis, radius, out, angle, climb] => {
            let (length, about, axis, radius, out, angle) = (as_num(length)?, point(about)?, point(axis)?, as_num(radius)?, point(out)?, as_num(angle)?);
            let climb = if *kind == 2. { as_num(climb)? } else { 0. };
            let side = std::array::from_fn(|i| axis[(i + 1) % 3] * out[(i + 2) % 3] - axis[(i + 2) % 3] * out[(i + 1) % 3]);
            let turned = along * angle / length;
            let (sin, cos) = turned.sin_cos();
            match word.as_str() {
                "start" => sum([(about, 1.), (out, radius), none]),
                "move" => sum([(out, radius * (cos - 1.)), (side, radius * sin), (axis, climb * turned)]),
                "tangent" => {
                    let long = angle.signum() * radius.hypot(climb);
                    sum([(side, radius * cos / long), (out, -radius * sin / long), (axis, climb / long)])
                }
                _ => return Err(wrong()),
            }
        }
        _ => return Err(wrong()),
    };
    Ok(Val::Vec(at.map(number).to_vec()))
}

/// Parse a `polyline-distance-2d` point list `(vec (vec x y) ...)` into plain 2D points.
pub(super) fn parse_polyline_2d(pts_val: &Val) -> Result<Vec<[f64; 2]>, Val> {
    let refuse = |why: String| {
        Val::Opaque(Refusal::new(
            "polyline-distance-2d",
            "class-2-polyline-2d",
            why,
            "Give polyline-distance-2d plain 2D points and a positive radius; otherwise export mesh via `ink mesh`.",
        ))
    };
    let Val::Vec(items) = pts_val else {
        return Err(refuse("polyline-distance-2d expects a vec of 2D points".into()));
    };
    if items.is_empty() {
        return Err(refuse("polyline-distance-2d requires at least 1 point".into()));
    }
    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(items.len());
    for item in items {
        let Val::Vec(coords) = item else {
            return Err(refuse("polyline-distance-2d point must be a 2-vec".into()));
        };
        if coords.len() != 2 {
            return Err(refuse("polyline-distance-2d point must have 2 coordinates".into()));
        }
        let (Val::Num(x, _), Val::Num(y, _)) = (&coords[0], &coords[1]) else {
            return Err(refuse("polyline-distance-2d coordinates must be plain numbers".into()));
        };
        pts.push([*x, *y]);
    }
    Ok(pts)
}

pub(super) fn capped_offset(paths: &[Vec<[f64; 2]>], cap: f64, shift: f64) -> Result<Val, EvalError> {
    let radius = level() + shift;
    if cap < radius {
        return Ok(Val::Full);
    }
    if cap == radius {
        return Ok(offset_refusal("min", "the capped distance has a zero plateau"));
    }
    let mut value = polylines_2d_offset(paths, radius)?;
    if cap.is_finite()
        && let Val::Profile(p) = &mut value
    {
        p.exact.0 = false;
        p.grow_limit = cap - radius;
    }
    Ok(value)
}

/// Exact 2D profile for `(- (min (polyline-distance-2d p0) ...) r)` at radius `r > 0`: union of
/// 2D capsules (`stadium_2d`) along every segment of every polyline, or `circle_2d` for 1-point paths.
pub(super) fn polylines_2d_offset(polylines: &[Vec<[f64; 2]>], r: f64) -> Result<Val, EvalError> {
    let refuse = |why: String| {
        Ok(Val::Opaque(Refusal::new(
            "polyline-distance-2d",
            "class-2-polyline-2d",
            why,
            "Give polyline-distance-2d plain 2D points and a positive radius; otherwise export mesh via `ink mesh`.",
        )))
    };
    if !r.is_finite() {
        return refuse("polyline-distance-2d radius must be finite".into());
    }
    if r <= 0.0 {
        return Ok(Val::Opaque(Refusal::new("polyline-distance-2d", OFFSET_GONE, format!("polyline-distance-2d radius {r} mm has no inside"), "Use a positive radius.")));
    }
    if polylines.is_empty() {
        return refuse("polyline-distance-2d produced an empty profile".into());
    }
    let mut acc: Option<Vec<Region2>> = None;
    for pts in polylines {
        if pts.len() == 1 {
            let disc = ops::transform_regions(&ops::circle_2d(r).map_err(EvalError::Runtime)?, |p| cad_values::Vec2::new(p.x + pts[0][0], p.y + pts[0][1]), 0.0, false);
            acc = Some(match acc {
                None => disc,
                Some(prev) => ops::bool_2d(&prev, &disc, BooleanOp::Union).map_err(EvalError::Runtime)?,
            });
        } else {
            for w in pts.windows(2) {
                let cap = ops::stadium_2d(w[0][0], w[0][1], w[1][0], w[1][1], r).map_err(EvalError::Runtime)?;
                acc = Some(match acc {
                    None => cap,
                    Some(prev) => ops::bool_2d(&prev, &cap, BooleanOp::Union).map_err(EvalError::Runtime)?,
                });
            }
        }
    }
    let regions = acc.unwrap_or_default();
    if regions.is_empty() {
        return refuse("polyline-distance-2d produced an empty profile".into());
    }
    let exact_in = polylines.len() == 1 && polylines[0].len() <= 2;
    Ok(Val::Profile(Profile2D { exact: (true, exact_in), grow_limit: f64::INFINITY, regions, provenance: vec!["polyline-distance-2d".into()], ..Default::default() }))
}

/// Exact 2D profile for `(- (polyline-distance-2d pts) r)` at radius `r > 0`: union of 2D
/// capsules (`stadium_2d`) along every segment of `pts`, or a single `circle_2d` for 1 point.
pub(super) fn polyline_2d_offset(pts_val: &Val, r: f64) -> Result<Val, EvalError> {
    let pts = match parse_polyline_2d(pts_val) {
        Ok(p) => p,
        Err(refusal) => return Ok(refusal),
    };
    polylines_2d_offset(&[pts], r)
}

/// std's `(path-sweep section P)` for a plain 2D profile swept along a planar `path` of
/// `path-line` (extruded prism) and `path-arc` (revolved segment: torus/cylinders/planes) pieces.
pub(super) fn path_sweep(args: &[Val]) -> Result<Val, EvalError> {
    let refuse =
        |why: String| Ok(Val::Opaque(Refusal::new("path-sweep", "class-2-field-op", why, "Sweep a plain 2D profile along a planar line/arc path, or export mesh via `ink mesh`.")));
    if level() != 0.0 {
        return refuse("offsetting a `path-sweep` is not replayed".into());
    }
    let [Val::Profile(section), Val::Vec(path)] = args else {
        return refuse("`path-sweep` expects `(path-sweep section path)` with a 2D profile and planar path".into());
    };
    if section.deferred_blend.is_some() || !section.threads.is_empty() {
        return refuse("sweeping a blended or threaded profile along a path is not replayed".into());
    }
    let num = |v: Option<&Val>, what: &str| -> Result<f64, String> {
        match v {
            Some(Val::Num(x, _)) if x.is_finite() => Ok(*x),
            _ => Err(format!("path-sweep: {what} must be a finite number")),
        }
    };
    let vec3 = |v: Option<&Val>, what: &str| -> Result<[f64; 3], String> {
        let Some(Val::Vec(xs)) = v else {
            return Err(format!("path-sweep: {what} must be a 3-vec"));
        };
        if xs.len() != 3 {
            return Err(format!("path-sweep: {what} must be a 3-vec"));
        }
        Ok([num(xs.first(), what)?, num(xs.get(1), what)?, num(xs.get(2), what)?])
    };
    let Some(Val::Vec(raw_pieces)) = path.first() else {
        return refuse("path-sweep: path pieces must be a vec".into());
    };
    if raw_pieces.is_empty() {
        return refuse("path-sweep: path has no pieces".into());
    }
    let up = match vec3(path.get(1), "path up") {
        Ok(u) => {
            let l = norm3(u);
            if l <= 1e-9 {
                return refuse("path-sweep: zero up vector".into());
            }
            scale3(u, 1.0 / l)
        }
        Err(e) => return refuse(e),
    };
    let mut plane_w: Option<f64> = None;
    let mut check_plane = |p: [f64; 3]| -> Result<(), String> {
        let w = dot3(p, up);
        match plane_w {
            None => {
                plane_w = Some(w);
                Ok(())
            }
            Some(w0) if (w - w0).abs() <= 1e-6 => Ok(()),
            _ => Err("path-sweep: path pieces do not lie in one plane square to up".into()),
        }
    };
    let mut bodies: Vec<Body> = Vec::with_capacity(raw_pieces.len());
    let mut max_dev = 0.0_f64;
    for raw in raw_pieces {
        let Val::Vec(p) = raw else {
            return refuse("path-sweep: piece must be a vec".into());
        };
        let kind = match num(p.first(), "piece kind") {
            Ok(k) => k,
            Err(e) => return refuse(e),
        };
        if kind == 0.0 {
            let (a, b) = match (vec3(p.get(2), "line start"), vec3(p.get(3), "line end")) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => return refuse(e),
            };
            if let Err(e) = check_plane(a).and_then(|()| check_plane(b)) {
                return refuse(e);
            }
            let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let l = norm3(d);
            if l <= 1e-9 {
                continue;
            }
            let tn = scale3(d, 1.0 / l);
            let left_raw = cross3(up, tn);
            let left_len = norm3(left_raw);
            if left_len <= 1e-9 {
                return refuse("path-sweep: line runs along up".into());
            }
            let left = scale3(left_raw, 1.0 / left_len);
            let body = ops::extrude_regions(&section.regions, 'z', 0.0, l).map_err(EvalError::Runtime)?;
            let m = sweep::frame_matrix(a, left, up, tn);
            body.transform(&m).map_err(|e| EvalError::Runtime(format!("path-sweep line place: {e}")))?;
            bodies.push(body);
        } else if kind == 1.0 {
            let parsed = (|| -> Result<([f64; 3], [f64; 3], f64, [f64; 3], f64), String> {
                Ok((vec3(p.get(2), "arc centre")?, vec3(p.get(3), "arc axis")?, num(p.get(4), "arc radius")?, vec3(p.get(5), "arc start")?, num(p.get(6), "arc sweep")?))
            })();
            let (c, u_raw, r, f_raw, sweep_ang) = match parsed {
                Ok(v) => v,
                Err(e) => return refuse(e),
            };
            if let Err(e) = check_plane(c) {
                return refuse(e);
            }
            let u_len = norm3(u_raw);
            let f_len = norm3(f_raw);
            // std uses the supplied vectors directly in the radial coordinate.
            // Normalizing a scaled frame here would silently change the swept solid.
            if (u_len - 1.0).abs() > 1e-12 || (f_len - 1.0).abs() > 1e-12 {
                return refuse("path-sweep: arc axis and start direction must be unit vectors".into());
            }
            if r <= 1e-9 || sweep_ang.abs() <= 1e-9 {
                return refuse("path-sweep: degenerate arc piece".into());
            }
            let u = scale3(u_raw, 1.0 / u_len);
            let f = scale3(f_raw, 1.0 / f_len);
            if norm3(cross3(u, up)) > 1e-12 || dot3(f, u).abs() > 1e-12 {
                return refuse("path-sweep: arc axis must be parallel to path up and square to start".into());
            }
            // std extends each piece 0.2 mm past its end; a line parts from its tangent arc by 0.2^2 / (2 r).
            max_dev = max_dev.max(0.04 / (2.0 * r));
            if max_dev > 4e-3 {
                return refuse(format!("path-sweep: arc radius {r} mm lets std's 0.2 mm piece overlap stand {:.1} um off the arc (past 4 um)", max_dev * 1e3));
            }
            let sense = sweep_ang.signum();
            let z_ax = scale3(u, sense);
            let y_ax = cross3(z_ax, f);
            let s_up = dot3(z_ax, up).signum();
            // Map section (x_sec, y_sec) -> revolve (rho = r - s_up * x_sec, z = s_up * y_sec), det = -1.
            let rev_regs = ops::transform_regions(&section.regions, |pt| cad_values::Vec2::new(r - s_up * pt.x, s_up * pt.y), 0.0, true);
            let Some((lo, _)) = profile_2d_bounds(&rev_regs) else {
                return refuse("path-sweep: empty section profile".into());
            };
            if lo[0] <= 1e-6 {
                return refuse(format!("path-sweep: section reaches or crosses the arc centre (min radius {:.4} mm <= 0)", lo[0]));
            }
            let body = ops::revolve_z_regions_angle(&rev_regs, sweep_ang.abs()).map_err(EvalError::Runtime)?;
            let m = sweep::frame_matrix(c, f, y_ax, z_ax);
            body.transform(&m).map_err(|e| EvalError::Runtime(format!("path-sweep arc place: {e}")))?;
            bodies.push(body);
        } else {
            return refuse(format!("path-sweep: unknown piece kind {kind}"));
        }
    }
    if bodies.is_empty() {
        return refuse("path-sweep: path produced no solid pieces".into());
    }
    let mut iter = bodies.into_iter();
    let mut acc = iter.next().unwrap();
    for b in iter {
        acc = ops::boolean_past_rims(&acc, &b, BooleanOp::Union)
            .map_err(|e| EvalError::Runtime(format!("path-sweep union: {e}")))?
            .ok_or_else(|| EvalError::Runtime("path-sweep union empty".into()))?;
    }
    let mut prov = section.provenance.clone();
    prov.push("path-sweep".into());
    Ok(Val::Solid(SolidVal::single(acc, prov, vec![])))
}
