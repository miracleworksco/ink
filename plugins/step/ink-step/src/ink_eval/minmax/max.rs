//! `max` (intersection) of clips, placed profiles, 2D profiles, 3D solids, and complements.

use super::super::*;
use super::{eval_num_extremum, field_or_region, kinds, plain_solid, to_clip_item};

fn solid_error(e: solidcore_ops::Error) -> EvalError {
    EvalError::Runtime(e.to_string())
}

/// A profile cut by an oblique plane or a 3D complement needs a spatial
/// intersection. Likewise a complemented profile must cut the whole solid.
fn max_needs_region(args: &[Val]) -> bool {
    if args.iter().any(|a| matches!(a, Val::Field(_) | Val::Region(_))) {
        return true;
    }
    let profile = args.iter().any(|a| matches!(a, Val::Profile(_)));
    let solid = args.iter().any(|a| matches!(a, Val::Solid(_) | Val::PlacedProfile { .. }));
    if args.iter().any(|v| match v {
        Val::Neg(inner) if matches!(**inner, Val::Profile(_)) => solid,
        Val::Neg(_) => profile && !solid,
        _ => false,
    }) {
        return true;
    }
    profile
        && !solid
        && args.iter().filter_map(to_clip_item).flatten().any(|c| match c {
            ClipItem::Slab(_) => false,
            ClipItem::HalfSpace(h) => h.normal[2] != 0.0,
            ClipItem::Convex(cv) => cv.halfspaces().iter().any(|(n, _)| n[2].abs() > 1e-12),
        })
}

/// `max`, keeping a 2D result's field where it is exact atoms: a profile cut by straight lines
/// (a bore with flats) is the max of their fields, which a field built on it reads.
pub(crate) fn eval_max(args: Vec<Val>) -> Result<Val, EvalError> {
    // A profile cut by a slot open at one end is a profile still.
    let slot = |a: &Val| matches!(a, Val::Field(f) if f.is_planar());
    if args.iter().any(|a| matches!(a, Val::Profile(_))) && args.iter().any(slot) && args.iter().all(|a| slot(a) || matches!(a, Val::Profile(_))) {
        let (profiles, slots): (Vec<_>, Vec<_>) = args.into_iter().partition(|a| matches!(a, Val::Profile(_)));
        let Val::Profile(mut p) = eval_max(profiles)? else {
            return Err(EvalError::Runtime("max of profiles is no profile".into()));
        };
        p.resolve_blend()?;
        let mut field = Field::of_profile(&p).map(|f| vec![f]);
        for s in slots {
            let Val::Field(f) = s else { unreachable!() };
            let region = match f.region() {
                Ok(r) => r,
                Err(e) => return Ok(crate::region::refuse("max", e)),
            };
            p.regions = region.build_2d(&p.regions).map_err(EvalError::Runtime)?;
            region.collect(&mut p.provenance, &mut p.threads);
            if let Some(fs) = &mut field {
                fs.push(f);
            }
        }
        if p.regions.is_empty() {
            return Err(EvalError::Runtime("the shape is empty".into()));
        }
        p.radial = None;
        p.exact = (false, false);
        p.grow_limit = 0.0;
        p.field = field.filter(|fs| fs.iter().map(Field::atom_count).sum::<usize>() <= crate::region::MAX_ATOMS).map(|fs| Rc::new((Field::Max(fs), p.regions.clone())));
        return Ok(Val::Profile(p));
    }
    let flat = |a: &Val| match a {
        Val::Profile(_) => Field::of(a).is_some(),
        Val::Linear(l) => l.a[2] == 0.0 && l.c.is_finite(),
        Val::Convex(cv) => cv.linear.a[2] == 0.0 && cv.abs_terms.iter().all(|(_, t)| t.a[2] == 0.0),
        _ => false,
    };
    let field = (level() == 0.0 && args.iter().any(|a| matches!(a, Val::Profile(_))) && args.iter().all(flat))
        .then(|| args.iter().map(Field::of).collect::<Option<Vec<_>>>())
        .flatten()
        .filter(|fs| fs.iter().map(Field::atom_count).sum::<usize>() <= crate::region::MAX_ATOMS);
    let v = eval_max_inner(args)?;
    Ok(match (v, field) {
        (Val::Profile(mut p), Some(fs)) => {
            p.field = Some(Rc::new((Field::Max(fs), p.regions.clone())));
            Val::Profile(p)
        }
        (v, _) => v,
    })
}

pub(in crate::ink_eval) fn eval_max_inner(mut args: Vec<Val>) -> Result<Val, EvalError> {
    if args.is_empty() {
        return Err(EvalError::Runtime("max requires at least 1 argument".into()));
    }
    if args.iter().any(|v| matches!(v, Val::Full)) {
        args.retain(|v| !matches!(v, Val::Full));
        return if args.is_empty() { Ok(Val::Full) } else { super::region_only(args, "max", eval_max_inner) };
    }
    if args.iter().all(|v| matches!(v, Val::Num(_, _))) {
        return eval_num_extremum(&args, true);
    }
    if args.iter().any(|a| matches!(a, Val::Opaque(_))) {
        let mut first_refusal: Option<Refusal> = None;
        let mut has_eval_error = false;
        let mut base_solid_id: Option<u64> = None;
        for a in &args {
            match a {
                Val::Opaque(r) => {
                    if r.category == EVAL_ERROR {
                        has_eval_error = true;
                        first_refusal = Some(r.clone());
                        break;
                    }
                    if first_refusal.is_none() {
                        first_refusal = Some(r.clone());
                    }
                }
                Val::Solid(s) if base_solid_id.is_none() => {
                    base_solid_id = s.id();
                }
                _ => {}
            }
        }
        let mut r = first_refusal.unwrap();
        // Record that `max(solid, opaque)` is a geometric subset of `solid` (never for runtime
        // eval errors) so an enclosing union containing `solid` can absorb it cleanly.
        if !has_eval_error && r.category != OFFSET_GONE && base_solid_id.is_some() {
            r.subset_of = base_solid_id;
        }
        return Ok(Val::Opaque(r));
    }
    if args.iter().any(is_geometry) {
        // A through pocket's floor (-inf - z) is -inf at every finite point.
        // Dropping it preserves the exact field, even at nonzero levels.
        args.retain(|v| !matches!(v, Val::Linear(l) if l.c == f64::NEG_INFINITY && l.a.iter().all(|c| c.is_finite())));
        // A finite clamp below the level preserves only the region.
        if args.iter().any(|v| matches!(v, Val::Num(c, _) if *c < level())) {
            args.retain(|v| !matches!(v, Val::Num(c, _) if *c < level()));
            return super::region_only(args, "max", eval_max_inner);
        }
    }
    if let Some(v) = crate::region::max_with_constant(&args) {
        return Ok(v);
    }
    // An uncertainty marker can bound a feature with max(solid, positive).
    // At this level the intersection is empty. Keep it as a consumed leaf
    // so an offset re-reads the expression and arithmetic still refuses.
    if let [Val::Solid(_), Val::Num(c, _)] | [Val::Num(c, _), Val::Solid(_)] = args.as_slice()
        && *c > level()
    {
        return Ok(Val::Opaque(Refusal::new("max", OFFSET_GONE, "a constant above the level leaves no material", OFFSET_ROUTE)));
    }
    // Keep every constraint at nonzero levels too. Falling through to the
    // planar path would silently drop any clip that depends on Z.
    if max_needs_region(&args) {
        return Ok(field_or_region(&args, true)?.unwrap_or_else(|| {
            Val::Opaque(Refusal::new("max", "class-2-unsupported-intersect", "Cannot represent every operand of this spatial intersection", "Export mesh via `ink mesh`."))
        }));
    }

    // All clips -> ClipGroup (or bounded solid if 3 orthogonal slabs!)
    if args.iter().all(|v| to_clip_item(v).is_some()) {
        let unit = |l: &LinearExpr| (norm3(l.a) - 1.0).abs() < 1e-9;
        if level() == 0.0 && args.iter().any(|v| matches!(v, Val::Linear(l) if !unit(l))) {
            if let Some(fs) = args.iter().map(Field::of).collect::<Option<Vec<_>>>() {
                return Ok(Field::Max(fs).into_val());
            }
        }
        let mut clips = Vec::new();
        for v in &args {
            if let Some(cs) = to_clip_item(v) {
                clips.extend(cs);
            }
        }
        let mut lo = [f64::NEG_INFINITY; 3];
        let mut hi = [f64::INFINITY; 3];
        let mut extra = Vec::new();
        for c in &clips {
            match c {
                ClipItem::Slab(s) => {
                    lo[s.axis] = lo[s.axis].max(s.lo);
                    hi[s.axis] = hi[s.axis].min(s.hi);
                }
                other => extra.push(other.clone()),
            }
        }
        if lo.iter().all(|v| v.is_finite()) && hi.iter().all(|v| v.is_finite()) {
            let mut b = solidcore_ops::make_box(lo, [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]]).map_err(|e| EvalError::Runtime(format!("slab box: {e}")))?;
            for c in extra {
                b = apply_clip_3d(b, &c)?;
            }
            return Ok(Val::Solid(plain_solid(b, vec!["slabs".into()], vec![])));
        }
        return Ok(Val::Clip(clips));
    }

    // A clip by a non-unit linear term (or abs terms) is no distance: the result is not exact.
    let unit_clips = args.iter().all(|a| match a {
        Val::Linear(l) => (norm3(l.a) - 1.0).abs() < 1e-9,
        Val::HalfSpace(h) => (norm3(h.normal) - 1.0).abs() < 1e-9,
        Val::Convex(_) => false,
        _ => true,
    });

    // Separate solids, profiles, placed profiles, negated shapes, and clips
    let mut solids: Vec<SolidVal> = Vec::new();
    let mut profiles: Vec<Profile2D> = Vec::new();
    let mut placed_profiles: Vec<(Profile2D, Mat4)> = Vec::new();
    let mut negs: Vec<Val> = Vec::new();
    let mut clips: Vec<ClipItem> = Vec::new();
    for a in args {
        if let Some(cs) = to_clip_item(&a) {
            clips.extend(cs);
        } else {
            match a {
                Val::Solid(s) => solids.push(s),
                Val::Profile(p) => profiles.push(p),
                Val::PlacedProfile { profile, frame } => placed_profiles.push((profile, frame)),
                Val::Neg(inner) => negs.push(*inner),
                _ => {
                    return Ok(Val::Opaque(Refusal::new("max", "class-2-unsupported-intersect", "Unsupported operand in `max`", "Export mesh via `ink mesh`.")));
                }
            }
        }
    }

    // PlacedProfile + aligned/oblique slabs/half-spaces/solids -> finite extruded & placed solid!
    if !placed_profiles.is_empty() {
        if let Some(early) = resolve_placed_profiles(placed_profiles, &mut solids, &profiles, &negs, &mut clips)? {
            return Ok(early);
        }
    }

    // Profile2D + Z-slab => extruded 3D solid (common pattern for `(max (thread-iso d p) (slab-z -depth 1))`)!
    if solids.is_empty() && !profiles.is_empty() {
        let mut z_slab: Option<(f64, f64)> = None;
        let mut rem_clips = Vec::new();
        for c in clips {
            match c {
                ClipItem::Slab(s) if s.axis == 2 => {
                    z_slab = Some(match z_slab {
                        Some((lo, hi)) => (lo.max(s.lo), hi.min(s.hi)),
                        None => (s.lo, s.hi),
                    });
                }
                other => rem_clips.push(other),
            }
        }
        let mut p_iter = profiles.into_iter();
        let mut acc = p_iter.next().unwrap();
        let only = p_iter.len() == 0 && rem_clips.is_empty() && negs.is_empty();
        if !only {
            acc.resolve_blend()?;
            acc.radial = None;
            acc.exact.0 = false;
            acc.grow_limit = 0.0;
        }
        if !unit_clips {
            acc.exact = (false, false);
        }
        for mut p2 in p_iter {
            p2.resolve_blend()?;
            acc.exact.1 &= p2.exact.1;
            acc.regions = ops::bool_2d(&acc.regions, &p2.regions, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
            acc.provenance.extend(p2.provenance);
            acc.threads.extend(p2.threads);
        }
        for c in &rem_clips {
            acc.regions = apply_clip_2d(&acc.regions, c)?;
        }
        for n in negs {
            if let Val::Profile(mut np) = n {
                np.resolve_blend()?;
                acc.provenance.extend(np.provenance);
                acc.threads.extend(np.threads);
                acc.exact.1 &= np.exact.0;
                acc.regions = ops::bool_2d(&acc.regions, &np.regions, BooleanOp::Subtract).map_err(EvalError::Runtime)?;
            }
        }
        if let Some((z0, z1)) = z_slab {
            let b = extrude_profile(&acc, 'z', z0, z1, None)?;
            return Ok(Val::Solid(plain_solid(b, acc.provenance, acc.threads)));
        }
        return Ok(Val::Profile(acc));
    }

    // 3D Solid intersection (+ optional 2D profiles extruded infinitely in Z, clips, negs)
    if !solids.is_empty() {
        // When every solid is an axis-aligned Z-prism and all other operands are 2D profiles,
        // Z-clips or planar clips, intersect in 2D and extrude once (avoids SolidCore 3D
        // cylinder-cylinder seam failures and is dramatically faster).
        if let Some(v) = try_prism_max(&solids, &profiles, &clips, &negs)? {
            return Ok(v);
        }
        // Exact vertical-sector cut of an origin-centered `torus-z` by vertical half-spaces
        // through the Z axis (e.g. `max(torus-z(rc, r), x + |y|)` in Qualtek wire guards):
        // revolve the exact meridian circle over `[a0, a1]` directly with zero conic NURBS SSI.
        if solids.len() == 1
            && profiles.is_empty()
            && negs.is_empty()
            && !clips.is_empty()
            && let Some((major, minor)) = solids[0].torus_z
        {
            let mut planes_xy: Vec<[f64; 2]> = Vec::new();
            let mut rem_clips = Vec::new();
            for c in &clips {
                match c {
                    ClipItem::HalfSpace(h) if h.normal[2] == 0.0 && h.offset.abs() <= 1e-12 && h.normal[0].hypot(h.normal[1]) > 1e-12 => {
                        let len = h.normal[0].hypot(h.normal[1]);
                        planes_xy.push([h.normal[0] / len, h.normal[1] / len]);
                    }
                    ClipItem::Convex(cv) if cv.linear.a[2] == 0.0 && cv.abs_terms.iter().all(|(_, t)| t.a[2] == 0.0) => {
                        let hs = cv.halfspaces();
                        if 1usize.checked_shl(cv.abs_terms.len() as u32) == Some(hs.len()) && hs.iter().all(|(n, off)| n[2] == 0.0 && off.abs() <= 1e-12) {
                            for (n, _) in hs {
                                let len = n[0].hypot(n[1]);
                                if len > 1e-12 {
                                    planes_xy.push([n[0] / len, n[1] / len]);
                                }
                            }
                        } else {
                            rem_clips.push(c.clone());
                        }
                    }
                    other => rem_clips.push(other.clone()),
                }
            }
            if !planes_xy.is_empty()
                && let Some((a0, a1)) = intersect_origin_halfplanes_sector(&planes_xy)
            {
                let mut body = ops::prim_torus_z_sector(major, minor, a0, a1).map_err(EvalError::Runtime)?;
                for c in &rem_clips {
                    body = clip_body_fast(body, c)?.ok_or_else(|| EvalError::Runtime("3d intersect resulted in empty solid".into()))?;
                }
                return Ok(Val::Solid(plain_solid(body, solids[0].provenance.clone(), solids[0].threads.clone())));
            }
        }
        // Exact Z-clipped rounded disc: revolve the clipped 2D meridian directly so horizontal
        // cuts on small/spindle rounded discs (e.g. mounting-tape mushroom caps, mid-360-window)
        // produce exact analytic circles without NURBS-plane SSI.
        if solids.len() == 1
            && profiles.is_empty()
            && negs.is_empty()
            && !clips.is_empty()
            && let Some((center, major, minor, mut z0, mut z1)) = solids[0].disc_z
        {
            let mut rem_clips = Vec::new();
            let mut z_changed = false;
            for c in &clips {
                match c {
                    ClipItem::Slab(s) if s.axis == 2 => {
                        z0 = z0.max(s.lo);
                        z1 = z1.min(s.hi);
                        z_changed = true;
                    }
                    ClipItem::HalfSpace(h) if h.normal[0] == 0.0 && h.normal[1] == 0.0 && h.normal[2] != 0.0 => {
                        let z = h.offset / h.normal[2];
                        if h.normal[2] > 0.0 {
                            z1 = z1.min(z);
                        } else {
                            z0 = z0.max(z);
                        }
                        z_changed = true;
                    }
                    other => rem_clips.push(other.clone()),
                }
            }
            if z_changed {
                let mut body = ops::prim_rounded_disc_z_clipped(center, major, minor, z0, z1).map_err(EvalError::Runtime)?;
                for c in &rem_clips {
                    body = clip_body_fast(body, c)?.ok_or_else(|| EvalError::Runtime("3d intersect resulted in empty solid".into()))?;
                }
                let mut sv = SolidVal::single(body, solids[0].provenance.clone(), solids[0].threads.clone());
                if rem_clips.is_empty() {
                    sv.disc_z = Some((center, major, minor, z0, z1));
                }
                return Ok(Val::Solid(sv));
            }
        }

        let mut s_iter = solids.into_iter();
        let first = s_iter.next().unwrap();
        let mut prov = first.provenance;
        let mut threads = first.threads;
        // Distribute pure half-space / slab clips over multi-body solids (e.g. Dual Lock
        // stem-beds with 900+ disjoint/flush bodies) with an AABB fast-path so bodies strictly
        // inside the clip skip 3D booleans and never collapse into `union_all`.
        if s_iter.len() == 0 && first.bodies.len() > 1 && profiles.is_empty() && negs.is_empty() {
            let mut kept = Vec::with_capacity(first.bodies.len());
            for b_rc in first.bodies {
                let mut cur = Some(take_body(b_rc)?);
                for c in &clips {
                    let Some(body) = cur.take() else { break };
                    cur = clip_body_fast(body, c)?;
                }
                if let Some(body) = cur {
                    kept.push(Rc::new(body));
                }
            }
            if kept.is_empty() {
                return Err(EvalError::Runtime("3d intersect resulted in empty solid".into()));
            }
            return Ok(Val::Solid(SolidVal::of(kept, prov, threads)));
        }
        let mut acc_body = single_body_owned(first.bodies)?;
        let mut made = first.made;

        for s2 in s_iter {
            prov.extend(s2.provenance);
            threads.extend(s2.threads);
            let b2 = single_body_owned(s2.bodies)?;
            let shared = made.take().zip(s2.made);
            let plain = boolean::boolean(acc_body.copy().map_err(solid_error)?, b2.copy().map_err(solid_error)?, BooleanOp::Intersect).ok();
            let past = || {
                let (a, b) = shared?;
                let (prism, turned) = shared_walls::past_shared_walls((&a, &acc_body), (&b, &b2))?;
                boolean::boolean(prism, turned, BooleanOp::Intersect).ok()
            };
            let met = plain.or_else(past).map_or_else(|| boolean_3d(&acc_body, &b2, BooleanOp::Intersect, "3d intersect"), Ok);
            acc_body = met?.ok_or_else(|| EvalError::Runtime("3d intersect resulted in empty solid".into()))?;
        }
        for p in profiles {
            prov.extend(p.provenance.clone());
            threads.extend(p.threads.clone());
            let pb = extrude_through_body(&p, &acc_body)?;
            acc_body = boolean_3d(&acc_body, &pb, BooleanOp::Intersect, "3d+2d intersect")?.ok_or_else(|| EvalError::Runtime("3d+2d intersect empty".into()))?;
        }
        for n in negs {
            match n {
                Val::Solid(ns) => {
                    prov.extend(ns.provenance);
                    threads.extend(ns.threads);
                    for nb in ns.bodies {
                        let tool = take_body(nb)?;
                        acc_body = boolean_3d(&acc_body, &tool, BooleanOp::Subtract, "neg subtract")?.ok_or_else(|| EvalError::Runtime("subtract empty".into()))?;
                    }
                }
                Val::PlacedProfile { profile, frame } => {
                    prov.extend(profile.provenance.clone());
                    threads.extend(profile.threads.clone());
                    let (w_lo, w_hi) = w_bounds_from_body(&acc_body, &frame);
                    let tool = extrude_placed_profile(&profile, &frame, w_lo, w_hi)?;
                    acc_body = boolean_3d(&acc_body, &tool, BooleanOp::Subtract, "neg placed subtract")?.ok_or_else(|| EvalError::Runtime("subtract empty".into()))?;
                }
                _ => {}
            }
        }
        // Apply planar trims last. Cutting a sphere from a curved face
        // already split by a plane can hit SolidCore's unported face
        // projection at the rim. These intersections commute.
        for c in &clips {
            acc_body = clip_body_fast(acc_body, c)?.ok_or_else(|| EvalError::Runtime("3d intersect resulted in empty solid".into()))?;
        }
        return Ok(Val::Solid(plain_solid(acc_body, prov, threads)));
    }

    // Only complements and clips, as a groove's tool `(max (neg (circle-2d r)) (slab-z a b))`:
    if !negs.is_empty() {
        return eval_clips_and_negs_max(clips, negs);
    }

    Err(EvalError::Runtime("max produced no geometry".into()))
}

/// Clip `body` by `c`, short-circuiting via `body`'s AABB when the body lies strictly inside
/// or strictly outside every half-space of `c` (zero 3D booleans for non-straddling bodies).
fn clip_body_fast(body: Body, c: &ClipItem) -> Result<Option<Body>, EvalError> {
    if let Ok((lo, hi)) = body.bounds() {
        let halfspace_status = |n: [f64; 3], off: f64| -> i8 {
            let len = norm3(n);
            if !(len > 0.0 && len.is_finite()) {
                return 0;
            }
            let mut max_d = 0.0;
            let mut min_d = 0.0;
            for k in 0..3 {
                let (a, b) = (n[k] * lo[k], n[k] * hi[k]);
                max_d += a.max(b);
                min_d += a.min(b);
            }
            if max_d <= off + 1e-9 * len {
                1 // inside (or touching boundary)
            } else if min_d >= off + 1e-6 * len {
                -1 // strictly outside
            } else {
                0 // straddles
            }
        };
        match c {
            ClipItem::HalfSpace(h) => match halfspace_status(h.normal, h.offset) {
                1 => return Ok(Some(body)),
                -1 => return Ok(None),
                _ => {}
            },
            ClipItem::Slab(s) => {
                if lo[s.axis] >= s.lo - 1e-9 && hi[s.axis] <= s.hi + 1e-9 {
                    return Ok(Some(body));
                }
                if hi[s.axis] <= s.lo - 1e-6 || lo[s.axis] >= s.hi + 1e-6 {
                    return Ok(None);
                }
            }
            ClipItem::Convex(cv) => {
                let hs = cv.halfspaces();
                let mut all_in = !hs.is_empty();
                for (n, off) in hs {
                    match halfspace_status(n, off) {
                        -1 => return Ok(None),
                        0 => all_in = false,
                        _ => {}
                    }
                }
                if all_in {
                    return Ok(Some(body));
                }
            }
        }
    }
    apply_clip_3d(body, c).map(Some)
}

/// Intersect Z-prisms with 2D profiles, Z-clips, planar clips, and negated 2D profiles in 2D
/// before extruding once over the combined Z range.
fn try_prism_max(solids: &[SolidVal], profiles: &[Profile2D], clips: &[ClipItem], negs: &[Val]) -> Result<Option<Val>, EvalError> {
    if !solids.iter().all(|s| s.prism.is_some())
        || !negs.iter().all(|n| matches!(n, Val::Profile(_)))
        || (profiles.is_empty() && solids.len() <= 1 && negs.is_empty() && clips.is_empty())
    {
        return Ok(None);
    }
    let mut z0 = f64::NEG_INFINITY;
    let mut z1 = f64::INFINITY;
    let mut planar_clips: Vec<&ClipItem> = Vec::new();
    for c in clips {
        match c {
            ClipItem::Slab(s) if s.axis == 2 => {
                z0 = z0.max(s.lo);
                z1 = z1.min(s.hi);
            }
            ClipItem::HalfSpace(h) if h.normal[0] == 0.0 && h.normal[1] == 0.0 && h.normal[2] != 0.0 => {
                let z = h.offset / h.normal[2];
                if h.normal[2] > 0.0 {
                    z1 = z1.min(z);
                } else {
                    z0 = z0.max(z);
                }
            }
            ClipItem::Slab(s) if s.axis < 2 => planar_clips.push(c),
            ClipItem::HalfSpace(h) if h.normal[2] == 0.0 => planar_clips.push(c),
            ClipItem::Convex(cv) if cv.linear.a[2] == 0.0 && cv.abs_terms.iter().all(|(_, t)| t.a[2] == 0.0) => {
                planar_clips.push(c);
            }
            _ => return Ok(None),
        }
    }
    let mut prov = Vec::new();
    let mut threads = Vec::new();
    let mut acc_regs: Option<Vec<Region2>> = None;
    for s in solids {
        let p = s.prism.as_ref().unwrap();
        z0 = z0.max(p.1);
        z1 = z1.min(p.2);
        prov.extend(s.provenance.iter().cloned());
        threads.extend(s.threads.iter().cloned());
        acc_regs = Some(match acc_regs {
            None => p.0.clone(),
            Some(acc) => ops::bool_2d(&acc, &p.0, BooleanOp::Intersect).map_err(EvalError::Runtime)?,
        });
    }
    if z1 <= z0 + 1e-12 {
        return Err(EvalError::Runtime("3d intersect resulted in empty solid".into()));
    }
    let mut regs = acc_regs.unwrap_or_default();
    for p in profiles {
        let mut p = p.clone();
        p.resolve_blend()?;
        prov.extend(p.provenance);
        threads.extend(p.threads);
        regs = ops::bool_2d(&regs, &p.regions, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
        if regs.is_empty() {
            return Err(EvalError::Runtime("3d+2d intersect empty".into()));
        }
    }
    for c in planar_clips {
        regs = apply_clip_2d(&regs, c)?;
        if regs.is_empty() {
            return Err(EvalError::Runtime("3d intersect resulted in empty solid".into()));
        }
    }
    for n in negs {
        let Val::Profile(np) = n else { unreachable!() };
        let mut np = np.clone();
        np.resolve_blend()?;
        prov.extend(np.provenance);
        threads.extend(np.threads);
        regs = ops::bool_2d(&regs, &np.regions, BooleanOp::Subtract).map_err(EvalError::Runtime)?;
        if regs.is_empty() {
            return Err(EvalError::Runtime("subtract empty".into()));
        }
    }
    if regs.is_empty() {
        return Err(EvalError::Runtime("3d intersect resulted in empty solid".into()));
    }
    let body = ops::extrude_regions(&regs, 'z', z0, z1).map_err(EvalError::Runtime)?;
    Ok(Some(Val::Solid(SolidVal { prism: Some(Rc::new((regs, z0, z1))), ..SolidVal::single(body, prov, threads) })))
}

fn resolve_placed_profiles(
    placed_profiles: Vec<(Profile2D, Mat4)>,
    solids: &mut Vec<SolidVal>,
    profiles: &[Profile2D],
    negs: &[Val],
    clips: &mut Vec<ClipItem>,
) -> Result<Option<Val>, EvalError> {
    let single_placed_only = placed_profiles.len() == 1 && solids.is_empty() && profiles.is_empty();
    let mut leftover_placed = Vec::new();
    for (prof, frame) in placed_profiles {
        let eu = [frame[0][0], frame[0][1], frame[0][2]];
        let ev = [frame[1][0], frame[1][1], frame[1][2]];
        let ew = [frame[2][0], frame[2][1], frame[2][2]];
        let p0 = [frame[3][0], frame[3][1], frame[3][2]];

        // 1. Tighten exact `[w_lo, w_hi]` from clips aligned with `+/-ew`.
        let mut w_lo = f64::NEG_INFINITY;
        let mut w_hi = f64::INFINITY;
        let mut unconsumed_clips = Vec::new();
        for c in clips.iter() {
            // A flat cap is independent of both section coordinates. A
            // near-parallel normal can still move the cap arbitrarily far
            // at a distant sketch point, so leave tilted planes for 3D.
            match c {
                ClipItem::Slab(s) if eu[s.axis] == 0.0 && ev[s.axis] == 0.0 && ew[s.axis] != 0.0 => {
                    let a = (s.lo - p0[s.axis]) / ew[s.axis];
                    let b = (s.hi - p0[s.axis]) / ew[s.axis];
                    w_lo = w_lo.max(a.min(b));
                    w_hi = w_hi.min(a.max(b));
                }
                ClipItem::HalfSpace(h) if dot3(h.normal, eu) == 0.0 && dot3(h.normal, ev) == 0.0 && dot3(h.normal, ew) != 0.0 => {
                    let d = dot3(h.normal, ew);
                    let w = (h.offset - dot3(h.normal, p0)) / d;
                    if d > 0.0 {
                        w_hi = w_hi.min(w);
                    } else {
                        w_lo = w_lo.max(w);
                    }
                }
                ClipItem::Convex(cv) => {
                    let hs = cv.halfspaces();
                    let aligned = 1usize.checked_shl(cv.abs_terms.len() as u32) == Some(hs.len())
                        && !hs.is_empty()
                        && hs.iter().all(|&(n, _)| dot3(n, eu) == 0.0 && dot3(n, ev) == 0.0 && dot3(n, ew) != 0.0);
                    if aligned {
                        for (n, off) in hs {
                            let d = dot3(n, ew);
                            let w = (off - dot3(n, p0)) / d;
                            if d > 0.0 {
                                w_hi = w_hi.min(w);
                            } else {
                                w_lo = w_lo.max(w);
                            }
                        }
                    } else {
                        unconsumed_clips.push(c.clone());
                    }
                }
                _ => unconsumed_clips.push(c.clone()),
            }
        }

        if w_lo.is_finite() && w_hi.is_finite() {
            if w_hi <= w_lo + 1e-9 {
                return Err(EvalError::Runtime("warped profile intersection with slab is empty".into()));
            }
            let body = extrude_placed_profile(&prof, &frame, w_lo, w_hi)?;
            solids.push(plain_solid(body, prof.provenance, prof.threads));
            if single_placed_only {
                *clips = unconsumed_clips;
            }
            continue;
        }

        // 2. If intersected with a finite 3D solid, bound `w` from the solid's AABB.
        if let Some(first_solid) = solids.first() {
            let (b_lo, b_hi) = first_solid.bodies.first().map(|b| w_bounds_from_body(b, &frame)).unwrap_or((-2000.0, 2000.0));
            let lo = w_lo.max(b_lo);
            let hi = w_hi.min(b_hi);
            if hi <= lo + 1e-9 {
                return Err(EvalError::Runtime("warped profile intersection with solid is empty".into()));
            }
            let body = extrude_placed_profile(&prof, &frame, lo, hi)?;
            solids.push(plain_solid(body, prof.provenance, prof.threads));
            continue;
        }

        // 3. If clipped by an oblique slab (`|dot(ew, n)| > 1e-3`), compute a safe outer `w`
        //    range from the profile's 2D bounding box and let `apply_clip_3d` trim exact caps.
        if let Some((uv_lo, uv_hi)) = profile_2d_bounds(&prof.regions) {
            let mut ob_lo = w_lo;
            let mut ob_hi = w_hi;
            for c in clips.iter() {
                if let ClipItem::Slab(s) = c {
                    let mut n = [0.0; 3];
                    n[s.axis] = 1.0;
                    let dw = dot3(ew, n);
                    if dw.abs() > 1e-3 {
                        let du = dot3(eu, n);
                        let dv = dot3(ev, n);
                        let p0n = dot3(p0, n);
                        let mut uv_min = f64::INFINITY;
                        let mut uv_max = f64::NEG_INFINITY;
                        for u in [uv_lo[0], uv_hi[0]] {
                            for v in [uv_lo[1], uv_hi[1]] {
                                let val = p0n + u * du + v * dv;
                                uv_min = uv_min.min(val);
                                uv_max = uv_max.max(val);
                            }
                        }
                        let (c_lo, c_hi) = if dw > 0.0 { ((s.lo - uv_max) / dw, (s.hi - uv_min) / dw) } else { ((s.hi - uv_min) / dw, (s.lo - uv_max) / dw) };
                        ob_lo = ob_lo.max(c_lo - 1.0);
                        ob_hi = ob_hi.min(c_hi + 1.0);
                    }
                }
            }
            if ob_lo.is_finite() && ob_hi.is_finite() && ob_hi > ob_lo + 1e-9 {
                let body = extrude_placed_profile(&prof, &frame, ob_lo, ob_hi)?;
                solids.push(plain_solid(body, prof.provenance, prof.threads));
                continue;
            }
        }

        leftover_placed.push((prof, frame));
    }

    if leftover_placed.is_empty() {
        return Ok(None);
    }

    // Pure in-plane clipping of a single PlacedProfile keeps it as a PlacedProfile.
    if leftover_placed.len() == 1 && solids.is_empty() && profiles.is_empty() && negs.is_empty() {
        let (mut prof, frame) = leftover_placed.pop().unwrap();
        if clips.is_empty() {
            return Ok(Some(Val::PlacedProfile { profile: prof, frame }));
        }
        let eu = [frame[0][0], frame[0][1], frame[0][2]];
        let ev = [frame[1][0], frame[1][1], frame[1][2]];
        let ew = [frame[2][0], frame[2][1], frame[2][2]];
        let p0 = [frame[3][0], frame[3][1], frame[3][2]];
        // A width such as |x| - w is a pair of planes. Keep the section
        // unbounded along ew only if *each* plane is independent of ew.
        let mut planes = Vec::new();
        let mut complete = true;
        for c in clips.iter() {
            match c {
                ClipItem::HalfSpace(h) => planes.push((h.normal, h.offset)),
                ClipItem::Slab(s) => {
                    let mut n = [0.0; 3];
                    n[s.axis] = 1.0;
                    planes.extend([(n, s.hi), (scale3(n, -1.0), -s.lo)]);
                }
                ClipItem::Convex(cv) => {
                    let hs = cv.halfspaces();
                    // Expansion may be capped or lose a degenerate plane.
                    if 1usize.checked_shl(cv.abs_terms.len() as u32) != Some(hs.len()) {
                        complete = false;
                        break;
                    }
                    planes.extend(hs);
                }
            }
        }
        // A half-space normal need not be unit length. Even a tiny nonzero
        // component along ew changes the section somewhere on this infinite prism.
        // Projection by dot products also requires orthogonal sketch axes.
        if complete && dot3(eu, ev) == 0.0 && planes.iter().all(|&(n, _)| dot3(n, ew) == 0.0) {
            prof.resolve_blend()?;
            // Only the cutting edge may touch the section, even for a sketch
            // drawn far from its own origin and then placed near world zero.
            let radius = profile_clip_radius(&prof.regions)?;
            for (n, d) in planes {
                let (u, v, offset) = (dot3(n, eu), dot3(n, ev), d - dot3(n, p0));
                let hr = ops::halfspace_2d_with_reach(u, v, offset, radius).map_err(EvalError::Runtime)?;
                prof.regions = ops::bool_2d(&prof.regions, &hr, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
            }
            prof.radial = None;
            prof.field = None;
            prof.thread_base = None;
            prof.exact = (false, false);
            prof.grow_limit = 0.0;
            return Ok(Some(Val::PlacedProfile { profile: prof, frame }));
        }
    }

    Ok(Some(Val::Opaque(Refusal::new(
        "max",
        "class-2-affine-warp",
        "Plane-warped 2D profile is not bounded along its extrusion axis.",
        "Intersect with a finite slab or solid along the warped profile's normal axis.",
    ))))
}

fn eval_clips_and_negs_max(clips: Vec<ClipItem>, negs: Vec<Val>) -> Result<Val, EvalError> {
    const REACH: f64 = 2000.0;
    let (mut lo, mut hi) = ([-REACH; 3], [REACH; 3]);
    let mut extra = Vec::new();
    for c in clips {
        match c {
            ClipItem::Slab(s) => {
                lo[s.axis] = lo[s.axis].max(s.lo);
                hi[s.axis] = hi[s.axis].min(s.hi);
            }
            other => extra.push(other),
        }
    }
    if (0..3).any(|k| hi[k] <= lo[k] + 1e-9) {
        return Err(EvalError::Runtime("max of clips and complements is empty".into()));
    }
    let mut acc_body = solidcore_ops::make_box(lo, [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]]).map_err(|e| EvalError::Runtime(format!("clip box: {e}")))?;
    for c in &extra {
        acc_body = apply_clip_3d(acc_body, c)?;
    }
    let (mut prov, mut threads) = (Vec::new(), Vec::new());
    for n in negs {
        let tool = match n {
            Val::Solid(ns) => {
                prov.extend(ns.provenance);
                threads.extend(ns.threads);
                single_body_owned(ns.bodies)?
            }
            Val::Profile(np) => {
                prov.extend(np.provenance.clone());
                threads.extend(np.threads.clone());
                extrude_profile(&np, 'z', lo[2] - 1.0, hi[2] + 1.0, None)?
            }
            Val::PlacedProfile { profile, frame } => {
                prov.extend(profile.provenance.clone());
                threads.extend(profile.threads.clone());
                let (w_lo, w_hi) = w_bounds_from_body(&acc_body, &frame);
                extrude_placed_profile(&profile, &frame, w_lo, w_hi)?
            }
            other => {
                return Ok(Val::Opaque(Refusal::new(
                    "max",
                    "class-2-unsupported-intersect",
                    format!("Unsupported complement of a {} in `max`", kinds(std::slice::from_ref(&other))),
                    "Export mesh via `ink mesh`.",
                )));
            }
        };
        acc_body = boolean_3d(&acc_body, &tool, BooleanOp::Subtract, "neg subtract")?.ok_or_else(|| EvalError::Runtime("max of clips and complements is empty".into()))?;
    }
    Ok(Val::Solid(plain_solid(acc_body, prov, threads)))
}

/// Intersect unit 2D half-planes `{ n_i . (cos t, sin t) <= 0 }` through the origin and return
/// the unique contiguous angular sector `(a0, a1)` (`0 < a1 - a0 <= pi`) if non-empty.
fn intersect_origin_halfplanes_sector(normals: &[[f64; 2]]) -> Option<(f64, f64)> {
    use std::f64::consts::{FRAC_PI_2, TAU};
    // Each half-plane `n . u <= 0` covers the semicircle `[atan2(ny, nx) + pi/2, + 3pi/2]`.
    // Represent active intervals modulo `TAU` starting from the first plane's semicircle.
    let n0 = normals[0];
    let mut a0 = n0[1].atan2(n0[0]) + FRAC_PI_2;
    let mut a1 = a0 + std::f64::consts::PI;
    for &[nx, ny] in &normals[1..] {
        let mut s0 = ny.atan2(nx) + FRAC_PI_2;
        // Shift s0 so [s0, s0 + pi] overlaps [a0, a1] cleanly.
        while s0 + std::f64::consts::PI <= a0 + 1e-12 {
            s0 += TAU;
        }
        while s0 >= a1 - 1e-12 {
            s0 -= TAU;
        }
        let s1 = s0 + std::f64::consts::PI;
        a0 = a0.max(s0);
        a1 = a1.min(s1);
        if a1 <= a0 + 1e-9 {
            return None;
        }
    }
    Some((a0, a1))
}
