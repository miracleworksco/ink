use super::*;

fn dummy_plane_face(edges: &[u32]) -> b::Face {
    b::Face {
        surface: Surface::Plane { origin: [0.0, 0.0, 0.0], u_axis: [1.0, 0.0, 0.0], v_axis: [0.0, 1.0, 0.0] },
        nurbs: None,
        domain: [[0.0, 1.0], [0.0, 1.0]],
        loops: vec![Loop::Edges {
            edges: edges
                .iter()
                .map(|&e| OrientedEdge { edge: e, forward: true, pcurve: Curve2::Spline { knots: vec![0.0, 0.0, 1.0, 1.0], points: vec![[0.0, 0.0], [1.0, 0.0]] }.into() })
                .collect(),
        }],
    }
}

fn empty_brep_with_faces(faces: Vec<b::Face>) -> Brep {
    Brep { version: 1, faces, edges: Vec::new(), vertices: Vec::new(), shells: Vec::new(), regions: Vec::new(), tolerance: 1e-6 }
}

#[test]
fn faceted_cylinder_24_gon_is_detected() {
    // 24 adjacent planar facets around Z meeting at 15 deg dihedral angles.
    let n = 24usize;
    let mut faces = Vec::with_capacity(n);
    let mut normals = HashMap::new();
    for i in 0..n {
        let e_left = i as u32;
        let e_right = ((i + 1) % n) as u32;
        faces.push(dummy_plane_face(&[e_left, e_right]));
        let ang = (i as f64) * TAU / (n as f64);
        normals.insert(i, [ang.cos(), ang.sin(), 0.0]);
    }
    let rec = empty_brep_with_faces(faces);
    let warn = detect_faceted_warning_for_solid(&rec, &normals);
    assert!(warn.as_deref().is_some_and(|w| w.contains("contiguous faceted chain of 24")), "expected faceted chain warning, got {warn:?}");
}

#[test]
fn cnc_plate_with_24_angled_lightning_pockets_is_not_flagged() {
    // 8 disjoint triangular pockets (24 angled walls at distinct angles around Y),
    // meeting at 60 deg / 120 deg sharp corners — must NOT trip faceted-cylinder warning.
    let mut faces = Vec::new();
    let mut normals = HashMap::new();
    let mut next_edge = 0u32;
    for pocket in 0..8usize {
        let base_ang = (pocket as f64) * 0.13; // distinct angles per pocket
        let e0 = next_edge;
        let e1 = next_edge + 1;
        let e2 = next_edge + 2;
        next_edge += 3;
        let tri_edges = [(e0, e1), (e1, e2), (e2, e0)];
        for (k, (ea, eb)) in tri_edges.into_iter().enumerate() {
            let fi = faces.len();
            faces.push(dummy_plane_face(&[ea, eb]));
            let ang = base_ang + (k as f64) * (TAU / 3.0);
            normals.insert(fi, [ang.cos(), 0.0, ang.sin()]);
        }
    }
    let rec = empty_brep_with_faces(faces);
    let warn = detect_faceted_warning_for_solid(&rec, &normals);
    assert!(warn.is_none(), "CNC pocketed plate falsely flagged as faceted: {warn:?}");
}

fn op(axes: [Option<[f64; 3]>; 3], origin: [f64; 3], scales: [Option<f64>; 3]) -> product::Operator {
    product::Operator { axis1: axes[0], axis2: axes[1], axis3: axes[2], origin, scale: scales[0], scale2: scales[1], scale3: scales[2] }
}

fn apply(m: &[[f64; 4]; 4], p: [f64; 3]) -> [f64; 3] {
    let mut out = [m[3][0], m[3][1], m[3][2]];
    for (k, o) in out.iter_mut().enumerate() {
        *o += p[0] * m[0][k] + p[1] * m[1][k] + p[2] * m[2][k];
    }
    out
}

fn assert_mat(got: [[f64; 4]; 4], want: [[f64; 4]; 4]) {
    for r in 0..4 {
        for c in 0..4 {
            assert!((got[r][c] - want[r][c]).abs() < 1e-12, "[{r}][{c}]: got {got:?}\nwant {want:?}");
        }
    }
}

/// OCCT writes `Mirror(x = 0) · Translate(+50, 0, 0)` as right-handed axes
/// (1,0,0)/(0,-1,0)/(0,0,-1), `local_origin = t/s = (+50, 0, 0)`, `scale = 1/s = -1`.
#[test]
fn occt_negative_scale_operator_is_read_in_occts_convention() {
    let o = op([Some([1.0, 0.0, 0.0]), Some([0.0, -1.0, 0.0]), Some([0.0, 0.0, -1.0])], [50.0, 0.0, 0.0], [Some(-1.0), None, None]);
    let want = [[-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [-50.0, 0.0, 0.0, 1.0]];
    // Negative scale is OCCT-only (ISO WR1 forbids it), so the header does not matter.
    assert_mat(eval_operator(&o, true).unwrap(), want);
    assert_mat(eval_operator(&o, false).unwrap(), want);
    // A point reflection about the origin: (+50, 0, 0) -> (-50, 0, 0).
    let pr = op([None, None, None], [0.0; 3], [Some(-1.0), None, None]);
    let m = eval_operator(&pr, true).unwrap();
    assert_eq!(apply(&m, [50.0, 0.0, 5.0]), [-50.0, 0.0, -5.0]);
}

/// OCCT writes `Scale(2) · Translate(10, 0, 0)` (p -> 2p + 20) as `scale = 0.5`,
/// `local_origin = (10, 0, 0)`; an ISO writer's `scale = 0.5` is p -> 0.5p + origin.
#[test]
fn scaled_operator_follows_the_writer_convention() {
    let o = op([None, None, None], [10.0, 0.0, 0.0], [Some(0.5), None, None]);
    let occt = eval_operator(&o, true).unwrap();
    assert_eq!(apply(&occt, [1.0, 0.0, 0.0]), [22.0, 0.0, 0.0]);
    let iso = eval_operator(&o, false).unwrap();
    assert_eq!(apply(&iso, [1.0, 0.0, 0.0]), [10.5, 0.0, 0.0]);
}

/// ISO 10303-42 writes a reflection as a left-handed basis with `scale = +1`; `axis3` keeps
/// its sign (forcing `axis1 × axis2` would turn the mirror into a half-turn).
#[test]
fn iso_left_handed_operator_is_a_reflection() {
    let o = op([Some([-1.0, 0.0, 0.0]), Some([0.0, 1.0, 0.0]), Some([0.0, 0.0, 1.0])], [50.0, 0.0, 0.0], [Some(1.0), None, None]);
    for occt in [false, true] {
        let m = eval_operator(&o, occt).unwrap();
        assert_mat(m, [[-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [50.0, 0.0, 0.0, 1.0]]);
        assert!(crate::brep_ops::mat_det3(&m) < 0.0);
    }
    // Absent axis3 is axis1 x axis2 (right-handed): a half-turn about y, not a mirror.
    let rh = op([Some([-1.0, 0.0, 0.0]), Some([0.0, 1.0, 0.0]), None], [0.0; 3], [None, None, None]);
    let m = eval_operator(&rh, false).unwrap();
    assert_eq!(m[2][..3], [0.0, 0.0, -1.0]);
}

#[test]
fn non_uniform_negative_scale_and_axis_orthonormalization() {
    let o = op([None, None, None], [0.0; 3], [Some(1.0), Some(2.0), Some(-1.0)]);
    let m = eval_operator(&o, false).unwrap();
    assert_eq!(apply(&m, [1.0, 1.0, 1.0]), [1.0, 2.0, -1.0]);
    // Skewed axis2 is made square to axis1 (base_axis), keeping its side.
    let sk = op([Some([2.0, 0.0, 0.0]), Some([1.0, 1.0, 0.0]), None], [0.0; 3], [None, None, None]);
    assert_mat(eval_operator(&sk, false).unwrap(), IDENTITY4);
    // axis2 collinear with axis1 falls back to the default direction.
    let col = op([Some([0.0, 1.0, 0.0]), Some([0.0, 2.0, 0.0]), None], [0.0; 3], [None; 3]);
    let m = eval_operator(&col, false).unwrap();
    assert_eq!(m[1][..3], [1.0, 0.0, 0.0]);
}

#[test]
fn degenerate_operators_are_refused() {
    let zero = op([None, None, None], [0.0; 3], [Some(0.0), None, None]);
    assert!(eval_operator(&zero, false).unwrap_err().contains("scale"));
    let nan = op([None, None, None], [0.0; 3], [Some(f64::NAN), None, None]);
    assert!(eval_operator(&nan, true).is_err());
    let zero3 = op([None, None, None], [0.0; 3], [Some(1.0), Some(1.0), Some(0.0)]);
    assert!(eval_operator(&zero3, false).unwrap_err().contains("scale3"));
    let axis = op([Some([0.0; 3]), None, None], [0.0; 3], [None; 3]);
    assert!(eval_operator(&axis, false).unwrap_err().contains("axis1"));
    let flat = op([Some([1.0, 0.0, 0.0]), Some([0.0, 1.0, 0.0]), Some([1.0, 1.0, 0.0])], [0.0; 3], [None; 3]);
    assert!(eval_operator(&flat, false).unwrap_err().contains("axis3"));
}

/// A cylinder written as a cone of no angle (as other systems' files have it) is canonicalized to
/// the cylinder it is, so inspect / features / frames see a cylinder; so does a reflected one.
#[test]
fn a_cone_of_no_angle_is_canonicalized_to_a_cylinder() {
    let body = crate::brep_ops::prim_cylinder('z', 10.0, 20.0).unwrap();
    let mirror = [[-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [-50.0, 0.0, 0.0, 1.0]];
    body.transform(&mirror).unwrap();
    let (mut rec, _) = body.to_record().unwrap();
    let kinds = |rec: &Brep| rec.faces.iter().map(|f| surface_kind_name(&f.surface)).filter(|k| *k != "plane").collect::<Vec<_>>();
    assert_eq!(kinds(&rec), ["cylinder"], "a reflected cylinder");
    for face in &mut rec.faces {
        if let Surface::Cylinder { frame, radius } = &face.surface {
            face.surface = Surface::Cone { frame: frame.clone(), radius_at_origin: *radius, half_angle: 0.0 };
        }
    }
    assert_eq!(kinds(&rec), ["cone"]);
    for (angle, height, expected) in [(1e-16, 20., "cylinder"), (9e-11, 2e9, "cone")] {
        let mut tilted = rec.clone();
        for face in &mut tilted.faces {
            if let Surface::Cone { half_angle, .. } = &mut face.surface {
                *half_angle = angle;
            }
        }
        for v in &mut tilted.vertices {
            v.point[2] *= height / 20.;
        }
        canonicalize_brep_surfaces(&mut tilted);
        assert_eq!(kinds(&tilted), [expected]);
    }
    canonicalize_brep_surfaces(&mut rec);
    assert_eq!(kinds(&rec), ["cylinder"]);
    let Some(Surface::Cylinder { frame, radius }) = rec.faces.iter().map(|f| &f.surface).find(|s| matches!(s, Surface::Cylinder { .. })) else { unreachable!() };
    assert_eq!(*radius, 10.0);
    assert!((frame.origin[0] + 50.0).abs() < 1e-9 && frame.origin[1].abs() < 1e-9);
}

#[test]
fn decode_step_bytes_handles_utf8_and_latin1() {
    let utf8 = b"ISO-10303-21;\nHEADER;ENDSEC;".to_vec();
    assert_eq!(decode_step_bytes(utf8), "ISO-10303-21;\nHEADER;ENDSEC;");
    // Latin-1 bytes: 0xD8 = 'Ø', 0xB1 = '±', 0xFC = 'ü'
    let latin1 = vec![b'M', 0xFC, b'l', b'l', b'e', b'r', b' ', 0xD8, b'1', b'0', 0xB1, b'0'];
    assert_eq!(decode_step_bytes(latin1), "Müller Ø10±0");
}

#[test]
fn detect_step_units_is_entity_scoped_and_case_insensitive() {
    assert_eq!(detect_step_units("HEADER;ENDSEC;DATA;#1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.milli.,.metre.));"), "mm");
    assert_eq!(detect_step_units("DATA;#1=CONVERSION_BASED_UNIT('INCH',#2);#3=SI_UNIT(.MILLI.,.METRE.);"), "in (converted to mm by SolidCore)");
    assert_eq!(detect_step_units("DATA;#1=CONVERSION_BASED_UNIT('foot',#2);"), "ft (converted to mm by SolidCore)");
    assert_eq!(detect_step_units("DATA;#1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.));"), "m (converted to mm by SolidCore)");
    // Unrelated `$` in another entity must not turn `.NANO.` into metres.
    assert_eq!(detect_step_units("DATA;#1=FOO($);#2=SI_UNIT(.NANO.,.METRE.);"), "unspecified (assumed mm by SolidCore)");
}

#[test]
fn rigid_placed_solid_reflection_matches_transformed_body() {
    let body = crate::brep_ops::prim_box(10.0, 20.0, 30.0).unwrap();
    let (_, order) = body.to_record().unwrap();
    let mirror = [[-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [40.0, -10.0, 5.0, 1.0]];
    assert!(is_rigid_isometry(&mirror));
    assert!(is_axis_aligned_rigid(&mirror));
    let placed =
        PlacedSolid { body: Arc::new(body), order: Arc::new(order), face_oracles: Arc::new(HashMap::new()), from_proto: mirror, to_proto: inv_rigid(&mirror), is_identity: false };
    // Center [0,0,0] maps to [40,-10,5] -> must be Inside.
    assert_eq!(placed.classify_points(&[[40.0, -10.0, 5.0], [0.0, 0.0, 0.0]]), vec![Some(PointClass::Inside), Some(PointClass::Outside)]);
    // Closest point from [50, -10, 5] to box X in [35, 45] is [45, -10, 5] at distance 5.0.
    let faces: Vec<usize> = (0..placed.n_faces()).collect();
    let (pt, dist) = placed.closest_to_point(&faces, [50.0, -10.0, 5.0]).unwrap().unwrap();
    assert!((dist - 5.0).abs() < 1e-6);
    assert!((pt[0] - 45.0).abs() < 1e-6 && (pt[1] + 10.0).abs() < 1e-6 && (pt[2] - 5.0).abs() < 1e-6);
    // Measured side by side on per-thread copies, each face of each query answers exactly as
    // the body itself does (the copies' record faces are the body's).
    let probes: Vec<[f64; 3]> = (0..24).map(|i| [30.0 + i as f64, -30.0 + 2.5 * i as f64, -20.0 + 1.7 * i as f64]).collect();
    let singles: Vec<[usize; 1]> = (0..24).map(|i| [i % placed.n_faces()]).collect();
    let queries: Vec<(&PlacedSolid, &[usize], [f64; 3])> = probes.iter().zip(&singles).map(|(p, f)| (&placed, f.as_slice(), *p)).collect();
    let direct: Vec<_> = queries.iter().map(|(s, f, p)| s.closest_to_point(f, *p)).collect();
    assert_eq!(ClosestPool::default().closest(&queries), direct);
}

#[test]
fn closed_solid_check_accepts_single_face_torus_and_sphere_and_rejects_open_sheet() {
    let torus = crate::brep_ops::prim_torus_z(10.0, 3.0).unwrap();
    let proto = analyze_body_proto(torus, None, 1, 0.05).unwrap();
    assert!(proto.geom_valid);
    assert!(proto.closed, "single-face torus must be recognized as closed");
    assert_eq!(proto.face_types.get("torus"), Some(&1));

    let sphere = crate::brep_ops::prim_sphere(10.0).unwrap();
    let proto = analyze_body_proto(sphere, None, 2, 0.05).unwrap();
    assert!(proto.geom_valid);
    assert!(proto.closed, "single-face sphere must be recognized as closed");
    assert_eq!(proto.face_types.get("sphere"), Some(&1));

    // A valid single-face open planar sheet (1 region, 1 open shell): must NOT pass `closed`.
    let pts = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]];
    let vertices: Vec<Vertex> = pts.iter().map(|&point| Vertex { point, tolerance: 1e-6 }).collect();
    let edges: Vec<b::Edge> = (0..4)
        .map(|i| {
            let j = (i + 1) % 4;
            b::Edge {
                curve: b::Curve::Line { start: pts[i], end: pts[j] },
                nurbs: None,
                interval: [0.0, 1.0],
                vertices: [i as u32, j as u32],
                tolerance: 1e-6,
                uses: vec![EdgeUseRef { face: 0, r#loop: 0, position: i as u32, upper: false }],
            }
        })
        .collect();
    let oedges: Vec<OrientedEdge> = (0..4)
        .map(|i| {
            let j = (i + 1) % 4;
            OrientedEdge { edge: i as u32, forward: true, pcurve: Curve2::Spline { knots: vec![0.0, 0.0, 1.0, 1.0], points: vec![[pts[i][0], pts[i][1]], [pts[j][0], pts[j][1]]] }.into() }
        })
        .collect();
    let open_rec = Brep {
        version: b::VERSION,
        tolerance: 1e-6,
        vertices,
        edges,
        faces: vec![b::Face {
            surface: Surface::Plane { origin: [0.0, 0.0, 0.0], u_axis: [1.0, 0.0, 0.0], v_axis: [0.0, 1.0, 0.0] },
            nurbs: None,
            domain: [[0.0, 10.0], [0.0, 10.0]],
            loops: vec![Loop::Edges { edges: oedges }],
        }],
        shells: vec![Shell::Faces { faces: vec![OrientedFace { face: 0, forward: true }], wires: vec![] }],
        regions: vec![Region { shells: vec![0], void: false }],
    };
    let (open_body, _) = Body::from_record(&open_rec, false).unwrap();
    let open_proto = analyze_body_proto(open_body, None, 3, 0.05).unwrap();
    assert!(!open_proto.closed, "open single-face sheet must be flagged not closed");
}

/// A round wire's bend is a torus however shallow and wherever on the wire its seam runs: the seam is set by the wire's
/// first bend, and a later one turns another way. SolidCore loses the label of a shallow one, and the B-spline written in
/// its place may not read back (a motor's lead whose 21 mm of one bend had a radius of 5.5 m).
#[test]
fn a_shallow_wire_bend_is_a_torus_wherever_its_seam_runs() {
    use solidcore_ops::sweep::{Curve, SweepFrame, sweep_placed};
    let (start, dir) = ([60.35, -38.7, 6.], normalize3([0.99, 0.13, -0.05]));
    let axis = normalize3(cross3(dir, [0.1, 0.4, 0.9]));
    let out = cross3(dir, axis);
    for radius in [134., 1663.1790719938404, 3969.516915696504, 5488.727945690658] {
        for seam in (0..16).map(|k| 0.41 * k as f64) {
            let reference = std::array::from_fn(|k| out[k] * seam.cos() + axis[k] * seam.sin());
            let path = [Curve::Arc { center: sub3(start, scale3(out, radius)), axis, reference: out, radius, start: 0., end: 21.161209215742115 / radius }];
            let profile = [Curve::Arc { center: start, axis: dir, reference, radius: 0.55, start: 0., end: 2. * std::f64::consts::PI }];
            let (body, ..) = sweep_placed(&profile, &path, SweepFrame::Follow, true).unwrap();
            let (mut rec, _) = body.to_record().unwrap();
            canonicalize_brep_surfaces(&mut rec);
            let tori: Vec<_> = rec.faces.iter().filter(|f| surface_kind_name(&f.surface) != "plane").map(|f| &f.surface).collect();
            let [Surface::Torus { major_radius, minor_radius, .. }] = tori[..] else { panic!("{radius} mm, seam at {seam}: {tori:?}") };
            assert!((major_radius - radius).abs() < 1e-9 * radius * radius && (minor_radius - 0.55).abs() < 1e-9, "{major_radius} {minor_radius}");
        }
    }
}

#[test]
fn split_round_requires_one_radius_over_the_whole_face() {
    let w = std::f64::consts::FRAC_1_SQRT_2;
    let round = |end_radius: f64| {
        let mut face = dummy_plane_face(&[]);
        face.surface = Surface::RationalSpline {
            u_knots: vec![0., 0., 0., 1., 1., 2., 2., 2.],
            v_knots: vec![0., 0., 1., 1.],
            homogeneous: [(1., 0., 1.), (1., 1., w), (0., 1., 1.), (-1., 1., w), (-1., 0., 1.)]
                .into_iter()
                .map(|(x, y, weight)| vec![[10. * x * weight, 10. * y * weight, 0., weight], [end_radius * x * weight, end_radius * y * weight, 2e9 * weight, weight]])
                .collect(),
        };
        let mut rec = empty_brep_with_faces(vec![face]);
        canonicalize_brep_surfaces(&mut rec);
        rec.faces.remove(0).surface
    };
    assert!(matches!(round(10.), Surface::Cylinder { .. }));
    // Only 9e-11 radians of taper, but the two rims differ by 0.18 mm.
    assert!(matches!(round(10.18), Surface::RationalSpline { .. }));
}
