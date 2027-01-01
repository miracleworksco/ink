//! Shape operations: extrusion of profiles, profile scaling and warps, rigid and mirrored
//! placement of values (`transform_val`), and `symmetric-*`.

use super::*;

impl DeferredBlend2D {
    fn prism(&self, a0: f64, a1: f64, cap: Option<&dyn Fn([f64; 3]) -> bool>) -> Result<Body, EvalError> {
        let ba = extrude_profile(&self.a, 'z', a0, a1, None)?;
        let bb = extrude_profile(&self.b, 'z', a0, a1, None)?;
        ops::blend_3d_bodies(ba, bb, self.bop, self.kind, self.radius, cap, true)
            .map_err(|e| EvalError::Refused(Refusal::new("blend-2d", "class-2-2d-blend-failed", e, "Reduce blend radius or export mesh via `ink mesh`.")))
    }
}

impl Profile2D {
    /// Blends are deferred to extrusion so the kernel can round or bevel only the vertical
    /// edges. When a planar operation needs the loops first, take an exact interior section
    /// of that same prism. Never use its empty placeholder regions for a cut or a fold.
    pub(super) fn resolve_blend(&mut self) -> Result<(), EvalError> {
        self.resolve_blend_with_cap(None)
    }

    pub(super) fn resolve_blend_with_cap(&mut self, cap: Option<&dyn Fn([f64; 3]) -> bool>) -> Result<(), EvalError> {
        if let Some(db) = &self.deferred_blend {
            let prism = db.prism(-1.0, 1.0, cap)?;
            self.regions = solidcore_ops::prism::plane_section_regions(&prism, &cad_values::Plane::XY, 1e-6).map_err(|e| {
                EvalError::Refused(Refusal::new(
                    "blend-2d",
                    "class-2-2d-blend-failed",
                    format!("Cannot read the blended profile as exact lines and arcs: {e}"),
                    "Draw the outline with explicit polygon corners and arcs.",
                ))
            })?;
            self.deferred_blend = None;
        }
        Ok(())
    }
}

pub(crate) fn extrude_profile(prof: &Profile2D, axis: char, a0: f64, a1: f64, round_r: Option<f64>) -> Result<Body, EvalError> {
    if let Some(db) = &prof.deferred_blend {
        if axis != 'z' && axis != 'Z' {
            return Err(EvalError::Refused(Refusal::new(
                "extrude",
                "class-2-2d-blend-axis",
                "2D blended profiles currently support Z extrusion only",
                "Export mesh via `ink mesh`.",
            )));
        }
        let blended = db.prism(a0, a1, None)?;
        if let Some(rr) = round_r {
            ops::apply_top_round(&blended, a1, rr)
                .map_err(|e| EvalError::Refused(Refusal::new("extrude-z-round", "class-2-round-failed", e, "Reduce round radius or export mesh via `ink mesh`.")))?;
        }
        return Ok(blended);
    }
    if let Some(rr) = round_r {
        ops::extrude_z_round(&prof.regions, a0, a1, rr)
            .map_err(|e| EvalError::Refused(Refusal::new("extrude-z-round", "class-2-round-failed", e, "Reduce round radius or export mesh via `ink mesh`.")))
    } else {
        ops::extrude_regions(&prof.regions, axis, a0, a1).map_err(|err| {
            if prof.provenance.iter().any(|p| p == "timing-tooth-2d") {
                EvalError::Refused(Refusal::new(
                    "timing-tooth-2d",
                    "class-2-timing",
                    format!("Cannot make a closed solid from the timing tooth profile with its root rounds: {err}"),
                    "Check the clearance at the tooth root.",
                ))
            } else {
                EvalError::Runtime(err)
            }
        })
    }
}

fn scale_profile_2d(mut p: Profile2D, k: f64) -> Result<Profile2D, EvalError> {
    if (k - 1.0).abs() <= 1e-9 {
        return Ok(p);
    }
    if let Some(mut db) = p.deferred_blend.take() {
        db.a = scale_profile_2d(db.a, k)?;
        db.b = scale_profile_2d(db.b, k)?;
        db.radius *= k;
        p.deferred_blend = Some(db);
        return Ok(p);
    }
    p.regions = ops::scale_regions(&p.regions, k);
    p.radial = p.radial.map(|r| match r {
        Radial::Circle { c, r } => Radial::Circle { c: [c[0] * k, c[1] * k], r: r * k },
        Radial::Ring { c, ri, ro } => Radial::Ring { c: [c[0] * k, c[1] * k], ri: ri * k, ro: ro * k },
    });
    p.grow_limit *= k;
    Ok(p)
}

/// Replay `(warp profile lx ly lz)` for a 2D profile: `u = lx.a . p + lx.c`, `v = ly.a . p + ly.c`.
/// Exact when `lx.a` and `ly.a` are orthogonal and equal-length (rigid or uniform scale).
pub(super) fn warp_profile_2d(mut prof: Profile2D, lx: &LinearExpr, ly: &LinearExpr) -> Result<Val, EvalError> {
    let s0 = norm3(lx.a);
    let s1 = norm3(ly.a);
    let s_max = s0.max(s1);
    if !(s0 > 1e-12 && s1 > 1e-12 && (s0 - s1).abs() <= 1e-7 * s_max) {
        return Ok(Val::Opaque(Refusal::new(
            "warp",
            "class-2-affine-warp",
            "Non-uniformly scaled or degenerate 2D profile affine warp is not replayed.",
            "Use an orthogonal rigid or uniform-scale warp, or export mesh via `ink mesh`.",
        )));
    }
    if dot3(lx.a, ly.a).abs() > 1e-7 * s0 * s1 {
        return Ok(Val::Opaque(Refusal::new(
            "warp",
            "class-2-affine-warp",
            "Sheared (non-orthogonal) 2D profile affine warp is not replayed.",
            "Use an orthogonal rigid or uniform-scale warp, or export mesh via `ink mesh`.",
        )));
    }
    let s = 0.5 * (s0 + s1);
    let eu = scale3(lx.a, 1.0 / s0);
    let ev = scale3(ly.a, 1.0 / s1);
    let ew = cross3(eu, ev);
    let k = 1.0 / s;
    prof = scale_profile_2d(prof, k)?;
    let p0 = [(-lx.c / s0) * eu[0] + (-ly.c / s1) * ev[0], (-lx.c / s0) * eu[1] + (-ly.c / s1) * ev[1], (-lx.c / s0) * eu[2] + (-ly.c / s1) * ev[2]];
    // If both warped axes remain in the XY plane, keep it as a plain 2D Profile2D.
    if eu[2] == 0.0 && ev[2] == 0.0 {
        let is_mirror = ew[2] < 0.0;
        let m: Mat4 = [[eu[0], eu[1], 0.0, 0.0], [ev[0], ev[1], 0.0, 0.0], [0.0, 0.0, if is_mirror { -1.0 } else { 1.0 }, 0.0], [p0[0], p0[1], 0.0, 1.0]];
        prof.provenance.push("warp".into());
        return transform_val(Val::Profile(prof), &m);
    }
    let frame: Mat4 = [[eu[0], eu[1], eu[2], 0.0], [ev[0], ev[1], ev[2], 0.0], [ew[0], ew[1], ew[2], 0.0], [p0[0], p0[1], p0[2], 1.0]];
    prof.provenance.push("warp".into());
    Ok(Val::PlacedProfile { profile: prof, frame })
}

pub(super) fn extrude_placed_profile(profile: &Profile2D, frame: &Mat4, w0: f64, w1: f64) -> Result<Body, EvalError> {
    let body = extrude_profile(profile, 'z', w0, w1, None)?;
    body.transform(frame).map_err(|e| EvalError::Runtime(format!("placed-profile transform: {e}")))?;
    Ok(body)
}

pub(crate) fn profile_2d_bounds(regs: &[Region2]) -> Option<([f64; 2], [f64; 2])> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut push = |x: f64, y: f64| {
        lo[0] = lo[0].min(x);
        lo[1] = lo[1].min(y);
        hi[0] = hi[0].max(x);
        hi[1] = hi[1].max(y);
    };
    for r in regs {
        for seg in &r.outer.segs {
            match *seg {
                cad_values::Seg2::Line { a, b } => {
                    push(a.x, a.y);
                    push(b.x, b.y);
                }
                cad_values::Seg2::Arc { center, radius, .. } => {
                    push(center.x - radius, center.y - radius);
                    push(center.x + radius, center.y + radius);
                }
                cad_values::Seg2::Cubic { p0, p1, p2, p3 } => {
                    for p in [p0, p1, p2, p3] {
                        push(p.x, p.y);
                    }
                }
                cad_values::Seg2::Conic { a, apex, b, .. } => {
                    for p in [a, apex, b] {
                        push(p.x, p.y);
                    }
                }
                _ => {}
            }
        }
    }
    lo[0].is_finite().then_some((lo, hi))
}

/// Only the front edge of a half-space tool may touch the section.
pub(super) fn profile_clip_radius(regs: &[Region2]) -> Result<f64, EvalError> {
    let (lo, hi) = profile_2d_bounds(regs).ok_or_else(|| EvalError::Runtime("No bounds for profile clip".into()))?;
    Ok(lo[0].abs().max(hi[0].abs()).hypot(lo[1].abs().max(hi[1].abs())) + 1.0)
}

/// A planar cutter must extend past both ends of the body it cuts.
pub(super) fn extrude_through_body(p: &Profile2D, body: &Body) -> Result<Body, EvalError> {
    let (lo, hi) = body.bounds().map_err(|e| EvalError::Runtime(format!("clip bounds: {e}")))?;
    extrude_profile(p, 'z', lo[2] - 1.0, hi[2] + 1.0, None)
}

/// Safe finite `[w_lo, w_hi]` extrusion interval covering `body`'s AABB along `frame`'s local Z.
pub(super) fn w_bounds_from_body(body: &Body, frame: &Mat4) -> (f64, f64) {
    let Ok((bmin, bmax)) = body.bounds() else {
        return (-2000.0, 2000.0);
    };
    let ew = [frame[2][0], frame[2][1], frame[2][2]];
    let p0 = [frame[3][0], frame[3][1], frame[3][2]];
    let mut w_lo = f64::INFINITY;
    let mut w_hi = f64::NEG_INFINITY;
    for ix in 0..2 {
        let x = if ix == 0 { bmin[0] } else { bmax[0] };
        for iy in 0..2 {
            let y = if iy == 0 { bmin[1] } else { bmax[1] };
            for iz in 0..2 {
                let z = if iz == 0 { bmin[2] } else { bmax[2] };
                let w = dot3([x - p0[0], y - p0[1], z - p0[2]], ew);
                w_lo = w_lo.min(w);
                w_hi = w_hi.max(w);
            }
        }
    }
    if w_lo.is_finite() && w_hi.is_finite() { (w_lo - 10.0, w_hi + 10.0) } else { (-2000.0, 2000.0) }
}

/// Project a `PlacedProfile` `(prof, src_frame)` into `dst_frame`'s `(u, v)` plane when their
/// extrusion axes are parallel. Even a small tilt diverges along an infinite prism.
pub(super) fn project_placed_profile_into(prof: &Profile2D, src_frame: &Mat4, dst_frame: &Mat4) -> Option<Profile2D> {
    if prof.deferred_blend.is_some() {
        return None;
    }
    let src_eu = [src_frame[0][0], src_frame[0][1], src_frame[0][2]];
    let src_ev = [src_frame[1][0], src_frame[1][1], src_frame[1][2]];
    let src_ew = [src_frame[2][0], src_frame[2][1], src_frame[2][2]];
    let src_p0 = [src_frame[3][0], src_frame[3][1], src_frame[3][2]];

    let dst_eu = [dst_frame[0][0], dst_frame[0][1], dst_frame[0][2]];
    let dst_ev = [dst_frame[1][0], dst_frame[1][1], dst_frame[1][2]];
    let dst_ew = [dst_frame[2][0], dst_frame[2][1], dst_frame[2][2]];
    let dst_p0 = [dst_frame[3][0], dst_frame[3][1], dst_frame[3][2]];

    if cross3(src_ew, dst_ew) != [0.0; 3] {
        return None;
    }
    let m00 = dot3(src_eu, dst_eu);
    let m01 = dot3(src_eu, dst_ev);
    let m10 = dot3(src_ev, dst_eu);
    let m11 = dot3(src_ev, dst_ev);
    let dp = [src_p0[0] - dst_p0[0], src_p0[1] - dst_p0[1], src_p0[2] - dst_p0[2]];
    let tx = dot3(dp, dst_eu);
    let ty = dot3(dp, dst_ev);
    let is_mirror = m00 * m11 - m01 * m10 < 0.0;
    let rot = m01.atan2(m00);
    let mut out = prof.clone();
    out.regions = ops::transform_regions(&prof.regions, |pt| cad_values::Vec2::new(m00 * pt.x + m10 * pt.y + tx, m01 * pt.x + m11 * pt.y + ty), rot, is_mirror);
    Some(out)
}

/// Preserve Z-prism metadata across upright transforms (XY rotation/mirror/uniform scale + Z scale/translate).
fn transform_prism(p: &(Vec<Region2>, f64, f64), mat: &Mat4) -> Option<Rc<(Vec<Region2>, f64, f64)>> {
    // Any XY/Z coupling changes the section or cap height, however small the angle.
    if mat[0][2] != 0.0 || mat[1][2] != 0.0 || mat[2][0] != 0.0 || mat[2][1] != 0.0 || mat[2][2].abs() <= 1e-12 {
        return None;
    }
    let (m00, m01, m10, m11) = (mat[0][0], mat[0][1], mat[1][0], mat[1][1]);
    let sx = m00.hypot(m01);
    let sy = m10.hypot(m11);
    if sx <= 1e-12 || (sx - sy).abs() > 1e-9 * sx.max(1.0) || (m00 * m10 + m01 * m11).abs() > 1e-9 * sx * sy {
        return None;
    }
    let (tx, ty, tz) = (mat[3][0], mat[3][1], mat[3][2]);
    let rot = m01.atan2(m00);
    let is_mirror = m00 * m11 - m01 * m10 < 0.0;
    let regs = ops::transform_regions_scaled(&p.0, |pt| cad_values::Vec2::new(m00 * pt.x + m10 * pt.y + tx, m01 * pt.x + m11 * pt.y + ty), rot, is_mirror, sx);
    let za = mat[2][2] * p.1 + tz;
    let zb = mat[2][2] * p.2 + tz;
    Some(Rc::new((regs, za.min(zb), za.max(zb))))
}

pub(super) fn transform_val(val: Val, mat: &Mat4) -> Result<Val, EvalError> {
    match val {
        Val::Opaque(mut r) => {
            r.subset_of = None;
            Ok(Val::Opaque(r))
        }
        Val::Solid(mut s) => {
            let det = mat[0][0] * (mat[1][1] * mat[2][2] - mat[1][2] * mat[2][1]) - mat[0][1] * (mat[1][0] * mat[2][2] - mat[1][2] * mat[2][0])
                + mat[0][2] * (mat[1][0] * mat[2][1] - mat[1][1] * mat[2][0]);
            // For a Z-prism under a reflection (`det < 0`, e.g. `mirror-*` or `(warp ... x z y)`),
            // mirror the 2D profile cleanly and apply the equivalent proper rotation (`det > 0`),
            // avoiding SolidCore's reflection path that leaves degenerate cylinder/ellipse NURBS.
            if det < 0.0
                && s.bodies.len() == 1
                && let Some(prism) = &s.prism
                && let Ok(mirror_y) = ops::mat_mirror_axis(1)
            {
                let mirrored_regs = ops::transform_regions(&prism.0, |pt| cad_values::Vec2::new(pt.x, -pt.y), 0.0, true);
                let body = ops::extrude_regions(&mirrored_regs, 'z', prism.1, prism.2).map_err(EvalError::Runtime)?;
                let proper = ops::mat_mul(&mirror_y, mat);
                body.transform(&proper).map_err(|e| EvalError::Runtime(format!("transform: {e}")))?;
                s.bodies = vec![Rc::new(body)];
            } else {
                let mut new_bodies = Vec::with_capacity(s.bodies.len());
                for b in s.bodies {
                    let body = take_body(b)?;
                    body.transform(mat).map_err(|e| EvalError::Runtime(format!("transform: {e}")))?;
                    new_bodies.push(Rc::new(body));
                }
                s.bodies = new_bodies;
            }
            s.prism = s.prism.and_then(|p| transform_prism(&p, mat));
            s.made = s.made.filter(|_| det > 0.0 && crate::step_io::is_rigid_isometry(mat)).map(|m| Rc::new((m.0.clone(), ops::mat_mul(&m.1, mat))));
            s.disc_z = None;
            s.torus_z = None;
            s.diff = None;
            s.covers = vec![next_solid_id()];
            Ok(Val::Solid(s))
        }
        Val::Profile(profile) if mat[0][2] != 0.0 || mat[1][2] != 0.0 => {
            // A tilted profile is an infinite prism in its own frame. Projecting
            // its outline into XY would flatten a cross-drill turned by 90°.
            let frame = ops::mat_translate(0.0, 0.0, 0.0);
            transform_val(Val::PlacedProfile { profile, frame }, mat)
        }
        Val::Profile(mut p) => {
            let sx = mat[0][0].hypot(mat[0][1]);
            if let Some(mut db) = p.deferred_blend.take() {
                let na = match transform_val(Val::Profile(db.a), mat)? {
                    Val::Profile(na) => na,
                    _ => unreachable!(),
                };
                let nb = match transform_val(Val::Profile(db.b), mat)? {
                    Val::Profile(nb) => nb,
                    _ => unreachable!(),
                };
                db.radius *= sx;
                db.a = na;
                db.b = nb;
                p.deferred_blend = Some(db);
                return Ok(Val::Profile(p));
            }
            // Extract 2D affine part from XY plane of mat
            let planar = mat[0][2].abs() < 1e-12 && mat[1][2].abs() < 1e-12 && mat[2][0].abs() < 1e-12 && mat[2][1].abs() < 1e-12;
            p.radial = p.radial.filter(|_| planar).map(|r| r.moved(mat, sx));
            p.grow_limit = if planar { p.grow_limit * sx } else { 0.0 };
            if (sx - 1.0).abs() > 1e-6 {
                // A rescaled outline cannot stand in for a primitive's rim distances.
                p.provenance.push("scale".into());
            }
            let rot = mat[0][1].atan2(mat[0][0]);
            p.regions = ops::transform_regions_scaled(
                &p.regions,
                |pt| {
                    let q = ops::apply_point(mat, [pt.x, pt.y, 0.0]);
                    cad_values::Vec2::new(q[0], q[1])
                },
                rot,
                // A mirror in z preserves XY winding. A half-turn about x reverses it.
                mat[0][0] * mat[1][1] - mat[0][1] * mat[1][0] < 0.0,
                sx,
            );
            Ok(Val::Profile(p))
        }
        Val::PlacedProfile { profile, frame } => {
            let eu_raw = ops::apply_dir(mat, [frame[0][0], frame[0][1], frame[0][2]]);
            let ev_raw = ops::apply_dir(mat, [frame[1][0], frame[1][1], frame[1][2]]);
            let s0 = norm3(eu_raw);
            let s1 = norm3(ev_raw);
            if !(s0 > 1e-12 && s1 > 1e-12 && (s0 - s1).abs() <= 1e-7 * s0.max(s1)) {
                return Ok(Val::Opaque(Refusal::new(
                    "transform",
                    "class-2-affine-warp",
                    "Non-uniformly scaling a plane-warped 2D profile is not replayed.",
                    "Export mesh via `ink mesh`.",
                )));
            }
            let eu = scale3(eu_raw, 1.0 / s0);
            let ev = scale3(ev_raw, 1.0 / s1);
            // `cross(eu, ev)` stays right-handed even under reflections (an infinite prism is
            // invariant under flipping its extrusion direction `ew`).
            let ew = cross3(eu, ev);
            let p0 = ops::apply_point(mat, [frame[3][0], frame[3][1], frame[3][2]]);
            let scaled_prof = scale_profile_2d(profile, 0.5 * (s0 + s1))?;
            Ok(Val::PlacedProfile { profile: scaled_prof, frame: [[eu[0], eu[1], eu[2], 0.0], [ev[0], ev[1], ev[2], 0.0], [ew[0], ew[1], ew[2], 0.0], [p0[0], p0[1], p0[2], 1.0]] })
        }
        Val::Slab(sl) => {
            let mut n = [0.0; 3];
            n[sl.axis] = 1.0;
            let clips = vec![ClipItem::HalfSpace(HalfSpaceVal { normal: n, offset: sl.hi }), ClipItem::HalfSpace(HalfSpaceVal { normal: [-n[0], -n[1], -n[2]], offset: -sl.lo })];
            transform_val(Val::Clip(clips), mat)
        }
        Val::HalfSpace(hs) => {
            // Transform n·p - d itself. The point d·n lies on the plane
            // only for unit normals, which Ink's half-space does not require.
            let plane = linear_through(&LinearExpr { a: hs.normal, c: -hs.offset }, mat)?;
            Ok(Val::HalfSpace(HalfSpaceVal { normal: plane.a, offset: -plane.c }))
        }
        Val::Clip(items) => {
            let mut out = Vec::new();
            for it in items {
                match it {
                    ClipItem::Slab(sl) => {
                        if let Val::Clip(cs) = transform_val(Val::Slab(sl), mat)? {
                            out.extend(cs);
                        }
                    }
                    ClipItem::HalfSpace(hs) => {
                        if let Val::HalfSpace(nh) = transform_val(Val::HalfSpace(hs), mat)? {
                            out.push(ClipItem::HalfSpace(nh));
                        }
                    }
                    ClipItem::Convex(cv) => {
                        for (n, o) in cv.halfspaces() {
                            if let Val::HalfSpace(nh) = transform_val(Val::HalfSpace(HalfSpaceVal { normal: n, offset: o }), mat)? {
                                out.push(ClipItem::HalfSpace(nh));
                            }
                        }
                    }
                }
            }
            Ok(Val::Clip(out))
        }
        // Ink warps every component, including evaluation points used by distance fields.
        Val::Vec(v) => v.into_iter().map(|x| transform_val(x, mat)).collect::<Result<_, _>>().map(Val::Vec),
        // A field moves with its shape: f(p) becomes f(p · M⁻¹).
        Val::Linear(l) => Ok(Val::Linear(linear_through(&l, mat)?)),
        Val::Convex(cv) => Ok(Val::Convex(ConvexLinearExpr {
            abs_terms: cv.abs_terms.iter().map(|(w, t)| Ok((*w, linear_through(t, mat)?))).collect::<Result<_, EvalError>>()?,
            linear: linear_through(&cv.linear, mat)?,
        })),
        Val::Neg(inner) => Ok(Val::Neg(Box::new(transform_val(*inner, mat)?))),
        v @ (Val::Field(_) | Val::DistCircle2D { .. }) => {
            let Some(f) = Field::of(&v) else { unreachable!() };
            match f.placed(mat) {
                Some(f) => Ok(f.into_val()),
                None => {
                    Ok(Val::Opaque(Refusal::new("transform", "class-2-field-transform", "a cone field moved by a scaling or shear is not replayed", "Export mesh via `ink mesh`.")))
                }
            }
        }
        Val::Region(r) => match r.placed(mat) {
            Some(r) => Ok(Val::Region(r)),
            None => Ok(Val::Opaque(Refusal::new(
                "transform",
                "class-2-field-transform",
                "an unbounded region moved by a scaling or shear is not replayed",
                "Export mesh via `ink mesh`.",
            ))),
        },
        v @ (Val::Clamped(_) | Val::SegOffset(_) | Val::DistSeg2D { .. } | Val::Stepped(_) | Val::Wire(_)) => Ok(Val::Opaque(Refusal::new(
            "transform",
            "class-2-field-transform",
            format!("moving a {} is not replayed", kinds(std::slice::from_ref(&v))),
            "Export mesh via `ink mesh`.",
        ))),
        other => Ok(other),
    }
}

/// The linear field `l` carried by the affine map `mat` (row vectors, `world = local · mat`).
fn linear_through(l: &LinearExpr, mat: &Mat4) -> Result<LinearExpr, EvalError> {
    let inv = ops::mat_inverse(mat).map_err(EvalError::Runtime)?;
    let mut a = [0.0; 3];
    for (j, aj) in a.iter_mut().enumerate() {
        *aj = (0..3).map(|i| inv[j][i] * l.a[i]).sum();
    }
    let c = l.c + (0..3).map(|i| inv[3][i] * l.a[i]).sum::<f64>();
    Ok(LinearExpr { a, c })
}

pub(super) fn symmetric_val(val: Val, axis: usize) -> Result<Val, EvalError> {
    // `(warp f |x| y z)` reads f only at x >= 0: the union with the mirror image is that for a
    // shape known to lie at x >= 0 (as authored); any other (one crossing the plane, a grown
    // level set) is cut there first.
    let kept_side = level() == 0.0 && axis_extent(&val, axis).is_some_and(|(lo, _)| lo >= -1e-9);
    let val = if !kept_side {
        let mut n = [0.0; 3];
        n[axis] = -1.0;
        let half = LEVEL.with(|c| c.replace(0.0));
        let clipped = eval_max(vec![val, Val::HalfSpace(HalfSpaceVal { normal: n, offset: 0.0 })]);
        LEVEL.with(|c| c.set(half));
        clipped?
    } else {
        val
    };
    let m = ops::mat_mirror_axis(axis).map_err(EvalError::Runtime)?;
    let mirrored = transform_val(val.clone(), &m)?;
    let mut res = eval_min(vec![val, mirrored])?;
    let tag = match axis {
        0 => "symmetric-x",
        1 => "symmetric-y",
        _ => "symmetric-z",
    };
    match &mut res {
        Val::Solid(s) => s.provenance.push(tag.into()),
        Val::Profile(p) => p.provenance.push(tag.into()),
        _ => {}
    }
    Ok(res)
}

#[test]
fn tall_prism_keeps_reversed_caps_but_never_a_tilt() {
    let prism = (ops::rect_2d(2.0, 3.0).unwrap(), -2.0, 1e12);
    let mut m = ops::mat_translate(0.0, 0.0, 7.0);
    m[2][2] = -1.0;
    let p = transform_prism(&prism, &m).unwrap();
    assert_eq!((p.1, p.2), (7.0 - 1e12, 9.0));
    m[2][0] = 5e-13;
    m[0][2] = 5e-13;
    assert!(transform_prism(&prism, &m).is_none());
    let profile = Profile2D { regions: prism.0, ..Default::default() };
    let lx = LinearExpr { a: [1.0, 0.0, 5e-13], c: 0.0 };
    let ly = LinearExpr { a: [0.0, 1.0, 0.0], c: 0.0 };
    assert!(matches!(warp_profile_2d(profile.clone(), &lx, &ly), Ok(Val::PlacedProfile { .. })));
    assert!(matches!(transform_val(Val::Profile(profile), &m), Ok(Val::PlacedProfile { .. })));
}
