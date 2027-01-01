//! 2D profiles (including `opening-2d`), helical-thread substitution, frames, 3D primitives,
//! extrusions and revolves.

use super::*;

impl Profile2D {
    /// Both `circle-2d` and a radius subtracted from `len2` give the same profile.
    pub(super) fn circle(c: [f64; 2], r: f64) -> Result<Self, EvalError> {
        let mut regions = ops::circle_2d(r).map_err(EvalError::Runtime)?;
        if c != [0.0; 2] {
            regions = ops::transform_regions(&regions, |p| cad_values::Vec2::new(p.x + c[0], p.y + c[1]), 0.0, false);
        }
        Ok(Self { exact: (true, true), radial: Some(Radial::Circle { c, r }), grow_limit: f64::INFINITY, regions, provenance: vec!["circle-2d".into()], ..Default::default() })
    }
}

/// Some generators sample every quarter of a rounded rectangle uniformly.
/// Only fit a complete outline: match every vertex in order and account
/// for both coordinate rounding and the sagitta between samples. The
/// written part still has to pass fitted verification against the polygon.
fn sampled_round_rect(verts: &[(f64, f64, f64)]) -> Option<Vec<Region2>> {
    use cad_values::{Seg2, Vec2};
    let n = verts.len();
    if n < 16 || !n.is_multiple_of(4) || verts.iter().any(|v| v.2 != 0.) {
        return None;
    }
    let steps = n / 4 - 1;
    let pts = class2::ccw(&verts.iter().map(|&(x, y, _)| [x, y]).collect::<Vec<_>>());
    if pts.len() != n {
        return None;
    }
    let lo = pts.iter().fold([f64::INFINITY; 2], |a, b| [a[0].min(b[0]), a[1].min(b[1])]);
    let hi = pts.iter().fold([f64::NEG_INFINITY; 2], |a, b| [a[0].max(b[0]), a[1].max(b[1])]);
    let first = (0..n).find(|&i| pts[i][1] == lo[1] && pts[(i + 1) % n][1] == lo[1])?;
    let r = pts[first][0] - lo[0];
    let angle = PI / (2. * steps as f64);
    let rounding = 1e-6;
    if !(r > 0. && r * (1. - (angle / 2.).cos()) + rounding <= crate::verify::FREEFORM_TOL_MM) {
        return None;
    }
    let rect = ops::rounded_rect_2d(hi[0] - lo[0], hi[1] - lo[1], r).ok()?;
    let rect = ops::transform_regions(&rect, |p| Vec2::new(p.x + (lo[0] + hi[0]) / 2., p.y + (lo[1] + hi[1]) / 2.), 0., false);
    let segs = &rect[0].outer.segs;
    if segs.len() != 8 {
        return None;
    }
    for corner in 0..4 {
        let Seg2::Arc { center, start, .. } = segs[2 * corner + 1] else { return None };
        for j in 0..=steps {
            let [x, y] = pts[(first + 1 + corner * (steps + 1) + j) % n];
            let (s, c) = (start + angle * j as f64).sin_cos();
            if !((x - center.x - r * c).hypot(y - center.y - r * s) <= rounding) {
                return None;
            }
        }
    }
    Some(rect)
}

impl InkEvaluator {
    /// `(opening-2d f r [h])` of a straight-edged profile: exactly its convex corners rounded to
    /// r (see `rounding`), recorded so the export is certified against Ink's exact rounds.
    pub(super) fn opening_2d(&mut self, form: &SExpr, args: &[Val], cur_file: &Path) -> Val {
        if let Some(r) = args.iter().find_map(|v| match v {
            Val::Opaque(r) => Some(r.clone()),
            _ => None,
        }) {
            return Val::Opaque(r);
        }
        let refuse = |msg: String| {
            Val::Opaque(Refusal::new("opening-2d", "class-2-opening", msg, "Write the outline as a polygon with rounded corners `(vec u v 0 r)`, or export mesh via `ink mesh`."))
        };
        let (Some(f), Some(Val::Num(r, _))) = (args.first(), args.get(1)) else {
            return refuse("opening-2d expects (opening-2d profile r [cell])".into());
        };
        let Val::Profile(p) = f else {
            return refuse(format!("opening-2d of {f:?} is not replayed: only of a 2D profile"));
        };
        if *r <= 0.0 {
            return f.clone();
        }
        if p.deferred_blend.is_some() {
            return refuse("opening-2d of a blended profile is not replayed".into());
        }
        let straight = p.regions.iter().all(|reg| reg.loops().all(|lp| rounding::loop_corners(lp).is_some()));
        if !straight {
            // Lines and arcs: the opening's arcs are built and written as bulge polygons.
            let o = match crate::opening::opening_2d(&p.regions, *r) {
                Ok(o) => o,
                Err(e) => return refuse(e),
            };
            let cell = match args.get(2) {
                Some(Val::Num(h, _)) => *h,
                _ => match profile_2d_bounds(&o.regions) {
                    Some((lo, hi)) => rounding::ink_opening_cell(hi[0] - lo[0], hi[1] - lo[1], *r),
                    None => return refuse("opening-2d of an empty profile".into()),
                },
            };
            let ink_tol_mm = crate::opening::sampled_tolerance(cell, *r, &o.regions);
            self.openings.push(OpeningCall { file: cur_file.to_path_buf(), form: form.clone(), exact_ink: o.ink, ink_tol_mm });
            let mut provenance = p.provenance.clone();
            provenance.push("opening-2d".into());
            return Val::Profile(Profile2D { regions: o.regions, provenance, threads: p.threads.clone(), ..Default::default() });
        }
        let o = match rounding::opening_2d(&p.regions, *r) {
            Ok(o) => o,
            Err(e) => return refuse(e),
        };
        let cell = match args.get(2) {
            Some(Val::Num(h, _)) => *h,
            _ => {
                let pts = o.corners.iter().flatten().flatten().map(|c| c.p);
                let (lo, hi) = pts.fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), q| ([lo[0].min(q[0]), lo[1].min(q[1])], [hi[0].max(q[0]), hi[1].max(q[1])]));
                rounding::ink_opening_cell(hi[0] - lo[0], hi[1] - lo[1], *r)
            }
        };
        self.openings.push(OpeningCall {
            file: cur_file.to_path_buf(),
            form: form.clone(),
            exact_ink: rounding::ink_rounded_polygons(&o.corners),
            ink_tol_mm: crate::opening::sampled_tolerance(cell, *r, &o.regions),
        });
        let mut provenance = p.provenance.clone();
        provenance.push("opening-2d".into());
        Val::Profile(Profile2D { regions: o.regions, provenance, threads: p.threads.clone(), ..Default::default() })
    }

    /// 2D profiles, threads, frames, 3D primitives, extrusions and revolves; any other name
    /// goes on to `eval_shape_op`.
    pub(super) fn eval_primitive(&mut self, name: &str, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        // A raw arc level determines one outline. A round or bevel needs
        // every intermediate level, even after a union or extrusion.
        if matches!(name, "extrude-z-round" | "extrude-z-chamfer" | "extrude-z-chamfer-ends" | "fillet-union" | "fillet-intersect" | "chamfer-union" | "chamfer-intersect")
            && args.iter().any(|a| {
                let provenance = match a {
                    Val::Profile(p) | Val::PlacedProfile { profile: p, .. } => &p.provenance,
                    Val::Solid(s) => &s.provenance,
                    _ => return false,
                };
                provenance.iter().any(|op| op == "arc-polygon@offset")
            })
        {
            return Ok(Val::Opaque(Refusal::new(
                name,
                "class-2-blend-distance",
                "A shifted arc polygon cannot supply a blend's setback distances.",
                "Draw the transition explicitly or export mesh via `ink mesh`.",
            )));
        }
        match name {
            // ---------------- 2D Profiles ----------------
            "circle-2d" => Ok(Val::Profile(Profile2D::circle([0.0; 2], as_num(&args[0])?)?)),
            "rect-2d" | "rounded-rect-2d" => {
                let rounded = name == "rounded-rect-2d";
                if !rounded && let Some(v) = crate::region::tapered_rect(args.first(), args.get(1)) {
                    return Ok(v);
                }
                let (sx, sy) = (as_num(&args[0])?, as_num(&args[1])?);
                let r = if rounded { as_num(&args[2])? } else { 0. };
                if rounded && r > 0.5 * sx.min(sy) + 1e-9 {
                    return Ok(Val::Opaque(Refusal::new(
                        "rounded-rect-2d",
                        "class-2-oversized-rounded-rect",
                        format!("rounded-rect-2d radius {r} exceeds min(sx, sy)/2 = {}", 0.5 * sx.min(sy)),
                        "Keep r <= min(sx, sy)/2 or export mesh via `ink mesh`.",
                    )));
                }
                let regs = if rounded { ops::rounded_rect_2d(sx, sy, r) } else { ops::rect_2d(sx, sy) }.map_err(EvalError::Runtime)?;
                let field = Some(Rc::new((Field::outline(Outline::RoundedRect { c: [0.0; 2], half: [0.5 * sx, 0.5 * sy], r }), regs.clone())));
                Ok(Val::Profile(Profile2D { exact: (true, true), grow_limit: f64::INFINITY, regions: regs, provenance: vec![name.into()], field, ..Default::default() }))
            }
            "ring-2d" => {
                let (ri, ro) = (as_num(&args[0])?, as_num(&args[1])?);
                let regs = ops::ring_2d(ri, ro).map_err(EvalError::Runtime)?;
                Ok(Val::Profile(Profile2D {
                    // With no hole it is a disc, whose field still falls to 0 at the middle.
                    exact: (true, ri > 0.0),
                    radial: (ri > 0.0).then_some(Radial::Ring { c: [0.0, 0.0], ri, ro }),
                    grow_limit: ri,
                    regions: regs,
                    provenance: vec!["ring-2d".into()],
                    ..Default::default()
                }))
            }
            "hexagon-2d" => {
                let regs = ops::hexagon_2d(as_num(&args[0])?).map_err(EvalError::Runtime)?;
                Ok(Val::Profile(Profile2D { exact: (true, true), grow_limit: f64::INFINITY, regions: regs, provenance: vec!["hexagon-2d".into()], ..Default::default() }))
            }
            "polygon" => {
                if args.len() != 1 && args.len() != 4 {
                    return Err(EvalError::Runtime("polygon expects 1 argument `(polygon pts)` or 4 arguments `(polygon pts drafts z0 z1)`".into()));
                }
                let Val::Vec(pts) = &args[0] else {
                    return Err(EvalError::Runtime("polygon expects vec of points".into()));
                };
                let mut verts = Vec::with_capacity(pts.len());
                let mut rounds = Vec::with_capacity(pts.len());
                for p in pts {
                    let Val::Vec(coords) = p else {
                        return Err(EvalError::Runtime("polygon vertex must be vec".into()));
                    };
                    let x = as_num(&coords[0])?;
                    let y = as_num(&coords[1])?;
                    let bulge = coords.get(2).map(as_num).transpose()?.unwrap_or(0.0);
                    rounds.push(coords.get(3).map(as_num).transpose()?.unwrap_or(0.0));
                    verts.push((x, y, bulge));
                }
                if rounds.iter().any(|r| *r != 0.0) {
                    // Rounded corners of a straight-edged polygon: each the arc tangent to its edges.
                    if args.len() != 1 || verts.iter().any(|v| v.2 != 0.0) {
                        return Ok(Val::Opaque(Refusal::new(
                            "polygon",
                            "class-2-polygon-corner-round",
                            "Corner rounds `(vec u v b r)` are replayed in an undrafted straight-edged `polygon` only, not beside bulge arcs or drafted.",
                            "Replace rounded corners with explicit bulge arcs or export mesh via `ink mesh`.",
                        )));
                    }
                    let mut corners: Vec<rounding::Corner> = verts.iter().zip(&rounds).map(|(v, r)| rounding::Corner { p: [v.0, v.1], r: *r }).collect();
                    let area2: f64 = (0..corners.len())
                        .map(|i| {
                            let (a, b) = (corners[i].p, corners[(i + 1) % corners.len()].p);
                            a[0] * b[1] - b[0] * a[1]
                        })
                        .sum();
                    if area2 < 0.0 {
                        corners.reverse();
                    }
                    return Ok(match rounding::round_loop(&corners) {
                        Ok(outer) => Val::Profile(Profile2D { regions: vec![Region2 { outer, holes: vec![] }], provenance: vec!["polygon".into()], ..Default::default() }),
                        Err(e) => Val::Opaque(Refusal::new(
                            "polygon",
                            "class-2-polygon-corner-round",
                            format!("polygon corner rounds do not fit: {e}"),
                            "Use smaller rounds or export mesh via `ink mesh`.",
                        )),
                    });
                }
                if args.len() == 4 {
                    let drafts: Vec<f64> = match &args[1] {
                        Val::Vec(ds) => ds.iter().map(as_num).collect::<Result<Vec<_>, _>>()?,
                        other => vec![as_num(other)?; verts.len()],
                    };
                    let z0 = as_num(&args[2])?;
                    let z1 = as_num(&args[3])?;
                    if drafts.iter().all(|d| d.abs() < 1e-12) {
                        let regs = ops::polygon_2d(&verts).map_err(EvalError::Runtime)?;
                        return Ok(Val::Profile(Profile2D {
                            exact: (false, polygon_convex_straight(&verts)),
                            regions: regs,
                            provenance: vec!["polygon".into()],
                            ..Default::default()
                        }));
                    }
                    match ops::drafted_polygon_3d(&verts, &drafts, z0, z1).map_err(EvalError::Runtime)? {
                        Some(body) => return Ok(SolidVal::prim(body, "polygon-drafted")),
                        None => {
                            return Ok(Val::Opaque(Refusal::new(
                                "polygon",
                                "class-2-drafted-polygon",
                                "This drafted `(polygon pts drafts z0 z1)` (non-convex or mixed line/arc draft) has walls STEP export does not build.",
                                "Use a circular or convex drafted polygon, or export mesh via `ink mesh`.",
                            )));
                        }
                    }
                }
                if self.freeform
                    && level() == 0.
                    && let Some(regions) = sampled_round_rect(&verts)
                {
                    return Ok(Val::Profile(Profile2D { regions, provenance: vec!["polygon".into(), "freeform".into()], ..Default::default() }));
                }
                let regs = ops::polygon_2d(&verts).map_err(EvalError::Runtime)?;
                let convex = polygon_convex_straight(&verts);
                let field = convex.then(|| Rc::new((convex_polygon_field(&verts), regs.clone())));
                Ok(Val::Profile(Profile2D { exact: (false, convex), regions: regs, provenance: vec!["polygon".into()], field, ..Default::default() }))
            }

            // ---------------- Helical Threads (--threads refuse|tap-drill|nominal) ----------------
            "thread-iso" => {
                let d = as_num(&args[0])?;
                let pitch = as_num(&args[1])?;
                match self.thread_mode.as_str() {
                    "refuse" => Ok(Val::Opaque(Refusal::new(
                        "thread-iso",
                        "class-2-helical-thread",
                        format!(
                            "Helical `thread-iso` (M{d}x{pitch}) has no exact analytic B-rep. \
                             Re-run with `--threads tap-drill` (ISO 68-1 minor bore) or `--threads nominal` (major cylinder)."
                        ),
                        "Pass `--threads tap-drill` or `--threads nominal`, or export mesh via `ink mesh`.",
                    ))),
                    "tap-drill" | "nominal" => self.thread_profile("thread-iso", d, pitch, 1.0825318, None, cur_file),
                    other => Err(EvalError::Runtime(format!("unknown thread mode {other}"))),
                }
            }

            // ---------------- Frames ----------------
            "right-handed" => {
                let [Val::Frame(m)] = args.as_slice() else {
                    return Err(EvalError::Runtime("right-handed expects (right-handed FRAME)".into()));
                };
                Ok(Val::Frame(right_handed_frame(m)?))
            }
            "face-at" => {
                let (Some(Val::Frame(dir)), 4) = (args.first(), args.len()) else {
                    return Err(EvalError::Runtime("face-at expects (face-at DIR px py pz)".into()));
                };
                let t = ops::mat_translate(as_num(&args[1])?, as_num(&args[2])?, as_num(&args[3])?);
                Ok(Val::Frame(ops::mat_mul(dir, &t)))
            }

            // ---------------- 3D Primitives ----------------
            "box-bounds" => {
                if args.len() != 6 {
                    return Err(EvalError::Runtime("box-bounds expects (box-bounds x0 x1 y0 y1 z0 z1)".into()));
                }
                let mut lo = [0.0; 3];
                let mut hi = [0.0; 3];
                for k in 0..3 {
                    let a = as_num(&args[2 * k])?;
                    let b = as_num(&args[2 * k + 1])?;
                    lo[k] = a.min(b);
                    hi[k] = a.max(b);
                }
                let b = ops::prim_box(hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]).map_err(EvalError::Runtime)?;
                let cx = 0.5 * (lo[0] + hi[0]);
                let cy = 0.5 * (lo[1] + hi[1]);
                let c = ops::mat_translate(cx, cy, 0.5 * (lo[2] + hi[2]));
                b.transform(&c).map_err(|e| EvalError::Runtime(e.to_string()))?;
                let regs =
                    ops::transform_regions(&ops::rect_2d(hi[0] - lo[0], hi[1] - lo[1]).map_err(EvalError::Runtime)?, |p| cad_values::Vec2::new(p.x + cx, p.y + cy), 0.0, false);
                Ok(SolidVal::prism(b, name, regs, lo[2], hi[2]))
            }
            "box" => {
                let size = [as_num(&args[0])?, as_num(&args[1])?, as_num(&args[2])?];
                // A box with a side of 0 has no inside (`(box 0 0 0)`, a part's "nothing" in an
                // `if`): empty, as a union or a subtraction's tool reads it.
                if size.iter().any(|&s| s <= 0.0) {
                    return Ok(Val::Opaque(Refusal::new(
                        "box",
                        OFFSET_GONE,
                        format!("a box of size {} x {} x {} has no inside", size[0], size[1], size[2]),
                        "Give the box positive sides, or leave it out.",
                    )));
                }
                let b = ops::prim_box(size[0], size[1], size[2]).map_err(EvalError::Runtime)?;
                let regs = ops::rect_2d(size[0], size[1]).map_err(EvalError::Runtime)?;
                Ok(SolidVal::prism(b, name, regs, -0.5 * size[2], 0.5 * size[2]))
            }
            "rounded-box" => {
                let b = ops::prim_rounded_box(as_num(&args[0])?, as_num(&args[1])?, as_num(&args[2])?, as_num(&args[3])?).map_err(EvalError::Runtime)?;
                Ok(SolidVal::prim(b, "rounded-box"))
            }
            "sphere" => {
                let b = ops::prim_sphere(as_num(&args[0])?).map_err(EvalError::Runtime)?;
                Ok(SolidVal::prim(b, "sphere"))
            }
            "cylinder-x" | "cylinder-y" => {
                let ax = name.chars().last().unwrap();
                let b = ops::prim_cylinder(ax, as_num(&args[0])?, as_num(&args[1])?).map_err(EvalError::Runtime)?;
                Ok(SolidVal::prim(b, name))
            }
            "cylinder-z" => {
                let (r, h) = (as_num(&args[0])?, as_num(&args[1])?);
                let b = ops::prim_cylinder('z', r, h).map_err(EvalError::Runtime)?;
                let regs = ops::circle_2d(r).map_err(EvalError::Runtime)?;
                Ok(SolidVal::prism(b, name, regs, -0.5 * h, 0.5 * h))
            }
            "cone-z" => {
                let b = ops::prim_cone_z(as_num(&args[0])?, as_num(&args[1])?, as_num(&args[2])?, as_num(&args[3])?).map_err(EvalError::Runtime)?;
                Ok(SolidVal::prim(b, "cone-z"))
            }
            "torus-z" => {
                let (major, minor) = (as_num(&args[0])?, as_num(&args[1])?);
                let b = ops::prim_torus_z(major, minor).map_err(EvalError::Runtime)?;
                let mut sv = SolidVal::single(b, vec!["torus-z".into()], vec![]);
                sv.torus_z = Some((major, minor));
                Ok(Val::Solid(sv))
            }
            "capsule-z" => {
                // std: from (0 0 0) to (0 0 h).
                let b = class2::capsule_z(as_num(&args[0])?, as_num(&args[1])?).map_err(EvalError::Runtime)?;
                Ok(SolidVal::prim(b, "capsule-z"))
            }
            "slab-x" | "slab-y" | "slab-z" => {
                let axis = Axis::suffix(name) as usize;
                Ok(Val::Slab(SlabVal { axis, lo: as_num(&args[0])?, hi: as_num(&args[1])? }))
            }
            "half-space" => Ok(Val::HalfSpace(HalfSpaceVal { normal: [as_num(&args[0])?, as_num(&args[1])?, as_num(&args[2])?], offset: as_num(&args[3])? })),

            // ---------------- Extrusions & Revolve ----------------
            "extrude-x" | "extrude-y" | "extrude-z" => {
                let ax = name.chars().last().unwrap();
                let a0 = as_num(&args[1])?;
                let a1 = as_num(&args[2])?;
                match &args[0] {
                    Val::Profile(prof) => {
                        let body = extrude_profile(prof, ax, a0, a1, None)?;
                        let mut prov = prof.provenance.clone();
                        prov.push(name.into());
                        let mut solid = SolidVal::single(body, prov, prof.threads.clone());
                        solid.made =
                            (prof.deferred_blend.is_none()).then(|| Rc::new((shared_walls::Made::Prism(prof.regions.clone(), a0.min(a1), a0.max(a1)), extrusion_frame(ax))));
                        solid.prism = (ax == 'z' && prof.deferred_blend.is_none()).then(|| Rc::new((prof.regions.clone(), a0.min(a1), a0.max(a1))));
                        Ok(Val::Solid(solid))
                    }
                    Val::Region(reg) => {
                        let clipped = Region::Max(vec![reg.clone(), Region::Clip(ClipItem::Slab(SlabVal { axis: 2, lo: a0.min(a1), hi: a0.max(a1) }))]);
                        let placed = if ax == 'z' { clipped } else { Region::Placed(Box::new(clipped), extrusion_frame(ax)) };
                        placed.into_val()
                    }
                    Val::Solid(s) => {
                        // In Ink std, `(extrude-z g z0 z1)` clips any field g (e.g. a drafted polygon
                        // or boolean involving one) to z in [z0, z1]; `extrude-x`/`extrude-y` warp
                        // (u, v, w) -> (w, u, v) / (v, w, u) afterward.
                        let clip = ClipItem::Slab(SlabVal { axis: 2, lo: a0.min(a1), hi: a0.max(a1) });
                        let body = apply_clip_3d(single_body(&s.bodies)?, &clip)?;
                        if ax != 'z' {
                            body.transform(&extrusion_frame(ax)).map_err(|e| EvalError::Runtime(format!("{name} warp: {e}")))?;
                        }
                        let mut prov = s.provenance.clone();
                        prov.push(name.into());
                        Ok(Val::Solid(SolidVal::single(body, prov, s.threads.clone())))
                    }
                    // A region constant along z, bounded across it: the 2D profile it is.
                    other => match (!matches!(other, Val::Opaque(_))).then(|| crate::region::planar_profile(other)).flatten() {
                        Some(p) => self.eval_primitive(name, vec![Val::Profile(p), args[1].clone(), args[2].clone()], cur_file),
                        None if let Val::Field(f) = other
                            && let Ok(r) = f.region() =>
                        {
                            self.eval_primitive(name, vec![Val::Region(r), args[1].clone(), args[2].clone()], cur_file)
                        }
                        None => Ok(Val::Opaque(Refusal::new(
                            name,
                            "class-2-non-profile-extrude",
                            format!("{name} is given {}, where STEP export needs a 2D outline it can build exactly", super::minmax::kinds(std::slice::from_ref(other))),
                            "Export mesh via `ink mesh`.",
                        ))),
                    },
                }
            }
            "extrude-z-chamfer" | "extrude-z-chamfer-ends" | "extrude-z-round" | "revolve-z" => {
                let Val::Profile(prof) = &args[0] else {
                    let cat = if name == "revolve-z" { "class-2-non-profile-revolve" } else { "class-2-non-profile-extrude" };
                    return Ok(Val::Opaque(Refusal::new(
                        name,
                        cat,
                        format!("{name} is given {}, where STEP export needs a 2D outline it can build exactly", super::minmax::kinds(&args[..1])),
                        "Export mesh via `ink mesh`.",
                    )));
                };
                let mut made = None;
                let b = match name {
                    "extrude-z-chamfer" => ops::extrude_z_bevel(&prof.regions, as_num(&args[1])?, as_num(&args[2])?, 0.0, as_num(&args[3])?).map_err(EvalError::Runtime)?,
                    "extrude-z-chamfer-ends" => {
                        ops::extrude_z_bevel(&prof.regions, as_num(&args[1])?, as_num(&args[2])?, as_num(&args[3])?, as_num(&args[4])?).map_err(EvalError::Runtime)?
                    }
                    "extrude-z-round" => extrude_profile(prof, 'z', as_num(&args[1])?, as_num(&args[2])?, Some(as_num(&args[3])?))?,
                    _ => {
                        let half = off_axis_half(&prof.regions)?;
                        made = profile_2d_bounds(&half).map(|(lo, hi)| Rc::new((shared_walls::Made::Turned { r: [lo[0], hi[0]], z: [lo[1], hi[1]] }, ops::IDENTITY)));
                        ops::revolve_z_regions(&half).map_err(EvalError::Runtime)?
                    }
                };
                let mut prov = prof.provenance.clone();
                prov.push(name.into());
                Ok(Val::Solid(SolidVal { made, ..SolidVal::single(b, prov, prof.threads.clone()) }))
            }
            _ => self.eval_shape_op(name, args, cur_file),
        }
    }
}

/// Where `extrude-x` and `extrude-y` stand an extrusion along z: (u, v, w) to (w, u, v) and (v, w, u).
fn extrusion_frame(axis: char) -> Mat4 {
    match axis {
        'x' => [[0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
        'y' => [[0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
        _ => ops::IDENTITY,
    }
}

/// The part of a `revolve-z` profile Ink turns: it reads the profile at the radius, which is
/// never negative, so a profile drawn across the axis (a lens barrel's, closed 8 mm past it
/// so no edge of it lies on the axis) is that profile cut at x = 0. A profile that stays at
/// x >= 0 is turned as given.
fn off_axis_half(regs: &[Region2]) -> Result<Vec<Region2>, EvalError> {
    use cad_values::Seg2;
    let past_axis = |seg: &Seg2| match *seg {
        Seg2::Line { a, b } => a.x.min(b.x),
        // An arc's least x: its circle's where it turns through pi, else an end's.
        Seg2::Arc { center, radius, start, sweep } => {
            let (lo, hi) = (start.min(start + sweep), start.max(start + sweep));
            let k = ((lo - PI) / (2.0 * PI)).ceil();
            if PI + 2.0 * PI * k <= hi {
                center.x - radius
            } else {
                center.x + radius * start.cos().min((start + sweep).cos())
            }
        }
        _ => f64::NEG_INFINITY,
    } < -1e-9;
    if !regs.iter().any(|r| r.outer.segs.iter().any(past_axis)) {
        return Ok(regs.to_vec());
    }
    let half = class2::clip_right(regs).map_err(EvalError::Runtime)?;
    if half.is_empty() {
        return Err(EvalError::Runtime("revolve-z: the profile lies at x < 0, where Ink reads none of it".into()));
    }
    Ok(half)
}

// Match the actual field before replacing it in both replay and verification.
// A same-named helper with another profile must keep its own geometry.
const PIPE_PROFILE: &str = "
    (let ((phase (- z (* (/ p (* 2 pi)) (atan2 y x))))
          (w (* p (abs (- (/ phase p) (floor (+ (/ phase p) 0.5))))))
          (r (- (/ d 2) (* taper z))))
      (- (len2 x y) (- r (min depth (* (/ 1 (tan (deg->rad (/ angle 2))))
                                      (max 0 (- w (/ p 16))))))))";

/// The catalog's lead-screw thread: its name, its defining file and its parameters.
pub const TRAPEZOID: (&str, &str, [&str; 5]) = ("nema-trapezoidal-thread", "nema/catalog-stepper.ink", ["d", "minor", "pitch", "lead", "crest-width"]);

/// `TRAPEZOID`'s body as the catalog writes it: a radius between the minor and major diameters,
/// set by the distance along z to the nearest crest's centre on the helix of its lead.
const TRAPEZOID_PROFILE: &str = "
    (let ((phase (- z (* (/ lead (* 2 pi)) (atan2 y x))))
          (q (abs (- phase (* pitch (floor (+ (/ phase pitch) 0.5))))))
          (radius (max (* 0.5 minor)
            (min (* 0.5 d) (- (* 0.5 d)
              (/ (- q (* 0.5 crest-width)) (tan (/ pi 12))))))))
      (- (len2 x y) radius))";

/// Helical thread functions the catalog defines (name, defining file) and the minor diameter
/// each cuts to, `d - k·p`: BS 84 Whitworth (BSPP's G series), whose basic depth is 0.640327 p
/// a side.
pub const NAMED_THREADS: &[(&str, &str, f64)] = &[("whitworth-thread", "pipe-fitting.ink", 1.280654)];

impl InkEvaluator {
    /// The cylinder `--threads tap-drill|nominal` exports for a helical thread `op` of major
    /// diameter `d` and pitch `p` (the minor diameter `d - minor_k·p`, or `d`), recorded so
    /// certification reads the same cylinder in a shadow of `file`, where `op` is defined.
    pub(super) fn thread_profile(&mut self, op: &str, d: f64, p: f64, minor_k: f64, lead: Option<f64>, file: &Path) -> Result<Val, EvalError> {
        let mode = self.thread_mode.clone();
        let exported_d = if mode == "tap-drill" { d - minor_k * p } else { d };
        let trec = ThreadRecord {
            op: op.into(),
            nominal_diameter_mm: d,
            pitch_mm: p,
            mode: mode.clone(),
            radial_offset_mm: 0.0,
            exported_diameter_mm: exported_d,
            lead_mm: lead,
            source_file: file.to_path_buf(),
        };
        let regs = ops::circle_2d(exported_d * 0.5).map_err(EvalError::Runtime)?;
        Ok(Val::Profile(Profile2D {
            regions: regs,
            radial: (op == "pipe-profile").then_some(Radial::Circle { c: [0.0; 2], r: exported_d * 0.5 }),
            provenance: vec![format!("{op}({mode})")],
            threads: vec![trec.clone()],
            deferred_blend: None,
            thread_base: Some(trec),
            ..Default::default()
        }))
    }

    /// A call of a catalog's named helical thread function (see `NAMED_THREADS`): refused as a
    /// thread under `--threads refuse`, else its cylinder; `None` for any other function.
    pub(super) fn named_thread(&mut self, cl: &Closure, args: &[Val]) -> Option<Result<Val, EvalError>> {
        let defined_in = |file: &str| cl.source_file.file_name().is_some_and(|f| f == file);
        // The pneumatic catalog applies the taper *after* shifting this
        // straight thread's phase. Only replace the helical term itself.
        if cl.name == "pipe-profile"
            && cl.source_file.ends_with("pneumatic/common.ink")
            && cl.params == ["d", "p", "angle", "depth", "taper"]
            && let [Val::Num(d, _), Val::Num(p, _), Val::Num(55.0, _), Val::Num(depth, _), Val::Num(0.0, _)] = args
            && *depth == 0.640327 * p
            && level() == 0.0
            && cl.body == parse_sexp(PIPE_PROFILE).ok()?
        {
            if self.thread_mode == "refuse" {
                return Some(Ok(Val::Opaque(Refusal::new(
                    "pipe-profile",
                    "class-2-helical-thread",
                    "The pipe thread has a helical flank.",
                    "Pass `--threads nominal` or `--threads tap-drill` to export the tapered envelope.",
                ))));
            }
            return Some(self.thread_profile("pipe-profile", *d, *p, 1.280654, None, &cl.source_file));
        }
        // The catalog's lead-screw steppers' multistart 30-degree trapezoidal thread (a Tr8x8's
        // four starts at a 2 mm pitch), its minor diameter the record's: exactly this one.
        if cl.name == TRAPEZOID.0
            && cl.source_file.ends_with(TRAPEZOID.1)
            && cl.params == TRAPEZOID.2
            && let [Val::Num(d, _), Val::Num(minor, _), Val::Num(p, _), Val::Num(lead, _), Val::Num(_, _)] = args
            && *d > *minor
            && *minor > 0.0
            && *p > 0.0
            && cl.body == parse_sexp(TRAPEZOID_PROFILE).ok()?
        {
            if level() != 0.0 {
                return Some(Ok(offset_refusal(TRAPEZOID.0, "an offset of a helical trapezoidal thread is not replayed")));
            }
            if self.thread_mode == "refuse" {
                return Some(Ok(Val::Opaque(Refusal::new(
                    TRAPEZOID.0,
                    "class-2-helical-thread",
                    format!("Helical trapezoidal thread Tr{d}x{lead} (P{p}) has no exact analytic B-rep."),
                    "Pass `--threads nominal` (major cylinder) or `--threads tap-drill` (minor cylinder), or export mesh via `ink mesh`.",
                ))));
            }
            return Some(self.thread_profile(TRAPEZOID.0, *d, *p, (d - minor) / p, Some(*lead), &cl.source_file));
        }
        let &(op, _, minor_k) = NAMED_THREADS.iter().find(|(n, file, _)| *n == cl.name && defined_in(file))?;
        if cl.params.len() != 2 || args.len() != 2 {
            return None;
        }
        // Read at an offset its thread has no exact offset (as `thread-iso`'s).
        if level() != 0.0 {
            return Some(Ok(offset_refusal(op, format!("an offset of `{op}` (a helical thread) is not replayed"))));
        }
        // A number, or a field of none of x, y, z (a taper of 0: `(+ d (* 2 z 0))`).
        let constant = |v: &Val| match v {
            Val::Num(c, _) => Some(*c),
            Val::Linear(l) if l.a == [0.0; 3] => Some(l.c),
            _ => None,
        };
        let refuse =
            |why: String| Ok(Val::Opaque(Refusal::new(op, "class-2-helical-thread", why, "Pass `--threads tap-drill` or `--threads nominal`, or export mesh via `ink mesh`.")));
        let (Some(d), Some(p)) = (constant(&args[0]), constant(&args[1])) else {
            return Some(refuse(format!("`{op}` of a diameter or pitch that varies (a tapered thread) has no cylinder to stand for it")));
        };
        Some(match self.thread_mode.as_str() {
            "refuse" => refuse(format!(
                "Helical `{op}` ({d} mm x {p} mm) has no exact analytic B-rep. Re-run with `--threads tap-drill` (basic minor bore) or `--threads nominal` (major cylinder)."
            )),
            _ => self.thread_profile(op, d, p, minor_k, None, &cl.source_file),
        })
    }
}

/// Ink's field of a straight-edged convex `polygon`: the max of its edges' half-planes (exact
/// inside, mitred past the corners) and of its extent's box, which Ink adds to bound it.
fn convex_polygon_field(verts: &[(f64, f64, f64)]) -> crate::region::Field {
    use crate::region::{Affine, Field};
    let pts = class2::ccw(&verts.iter().map(|v| [v.0, v.1]).collect::<Vec<_>>());
    let n = pts.len();
    let plane = |a: f64, b: f64, c: f64| Field::Atom(Affine { rho: 0.0, c: [0.0; 2], lin: LinearExpr { a: [a, b, 0.0], c } });
    let mut atoms: Vec<Field> = (0..n)
        .map(|i| {
            let (p, q) = (pts[i], pts[(i + 1) % n]);
            let l = (q[0] - p[0]).hypot(q[1] - p[1]);
            let nn = [(q[1] - p[1]) / l, (p[0] - q[0]) / l];
            plane(nn[0], nn[1], -(nn[0] * p[0] + nn[1] * p[1]))
        })
        .collect();
    let (lo, hi) = pts.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]));
    atoms.extend([plane(1.0, 0.0, -hi[0]), plane(-1.0, 0.0, lo[0]), plane(0.0, 1.0, -hi[1]), plane(0.0, -1.0, lo[1])]);
    Field::Max(atoms)
}
