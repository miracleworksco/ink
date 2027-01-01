//! `subtract`, 2D and 3D edge blends (`fillet-*` / `chamfer-*`), and the body and clip helpers
//! they share.

use super::*;

pub(super) fn eval_subtract(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.len() < 2 {
        return Err(EvalError::Runtime("subtract requires at least 2 args".into()));
    }
    // Empty tools cut nothing. Keep only the region, not a distance
    // witness: max(f, -c) and f can differ below the surface.
    let constant_tools = is_geometry(&args[0]) || (level() == 0. && matches!(args[0], Val::Field(_)));
    let empty = |a: &Val| is_gone(a) || (constant_tools && matches!(a, Val::Num(c, _) if *c > level().abs()));
    if args[1..].iter().any(empty) {
        let mut iter = args.into_iter();
        let base = match iter.next().unwrap() {
            v @ Val::Field(_) => match Region::of(v) {
                Ok(r) => Val::Region(r),
                Err(v) => return Ok(v),
            },
            v => v,
        };
        let mut kept = vec![base];
        kept.extend(iter.filter(|a| !empty(a)));
        return region_only(kept, "subtract", eval_subtract);
    }
    for a in &args {
        if let Val::Opaque(r) = a {
            return Ok(Val::Opaque(r.clone()));
        }
    }
    // A slab minus a profile is unbounded until another operand supplies the stock.
    if level() == 0.0
        && (to_clip_item(&args[0]).is_some()
            || args.iter().any(|a| matches!(a, Val::Field(_) | Val::Region(_)))
            || (matches!(args[0], Val::Solid(_)) && args[1..].iter().any(|a| to_clip_item(a).is_some())))
    {
        let mut rs = Vec::with_capacity(args.len());
        for a in args {
            match Region::of(a) {
                Ok(r) => rs.push(r),
                Err(v) => return Ok(v),
            }
        }
        let base = rs.remove(0);
        return Region::Max(vec![base, Region::Neg(Box::new(Region::Min(rs)))]).into_val();
    }
    // A bore drawn as planes (a hexagon of half-spaces) leaves a 2D profile.
    if level() == 0.0 && matches!(args[0], Val::Profile(_)) && args[1..].iter().any(|a| to_clip_item(a).is_some()) {
        let rs = args.iter().cloned().map(Region::of).collect::<Result<Vec<_>, _>>();
        if let Ok(mut rs) = rs {
            let base = rs.remove(0);
            let cut = Val::Region(Region::Max(vec![base, Region::Neg(Box::new(Region::Min(rs)))]));
            return Ok(crate::region::planar_profile(&cut).map_or(cut, Val::Profile));
        }
    }
    let mut iter = args.into_iter();
    match iter.next().unwrap() {
        Val::Profile(mut acc) => {
            let mut rest: Vec<Val> = iter.collect();
            if rest.iter().all(|v| matches!(v, Val::Profile(_))) {
                acc.resolve_blend()?;
                for tool in &mut rest {
                    if let Val::Profile(p) = tool {
                        p.resolve_blend()?;
                    }
                }
                let holes: Vec<&Profile2D> = rest
                    .iter()
                    .map(|v| match v {
                        Val::Profile(p) => p,
                        _ => unreachable!(),
                    })
                    .collect();
                acc.exact = subtract_exactness(&acc, &holes);
                // Growing shrinks round holes, which stay open while their radius exceeds it.
                acc.grow_limit = holes.iter().fold(acc.grow_limit, |lim, h| match h.radial {
                    Some(Radial::Circle { r, .. }) => lim.min(r),
                    _ => 0.0,
                });
                acc.radial = None;
                for b in rest {
                    let Val::Profile(pb) = b else { unreachable!() };
                    acc.regions = ops::bool_2d(&acc.regions, &pb.regions, BooleanOp::Subtract).map_err(EvalError::Runtime)?;
                    acc.provenance.extend(pb.provenance);
                    acc.threads.extend(pb.threads);
                }
                return Ok(Val::Profile(acc));
            }
            // Mixed 2D profile base with 3D solid tool (e.g. `(subtract (circle-2d R) (polygon ... draft z0 z1))`):
            // promote the 2D profile to an extruded Z solid and subtract in 3D.
            let mut prov = acc.provenance.clone();
            let mut threads = acc.threads.clone();
            let mut acc_body = extrude_profile(&acc, 'z', -2000.0, 2000.0, None)?;
            for tool_val in rest {
                match tool_val {
                    Val::Solid(ts) => {
                        prov.extend(ts.provenance);
                        threads.extend(ts.threads);
                        for tb in ts.bodies {
                            let cp = take_body(tb)?;
                            acc_body = boolean_3d(&acc_body, &cp, BooleanOp::Subtract, "subtract 3d from 2d")?
                                .ok_or_else(|| EvalError::Runtime("subtract resulted in empty solid".into()))?;
                        }
                    }
                    Val::Profile(tp) => {
                        prov.extend(tp.provenance.clone());
                        threads.extend(tp.threads.clone());
                        let tb = extrude_profile(&tp, 'z', -2000.0, 2000.0, None)?;
                        acc_body = boolean_3d(&acc_body, &tb, BooleanOp::Subtract, "subtract 2d")?.ok_or_else(|| EvalError::Runtime("subtract empty".into()))?;
                    }
                    other => {
                        return Ok(Val::Opaque(Refusal::new(
                            "subtract",
                            "class-2-mixed-subtract",
                            format!("Cannot subtract a {} from a 2D profile", kinds(std::slice::from_ref(&other))),
                            "Export mesh via `ink mesh`.",
                        )));
                    }
                }
            }
            Ok(Val::Solid(SolidVal::single(acc_body, prov, threads)))
        }
        Val::Solid(first) => {
            let mut prov = first.provenance;
            let mut threads = first.threads;
            let copy = |b: &Body| b.copy().map_err(|e| EvalError::Runtime(e.to_string()));
            let first_body = single_body_owned(first.bodies)?;
            let base = copy(&first_body)?;
            // What the cuts so far have left; none once SolidCore fails one.
            let mut acc_body = Some(first_body);
            // Each tool as built, with what its cut is called when it fails or leaves nothing.
            let mut cuts: Vec<Cut> = Vec::new();
            let mut all_solids = true;
            // Why SolidCore could not cut a tool from what the tools before it had left.
            let mut stuck: Option<String> = None;
            for tool_val in iter {
                let made: Vec<Cut> = match tool_val {
                    Val::Solid(ts) => {
                        prov.extend(ts.provenance);
                        threads.extend(ts.threads);
                        ts.bodies.into_iter().map(|tb| Ok((take_body(tb)?, "subtract", "subtract resulted in empty solid"))).collect::<Result<_, EvalError>>()?
                    }
                    Val::Profile(tp) => {
                        prov.extend(tp.provenance.clone());
                        threads.extend(tp.threads.clone());
                        all_solids = false;
                        vec![(extrude_through_body(&tp, &base)?, "subtract 2d", "subtract empty")]
                    }
                    Val::PlacedProfile { profile, frame } => {
                        prov.extend(profile.provenance.clone());
                        threads.extend(profile.threads.clone());
                        all_solids = false;
                        // What the cuts so far have left lies within the base: either's reach covers it.
                        let (w_lo, w_hi) = w_bounds_from_body(acc_body.as_ref().unwrap_or(&base), &frame);
                        vec![(extrude_placed_profile(&profile, &frame, w_lo, w_hi)?, "subtract placed-2d", "subtract empty")]
                    }
                    _ => {
                        return Ok(Val::Opaque(Refusal::new("subtract", "class-2-unsupported-subtract", "Unsupported subtract tool operand", "Export mesh via `ink mesh`.")));
                    }
                };
                for (tb, what, empty) in made {
                    let kept = copy(&tb)?;
                    if let Some(acc) = acc_body.take() {
                        match boolean::boolean(acc, tb, BooleanOp::Subtract) {
                            Ok(Some(cut)) => acc_body = Some(cut),
                            Ok(None) => {
                                return Ok(Val::Opaque(Refusal::new("subtract", OFFSET_GONE, empty, "Ensure the subtraction leaves material, or omit it from a union.")));
                            }
                            Err(e) => stuck = Some(format!("{what}: {}", ops::too_close(&e))),
                        }
                    }
                    cuts.push((kept, what, empty));
                }
            }
            let acc_body = match (acc_body, stuck) {
                (Some(b), _) => b,
                (None, Some(why)) => match subtract_replayed(&base, &cuts, why)? {
                    Some(b) => b,
                    None => {
                        return Ok(Val::Opaque(Refusal::new(
                            "subtract",
                            OFFSET_GONE,
                            "subtract resulted in empty solid",
                            "Ensure the subtraction leaves material, or omit it from a union.",
                        )));
                    }
                },
                (None, None) => return Err(EvalError::Runtime("subtract lost its base".into())),
            };
            let tools: Vec<Body> = if all_solids { cuts.into_iter().map(|c| c.0).collect() } else { Vec::new() };
            let diff = (!tools.is_empty()).then(|| Rc::new((base, tools)));
            Ok(Val::Solid(SolidVal { diff, ..SolidVal::single(acc_body, prov, threads) }))
        }
        _ => Ok(Val::Opaque(Refusal::new("subtract", "class-2-unsupported-subtract", "Unsupported subtract base operand", "Export mesh via `ink mesh`."))),
    }
}

/// A subtraction's tool as built, what its cut is called when SolidCore fails it, and what it
/// is called when it leaves nothing.
type Cut = (Body, &'static str, &'static str);

/// `base` less every tool of `cuts`, where SolidCore could not cut one of them from what the
/// tools before it had left (`why`). First in the order written, each cut read past a rim
/// (`ops::boolean_past_rims`). Then, a difference being the same set in any order, with the
/// tool it stuck on cut first, from the base as built, and the others after it as written (a
/// camera cover's lens bore, cut before the pockets it opens into); a tool that sticks in turn
/// moves to the front the same way, each once. Finally try all tools together. If every
/// replay fails, report the original failure.
fn subtract_replayed(base: &Body, cuts: &[Cut], why: String) -> Result<Option<Body>, EvalError> {
    let mut order: Vec<usize> = (0..cuts.len()).collect();
    let mut moved = vec![false; cuts.len()];
    loop {
        let mut acc = base.copy().map_err(|e| EvalError::Runtime(e.to_string()))?;
        let mut stuck = None;
        for &i in &order {
            let (tool, _, _empty) = &cuts[i];
            match ops::boolean_past_rims(&acc, tool, BooleanOp::Subtract) {
                Ok(Some(cut)) => acc = cut,
                Ok(None) => return Ok(None),
                Err(_) => {
                    stuck = Some(i);
                    break;
                }
            }
        }
        let Some(i) = stuck else { return Ok(Some(acc)) };
        if order[0] == i || std::mem::replace(&mut moved[i], true) {
            break;
        }
        order.retain(|&j| j != i);
        order.insert(0, i);
    }
    // Repeated slots can leave a split face that SolidCore cannot cut a
    // second time. Cutting the union intersects the original face once.
    if cuts.len() > 1
        && let Ok(tools) = cuts.iter().map(|(tool, ..)| tool.copy()).collect::<Result<Vec<_>, _>>()
        && let Ok(tool) = boolean::union_all(tools)
        && let Ok(result) = ops::boolean_past_rims(base, &tool, BooleanOp::Subtract)
    {
        return Ok(result);
    }
    Err(EvalError::Runtime(why))
}

/// In a tangent chain of circular walls, the inward parallel arcs meet on
/// the same normals up to the first collapsed arc. A sharp reentrant corner
/// or a composite field need not read as distance in that band.
fn roundable_rim(p: &Profile2D, r: f64) -> bool {
    // The unmodified rectangle reads max(dx, dy) inside. Each corner-reach
    // shift leaves the other field unchanged (XY vs Z), so the XZ and YZ
    // cylinders meet in a mitre. Leave room for the opposite rounds.
    if p.provenance.len() != 1 {
        return false;
    }
    if p.exact == (true, true) {
        return p.provenance != ["rect-2d"] || profile_2d_bounds(&p.regions).is_some_and(|(lo, hi)| (hi[0] - lo[0]).min(hi[1] - lo[1]) > 2.0 * r);
    }
    let [region] = p.regions.as_slice() else { return false };
    if p.provenance != ["polygon"] || !region.holes.is_empty() {
        return false;
    }
    let arcs = &region.outer.segs;
    !arcs.is_empty()
        && arcs.iter().zip(arcs.iter().cycle().skip(1)).all(|(a, b)| {
            use cad_values::Seg2::Arc;
            let Arc { start, sweep, radius, .. } = *a else { return false };
            let Arc { start: next, sweep: turn, .. } = *b else { return false };
            let angle = start + sweep - next;
            radius > r && angle.sin().abs() < 1e-9 && angle.cos() * sweep * turn > 0.0
        })
}

pub(super) fn eval_edge_blend(op_name: &str, args: Vec<Val>) -> Result<Val, EvalError> {
    if args.len() < 3 {
        return Err(EvalError::Runtime(format!("{op_name} requires at least 3 args")));
    }
    for a in &args {
        if let Val::Opaque(r) = a {
            return Ok(Val::Opaque(r.clone()));
        }
    }
    let is_fillet = op_name.starts_with("fillet-");
    let is_union = op_name.ends_with("-union");
    let bop = if is_union { BooleanOp::Union } else { BooleanOp::Intersect };
    let kind = if is_fillet { Blend::Round } else { Blend::Chamfer };

    let r = as_num(&args[2])?;
    if r < 0.0 {
        return Ok(Val::Opaque(Refusal::new(op_name, "class-2-negative-blend-radius", format!("{op_name} radius must be non-negative, got {r}"), "Use a positive blend radius.")));
    }

    // Fillet takes optional angle arg (default 90), then optional cap
    let cap_idx = if is_fillet {
        if let Some(ang_v) = args.get(3) {
            let ang = as_num(ang_v)?;
            if !(ang > 0.0 && ang < 180.0) {
                return Ok(Val::Opaque(Refusal::new(
                    op_name,
                    "class-2-invalid-blend-angle",
                    format!("{op_name} dihedral angle must be in (0, 180), got {ang}"),
                    "Specify a valid angle between 0 and 180 degrees.",
                )));
            }
        }
        4
    } else {
        3
    };

    if r <= 1e-9 {
        return if is_union { eval_min(vec![args[0].clone(), args[1].clone()]) } else { eval_max(vec![args[0].clone(), args[1].clone()]) };
    }

    // Equal-leg bevels and rounds require distances. Read the original
    // coefficients here, before a geometric clip would normalize them.
    let plane = match &args[1] {
        Val::HalfSpace(h) => Some(h.clone()),
        Val::Linear(l) => Some(HalfSpaceVal { normal: l.a, offset: level() - l.c }),
        Val::Clip(cs) => match cs.as_slice() {
            [ClipItem::HalfSpace(h)] => Some(h.clone()),
            _ => None,
        },
        _ => None,
    };
    if matches!(args[0], Val::Profile(_) | Val::Solid(_)) && plane.as_ref().is_some_and(|h| (norm3(h.normal) - 1.0).abs() >= 1e-12) {
        return Ok(Val::Opaque(Refusal::new(
            op_name,
            "class-2-blend-distance",
            "A non-unit plane field cannot be replayed as an equal-distance blend.",
            "Use a unit plane normal for a distance-based blend.",
        )));
    }

    // A cap selects seams by position. Its tolerance is a distance in mm,
    // independent of the scale of the plane equation.
    let cap_fn: Option<Box<dyn Fn([f64; 3]) -> bool>> = if let Some(cap_val) = args.get(cap_idx) {
        let plane_cap = |normal, offset| -> Result<_, EvalError> {
            let (n, d) = crate::math::unit_plane(normal, offset).map_err(EvalError::Runtime)?;
            Ok(move |p| dot3(n, p) <= d + 1e-3)
        };
        match cap_val {
            Val::Linear(l) => Some(Box::new(plane_cap(l.a, -l.c)?)),
            Val::HalfSpace(h) => Some(Box::new(plane_cap(h.normal, h.offset)?)),
            Val::Convex(cv) => {
                let cc = cv.clone();
                Some(Box::new(move |p| cc.eval_at(p) <= 1e-3))
            }
            _ => {
                return Ok(Val::Opaque(Refusal::new(
                    op_name,
                    "class-2-unsupported-blend-cap",
                    "Blend cap must be an analytic plane or convex-abs linear expression",
                    "Export mesh via `ink mesh`.",
                )));
            }
        }
    } else {
        None
    };

    // A profile's prism meeting a plane square to it (a boss on a floor, a screw's underhead
    // fillet): the 3D blend of the prism, run well past the plane, with the plane's half-space.
    let mut args = args;
    if let (Val::Profile(pa), Some(hs)) = (&args[0], plane)
        && pa.deferred_blend.is_none()
        && hs.normal[0] == 0.0
        && hs.normal[1] == 0.0
        && hs.normal[2] != 0.0
    {
        // A prism blend reads a geometric setback. Ink reads the profile
        // field outside a union or inside an intersection. Even tangent
        // arcs can switch to a chord before that setback is reached.
        let distance = if is_union { pa.exact.0 } else { pa.exact.1 };
        if !distance {
            return Ok(Val::Opaque(Refusal::new(
                op_name,
                "class-2-blend-distance",
                "A profile-to-plane blend needs the profile's distance throughout the setback.",
                "Draw the transition explicitly or export mesh via `ink mesh`.",
            )));
        }
        let z0 = hs.offset / hs.normal[2];
        let prism = extrude_profile(pa, 'z', z0 - 1000.0, z0 + 1000.0, None)?;
        args[0] = Val::Solid(SolidVal::single(prism, pa.provenance.clone(), pa.threads.clone()));
        args[1] = Val::HalfSpace(hs);
    }

    // Two perpendicular planes filleted (a D-flat's runout, `(fillet-intersect (- f y) (- z0 z) r
    // 90)`): Ink's field there is sqrt((a + r)² + (b + r)²) - r, so the region is the two
    // quarter-spaces set back by r and the cylinder of radius r along their edge.
    if is_fillet && !is_union && level() == 0.0 && args.len() <= 4 {
        if let (Val::Linear(a), Val::Linear(b)) = (&args[0], &args[1]) {
            let (na, nb) = (norm3(a.a), norm3(b.a));
            let ang = args.get(3).map(as_num).transpose()?.unwrap_or(90.0);
            if (na - 1.0).abs() < 1e-9 && (nb - 1.0).abs() < 1e-9 && dot3(a.a, b.a).abs() < 1e-9 && (ang - 90.0).abs() < 1e-9 {
                let shift = |l: &LinearExpr, d: f64| Val::Linear(LinearExpr { a: l.a, c: l.c + d });
                let half = |v: Val| Region::of(v).map_err(|_| EvalError::Runtime("fillet half-space".into()));
                let d = cross3(a.a, b.a);
                let p0 = [0, 1, 2].map(|k| (-r - a.c) * a.a[k] + (-r - b.c) * b.a[k]);
                let frame: Mat4 = [[a.a[0], a.a[1], a.a[2], 0.0], [b.a[0], b.a[1], b.a[2], 0.0], [d[0], d[1], d[2], 0.0], [p0[0], p0[1], p0[2], 1.0]];
                let cyl = Field::Placed(Box::new(Field::Atom(crate::region::Affine { rho: 1.0, c: [0.0; 2], lin: LinearExpr { a: [0.0; 3], c: -r } })), frame);
                let cyl = cyl.region().map_err(EvalError::Runtime)?;
                return Region::Min(vec![
                    Region::Max(vec![half(shift(a, r))?, half(Val::Linear(b.clone()))?]),
                    Region::Max(vec![half(Val::Linear(a.clone()))?, half(shift(b, r))?]),
                    cyl,
                ])
                .into_val();
            }
        }
    }

    // A profile and a z slab meet squarely on both rims. With the two
    // setbacks disjoint, each end is the same quarter round or 45° bevel.
    if !is_union && cap_idx >= args.len() && (!is_fillet || (level() == 0.0 && args.get(3).map(as_num).transpose()?.unwrap_or(90.0) == 90.0)) {
        let pair = match (&args[0], &args[1]) {
            (Val::Profile(p), Val::Slab(sl)) | (Val::Slab(sl), Val::Profile(p)) => Some((p, sl)),
            _ => None,
        };
        if let Some((p, sl)) = pair
            && sl.axis == 2
            && p.deferred_blend.is_none()
            && p.thread_base.is_none()
            && sl.hi - sl.lo > 2.0 * r
            && (!is_fillet || roundable_rim(p, r))
        {
            let b = if is_fillet { class2::extrude_rounded(&p.regions, 'z', sl.lo, sl.hi, r) } else { ops::extrude_z_bevel(&p.regions, sl.lo, sl.hi, r, r) }
                .map_err(EvalError::Runtime)?;
            let mut prov = p.provenance.clone();
            prov.push(format!("{op_name} (slab-z)"));
            return Ok(Val::Solid(SolidVal::single(b, prov, p.threads.clone())));
        }
    }

    // 2D blend case
    if let (Val::Profile(pa), b_val) = (&args[0], &args[1]) {
        // The deferred vertical-edge round has no angle parameter. Do not
        // erase a different Ink dihedral before a select or an extrusion.
        if is_fillet && args.get(3).map(as_num).transpose()?.unwrap_or(90.0) != 90.0 {
            return Ok(Val::Opaque(Refusal::new(op_name, "class-2-2d-blend-angle", "Only a 90 degree profile fillet can be replayed.", "Draw the section with explicit arcs.")));
        }
        let pb = match b_val {
            Val::Profile(p) => p.clone(),
            Val::HalfSpace(hs) if hs.normal[2] == 0.0 => Profile2D {
                regions: ops::halfspace_2d(hs.normal[0], hs.normal[1], hs.offset).map_err(EvalError::Runtime)?,
                provenance: vec!["half-space".into()],
                threads: vec![],
                deferred_blend: None,
                thread_base: None,
                ..Default::default()
            },
            _ => {
                return Ok(Val::Opaque(Refusal::new(op_name, "class-2-2d-blend-failed", "Unsupported 2D blend operand", "Export mesh via `ink mesh`.")));
            }
        };
        let mut prov = pa.provenance.clone();
        prov.extend(pb.provenance.clone());
        prov.push(op_name.into());
        let mut threads = pa.threads.clone();
        threads.extend(pb.threads.clone());
        let mut profile =
            Profile2D { provenance: prov, threads, deferred_blend: Some(Box::new(DeferredBlend2D { a: pa.clone(), b: pb, bop, kind, radius: r })), ..Default::default() };
        // Select the seams in the cap's own coordinates, before any placement or scale.
        if let Some(cap) = args.get(cap_idx) {
            // A small coefficient can still select different seams at the
            // eventual extrusion height. Check the raw equation exactly.
            let varies_in_z = match cap {
                Val::Linear(l) => l.a[2] != 0.0,
                Val::HalfSpace(h) => h.normal[2] != 0.0,
                Val::Convex(c) => c.linear.a[2] != 0.0 || c.abs_terms.iter().any(|(w, t)| *w != 0.0 && t.a[2] != 0.0),
                _ => true,
            };
            if varies_in_z {
                return Ok(Val::Opaque(Refusal::new(
                    op_name,
                    "class-2-unsupported-blend-cap",
                    "A 2D blend cap cannot vary through the thickness.",
                    "Use a cap in x and y or blend the extruded solids.",
                )));
            }
            profile.resolve_blend_with_cap(cap_fn.as_deref())?;
        }
        return Ok(Val::Profile(profile));
    }

    // 3D blend case
    let Val::Solid(sa) = &args[0] else {
        return Ok(Val::Opaque(Refusal::new(op_name, "class-2-3d-blend-failed", "First blend operand must be a solid or 2D profile", "Export mesh via `ink mesh`.")));
    };
    let ba = single_body(&sa.bodies)?;
    let (bb, prov_b, threads_b) = match &args[1] {
        Val::Solid(sb) => (single_body(&sb.bodies)?, sb.provenance.clone(), sb.threads.clone()),
        Val::HalfSpace(hs) => (ops::make_halfspace_box(hs.normal, hs.offset).map_err(EvalError::Runtime)?, vec!["half-space".into()], vec![]),
        Val::Slab(sl) => (ops::make_slab_box(sl.axis, sl.lo, sl.hi, 2000.0).map_err(EvalError::Runtime)?, vec!["slab".into()], vec![]),
        _ => {
            return Ok(Val::Opaque(Refusal::new(op_name, "class-2-3d-blend-failed", "Unsupported second 3D blend operand", "Export mesh via `ink mesh`.")));
        }
    };

    let blended = ops::blend_3d_bodies(ba, bb, bop, kind, r, cap_fn.as_deref(), false).map_err(|e| {
        let cat = if e.contains("class-2-partial-cap-blend") { "class-2-partial-cap-blend" } else { "class-2-3d-blend-failed" };
        EvalError::Refused(Refusal::new(op_name, cat, e, "Reduce blend radius / adjust cap plane, or export mesh via `ink mesh`."))
    })?;

    let mut prov = sa.provenance.clone();
    prov.extend(prov_b);
    prov.push(op_name.into());
    let mut threads = sa.threads.clone();
    threads.extend(threads_b);
    Ok(Val::Solid(SolidVal::single(blended, prov, threads)))
}

/// Deterministically encode pure data arguments (`Num`, `Bool`, `Str`, `Nil`, `Frame`, and
/// nested `Vec`/`Map` of those) for body memoization. Returns `None` for geometry, closures,
/// modules, or opaque values so non-value arguments never alias or explode cache keys.
pub(super) fn encode_cacheable_args(args: &[Val]) -> Option<String> {
    fn push_val(v: &Val, out: &mut String) -> bool {
        use std::fmt::Write as _;
        match v {
            Val::Nil => out.push('n'),
            Val::Bool(b) => out.push(if *b { 'T' } else { 'F' }),
            Val::Num(f, deg) => {
                // Its very bits: `-0.0` is another number to what is built of it (`atan2`).
                let _ = write!(out, "f{:016x}{}", f.to_bits(), if *deg { 'd' } else { 'r' });
            }
            Val::Str(s) => {
                let _ = write!(out, "s{}:{s}", s.len());
            }
            Val::Frame(m) => {
                out.push('M');
                for row in m {
                    for &c in row {
                        let _ = write!(out, "{:016x},", c.to_bits());
                    }
                }
            }
            Val::Vec(vs) => {
                let _ = write!(out, "v{}[", vs.len());
                for x in vs {
                    if !push_val(x, out) {
                        return false;
                    }
                    out.push(';');
                }
                out.push(']');
            }
            Val::Map(m) => {
                let _ = write!(out, "m{}{{", m.len());
                for (k, val) in m.iter() {
                    let _ = write!(out, "{}:{k}=", k.len());
                    if !push_val(val, out) {
                        return false;
                    }
                    out.push(';');
                }
                out.push('}');
            }
            _ => return false,
        }
        true
    }
    let mut out = String::new();
    for a in args {
        if !push_val(a, &mut out) {
            return None;
        }
        out.push('|');
    }
    Some(out)
}

pub(super) fn take_body(b: Rc<Body>) -> Result<Body, EvalError> {
    match Rc::try_unwrap(b) {
        Ok(owned) => Ok(owned),
        Err(shared) => shared.copy().map_err(|e| EvalError::Runtime(format!("copy: {e}"))),
    }
}

pub(super) fn single_body_owned(mut bodies: Vec<Rc<Body>>) -> Result<Body, EvalError> {
    if bodies.is_empty() {
        return Err(EvalError::Runtime("empty solid".into()));
    }
    if bodies.len() == 1 {
        return take_body(bodies.pop().unwrap());
    }
    let owned: Vec<Body> = bodies.into_iter().map(take_body).collect::<Result<_, _>>()?;
    boolean::union_all(owned).map_err(|e| EvalError::Runtime(format!("union_all: {e}")))
}

pub(super) fn single_body(bodies: &[Rc<Body>]) -> Result<Body, EvalError> {
    if bodies.is_empty() {
        return Err(EvalError::Runtime("empty solid".into()));
    }
    if bodies.len() == 1 {
        return bodies[0].copy().map_err(|e| EvalError::Runtime(format!("copy: {e}")));
    }
    let copies: Vec<Body> = bodies.iter().map(|b| b.copy().map_err(|e| EvalError::Runtime(format!("copy: {e}")))).collect::<Result<_, _>>()?;
    boolean::union_all(copies).map_err(|e| EvalError::Runtime(format!("union_all: {e}")))
}

/// `a op b` past SolidCore's stops on rims and near-coincident faces, its failure named `what`.
pub(super) fn boolean_3d(a: &Body, b: &Body, op: BooleanOp, what: &str) -> Result<Option<Body>, EvalError> {
    ops::boolean_past_rims(a, b, op).map_err(|e| EvalError::Runtime(format!("{what}: {e}")))
}

pub(crate) fn apply_clip_3d(mut body: Body, clip: &ClipItem) -> Result<Body, EvalError> {
    // Keep the back and sides of each finite cutting tool outside the body.
    // A sphere around its box bounds the reach along any rotated tool axis.
    let (lo, hi) = body.bounds().map_err(|e| EvalError::Runtime(format!("clip bounds: {e}")))?;
    let radius = norm3(std::array::from_fn(|i| lo[i].abs().max(hi[i].abs()))) + 1.0;
    let halfspace = |n, d: f64| ops::make_halfspace_box_with_reach(n, d, radius).map_err(EvalError::Runtime);
    match clip {
        ClipItem::Slab(s) => {
            let box_c = ops::make_slab_box(s.axis, s.lo, s.hi, radius.max(2000.0)).map_err(EvalError::Runtime)?;
            boolean_3d(&body, &box_c, BooleanOp::Intersect, "slab clip")?.ok_or_else(|| EvalError::Runtime("slab clip empty".into()))
        }
        ClipItem::HalfSpace(h) => {
            let box_c = halfspace(h.normal, h.offset)?;
            boolean_3d(&body, &box_c, BooleanOp::Intersect, "halfspace clip")?.ok_or_else(|| EvalError::Runtime("halfspace clip empty".into()))
        }
        ClipItem::Convex(cv) => {
            for (n, o) in cv.halfspaces() {
                let box_c = halfspace(n, o)?;
                body = boolean_3d(&body, &box_c, BooleanOp::Intersect, "convex clip")?.ok_or_else(|| EvalError::Runtime("convex clip empty".into()))?;
            }
            Ok(body)
        }
    }
}

pub(crate) fn apply_clip_2d(regs: &[Region2], clip: &ClipItem) -> Result<Vec<Region2>, EvalError> {
    let radius = profile_clip_radius(regs)?;
    let halfspace = |x, y, d| ops::halfspace_2d_with_reach(x, y, d, radius).map_err(EvalError::Runtime);
    match clip {
        ClipItem::HalfSpace(h) if h.normal[2] == 0.0 => {
            let hr = halfspace(h.normal[0], h.normal[1], h.offset)?;
            ops::bool_2d(regs, &hr, BooleanOp::Intersect).map_err(EvalError::Runtime)
        }
        ClipItem::Slab(s) if s.axis == 0 || s.axis == 1 => {
            let (nx, ny) = if s.axis == 0 { (1.0, 0.0) } else { (0.0, 1.0) };
            let h1 = halfspace(nx, ny, s.hi)?;
            let h2 = halfspace(-nx, -ny, -s.lo)?;
            let r1 = ops::bool_2d(regs, &h1, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
            ops::bool_2d(&r1, &h2, BooleanOp::Intersect).map_err(EvalError::Runtime)
        }
        ClipItem::Convex(cv) => {
            let mut acc = regs.to_vec();
            for (n, o) in cv.halfspaces() {
                if n[2].abs() < 1e-9 {
                    let hr = halfspace(n[0], n[1], o)?;
                    acc = ops::bool_2d(&acc, &hr, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
                }
            }
            Ok(acc)
        }
        _ => Ok(regs.to_vec()),
    }
}

/// In the square [0,r]², std's corner-fillet keeps the part outside the circle
/// centred at (r,r). For a distance to opposing walls (a - abs(y)), the two
/// copies are independent only if the r-wide strips do not overlap.
pub(super) fn corner_fillet(args: &[Val]) -> Option<Result<Val, EvalError>> {
    let [u, v, Val::Num(r, _)] = args else { return None };
    let (walls, floor) = match (u, v) {
        (Val::Field(Field::Min(fs)), Val::Linear(l)) | (Val::Linear(l), Val::Field(Field::Min(fs))) => (fs, l),
        _ => return None,
    };
    let [Field::Atom(a), Field::Atom(b)] = walls.as_slice() else { return None };
    if *r <= 0.0
        || a.rho != 0.0
        || b.rho != 0.0
        || a.lin.a != b.lin.a.map(|x| -x)
        || a.lin.c + b.lin.c <= 2.0 * r
        || (norm3(a.lin.a) - 1.0).abs() > 1e-12
        || (norm3(floor.a) - 1.0).abs() > 1e-12
        || dot3(a.lin.a, floor.a).abs() > 1e-12
    {
        return None;
    }
    let regions = match ops::polygon_2d(&[(0.0, 0.0, 0.0), (*r, 0.0, 1.0 - 2.0_f64.sqrt()), (0.0, *r, 0.0)]) {
        Ok(regions) => regions,
        Err(e) => return Some(Err(EvalError::Runtime(e))),
    };
    let profile = Profile2D { regions, provenance: vec!["corner-fillet".into()], ..Default::default() };
    let mut parts = Vec::new();
    for wall in [&a.lin, &b.lin] {
        let origin = std::array::from_fn(|i| -wall.c * wall.a[i] - floor.c * floor.a[i]);
        let frame = class2::frame_matrix(origin, wall.a, floor.a, cross3(wall.a, floor.a));
        parts.push(Region::Profile(profile.clone()).placed(&frame)?);
    }
    Some(Region::Min(parts).into_val())
}
