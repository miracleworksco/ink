//! Per-solid analysis: surface kinds, prototype tessellation, and per-face feature extraction.

mod features;

use super::*;
use crate::math::add3;

pub(super) use self::features::{RawCyl, build_asm_node, detect_faceted_warning_for_solid, extract_color_map, merge_coaxial_cylinders};

pub(super) fn surface_kind_name(s: &Surface) -> &'static str {
    match s {
        Surface::Plane { .. } | Surface::PlaneThrough { .. } => "plane",
        Surface::Cylinder { .. } => "cylinder",
        Surface::Cone { .. } => "cone",
        Surface::Sphere { .. } | Surface::BallPatch { .. } => "sphere",
        Surface::Torus { .. } => "torus",
        Surface::Spline { .. } | Surface::RationalSpline { .. } => "bspline",
        Surface::PlacedRevolution { .. } => "revolution",
        _ => "other",
    }
}

fn is_analytic_surface(s: &Surface) -> bool {
    matches!(
        s,
        Surface::Plane { .. }
            | Surface::PlaneThrough { .. }
            | Surface::Cylinder { .. }
            | Surface::Cone { .. }
            | Surface::Sphere { .. }
            | Surface::BallPatch { .. }
            | Surface::Torus { .. }
    )
}

pub(crate) fn is_analytic_kind(kind: &str) -> bool {
    matches!(kind, "plane" | "cylinder" | "cone" | "sphere" | "torus")
}

pub(super) struct ProtoPlane {
    pub(super) face_idx: usize,
    pub(super) normal: [f64; 3],
    pub(super) origin: [f64; 3],
    pub(super) centroid: [f64; 3],
    pub(super) probe: [f64; 3],
    pub(super) area: f64,
}

pub(super) struct ProtoCone {
    pub(super) axis: [f64; 3],
    pub(super) origin: [f64; 3],
    pub(super) radius_at_origin: f64,
    pub(super) half_angle_deg: f64,
    pub(super) area: f64,
}

pub(super) struct ProtoSphere {
    pub(super) center: [f64; 3],
    pub(super) radius: f64,
    pub(super) area: f64,
}

pub(super) struct ProtoTorus {
    pub(super) center: [f64; 3],
    pub(super) axis: [f64; 3],
    pub(super) major_radius: f64,
    pub(super) minor_radius: f64,
    pub(super) area: f64,
}

pub(super) struct ProtoFaceMesh {
    pub(super) face_idx: usize,
    pub(super) stype: &'static str,
    pub(super) area_mm2: f64,
    pub(super) tris: Vec<[[f64; 3]; 3]>,
    pub(super) normals: Vec<[f64; 3]>,
}

pub(super) struct ProtoData {
    pub(super) body: Arc<Body>,
    pub(super) order: Arc<Order>,
    pub(super) face_oracles: Arc<HashMap<usize, ExactFaceOracle>>,
    pub(super) geom_valid: bool,
    pub(super) closed: bool,
    pub(super) vol: f64,
    pub(super) area: f64,
    pub(super) bmin: [f64; 3],
    pub(super) bmax: [f64; 3],
    pub(super) tol: f64,
    pub(super) counts: [usize; 3],
    pub(super) untessellated_faces: usize,
    pub(super) faceted_warning: Option<String>,
    pub(super) analytic_area: f64,
    pub(super) face_types: BTreeMap<String, usize>,
    pub(super) face_type_areas: BTreeMap<String, f64>,
    pub(super) face_meshes: Vec<ProtoFaceMesh>,
    pub(super) raw_cyls: Vec<RawCyl>,
    pub(super) planes: Vec<ProtoPlane>,
    pub(super) cones: Vec<ProtoCone>,
    pub(super) spheres: Vec<ProtoSphere>,
    pub(super) tori: Vec<ProtoTorus>,
}

/// Reconstruct SolidCore's generator lines without changing the B-rep. On a short
/// cylindrical face far from the origin, deriving the generator speed from its
/// endpoints can lose precision (a 0.02 mm sleeve at 285 mm). A rigid transform
/// restores the speed from the semi-angle. Two half turns are
/// exact sign changes. Require the entire record, including trims and tolerances,
/// to be unchanged, and run the full geometry check again.
fn rebuild_cylinder_generators(body: &Body, original: &Brep) -> Option<(Body, Order)> {
    use solidcore::geom::axis2_placement::Axis2Placement;
    use solidcore::geom::vector3d::Vec3;
    use solidcore::surface::surface::SurfaceKind;
    use solidcore::topology::brep::p1::faces;

    let copy = body.copy().ok()?;
    let k = solidcore::Kernel::new(&solidcore::KernelOptions::default());
    let turn = Axis2Placement::new(Vec3::new(0., 0., 0.), Vec3::new(-1., 0., 0.), Vec3::new(0., -1., 0.));
    {
        let mut brep = copy.kernel();
        for id in faces(&brep, None).ok()? {
            let Some(s) = brep.face_mut(id).ok()?.surface.as_mut() else { continue };
            if matches!(s.kind(), SurfaceKind::Cone(c) if c.is_cylinder_class()) {
                s.transform(&k, &turn, None).ok()?;
                s.transform(&k, &turn, None).ok()?;
            }
        }
    }
    let (rec, order) = copy.to_record().ok()?;
    if &rec != original || !copy.check(CheckLevel::Geometry).ok()?.is_valid() {
        return None;
    }
    Some((copy, order))
}

/// Whether `pts` (and there are some) all lie on the sphere or ring torus `src`, to a part in a
/// thousand of its size for a sphere (the rational patch SMLib makes of it) and to 1e-6 of the tube radius,
/// or four times the body's tolerance `gap` its vertices may stand off, for a torus.
fn lies_on<'a>(src: &Surface, gap: f64, pts: impl Iterator<Item = &'a [f64; 3]>) -> bool {
    let off: Box<dyn Fn([f64; 3]) -> f64> = match src {
        Surface::Sphere { frame, radius } if *radius > 1e-9 => {
            let (o, r) = (frame.origin, *radius);
            let tol = 1e-3 * (1.0 + r);
            Box::new(move |p| (norm3(sub3(p, o)) - r).abs() / tol)
        }
        Surface::Torus { frame, major_radius, minor_radius, .. } if *major_radius > *minor_radius && *minor_radius > 1e-9 => {
            let Some(axis) = placement::unit3(cross3(frame.x_axis, frame.y_axis)) else { return false };
            let (o, big, small) = (frame.origin, *major_radius, *minor_radius);
            // A large sweep radius must never hide a missing or stretched tube.
            let tol = (1e-6 * small).max(4.0 * gap);
            if !big.is_finite() || !gap.is_finite() || tol >= small || tol >= big - small {
                return false;
            }
            Box::new(move |p| {
                let v = sub3(p, o);
                let h = dot3(v, axis);
                let rho = norm3(sub3(v, scale3(axis, h)));
                ((rho - big).hypot(h) - small).abs() / tol
            })
        }
        _ => return false,
    };
    let mut any = false;
    for p in pts {
        if !(0.0..=1.0).contains(&off(*p)) {
            return false;
        }
        any = true;
    }
    any
}

#[test]
fn torus_readback_resolves_the_tube_even_on_a_large_ring() {
    let ring = |major_radius, minor_radius| Surface::Torus {
        frame: b::Frame { origin: [0.; 3], x_axis: [1., 0., 0.], y_axis: [0., 0.6, 0.8] },
        major_radius,
        minor_radius,
        tube_start: 0.,
    };
    let src = ring(100_000., 0.05);
    let on = [100_000., -0.04, 0.03];
    assert!(lies_on(&src, 1e-7, [&on].into_iter()));
    for off in [[100_000., 0., 0.], [100_000., -0.08, 0.06], [f64::NAN; 3]] {
        assert!(!lies_on(&src, 1e-7, [&on, &off].into_iter()), "{off:?}");
    }
    for major in [1., 2.] {
        assert!(!lies_on(&ring(major, 2.), 1e-7, [&[major + 2., 0., 0.]].into_iter()));
    }
}

#[test]
fn torus_readback_does_not_reuse_the_label_after_stretching() {
    let body = crate::brep_ops::prim_torus_z(10., 3.).unwrap();
    let mut stretch = IDENTITY4;
    stretch[0][0] = 2.;
    body.transform(&stretch).unwrap();
    let proto = analyze_body_proto(body, None, 1, 0.05).unwrap();
    assert!(proto.tori.is_empty());
    assert_eq!(proto.face_meshes.len(), proto.counts[0]);
    assert!(proto.face_meshes.iter().all(|f| !f.tris.is_empty()));
}

pub(super) fn analyze_body_proto(body: Body, source_brep: Option<&Brep>, item_id: u64, deflection_mm: f64) -> Result<ProtoData, StepReadError> {
    let (mut final_rec, final_order) = body.to_record().map_err(|e| StepReadError::Failed(format!("solid #{item_id}: to_record: {e}")))?;
    let (body, final_order, geom_valid) = match body.check(CheckLevel::Geometry) {
        Ok(r) if r.is_valid() => (body, final_order, true),
        Ok(_) if let Some((rebuilt, order)) = rebuild_cylinder_generators(&body, &final_rec) => (rebuilt, order, true),
        _ => (body, final_order, false),
    };
    canonicalize_brep_surfaces(&mut final_rec);
    let closed = body.is_manifold_solid().unwrap_or(false)
        || (final_rec.regions.iter().skip(1).any(|r| !r.void && !r.shells.is_empty())
            && solidcore_step::write::topology::layout(&final_rec).is_ok_and(|l| !l.solids.is_empty() && l.sheets.is_empty() && l.closed_sheets.is_empty()));
    let (bmin, bmax) = body.bounds().unwrap_or(([0.0; 3], [0.0; 3]));
    let tol = body.tolerance().unwrap_or(1e-6);
    let counts = body.counts().unwrap_or([0, 0, 0]);
    let diag = norm3(sub3(bmax, bmin)).max(1.0);
    let chord = deflection_mm.clamp(1e-4, 0.1).min(diag * 0.005);
    let mesh_tol = MeshTolerance::chord(chord);
    let mut tris_by_face: Vec<Vec<[[f64; 3]; 3]>> = vec![Vec::new(); final_rec.faces.len()];
    let mut nrms_by_face: Vec<Vec<[f64; 3]>> = vec![Vec::new(); final_rec.faces.len()];
    let mut untessellated_faces = 0usize;
    let mut mesh_vol6 = 0.0_f64;
    match solidcore_tess::plan(&final_rec, &mesh_tol, diag) {
        Ok((plan, _stats)) => {
            let (mesh, refused) = plan.evaluate();
            untessellated_faces += refused.len();
            for (ti, tri) in mesh.triangles.iter().enumerate() {
                let fi = mesh.tri_face.get(ti).copied().unwrap_or(0) as usize;
                if fi >= tris_by_face.len() {
                    continue;
                }
                let (Some(&p0), Some(&p1), Some(&p2)) = (mesh.positions.get(tri[0] as usize), mesh.positions.get(tri[1] as usize), mesh.positions.get(tri[2] as usize)) else {
                    continue;
                };
                let (a, b_pt, c) = ([p0.x, p0.y, p0.z], [p1.x, p1.y, p1.z], [p2.x, p2.y, p2.z]);
                let n = normalize3(cross3(sub3(b_pt, a), sub3(c, a)));
                let (ao, bo, co) = (sub3(a, bmin), sub3(b_pt, bmin), sub3(c, bmin));
                mesh_vol6 += dot3(ao, cross3(bo, co));
                tris_by_face[fi].push([a, b_pt, c]);
                nrms_by_face[fi].push(n);
            }
        }
        Err(_) => {
            untessellated_faces += final_rec.faces.len();
        }
    }
    let mesh_vol = mesh_vol6 / 6.0;
    let mut face_areas = Vec::with_capacity(final_rec.faces.len());
    let mut radial_signs: Vec<Option<f64>> = vec![None; final_rec.faces.len()];
    let mut all_face_areas_ok = !final_rec.faces.is_empty();
    let mut total_face_area = 0.0_f64;
    let mut face_types: BTreeMap<String, usize> = BTreeMap::new();
    let mut face_type_areas: BTreeMap<String, f64> = BTreeMap::new();
    let mut analytic_area = 0.0;
    let mut face_meshes = Vec::with_capacity(final_rec.faces.len());
    let mut raw_cyls = Vec::new();
    let mut planes = Vec::new();
    let mut cones = Vec::new();
    let mut spheres = Vec::new();
    let mut tori = Vec::new();
    let mut solid_plane_normals: HashMap<usize, [f64; 3]> = HashMap::new();
    let mut probes: Vec<[f64; 3]> = Vec::new();
    let mut pending_cyls: Vec<(Option<usize>, RawCyl)> = Vec::new();
    let mut pending_planes: Vec<(usize, Option<usize>, [f64; 3])> = Vec::new();
    let mut cyl_fallback_faces: Vec<(usize, usize)> = Vec::new();

    for (fi, face) in final_rec.faces.iter().enumerate() {
        let fa = match body.face_area(&final_order, fi, 1e-4) {
            Ok(a) if a.is_finite() => a.max(0.0),
            _ => {
                all_face_areas_ok = false;
                0.0
            }
        };
        face_areas.push(fa);
        total_face_area += fa;

        let ftris = std::mem::take(&mut tris_by_face[fi]);
        let fnrms = std::mem::take(&mut nrms_by_face[fi]);
        if ftris.is_empty() && fa > 1e-6 {
            untessellated_faces += 1;
        }

        let mut fbmin = [f64::INFINITY; 3];
        let mut fbmax = [f64::NEG_INFINITY; 3];
        let mut csum = [0.0; 3];
        let mut asum = 0.0;
        for tri in &ftris {
            let ta = 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
            asum += ta;
            for k in 0..3 {
                let mid = (tri[0][k] + tri[1][k] + tri[2][k]) / 3.0;
                csum[k] += ta * mid;
                for v in tri {
                    fbmin[k] = fbmin[k].min(v[k]);
                    fbmax[k] = fbmax[k].max(v[k]);
                }
            }
        }
        if !fbmin[0].is_finite() {
            fbmin = bmin;
            fbmax = bmax;
        }
        let centroid =
            if asum > 1e-12 { [csum[0] / asum, csum[1] / asum, csum[2] / asum] } else { [0.5 * (fbmin[0] + fbmax[0]), 0.5 * (fbmin[1] + fbmax[1]), 0.5 * (fbmin[2] + fbmax[2])] };

        // SMLib holds a STEP `SPHERICAL_SURFACE` patch (a rounded-box corner) or a
        // `TOROIDAL_SURFACE` face (an O-ring groove a pocket cuts across) as a rational NURBS, so
        // `Body::from_record` -> `to_record` reads it back as one. The file's face is the exact
        // analytic one: keep it where this face, its loop and its tessellation, lies on it.
        let effective_surface = match (&face.surface, source_brep.and_then(|sb| (sb.faces.len() == final_rec.faces.len()).then(|| &sb.faces[fi].surface))) {
            (Surface::RationalSpline { .. } | Surface::Spline { .. }, Some(src))
                if !ftris.is_empty() && lies_on(src, tol, face_loop_vertices(face, &final_rec.vertices, &final_rec.edges).iter().chain(ftris.iter().flatten())) =>
            {
                src
            }
            _ => &face.surface,
        };

        let kname = surface_kind_name(effective_surface);
        *face_types.entry(kname.into()).or_insert(0) += 1;
        *face_type_areas.entry(kname.into()).or_insert(0.0) += fa;
        if is_analytic_surface(effective_surface) {
            analytic_area += fa;
        }

        match effective_surface {
            Surface::Cylinder { frame, radius } => {
                let axis = normalize3(cross3(frame.x_axis, frame.y_axis));
                let origin = frame.origin;
                let mut s_min = f64::INFINITY;
                let mut s_max = f64::NEG_INFINITY;
                for tri in &ftris {
                    for &v in tri {
                        let s_val = dot3(sub3(v, origin), axis);
                        s_min = s_min.min(s_val);
                        s_max = s_max.max(s_val);
                    }
                }
                if !s_min.is_finite() {
                    s_min = 0.0;
                    s_max = 0.0;
                }
                let mut kind = String::new();
                if closed && mesh_vol > 0.0 && !ftris.is_empty() {
                    let mut vote = 0.0_f64;
                    let mut weight = 0.0_f64;
                    for (tri, nrm) in ftris.iter().zip(fnrms.iter()) {
                        let mid = [(tri[0][0] + tri[1][0] + tri[2][0]) / 3.0, (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0, (tri[0][2] + tri[1][2] + tri[2][2]) / 3.0];
                        let d = sub3(mid, origin);
                        let rad = sub3(d, scale3(axis, dot3(d, axis)));
                        let rlen = norm3(rad);
                        if rlen > 1e-9 {
                            let ta = 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
                            vote += ta * dot3(*nrm, rad) / rlen;
                            weight += ta;
                        }
                    }
                    if weight > 1e-12 && vote.abs() > 0.5 * weight {
                        kind = if vote > 0.0 { "boss" } else { "bore" }.into();
                    }
                    if weight > 1e-12 && vote.abs() > 0.8 * weight {
                        radial_signs[fi] = Some(vote.signum());
                    }
                }
                let raw_cyl = RawCyl { solid_idx: 0, kind, radius: *radius, axis, origin, s_min, s_max, area: fa };
                if raw_cyl.kind.is_empty() {
                    let idx = pending_cyls.len();
                    cyl_fallback_faces.push((fi, idx));
                    pending_cyls.push((None, raw_cyl));
                } else {
                    raw_cyls.push(raw_cyl);
                }
            }
            Surface::Plane { origin, u_axis, v_axis } => {
                let raw_n = normalize3(cross3(*u_axis, *v_axis));
                let (out_n, at) = match plane_side_probes(&body, &final_order, fi, raw_n, centroid) {
                    Ok(n) => (n, None),
                    Err(pair) => {
                        probes.extend(pair);
                        (raw_n, Some(probes.len() - 2))
                    }
                };
                pending_planes.push((planes.len(), at, raw_n));
                let probe = if fa >= 10.0 { deepest_point(&ftris, chord).unwrap_or(centroid) } else { centroid };
                planes.push(ProtoPlane { face_idx: fi, normal: out_n, origin: *origin, centroid, probe, area: fa });
            }
            Surface::Cone { frame, radius_at_origin, half_angle } => {
                let axis = normalize3(cross3(frame.x_axis, frame.y_axis));
                cones.push(ProtoCone { axis, origin: frame.origin, radius_at_origin: *radius_at_origin, half_angle_deg: half_angle.to_degrees(), area: fa });
            }
            Surface::Sphere { frame, radius } => {
                if closed && mesh_vol > 0.0 && !ftris.is_empty() {
                    let mut vote = 0.0_f64;
                    let mut weight = 0.0_f64;
                    for (tri, nrm) in ftris.iter().zip(fnrms.iter()) {
                        let mid = [(tri[0][0] + tri[1][0] + tri[2][0]) / 3.0, (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0, (tri[0][2] + tri[1][2] + tri[2][2]) / 3.0];
                        let rad = sub3(mid, frame.origin);
                        let rlen = norm3(rad);
                        if rlen > 1e-9 {
                            let ta = 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
                            vote += ta * dot3(*nrm, rad) / rlen;
                            weight += ta;
                        }
                    }
                    if weight > 1e-12 && vote.abs() > 0.8 * weight {
                        radial_signs[fi] = Some(vote.signum());
                    }
                }
                spheres.push(ProtoSphere { center: frame.origin, radius: *radius, area: fa });
            }
            Surface::BallPatch { center, radius } => {
                if closed && mesh_vol > 0.0 && !ftris.is_empty() {
                    let mut vote = 0.0_f64;
                    let mut weight = 0.0_f64;
                    for (tri, nrm) in ftris.iter().zip(fnrms.iter()) {
                        let mid = [(tri[0][0] + tri[1][0] + tri[2][0]) / 3.0, (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0, (tri[0][2] + tri[1][2] + tri[2][2]) / 3.0];
                        let rad = sub3(mid, *center);
                        let rlen = norm3(rad);
                        if rlen > 1e-9 {
                            let ta = 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
                            vote += ta * dot3(*nrm, rad) / rlen;
                            weight += ta;
                        }
                    }
                    if weight > 1e-12 && vote.abs() > 0.8 * weight {
                        radial_signs[fi] = Some(vote.signum());
                    }
                }
                spheres.push(ProtoSphere { center: *center, radius: *radius, area: fa });
            }
            Surface::Torus { frame, major_radius, minor_radius, .. } => {
                let axis = normalize3(cross3(frame.x_axis, frame.y_axis));
                tori.push(ProtoTorus { center: frame.origin, axis, major_radius: *major_radius, minor_radius: *minor_radius, area: fa });
            }
            _ => {}
        }

        face_meshes.push(ProtoFaceMesh { face_idx: fi, stype: kname, area_mm2: fa, tris: ftris, normals: fnrms });
    }

    let area = if all_face_areas_ok && total_face_area > 0.0 { total_face_area } else { body.area(1e-5).unwrap_or(0.0) };
    let vol = if closed && final_rec.faces.len() >= 64 {
        analytic_closed_volume(&final_rec, &face_areas, &radial_signs, bmin, area, mesh_vol).unwrap_or_else(|| body.volume(1e-5).unwrap_or(0.0))
    } else {
        body.volume(1e-5).unwrap_or(0.0)
    };
    if !cyl_fallback_faces.is_empty() {
        let fb_faces: Vec<usize> = cyl_fallback_faces.iter().map(|&(fi, _)| fi).collect();
        let cyl_points = face_interior_points(&body, &final_order, &fb_faces);
        for (fi, idx) in cyl_fallback_faces {
            let cyl = &pending_cyls[idx].1;
            if let Some(&pt) = cyl_points.get(&fi)
                && let Some(pair) = cylinder_kind_probes(pt, cyl.origin, cyl.axis, cyl.radius)
            {
                probes.extend(pair);
                pending_cyls[idx].0 = Some(probes.len() - 2);
            }
        }
    }
    let classes = classify_each(&body, &probes);
    let pair = |at: usize| (classes.get(at).copied().flatten(), classes.get(at + 1).copied().flatten());
    for (at, mut cyl) in pending_cyls {
        let kind = match at.map(pair) {
            Some((Some(PointClass::Inside), Some(PointClass::Outside))) => "bore",
            Some((Some(PointClass::Outside), Some(PointClass::Inside))) => "boss",
            _ => continue,
        };
        cyl.kind = kind.into();
        raw_cyls.push(cyl);
    }
    for (pi, at, raw_n) in pending_planes {
        if let Some(at) = at
            && let (Some(PointClass::Inside), Some(PointClass::Outside)) = pair(at)
        {
            planes[pi].normal = [-raw_n[0], -raw_n[1], -raw_n[2]];
        }
        solid_plane_normals.insert(planes[pi].face_idx, planes[pi].normal);
    }

    let faceted_warning = detect_faceted_warning_for_solid(&final_rec, &solid_plane_normals);
    let mut face_oracles: HashMap<usize, ExactFaceOracle> = HashMap::new();
    let use_all_oracles = final_rec.faces.len() >= 32;
    for (fi, face) in final_rec.faces.iter().enumerate() {
        match face.surface {
            Surface::Plane { .. } | Surface::PlaneThrough { .. } => {
                let n_edges: usize = face
                    .loops
                    .iter()
                    .map(|lp| match lp {
                        solidcore_record::brep::Loop::Edges { edges } => edges.len(),
                        solidcore_record::brep::Loop::Vertex { .. } => 0,
                    })
                    .sum();
                if (use_all_oracles || n_edges >= 24)
                    && let Some(oracle) = ExactPlanarFace::from_brep_face(&final_rec, fi)
                {
                    face_oracles.insert(fi, ExactFaceOracle::Planar(oracle));
                }
            }
            Surface::Cylinder { .. } if use_all_oracles => {
                if let Some(oracle) = ExactCylStrip::from_brep_face(&final_rec, fi) {
                    face_oracles.insert(fi, ExactFaceOracle::CylStrip(oracle));
                }
            }
            _ => {}
        }
    }

    Ok(ProtoData {
        body: Arc::new(body),
        order: Arc::new(final_order),
        face_oracles: Arc::new(face_oracles),
        geom_valid,
        closed,
        vol,
        area,
        bmin,
        bmax,
        tol,
        counts,
        untessellated_faces,
        faceted_warning,
        analytic_area,
        face_types,
        face_type_areas,
        face_meshes,
        raw_cyls,
        planes,
        cones,
        spheres,
        tori,
    })
}

pub(super) fn tri_bounds(tris: &[[[f64; 3]; 3]], fallback: ([f64; 3], [f64; 3])) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for tri in tris {
        for v in tri {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
    }
    if lo[0].is_finite() { (lo, hi) } else { fallback }
}

/// An interior point of each of record faces `faces` that has one: found in one call for them
/// all (one hold of the body, not one a face), else face by face where that call fails.
fn face_interior_points(body: &Body, order: &Order, faces: &[usize]) -> HashMap<usize, [f64; 3]> {
    let sub = Order { faces: faces.iter().filter_map(|&fi| order.faces.get(fi).copied()).collect(), ..Order::default() };
    match body.face_internal_points(&sub) {
        Ok(pts) if pts.len() == faces.len() => faces.iter().copied().zip(pts).collect(),
        _ => faces.iter().filter_map(|&fi| Some((fi, body.face_internal_point(order, fi).ok()?))).collect(),
    }
}

/// The points either side of a cylinder face at its interior point `pt`, just outside and just
/// inside its radius: material outside and air inside is a bore, the reverse a boss.
fn cylinder_kind_probes(pt: [f64; 3], origin: [f64; 3], axis: [f64; 3], radius: f64) -> Option<[[f64; 3]; 2]> {
    let d = sub3(pt, origin);
    let rad = sub3(d, scale3(axis, dot3(d, axis)));
    let rlen = norm3(rad);
    if rlen <= 1e-9 {
        return None;
    }
    let eps = (radius * 0.02).clamp(1e-3, 0.2);
    let rdir = [rad[0] / rlen, rad[1] / rlen, rad[2] / rlen];
    Some([[pt[0] + eps * rdir[0], pt[1] + eps * rdir[1], pt[2] + eps * rdir[2]], [pt[0] - eps * rdir[0], pt[1] - eps * rdir[1], pt[2] - eps * rdir[2]]])
}

/// Cox-de Boor B-spline basis values and first derivatives at `t` for degree `p <= 3`.
fn bspline_basis(knots: &[f64], n_ctrl: usize, p: usize, t: f64) -> Option<(usize, [f64; 4], [f64; 4])> {
    if p == 0 || p > 3 || n_ctrl <= p || knots.len() != n_ctrl + p + 1 {
        return None;
    }
    let t = t.clamp(knots[p], knots[n_ctrl]);
    let mut k = knots[p..=n_ctrl].partition_point(|&x| x <= t) + p - 1;
    k = k.clamp(p, n_ctrl - 1);
    let (mut n, mut lower) = ([0.0; 4], [0.0; 4]);
    n[0] = 1.0;
    for j in 1..=p {
        if j == p {
            lower = n;
        }
        let mut saved = 0.0;
        for r in 0..j {
            let denom = knots[k + r + 1] - knots[k + 1 + r - j];
            if denom.abs() <= 1e-30 {
                return None;
            }
            let temp = n[r] / denom;
            n[r] = saved + (knots[k + r + 1] - t) * temp;
            saved = (t - knots[k + 1 + r - j]) * temp;
        }
        n[j] = saved;
    }
    let mut d = [0.0; 4];
    for r in 0..=p {
        let i = k - p + r;
        if r >= 1 {
            let denom = knots[i + p] - knots[i];
            if denom.abs() > 1e-30 {
                d[r] += p as f64 * lower[r - 1] / denom;
            }
        }
        if r < p {
            let denom = knots[i + p + 1] - knots[i + 1];
            if denom.abs() > 1e-30 {
                d[r] -= p as f64 * lower[r] / denom;
            }
        }
    }
    Some((k - p, n, d))
}

fn eval_spline(knots: &[f64], points: &[[f64; 3]], t: f64) -> Option<([f64; 3], [f64; 3])> {
    let n = points.len();
    let p = knots.len().checked_sub(n + 1)?;
    let (first, b, db) = bspline_basis(knots, n, p, t)?;
    let (mut pos, mut vel) = ([0.0; 3], [0.0; 3]);
    for r in 0..=p {
        let cp = points[first + r];
        for c in 0..3 {
            pos[c] += b[r] * cp[c];
            vel[c] += db[r] * cp[c];
        }
    }
    Some((pos, vel))
}

fn eval_rational_spline(knots: &[f64], homog: &[[f64; 4]], t: f64) -> Option<([f64; 3], [f64; 3])> {
    eval_rational_relative(knots, homog, t, [0.0; 3])
}

// Translate homogeneous controls before accumulating either the numerator or
// its derivative. Subtracting the origin after division loses local precision.
fn eval_rational_relative(knots: &[f64], homog: &[[f64; 4]], t: f64, origin: [f64; 3]) -> Option<([f64; 3], [f64; 3])> {
    let n = homog.len();
    let p = knots.len().checked_sub(n + 1)?;
    let (first, b, db) = bspline_basis(knots, n, p, t)?;
    let (mut num, mut dnum) = ([0.0; 3], [0.0; 3]);
    let (mut w, mut dw) = (0.0, 0.0);
    for r in 0..=p {
        let h = homog[first + r];
        w += b[r] * h[3];
        dw += db[r] * h[3];
        for c in 0..3 {
            let local = (-origin[c]).mul_add(h[3], h[c]);
            num[c] += b[r] * local;
            dnum[c] += db[r] * local;
        }
    }
    if w.abs() <= 1e-15 {
        return None;
    }
    let inv_w = 1.0 / w;
    let pos = [num[0] * inv_w, num[1] * inv_w, num[2] * inv_w];
    let vel = [(dnum[0] - pos[0] * dw) * inv_w, (dnum[1] - pos[1] * dw) * inv_w, (dnum[2] - pos[2] * dw) * inv_w];
    Some((pos, vel))
}

/// 4-point Gauss-Legendre quadrature of `integral_{interval} (p(t) - o0) x p'(t) dt` over each
/// active knot span of a polynomial or rational B-spline curve.
fn integrate_spline_cross(knots: &[f64], interval: [f64; 2], o0: [f64; 3], rational: bool, eval: impl Fn(f64) -> Option<([f64; 3], [f64; 3])>) -> Option<[f64; 3]> {
    const GL_X: [f64; 4] = [-0.861_136_311_594_052_6, -0.339_981_043_584_856_26, 0.339_981_043_584_856_26, 0.861_136_311_594_052_6];
    const GL_W: [f64; 4] = [0.347_854_845_137_453_85, 0.652_145_154_862_546_1, 0.652_145_154_862_546_1, 0.347_854_845_137_453_85];
    let (t_lo, t_hi) = if interval[0] <= interval[1] { (interval[0], interval[1]) } else { (interval[1], interval[0]) };
    let sign = if interval[0] <= interval[1] { 1.0 } else { -1.0 };
    let mut sum = [0.0; 3];
    for w in knots.windows(2) {
        let a = w[0].max(t_lo);
        let b = w[1].min(t_hi);
        if b <= a + 1e-15 {
            continue;
        }
        let integrate = |parts: usize| {
            let half = (b - a) / (2 * parts) as f64;
            let mut area = [0.0; 3];
            for i in 0..parts {
                let mid = a + (2 * i + 1) as f64 * half;
                for (&gx, &gw) in GL_X.iter().zip(&GL_W) {
                    let (p, dp) = eval(mid + half * gx)?;
                    area = add3(area, scale3(cross3(sub3(p, o0), dp), gw * half));
                }
            }
            Some(area)
        };
        // Four points integrate cubic polynomial splines exactly. A rational
        // parametrization needs a convergence check, even for a quarter circle.
        let mut area = integrate(1)?;
        if rational {
            for parts in [2, 4, 8, 16, 32, 64] {
                let finer = integrate(parts)?;
                let err = norm3(sub3(finer, area));
                area = finer;
                if err <= 1e-12 * norm3(area).max(1.0) {
                    break;
                }
                if parts == 64 {
                    return None;
                }
            }
        }
        sum = add3(sum, area);
    }
    Some(scale3(sum, sign))
}

fn eval_nurbs_curve(curve: &solidcore_record::brep::Curve, t: f64) -> Option<([f64; 3], [f64; 3])> {
    use solidcore_record::brep::Curve;
    match curve {
        Curve::Spline { knots, points } => eval_spline(knots, points, t),
        Curve::RationalSpline { knots, homogeneous } => eval_rational_spline(knots, homogeneous, t),
        _ => None,
    }
}

/// Resolve the exact signed radian sweep `dt` from `v0` to `v1` of a `Curve::Circle` edge
/// in `frame`'s `(x_axis, y_axis)` plane, handling both direct radian intervals (`nurbs: None`)
/// and SMLib's NURBS-parameterized conics (`nurbs: Some(...)`).
fn resolve_circle_sweep(edge: &solidcore_record::brep::Edge, v0: [f64; 3], v1: [f64; 3], frame: &solidcore_record::brep::Frame, radius: f64) -> Option<f64> {
    if !(radius.is_finite() && radius > 1e-9) {
        return None;
    }
    let [t0, t1] = edge.interval;
    if !(t0.is_finite() && t1.is_finite() && (t1 - t0).abs() > 1e-12) {
        return None;
    }
    let tol = (edge.tolerance * 10.0).max(1e-3);
    if let Some(nurbs) = &edge.nurbs {
        let (p0, _) = eval_nurbs_curve(nurbs, t0)?;
        let (p1, _) = eval_nurbs_curve(nurbs, t1)?;
        if norm3(sub3(p0, v0)) > tol || norm3(sub3(p1, v1)) > tol {
            return None;
        }
        let ex = normalize3(frame.x_axis);
        let ez = normalize3(cross3(ex, frame.y_axis));
        let ey = cross3(ez, ex);
        let mut mid_sample = eval_nurbs_curve(nurbs, 0.5 * (t0 + t1))?;
        if norm3(sub3(mid_sample.0, v0)) <= 0.1 * radius {
            mid_sample = eval_nurbs_curve(nurbs, t0 + 0.25 * (t1 - t0))?;
        }
        let (pm, vm) = mid_sample;
        let dm = sub3(pm, frame.origin);
        if dot3(dm, ez).abs() > tol || (norm3(dm) - radius).abs() > tol {
            return None;
        }
        let dir = scale3(vm, (t1 - t0).signum());
        let tdot = dot3(dir, cross3(ez, dm));
        if tdot.abs() <= 1e-9 {
            return None;
        }
        let sign = tdot.signum();
        let closed_edge = edge.vertices[0] == edge.vertices[1] || norm3(sub3(v0, v1)) <= tol;
        if closed_edge {
            return (norm3(sub3(pm, v0)) > 0.1 * radius).then_some(sign * std::f64::consts::TAU);
        }
        let ang = |p: [f64; 3]| {
            let d = sub3(p, frame.origin);
            dot3(d, ey).atan2(dot3(d, ex))
        };
        let (a0, am, a1) = (ang(v0), ang(pm), ang(v1));
        let sweep = if sign > 0.0 { (a1 - a0).rem_euclid(std::f64::consts::TAU) } else { -((a0 - a1).rem_euclid(std::f64::consts::TAU)) };
        let mid_rel = if sign > 0.0 { (am - a0).rem_euclid(std::f64::consts::TAU) } else { (a0 - am).rem_euclid(std::f64::consts::TAU) };
        if sweep.abs() <= 1e-9 || mid_rel <= 1e-6 || mid_rel >= sweep.abs() - 1e-6 {
            return None;
        }
        Some(sweep)
    } else {
        let dt = t1 - t0;
        let pt_at = |t: f64| {
            let (ct, st) = (t.cos(), t.sin());
            [
                frame.origin[0] + radius * (ct * frame.x_axis[0] + st * frame.y_axis[0]),
                frame.origin[1] + radius * (ct * frame.x_axis[1] + st * frame.y_axis[1]),
                frame.origin[2] + radius * (ct * frame.x_axis[2] + st * frame.y_axis[2]),
            ]
        };
        if norm3(sub3(pt_at(t0), v0)) > tol || norm3(sub3(pt_at(t1), v1)) > tol {
            return None;
        }
        Some(dt)
    }
}

fn curve_cross_integral(edge: &solidcore_record::brep::Edge, curve: &solidcore_record::brep::Curve, v0: [f64; 3], v1: [f64; 3], o0: [f64; 3]) -> Option<[f64; 3]> {
    use solidcore_record::brep::Curve;
    let p0 = sub3(v0, o0);
    let p1 = sub3(v1, o0);
    match curve {
        Curve::Line { .. } => Some(cross3(p0, p1)),
        Curve::Circle { frame, radius } => {
            let dt = resolve_circle_sweep(edge, v0, v1, frame, *radius)?;
            let c = sub3(frame.origin, o0);
            let ez = normalize3(cross3(frame.x_axis, frame.y_axis));
            Some(add3(cross3(c, sub3(p1, p0)), scale3(ez, (*radius) * (*radius) * dt)))
        }
        Curve::Polyline { points } if points.len() >= 2 => {
            let mut acc = [0.0; 3];
            for w in points.windows(2) {
                acc = add3(acc, cross3(sub3(w[0], o0), sub3(w[1], o0)));
            }
            Some(acc)
        }
        Curve::Spline { knots, points } => {
            let (s0, _) = eval_spline(knots, points, edge.interval[0])?;
            let (s1, _) = eval_spline(knots, points, edge.interval[1])?;
            let tol = (edge.tolerance * 10.0).max(1e-3);
            if norm3(sub3(s0, v0)) > tol || norm3(sub3(s1, v1)) > tol {
                return None;
            }
            integrate_spline_cross(knots, edge.interval, o0, false, |t| eval_spline(knots, points, t))
        }
        Curve::RationalSpline { knots, homogeneous } => {
            // Integrate about the edge start. The change of origin contributes
            // (v0 - o0) × (s1 - s0) exactly, independent of quadrature error.
            let local = |t| eval_rational_relative(knots, homogeneous, t, v0);
            let (s0, _) = local(edge.interval[0])?;
            let (s1, _) = local(edge.interval[1])?;
            let tol = (edge.tolerance * 10.0).max(1e-3);
            if norm3(s0) > tol || norm3(sub3(s1, sub3(v1, v0))) > tol {
                return None;
            }
            let area = integrate_spline_cross(knots, edge.interval, [0.0; 3], true, local)?;
            Some(add3(area, cross3(p0, sub3(s1, s0))))
        }
        Curve::SurfaceIntersection { leader, .. } => curve_cross_integral(edge, leader, v0, v1, o0),
        _ => None,
    }
}

/// Positive weights make each trimmed Bézier span lie in its control hull.
/// Keep Cartesian coordinates and the weight for the circle identity below.
fn spline_spans(curve: &b::Curve, [t0, t1]: [f64; 2]) -> Option<Vec<Vec<[f64; 4]>>> {
    use solidcore::eval::query::bezier_spans;
    let range = [t0.min(t1), t0.max(t1)];
    let spans = match curve {
        b::Curve::Spline { knots, points } => {
            let h: Vec<_> = points.iter().map(|&[x, y, z]| [x, y, z, 1.0]).collect();
            bezier_spans(knots, &h, range)?
        }
        b::Curve::RationalSpline { knots, homogeneous } => bezier_spans(knots, homogeneous, range)?,
        _ => return None,
    };
    if spans.first()?.1.len() > 4 || spans.first()?.0[0] != range[0] || spans.last()?.0[1] != range[1] {
        return None;
    }
    Some(
        spans
            .into_iter()
            .map(|(_, mut piece)| {
                for h in &mut piece {
                    let [x, y, z, w] = *h;
                    *h = [x / w, y / w, z / w, w];
                }
                piece
            })
            .collect(),
    )
}

/// Bound |P-C|²-r² over a whole rational Bézier span. In Bernstein form the
/// residual is a weighted average of the coefficient ratios below (the common
/// binomial denominator cancels). No oscillation can hide between samples.
fn circular_span(piece: &[[f64; 4]], c: [f64; 2], r: f64, direction: f64) -> Option<f64> {
    let n = piece.len() - 1;
    let binomial: &[f64] = match n {
        1 => &[1., 1.],
        2 => &[1., 2., 1.],
        3 => &[1., 3., 3., 1.],
        _ => return None,
    };
    let radial = |i: usize| [piece[i][0] - c[0], piece[i][1] - c[1]];
    for k in 0..=2 * n {
        let (mut residual, mut weight) = (0.0, 0.0);
        for i in k.saturating_sub(n)..=k.min(n) {
            let j = k - i;
            let (a, b) = (radial(i), radial(j));
            let w = binomial[i] * binomial[j] * piece[i][3] * piece[j][3];
            residual += w * (a[0] * b[0] + a[1] * b[1] - r * r);
            weight += w;
        }
        if !(weight.is_finite() && weight > 0.0 && residual.abs() <= 1e-6 * r * weight) {
            return None;
        }
    }
    // A control hull inside the endpoint sector cannot double back outside
    // the arc. Refuse spans of a half turn or more (no convex sector bound).
    let a = radial(0);
    let angle = |b: [f64; 2]| direction * (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
    let span = angle(radial(n));
    (span > 0.0 && span < std::f64::consts::PI && (1..n).all(|i| (0.0..=span).contains(&angle(radial(i))))).then_some(span)
}

/// Exact 2D analytic boundary segment on a planar B-rep face.
#[derive(Clone, Debug)]
enum ExactSeg2 {
    Line {
        a: [f64; 2],
        b: [f64; 2],
        lo: [f64; 2],
        hi: [f64; 2],
    },
    Arc {
        a: [f64; 2],
        b: [f64; 2],
        c: [f64; 2],
        r: f64,
        start: f64,
        sweep: f64, // always 0 < |sweep| <= PI + eps
        lo: [f64; 2],
        hi: [f64; 2],
    },
}

/// Exact analytic closest-point oracle for a planar B-rep face bounded by lines and circular arcs,
/// operating in prototype coordinates with machine-precision accuracy (eliminating SMLib's O(E²)
/// boundary search on multi-thousand-edge planar faces such as belt caps and PCB outlines).
#[derive(Clone, Debug)]
pub(crate) struct ExactPlanarFace {
    origin: [f64; 3],
    u_axis: [f64; 3],
    v_axis: [f64; 3],
    normal: [f64; 3],
    segs: Vec<ExactSeg2>,
}

impl ExactPlanarFace {
    fn push_arc(out: &mut Vec<ExactSeg2>, c: [f64; 2], r: f64, start: f64, sweep: f64) {
        if !(r.is_finite() && r > 1e-12 && sweep.is_finite() && sweep.abs() > 1e-12) {
            return;
        }
        let n_parts = (sweep.abs() / std::f64::consts::PI).ceil().max(1.0) as usize;
        let ds = sweep / (n_parts as f64);
        for k in 0..n_parts {
            let s0 = start + (k as f64) * ds;
            let s1 = s0 + ds;
            let a = [c[0] + r * s0.cos(), c[1] + r * s0.sin()];
            let b = [c[0] + r * s1.cos(), c[1] + r * s1.sin()];
            let lo = [c[0] - r, c[1] - r];
            let hi = [c[0] + r, c[1] + r];
            out.push(ExactSeg2::Arc { a, b, c, r, start: s0, sweep: ds, lo, hi });
        }
    }

    fn from_brep_face(rec: &Brep, face_idx: usize) -> Option<Self> {
        use solidcore_record::brep::{Curve, Loop};
        let face = rec.faces.get(face_idx)?;
        let (origin, raw_u, raw_v) = match &face.surface {
            Surface::Plane { origin, u_axis, v_axis } => (*origin, *u_axis, *v_axis),
            Surface::PlaneThrough { origin, u_point, v_point } => (*origin, sub3(*u_point, *origin), sub3(*v_point, *origin)),
            _ => return None,
        };
        let u_axis = normalize3(raw_u);
        let normal = normalize3(cross3(u_axis, raw_v));
        if norm3(u_axis) < 0.5 || norm3(normal) < 0.5 {
            return None;
        }
        let v_axis = cross3(normal, u_axis);
        let proj = |p: [f64; 3]| -> Option<[f64; 2]> {
            let d = sub3(p, origin);
            if dot3(d, normal).abs() > 1e-4 {
                return None;
            }
            Some([dot3(d, u_axis), dot3(d, v_axis)])
        };
        let mut segs = Vec::new();
        for lp in &face.loops {
            let Loop::Edges { edges } = lp else { continue };
            for oe in edges {
                let edge = rec.edges.get(oe.edge as usize)?;
                let v0 = rec.vertices.get(edge.vertices[0] as usize)?.point;
                let v1 = rec.vertices.get(edge.vertices[1] as usize)?.point;
                let a0 = proj(v0)?;
                let b0 = proj(v1)?;
                let (a, b) = if oe.forward { (a0, b0) } else { (b0, a0) };
                let mut cur: &Curve = &edge.curve;
                while let Curve::SurfaceIntersection { leader, .. } = cur {
                    cur = leader;
                }
                match cur {
                    Curve::Line { .. } => {
                        segs.push(ExactSeg2::Line { a, b, lo: [a[0].min(b[0]), a[1].min(b[1])], hi: [a[0].max(b[0]), a[1].max(b[1])] });
                    }
                    Curve::Circle { frame, radius } => {
                        let r = *radius;
                        let dt = resolve_circle_sweep(edge, v0, v1, frame, r)?;
                        let c = proj(frame.origin)?;
                        let ez = normalize3(cross3(frame.x_axis, frame.y_axis));
                        let sign_n = dot3(ez, normal);
                        if sign_n.abs() < 1.0 - 1e-5 {
                            return None;
                        }
                        let sweep = dt * sign_n.signum() * if oe.forward { 1.0 } else { -1.0 };
                        let start = (a[1] - c[1]).atan2(a[0] - c[0]);
                        // Verify arc end matches `b`.
                        let end_pt = [c[0] + r * (start + sweep).cos(), c[1] + r * (start + sweep).sin()];
                        if (end_pt[0] - b[0]).hypot(end_pt[1] - b[1]) > (edge.tolerance * 10.0).max(1e-3) {
                            return None;
                        }
                        Self::push_arc(&mut segs, c, r, start, sweep);
                    }
                    Curve::Spline { .. } | Curve::RationalSpline { .. } => {
                        let [t0, t1] = edge.interval;
                        let mut spans = spline_spans(cur, edge.interval)?;
                        for h in spans.iter_mut().flatten() {
                            let [x, y] = proj([h[0], h[1], h[2]])?;
                            h[0] = x;
                            h[1] = y;
                        }
                        if !Self::classify_spline_2d(&mut segs, a, b, oe.forward, &spans, t1 > t0, |f| eval_nurbs_curve(cur, t0 + f * (t1 - t0)).and_then(|(p, _)| proj(p))) {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
        }
        if segs.is_empty() {
            return None;
        }
        Some(Self { origin, u_axis, v_axis, normal, segs })
    }

    fn classify_spline_2d(
        out: &mut Vec<ExactSeg2>,
        a: [f64; 2],
        b: [f64; 2],
        forward: bool,
        spans: &[Vec<[f64; 4]>],
        increasing: bool,
        sample: impl Fn(f64) -> Option<[f64; 2]>,
    ) -> bool {
        let mut pts = [[0.0; 2]; 9];
        for (i, slot) in pts.iter_mut().enumerate() {
            let f = (i as f64) / 8.0;
            let Some(p) = sample(if forward { f } else { 1.0 - f }) else {
                return false;
            };
            *slot = p;
        }
        if (pts[0][0] - a[0]).hypot(pts[0][1] - a[1]) > 1e-4 || (pts[8][0] - b[0]).hypot(pts[8][1] - b[1]) > 1e-4 {
            return false;
        }
        // Check straight line first.
        let ab = [b[0] - a[0], b[1] - a[1]];
        let len = ab[0].hypot(ab[1]);
        if len > 1e-12 {
            let is_line = spans.iter().flatten().all(|p| {
                let ap = [p[0] - a[0], p[1] - a[1]];
                let perp = (ab[0] * ap[1] - ab[1] * ap[0]).abs() / len;
                let along = (ab[0] * ap[0] + ab[1] * ap[1]) / len;
                let slack = 1e-6 * len.min(1.0);
                perp <= 1e-6 && (-slack..=len + slack).contains(&along)
            });
            if is_line {
                out.push(ExactSeg2::Line { a, b, lo: [a[0].min(b[0]), a[1].min(b[1])], hi: [a[0].max(b[0]), a[1].max(b[1])] });
                return true;
            }
        }
        // Fit exact circular arc through (pts[0], pts[4], pts[8]) and verify all 9 points.
        let (p0, pm, p1) = (pts[0], pts[4], pts[8]);
        let ax = pm[0] - p0[0];
        let ay = pm[1] - p0[1];
        let bx = p1[0] - p0[0];
        let by = p1[1] - p0[1];
        let d = 2.0 * (ax * by - ay * bx);
        if d.abs() <= 1e-12 {
            return false;
        }
        let a2 = ax * ax + ay * ay;
        let b2 = bx * bx + by * by;
        let cx = p0[0] + (by * a2 - ay * b2) / d;
        let cy = p0[1] + (ax * b2 - bx * a2) / d;
        let r = (p0[0] - cx).hypot(p0[1] - cy);
        if !(r.is_finite() && r > 1e-6) {
            return false;
        }
        if !pts.iter().all(|p| ((p[0] - cx).hypot(p[1] - cy) - r).abs() <= 1e-6) {
            return false;
        }
        // Accumulate monotonic signed angle sweep from pts[0]..pts[8].
        let mut sweep = 0.0_f64;
        let start = (p0[1] - cy).atan2(p0[0] - cx);
        for w in pts.windows(2) {
            let u0 = [w[0][0] - cx, w[0][1] - cy];
            let u1 = [w[1][0] - cx, w[1][1] - cy];
            sweep += (u0[0] * u1[1] - u0[1] * u1[0]).atan2(u0[0] * u1[0] + u0[1] * u1[1]);
        }
        if sweep.abs() <= 1e-9 || sweep.abs() > std::f64::consts::TAU + 1e-6 {
            return false;
        }
        let direction = if increasing == forward { sweep.signum() } else { -sweep.signum() };
        let certified: Option<f64> = spans.iter().map(|p| circular_span(p, [cx, cy], r, direction)).sum();
        if !certified.is_some_and(|angle| (angle - sweep.abs()).abs() <= 1e-9) {
            return false;
        }
        Self::push_arc(out, [cx, cy], r, start, sweep);
        true
    }

    /// Exact closest point and distance from prototype-space `pt` to this planar face.
    pub(crate) fn closest(&self, pt: [f64; 3]) -> ([f64; 3], f64) {
        let d = sub3(pt, self.origin);
        let signed = dot3(d, self.normal);
        let qu = dot3(d, self.u_axis);
        let qv = dot3(d, self.v_axis);
        let mut best_d2 = f64::INFINITY;
        let mut best_uv = [qu, qv];
        let mut winding = 0.0_f64;

        for seg in &self.segs {
            match *seg {
                ExactSeg2::Line { a, b, lo, hi } => {
                    let da = [a[0] - qu, a[1] - qv];
                    let db = [b[0] - qu, b[1] - qv];
                    winding += (da[0] * db[1] - da[1] * db[0]).atan2(da[0] * db[0] + da[1] * db[1]);

                    let dx = (lo[0] - qu).max(0.0).max(qu - hi[0]);
                    let dy = (lo[1] - qv).max(0.0).max(qv - hi[1]);
                    if dx * dx + dy * dy >= best_d2 {
                        continue;
                    }
                    let ab = [b[0] - a[0], b[1] - a[1]];
                    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
                    let t = if l2 > 1e-30 { (((qu - a[0]) * ab[0] + (qv - a[1]) * ab[1]) / l2).clamp(0.0, 1.0) } else { 0.0 };
                    let cp = [a[0] + t * ab[0], a[1] + t * ab[1]];
                    let d2 = (cp[0] - qu).powi(2) + (cp[1] - qv).powi(2);
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_uv = cp;
                    }
                }
                ExactSeg2::Arc { a, b, c, r, start, sweep, lo, hi } => {
                    let da = [a[0] - qu, a[1] - qv];
                    let db = [b[0] - qu, b[1] - qv];
                    let cross = da[0] * db[1] - da[1] * db[0];
                    let dot = da[0] * db[0] + da[1] * db[1];
                    let qc = [qu - c[0], qv - c[1]];
                    let q_r2 = qc[0] * qc[0] + qc[1] * qc[1];
                    if q_r2 < r * r && cross.abs() <= 1e-15 * (r * r) && dot < 0.0 {
                        // `q` lies directly on the open chord `a -> b` (e.g. circle center of a
                        // 180° semicircle): the arc sweeps ±PI around `q` in `sweep`'s direction.
                        winding += sweep.signum() * std::f64::consts::PI;
                    } else {
                        winding += cross.atan2(dot);
                        if q_r2 < r * r {
                            if sweep > 0.0 && cross < 0.0 {
                                winding += std::f64::consts::TAU;
                            } else if sweep < 0.0 && cross > 0.0 {
                                winding -= std::f64::consts::TAU;
                            }
                        }
                    }

                    let dx = (lo[0] - qu).max(0.0).max(qu - hi[0]);
                    let dy = (lo[1] - qv).max(0.0).max(qv - hi[1]);
                    if dx * dx + dy * dy >= best_d2 {
                        continue;
                    }
                    let q_r = q_r2.sqrt();
                    let in_span = if q_r > 1e-12 {
                        let ang = qc[1].atan2(qc[0]);
                        let rel = if sweep > 0.0 { (ang - start).rem_euclid(std::f64::consts::TAU) } else { (start - ang).rem_euclid(std::f64::consts::TAU) };
                        rel <= sweep.abs() + 1e-12
                    } else {
                        false
                    };
                    let cp = if in_span {
                        [c[0] + r * qc[0] / q_r, c[1] + r * qc[1] / q_r]
                    } else {
                        let da2 = da[0] * da[0] + da[1] * da[1];
                        let db2 = db[0] * db[0] + db[1] * db[1];
                        if da2 <= db2 { a } else { b }
                    };
                    let d2 = (cp[0] - qu).powi(2) + (cp[1] - qv).powi(2);
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_uv = cp;
                    }
                }
            }
        }

        if best_d2 <= 1e-18 || winding.abs() > std::f64::consts::PI {
            let p3 = sub3(pt, scale3(self.normal, signed));
            (p3, signed.abs())
        } else {
            let p3 = [
                self.origin[0] + best_uv[0] * self.u_axis[0] + best_uv[1] * self.v_axis[0],
                self.origin[1] + best_uv[0] * self.u_axis[1] + best_uv[1] * self.v_axis[1],
                self.origin[2] + best_uv[0] * self.u_axis[2] + best_uv[1] * self.v_axis[2],
            ];
            (p3, (signed * signed + best_d2).sqrt())
        }
    }
}

/// Exact analytic closest-point oracle for an untrimmed cylindrical face (either a full 360°
/// cylinder between `z_lo..z_hi` or a 4-edge axial strip `theta in [start, start + sweep]`,
/// `z in [z_lo, z_hi]`), operating in prototype coordinates to machine precision.
#[derive(Clone, Debug)]
pub(crate) struct ExactCylStrip {
    origin: [f64; 3],
    x_axis: [f64; 3],
    y_axis: [f64; 3],
    z_axis: [f64; 3],
    radius: f64,
    z_lo: f64,
    z_hi: f64,
    span: Option<(f64, f64)>,
}

impl ExactCylStrip {
    fn from_brep_face(rec: &Brep, face_idx: usize) -> Option<Self> {
        use solidcore_record::brep::{Curve, Loop};
        let face = rec.faces.get(face_idx)?;
        let Surface::Cylinder { frame, radius } = &face.surface else {
            return None;
        };
        let r = *radius;
        if !(r.is_finite() && r > 1e-9) {
            return None;
        }
        let x_axis = normalize3(frame.x_axis);
        let z_axis = normalize3(cross3(x_axis, frame.y_axis));
        if norm3(x_axis) < 0.5 || norm3(z_axis) < 0.5 {
            return None;
        }
        let y_axis = cross3(z_axis, x_axis);
        let origin = frame.origin;
        let cyl_coords = |p: [f64; 3]| -> (f64, f64, f64) {
            let d = sub3(p, origin);
            let qx = dot3(d, x_axis);
            let qy = dot3(d, y_axis);
            let z = dot3(d, z_axis);
            (qx.hypot(qy), qy.atan2(qx), z)
        };

        // Helper: check a coaxial circle edge, returning (z, start_rad, signed_sweep_rad) along
        // `z_axis` in the edge's own direction (after `oe.forward` is applied by caller if needed).
        let check_coaxial_circle = |edge: &solidcore_record::brep::Edge, v0: [f64; 3], v1: [f64; 3]| -> Option<(f64, f64, f64)> {
            let mut cur = &edge.curve;
            while let Curve::SurfaceIntersection { leader, .. } = cur {
                cur = leader;
            }
            let Curve::Circle { frame: cframe, radius: cr } = cur else {
                return None;
            };
            let tol = (edge.tolerance * 10.0).max(1e-4);
            if (*cr - r).abs() > tol {
                return None;
            }
            let dc = sub3(cframe.origin, origin);
            let zc = dot3(dc, z_axis);
            if norm3(sub3(dc, scale3(z_axis, zc))) > tol {
                return None;
            }
            let ez = normalize3(cross3(cframe.x_axis, cframe.y_axis));
            let sgn = dot3(ez, z_axis);
            if sgn.abs() < 1.0 - 1e-5 {
                return None;
            }
            let dt = resolve_circle_sweep(edge, v0, v1, cframe, *cr)?;
            let sweep = dt * sgn.signum();
            let (r0, a0, z0) = cyl_coords(v0);
            let (r1, _, z1) = cyl_coords(v1);
            if (r0 - r).abs() > tol || (r1 - r).abs() > tol || (z0 - zc).abs() > tol || (z1 - zc).abs() > tol {
                return None;
            }
            Some((zc, a0, sweep))
        };

        if face.loops.len() == 2 {
            // Case 1: Full 360° cylinder with two constant-z coaxial circular boundary loops.
            let mut zs = [0.0_f64; 2];
            for (li, lp) in face.loops.iter().enumerate() {
                let Loop::Edges { edges } = lp else {
                    return None;
                };
                if edges.is_empty() {
                    return None;
                }
                let mut z_ref: Option<f64> = None;
                let mut total_sweep = 0.0_f64;
                for oe in edges {
                    let edge = rec.edges.get(oe.edge as usize)?;
                    let v0 = rec.vertices.get(edge.vertices[0] as usize)?.point;
                    let v1 = rec.vertices.get(edge.vertices[1] as usize)?.point;
                    let (zc, _, sweep) = check_coaxial_circle(edge, v0, v1)?;
                    if let Some(zr) = z_ref {
                        if (zc - zr).abs() > (edge.tolerance * 10.0).max(1e-4) {
                            return None;
                        }
                    } else {
                        z_ref = Some(zc);
                    }
                    total_sweep += if oe.forward { sweep } else { -sweep };
                }
                if (total_sweep.abs() - std::f64::consts::TAU).abs() > 1e-4 {
                    return None;
                }
                zs[li] = z_ref?;
            }
            let (z_lo, z_hi) = if zs[0] <= zs[1] { (zs[0], zs[1]) } else { (zs[1], zs[0]) };
            if z_hi <= z_lo + 1e-9 {
                return None;
            }
            return Some(Self { origin, x_axis, y_axis, z_axis, radius: r, z_lo, z_hi, span: None });
        }

        if face.loops.len() == 1 {
            // Case 2: 4-edge axial strip (2 axial lines + 2 coaxial arcs with matching angular
            // span), or a 4-edge seamed full 360° cylinder (2 full circles + 2 coincident seam lines).
            let Loop::Edges { edges } = &face.loops[0] else {
                return None;
            };
            if edges.len() != 4 {
                return None;
            }
            let is_straight_3d = |edge: &solidcore_record::brep::Edge, cur: &Curve, v0: [f64; 3], v1: [f64; 3], tol: f64| -> bool {
                match cur {
                    Curve::Line { .. } => true,
                    Curve::Spline { .. } | Curve::RationalSpline { .. } => {
                        let Some(spans) = spline_spans(cur, edge.interval) else { return false };
                        for (t, vertex) in edge.interval.into_iter().zip([v0, v1]) {
                            let Some((p, _)) = eval_nurbs_curve(cur, t) else { return false };
                            if norm3(sub3(p, vertex)) > tol {
                                return false;
                            }
                        }
                        let ab = sub3(v1, v0);
                        let len = norm3(ab);
                        if len <= 1e-12 {
                            return false;
                        }
                        let dir = scale3(ab, 1.0 / len);
                        for &[x, y, z, _] in spans.iter().flatten() {
                            let ap = sub3([x, y, z], v0);
                            let along = dot3(ap, dir);
                            let perp = norm3(sub3(ap, scale3(dir, along)));
                            if perp > tol || along < -tol || along > len + tol {
                                return false;
                            }
                        }
                        true
                    }
                    _ => false,
                }
            };
            let mut arcs: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(2); // (z, start, pos_sweep, tol)
            let mut lines: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(2); // (angle, z_lo, z_hi, tol)
            for oe in edges {
                let edge = rec.edges.get(oe.edge as usize)?;
                let v0 = rec.vertices.get(edge.vertices[0] as usize)?.point;
                let v1 = rec.vertices.get(edge.vertices[1] as usize)?.point;
                let tol = (edge.tolerance * 10.0).max(1e-4);
                let mut cur = &edge.curve;
                while let Curve::SurfaceIntersection { leader, .. } = cur {
                    cur = leader;
                }
                match cur {
                    Curve::Circle { .. } => {
                        let (zc, a0, sweep) = check_coaxial_circle(edge, v0, v1)?;
                        if sweep.abs() <= 1e-7 || sweep.abs() > std::f64::consts::TAU + 1e-4 {
                            return None;
                        }
                        let (start, pos_sweep) = if sweep > 0.0 { (a0, sweep) } else { (a0 + sweep, -sweep) };
                        arcs.push((zc, start.rem_euclid(std::f64::consts::TAU), pos_sweep, tol));
                    }
                    _ if is_straight_3d(edge, cur, v0, v1, tol) => {
                        let (r0, a0, z0) = cyl_coords(v0);
                        let (r1, a1, z1) = cyl_coords(v1);
                        if (r0 - r).abs() > tol || (r1 - r).abs() > tol {
                            return None;
                        }
                        let da = (a1 - a0 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
                        if da.abs() * r > tol {
                            return None;
                        }
                        lines.push((a0, z0.min(z1), z0.max(z1), tol));
                    }
                    _ => return None,
                }
            }
            if arcs.len() != 2 || lines.len() != 2 {
                return None;
            }
            let z_lo = arcs[0].0.min(arcs[1].0);
            let z_hi = arcs[0].0.max(arcs[1].0);
            if z_hi <= z_lo + 1e-9 {
                return None;
            }
            let tol = arcs[0].3.max(arcs[1].3).max(lines[0].3).max(lines[1].3);
            let ang_tol = (tol / r).max(1e-5);
            let ang_diff = |a: f64, b: f64| ((a - b + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI).abs();
            if (arcs[0].2 - std::f64::consts::TAU).abs() <= 1e-4 && (arcs[1].2 - std::f64::consts::TAU).abs() <= 1e-4 {
                if ang_diff(lines[0].0, lines[1].0) > ang_tol {
                    return None;
                }
                for &(_, lz0, lz1, _) in &lines {
                    if (lz0 - z_lo).abs() > tol || (lz1 - z_hi).abs() > tol {
                        return None;
                    }
                }
                return Some(Self { origin, x_axis, y_axis, z_axis, radius: r, z_lo, z_hi, span: None });
            }
            if arcs[0].2 >= std::f64::consts::TAU - 1e-4 || arcs[1].2 >= std::f64::consts::TAU - 1e-4 {
                return None;
            }
            if ang_diff(arcs[0].1, arcs[1].1) > ang_tol || (arcs[0].2 - arcs[1].2).abs() > ang_tol {
                return None;
            }
            let start = arcs[0].1;
            let sweep = arcs[0].2;
            let end = (start + sweep).rem_euclid(std::f64::consts::TAU);
            for &(la, lz0, lz1, _) in &lines {
                if (lz0 - z_lo).abs() > tol || (lz1 - z_hi).abs() > tol {
                    return None;
                }
                if ang_diff(la, start) > ang_tol && ang_diff(la, end) > ang_tol {
                    return None;
                }
            }
            return Some(Self { origin, x_axis, y_axis, z_axis, radius: r, z_lo, z_hi, span: Some((start, sweep)) });
        }

        None
    }

    pub(crate) fn closest(&self, pt: [f64; 3]) -> ([f64; 3], f64) {
        let d = sub3(pt, self.origin);
        let z = dot3(d, self.z_axis).clamp(self.z_lo, self.z_hi);
        let qx = dot3(d, self.x_axis);
        let qy = dot3(d, self.y_axis);
        let rho = qx.hypot(qy);
        let r = self.radius;
        let (cx, cy) = match self.span {
            None => {
                if rho > 1e-12 {
                    (r * qx / rho, r * qy / rho)
                } else {
                    (r, 0.0)
                }
            }
            Some((start, sweep)) => {
                let in_span = if rho > 1e-12 { (qy.atan2(qx) - start).rem_euclid(std::f64::consts::TAU) <= sweep + 1e-12 } else { false };
                if in_span {
                    (r * qx / rho, r * qy / rho)
                } else {
                    let a0 = (r * start.cos(), r * start.sin());
                    let a1 = (r * (start + sweep).cos(), r * (start + sweep).sin());
                    let d0 = (qx - a0.0).powi(2) + (qy - a0.1).powi(2);
                    let d1 = (qx - a1.0).powi(2) + (qy - a1.1).powi(2);
                    if d0 <= d1 { a0 } else { a1 }
                }
            }
        };
        let cp = [
            self.origin[0] + cx * self.x_axis[0] + cy * self.y_axis[0] + z * self.z_axis[0],
            self.origin[1] + cx * self.x_axis[1] + cy * self.y_axis[1] + z * self.z_axis[1],
            self.origin[2] + cx * self.x_axis[2] + cy * self.y_axis[2] + z * self.z_axis[2],
        ];
        (cp, norm3(sub3(pt, cp)))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ExactFaceOracle {
    Planar(ExactPlanarFace),
    CylStrip(ExactCylStrip),
}

impl ExactFaceOracle {
    pub(crate) fn closest(&self, pt: [f64; 3]) -> ([f64; 3], f64) {
        match self {
            Self::Planar(p) => p.closest(pt),
            Self::CylStrip(c) => c.closest(pt),
        }
    }
}

/// Exact analytic divergence-theorem volume for a closed B-rep bounded by planes, cylinders,
/// cones, and spheres:
///   V = (1/3) * sum_f integral_f ((p - o0) . n) dA
/// where each face's vector area `N_f = integral_f n dA = (1/2) * sum_e integral_e ((p - o0) x dp)`
/// uses closed forms for lines, circles and polylines, and quadrature for splines. Verified by
/// Gauss closure (`||sum N_f|| == 0`) and cross-checked against the independent tessellation
/// signed volume `mesh_vol`; returns `None` conservatively on any discrepancy so the caller falls
/// back to `body.volume(1e-5)`.
fn analytic_closed_volume(rec: &Brep, face_areas: &[f64], radial_signs: &[Option<f64>], o0: [f64; 3], total_area: f64, mesh_vol: f64) -> Option<f64> {
    use solidcore_record::brep::{Loop, Shell};

    if rec.shells.is_empty() || face_areas.len() != rec.faces.len() || !(total_area > 0.0) {
        return None;
    }
    let mut sum_i = 0.0_f64;
    let mut net_n = [0.0_f64; 3];
    let mut visited = 0usize;

    for shell in &rec.shells {
        let Shell::Faces { faces, wires } = shell else {
            return None;
        };
        if !wires.is_empty() {
            return None;
        }
        for of in faces {
            let fi = of.face as usize;
            let face = rec.faces.get(fi)?;
            let fa = *face_areas.get(fi)?;
            visited += 1;

            let mut nf2 = [0.0_f64; 3];
            for lp in &face.loops {
                match lp {
                    Loop::Vertex { .. } => {}
                    Loop::Edges { edges } => {
                        for oe in edges {
                            let edge = rec.edges.get(oe.edge as usize)?;
                            let v0 = rec.vertices.get(edge.vertices[0] as usize)?.point;
                            let v1 = rec.vertices.get(edge.vertices[1] as usize)?.point;
                            let contrib = curve_cross_integral(edge, &edge.curve, v0, v1, o0)?;
                            if oe.forward {
                                nf2 = add3(nf2, contrib);
                            } else {
                                nf2 = sub3(nf2, contrib);
                            }
                        }
                    }
                }
            }
            let n_f = if of.forward { scale3(nf2, 0.5) } else { scale3(nf2, -0.5) };
            net_n = add3(net_n, n_f);

            let face_i = match &face.surface {
                Surface::Plane { origin, .. } | Surface::PlaneThrough { origin, .. } => dot3(sub3(*origin, o0), n_f),
                Surface::Cylinder { frame, radius } => {
                    let s = (*radial_signs.get(fi)?)?;
                    dot3(sub3(frame.origin, o0), n_f) + s * (*radius) * fa
                }
                Surface::Cone { frame, radius_at_origin, half_angle } => {
                    let tan_a = half_angle.tan();
                    if !tan_a.is_finite() || tan_a.abs() < 1e-12 {
                        return None;
                    }
                    let axis = normalize3(cross3(frame.x_axis, frame.y_axis));
                    let apex = sub3(frame.origin, scale3(axis, radius_at_origin / tan_a));
                    dot3(sub3(apex, o0), n_f)
                }
                Surface::Sphere { frame, radius } => {
                    let s = (*radial_signs.get(fi)?)?;
                    dot3(sub3(frame.origin, o0), n_f) + s * (*radius) * fa
                }
                Surface::BallPatch { center, radius } => {
                    let s = (*radial_signs.get(fi)?)?;
                    dot3(sub3(*center, o0), n_f) + s * (*radius) * fa
                }
                _ => return None,
            };
            if !face_i.is_finite() {
                return None;
            }
            sum_i += face_i;
        }
    }

    if visited != rec.faces.len() {
        return None;
    }
    if norm3(net_n) > 1e-5 * total_area.max(1.0) {
        return None;
    }
    let vol = sum_i / 3.0;
    if !(vol > 0.0 && vol.is_finite()) {
        return None;
    }
    if !(mesh_vol > 0.0 && (vol - mesh_vol).abs() <= 0.02 * vol) {
        return None;
    }
    Some(vol)
}

/// A plane face's outward normal where the body knows it, else the points either side of it
/// along `raw_n` (material on the `raw_n` side and air on the other flips it).
fn plane_side_probes(body: &Body, order: &Order, face_idx: usize, raw_n: [f64; 3], fallback_pt: [f64; 3]) -> Result<[f64; 3], [[f64; 3]; 2]> {
    if let Ok(Some(n)) = body.face_plane_normal(order, face_idx) {
        return Ok(normalize3(n.value));
    }
    let pt = body.face_internal_point(order, face_idx).unwrap_or(fallback_pt);
    let step = scale3(raw_n, 1e-2);
    Err([add3(pt, step), sub3(pt, step)])
}

#[cfg(test)]
mod wave4_oracle_tests {
    use super::*;

    fn analyze_for_test(body: Body) -> (Brep, Order, Body, Vec<f64>, Vec<Option<f64>>, f64, f64) {
        let (mut rec, order) = body.to_record().unwrap();
        canonicalize_brep_surfaces(&mut rec);
        let (bmin, bmax) = body.bounds().unwrap();
        let diag = norm3(sub3(bmax, bmin)).max(1.0);
        let (plan, _) = solidcore_tess::plan(&rec, &MeshTolerance::chord(0.01), diag).unwrap();
        let (mesh, _) = plan.evaluate();
        let mut tris_by_face: Vec<Vec<[[f64; 3]; 3]>> = vec![Vec::new(); rec.faces.len()];
        let mut nrms_by_face: Vec<Vec<[f64; 3]>> = vec![Vec::new(); rec.faces.len()];
        let mut mesh_vol6 = 0.0;
        for (ti, tri) in mesh.triangles.iter().enumerate() {
            let fi = mesh.tri_face[ti] as usize;
            let p = |i: u32| {
                let v = mesh.positions[i as usize];
                [v.x, v.y, v.z]
            };
            let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
            let n = normalize3(cross3(sub3(b, a), sub3(c, a)));
            mesh_vol6 += dot3(sub3(a, bmin), cross3(sub3(b, bmin), sub3(c, bmin)));
            tris_by_face[fi].push([a, b, c]);
            nrms_by_face[fi].push(n);
        }
        let mut face_areas = Vec::with_capacity(rec.faces.len());
        let mut radial_signs = vec![None; rec.faces.len()];
        let mut total_area = 0.0;
        for (fi, face) in rec.faces.iter().enumerate() {
            let fa = body.face_area(&order, fi, 1e-5).unwrap();
            face_areas.push(fa);
            total_area += fa;
            match &face.surface {
                Surface::Cylinder { frame, .. } => {
                    let axis = normalize3(cross3(frame.x_axis, frame.y_axis));
                    let (mut vote, mut wt) = (0.0, 0.0);
                    for (tri, nrm) in tris_by_face[fi].iter().zip(&nrms_by_face[fi]) {
                        let mid = [(tri[0][0] + tri[1][0] + tri[2][0]) / 3.0, (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0, (tri[0][2] + tri[1][2] + tri[2][2]) / 3.0];
                        let d = sub3(mid, frame.origin);
                        let rad = sub3(d, scale3(axis, dot3(d, axis)));
                        let rlen = norm3(rad);
                        if rlen > 1e-9 {
                            let ta = 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
                            vote += ta * dot3(*nrm, rad) / rlen;
                            wt += ta;
                        }
                    }
                    if wt > 1e-12 && vote.abs() > 0.8 * wt {
                        radial_signs[fi] = Some(vote.signum());
                    }
                }
                Surface::Sphere { frame, .. } => {
                    let (mut vote, mut wt) = (0.0, 0.0);
                    for (tri, nrm) in tris_by_face[fi].iter().zip(&nrms_by_face[fi]) {
                        let mid = [(tri[0][0] + tri[1][0] + tri[2][0]) / 3.0, (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0, (tri[0][2] + tri[1][2] + tri[2][2]) / 3.0];
                        let rad = sub3(mid, frame.origin);
                        let rlen = norm3(rad);
                        if rlen > 1e-9 {
                            let ta = 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
                            vote += ta * dot3(*nrm, rad) / rlen;
                            wt += ta;
                        }
                    }
                    if wt > 1e-12 && vote.abs() > 0.8 * wt {
                        radial_signs[fi] = Some(vote.signum());
                    }
                }
                _ => {}
            }
        }
        (rec, order, body, face_areas, radial_signs, total_area, mesh_vol6 / 6.0)
    }

    #[test]
    fn rational_spline_box_volume_is_translation_invariant() {
        use crate::brep_ops::{mat_translate, prim_box};
        use solidcore_record::brep::Curve;

        for shift in [0.0, 10_000.0] {
            let body = prim_box(6.0, 4.0, 2.0).unwrap();
            body.transform(&mat_translate(shift, shift, shift)).unwrap();
            let (anchor, _) = body.bounds().unwrap();
            let (mut rec, _, _, areas, signs, total, mesh) = analyze_for_test(body);
            // Same straight edges, with nonuniform speed and exactly representable weights.
            for edge in &mut rec.edges {
                let [a, b] = edge.vertices.map(|i| rec.vertices[i as usize].point);
                let w = 65.0 / 64.0;
                edge.interval = [0.0, 1.0];
                edge.curve = Curve::RationalSpline { knots: vec![0.0, 0.0, 1.0, 1.0], homogeneous: vec![[a[0], a[1], a[2], 1.0], [b[0] * w, b[1] * w, b[2] * w, w]] };
            }
            let vol = analytic_closed_volume(&rec, &areas, &signs, anchor, total, mesh).unwrap();
            assert!((vol - 48.0).abs() < 1e-12, "shift={shift}, volume={vol}");

            // The rational quarter circle ((1-t²), 2t) / (1+t²) sweeps area π/4.
            let curve = Curve::RationalSpline {
                knots: vec![0., 0., 0., 1., 1., 1.],
                homogeneous: vec![[shift + 1., shift, shift, 1.], [shift + 1., shift + 1., shift, 1.], [2. * shift, 2. * (shift + 1.), 2. * shift, 2.]],
            };
            let a = [shift + 1., shift, shift];
            let b = [shift, shift + 1., shift];
            let area = curve_cross_integral(&rec.edges[0], &curve, a, b, [shift; 3]).unwrap();
            assert!((area[2] - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        }
    }

    #[test]
    fn planar_oracle_rejects_spline_wiggles_between_samples() {
        use solidcore_record::brep::{Curve, Loop};

        let (mut rec, _) = crate::brep_ops::prim_box(8.0, 8.0, 8.0).unwrap().to_record().unwrap();
        let Loop::Edges { edges } = &rec.faces[0].loops[0] else { panic!() };
        let idx = edges[0].edge as usize;
        let [a, b] = rec.edges[idx].vertices.map(|i| rec.vertices[i as usize].point);
        let [c, d] = rec.edges[edges[1].edge as usize].vertices.map(|i| rec.vertices[i as usize].point);
        let across = sub3(d, c);
        rec.edges[idx].interval = [0.0, 1.0];
        // In the face plane, all nine old probes coincide with a line or arc.
        // Between probes the path alternates to either side of that candidate.
        let center = scale3(add3(add3(a, b), across), 0.5);
        for arc in [false, true] {
            let knots: Vec<_> = (0..=16).map(|i| i as f64 / 16.0).collect();
            let points = knots
                .iter()
                .enumerate()
                .map(|(i, &t)| {
                    let p = if arc {
                        let (sin, cos) = (t * std::f64::consts::FRAC_PI_2).sin_cos();
                        add3(center, add3(scale3(sub3(a, center), cos), scale3(sub3(b, center), sin)))
                    } else {
                        add3(a, scale3(sub3(b, a), t))
                    };
                    let offset = [0.0, 0.1, 0.0, -0.1][i % 4];
                    add3(p, scale3(across, offset))
                })
                .collect();
            rec.edges[idx].curve = Curve::Spline { knots: [vec![0.0], knots, vec![1.0]].concat(), points };
            assert!(ExactPlanarFace::from_brep_face(&rec, 0).is_none(), "arc={arc}");
        }
        // Keep a genuine rational quarter circle on the fast path.
        let mid = sub3(add3(a, b), center);
        let w = std::f64::consts::FRAC_1_SQRT_2;
        rec.edges[idx].curve = Curve::RationalSpline {
            knots: vec![0., 0., 0., 1., 1., 1.],
            homogeneous: vec![[a[0], a[1], a[2], 1.], [mid[0] * w, mid[1] * w, mid[2] * w, w], [b[0], b[1], b[2], 1.]],
        };
        assert!(ExactPlanarFace::from_brep_face(&rec, 0).is_some());
    }

    #[test]
    fn analytic_closed_volume_matches_solidcore_on_bosses_bores_and_cones() {
        use solidcore_ops::boolean::{BooleanOp, boolean};
        let plate = crate::brep_ops::prim_box(20.0, 14.0, 4.0).unwrap();
        let hole = crate::brep_ops::prim_cylinder('z', 3.0, 10.0).unwrap();
        let bored_plate = boolean(plate, hole, BooleanOp::Subtract).unwrap().unwrap();
        let rounded_plate = crate::brep_ops::extrude_regions(&crate::brep_ops::rounded_rect_2d(16.0, 10.0, 2.5).unwrap(), 'z', -1.0, 3.0).unwrap();
        let hole2 = crate::brep_ops::prim_cylinder('z', 3.0, 10.0).unwrap();
        let rounded_bored = boolean(rounded_plate, hole2, BooleanOp::Subtract).unwrap().unwrap();
        let cone = crate::brep_ops::prim_cone_z(5.0, 2.0, 0.0, 8.0).unwrap();

        for (label, body) in [
            ("box", crate::brep_ops::prim_box(12.0, 8.0, 5.0).unwrap()),
            ("cylinder", crate::brep_ops::prim_cylinder('z', 4.5, 9.0).unwrap()),
            ("bored_plate", bored_plate),
            ("rounded_bored", rounded_bored),
            ("cone", cone),
        ] {
            let expected = body.volume(1e-7).unwrap();
            let (bmin, _) = body.bounds().unwrap();
            let (rec, _order, _body, areas, signs, total_area, mesh_vol) = analyze_for_test(body);
            let got = analytic_closed_volume(&rec, &areas, &signs, bmin, total_area, mesh_vol).unwrap_or_else(|| panic!("{label}: analytic_closed_volume returned None"));
            let rel = (got - expected).abs() / expected.abs().max(1e-9);
            assert!(rel < 1e-6, "{label}: got={got} expected={expected} rel={rel:.3e}");
        }
    }

    #[test]
    fn exact_planar_and_cyl_oracles_match_solidcore_closest_to_point() {
        use solidcore_ops::boolean::{BooleanOp, boolean};
        let rounded = crate::brep_ops::extrude_regions(&crate::brep_ops::rounded_rect_2d(16.0, 10.0, 2.5).unwrap(), 'z', 0.0, 4.0).unwrap();
        let hole = crate::brep_ops::prim_cylinder('z', 2.0, 10.0).unwrap();
        let body = boolean(rounded, hole, BooleanOp::Subtract).unwrap().unwrap();
        let (mut raw_rec, _) = body.to_record().unwrap();
        canonicalize_brep_surfaces(&mut raw_rec);
        let step_text = crate::step_io::write_step_products(
            &[crate::step_io::StepProductInput { name: "oracle_plate".into(), bodies: vec![("plate".into(), Arc::new(raw_rec), None)], children: vec![], pmi: Default::default() }],
            0,
            "AP242DIS",
            "oracle_plate.step",
            "oracle test",
        )
        .unwrap();
        let dir = crate::verify::TempDir::new("wave4-oracle-unit-").unwrap();
        let step_path = dir.path.join("oracle_plate.step");
        std::fs::write(&step_path, step_text).unwrap();
        let loaded = crate::step_io::read_step(&step_path, None, 0.01).unwrap();
        let placed = &loaded.bodies[0];
        let (mut rec, order) = placed.body.to_record().unwrap();
        canonicalize_brep_surfaces(&mut rec);

        let probes = [
            [0.0, 0.0, 2.0],   // on hole axis (inside bore; projects onto hole center)
            [2.0, 0.0, 2.0],   // on bore wall
            [5.0, 2.0, 4.5],   // above top planar face (interior)
            [0.5, 0.5, 4.5],   // above hole in top planar face (exterior of face!)
            [9.5, 6.5, 2.0],   // outside rounded corner cylinder strip
            [7.0, 4.0, -1.0],  // below rounded corner
            [-10.0, 0.0, 6.0], // far outside
        ];

        let mut planar_checked = 0usize;
        let mut cyl_checked = 0usize;
        for (fi, face) in rec.faces.iter().enumerate() {
            let oracle = match face.surface {
                Surface::Plane { .. } | Surface::PlaneThrough { .. } => {
                    planar_checked += 1;
                    ExactFaceOracle::Planar(ExactPlanarFace::from_brep_face(&rec, fi).unwrap_or_else(|| panic!("planar face {fi} oracle missing")))
                }
                Surface::Cylinder { .. } => {
                    cyl_checked += 1;
                    ExactFaceOracle::CylStrip(ExactCylStrip::from_brep_face(&rec, fi).unwrap_or_else(|| panic!("cylinder face {fi} oracle missing")))
                }
                _ => continue,
            };
            for &pt in &probes {
                let (got_cp, got_d) = oracle.closest(pt);
                let cl = placed.body.closest_to_point(&order, &[fi], &[], pt).unwrap().unwrap();
                assert!((got_d - cl.distance).abs() < 1e-5, "face {fi} probe {pt:?}: oracle d={got_d} vs solidcore d={} (cp={got_cp:?} vs {:?})", cl.distance, cl.to);
            }
        }
        assert!(planar_checked >= 6, "expected >=6 planar faces, got {planar_checked}");
        assert!(cyl_checked >= 5, "expected >=5 cylinder faces (4 corners + 1 bore), got {cyl_checked}");
    }
}
