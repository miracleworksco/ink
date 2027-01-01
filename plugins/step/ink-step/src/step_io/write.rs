//! Writing STEP: named AP242 / AP214 / AP203 products with colours and shared prototypes.

use super::*;

/// Translate every geometric point/origin in `rec` by pure translation `d`. Returns `false` if
/// the record contains a procedural `Blend` / `Sweep` / `PlacedRevolution` surface whose
/// internal definition cannot be shifted directly.
pub(crate) fn translate_brep(rec: &mut Brep, d: [f64; 3]) -> bool {
    fn shift_pt(p: &mut [f64; 3], d: [f64; 3]) {
        p[0] += d[0];
        p[1] += d[1];
        p[2] += d[2];
    }
    fn shift_homog(p: &mut [f64; 4], d: [f64; 3]) {
        let w = p[3];
        p[0] += d[0] * w;
        p[1] += d[1] * w;
        p[2] += d[2] * w;
    }
    fn shift_curve(c: &mut b::Curve, d: [f64; 3]) -> bool {
        match c {
            b::Curve::Line { start, end } => {
                shift_pt(start, d);
                shift_pt(end, d);
                true
            }
            b::Curve::Circle { frame, .. } | b::Curve::Ellipse { frame, .. } => {
                shift_pt(&mut frame.origin, d);
                true
            }
            b::Curve::Polyline { points } | b::Curve::Spline { points, .. } => {
                for p in points {
                    shift_pt(p, d);
                }
                true
            }
            b::Curve::RationalSpline { homogeneous, .. } => {
                for p in homogeneous {
                    shift_homog(p, d);
                }
                true
            }
            b::Curve::SurfaceIntersection { surfaces, leader, .. } => shift_surface(&mut surfaces[0], d) && shift_surface(&mut surfaces[1], d) && shift_curve(leader, d),
        }
    }
    fn shift_surface(s: &mut Surface, d: [f64; 3]) -> bool {
        match s {
            Surface::Plane { origin, .. } => {
                shift_pt(origin, d);
                true
            }
            Surface::PlaneThrough { origin, u_point, v_point } => {
                shift_pt(origin, d);
                shift_pt(u_point, d);
                shift_pt(v_point, d);
                true
            }
            Surface::Cylinder { frame, .. } | Surface::Cone { frame, .. } | Surface::Sphere { frame, .. } | Surface::Torus { frame, .. } => {
                shift_pt(&mut frame.origin, d);
                true
            }
            Surface::BallPatch { center, .. } => {
                shift_pt(center, d);
                true
            }
            Surface::Spline { points, .. } => {
                for row in points {
                    for p in row {
                        shift_pt(p, d);
                    }
                }
                true
            }
            Surface::RationalSpline { homogeneous, .. } => {
                for row in homogeneous {
                    for p in row {
                        shift_homog(p, d);
                    }
                }
                true
            }
            Surface::PlacedRevolution { .. } | Surface::Blend { .. } | Surface::Sweep { .. } => false,
        }
    }
    for v in &mut rec.vertices {
        shift_pt(&mut v.point, d);
    }
    for e in &mut rec.edges {
        if !shift_curve(&mut e.curve, d) {
            return false;
        }
        if let Some(n) = &mut e.nurbs
            && !shift_curve(n, d)
        {
            return false;
        }
    }
    for f in &mut rec.faces {
        if !shift_surface(&mut f.surface, d) {
            return false;
        }
        if let Some(n) = &mut f.nurbs
            && !shift_surface(n, d)
        {
            return false;
        }
    }
    true
}

/// Convert `body` to a portable `Brep` record. When a small revolved body translated far from
/// the origin loses conic NURBS precision in `Body::to_record` (e.g. a 0.385 mm mounting-tape
/// mushroom cap at y = 45 mm), recenter a temporary copy to the origin, extract its record at
/// full 53-bit precision, and translate the record back by the exact offset.
pub(crate) fn safe_to_record(body: &Body) -> Result<(Brep, solidcore_ops::Order), String> {
    match body.to_record() {
        Ok(ok) => Ok(ok),
        Err(first_err) => {
            let Ok((lo, hi)) = body.bounds() else {
                return Err(first_err.to_string());
            };
            let c = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), 0.5 * (lo[2] + hi[2])];
            if c[0] * c[0] + c[1] * c[1] + c[2] * c[2] <= 1e-6 {
                return Err(first_err.to_string());
            }
            let cp = body.copy().map_err(|_| first_err.to_string())?;
            let neg_c = crate::brep_ops::mat_translate(-c[0], -c[1], -c[2]);
            cp.transform(&neg_c).map_err(|_| first_err.to_string())?;
            let (mut rec, order) = cp.to_record().map_err(|_| first_err.to_string())?;
            if !translate_brep(&mut rec, c) {
                return Err(first_err.to_string());
            }
            Ok((rec, order))
        }
    }
}

/// Where a torus or cone meets a flat, a rim can start just before a
/// quadrant knot. Rebuilding it on that grid gives a near-zero span and
/// coincident control points in the planar trim. Keep the original NURBS,
/// rotating only its angular origin to keep both ends clear of quadrant knots.
pub(crate) fn orient_rim_arcs(rec: &mut Brep) {
    use solidcore::surface::face_surface::analytic_label;
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

    let kernel = std::cell::LazyCell::new(solidcore::kernel::Kernel::default);
    for edge in &rec.edges {
        if !matches!(edge.curve, b::Curve::Circle { .. })
            || edge.vertices[0] == edge.vertices[1]
            || !edge.uses.iter().any(|u| matches!(rec.faces[u.face as usize].surface, Surface::Plane { .. } | Surface::PlaneThrough { .. }))
        {
            continue;
        }
        for u in &edge.uses {
            let face = &mut rec.faces[u.face as usize];
            if face.nurbs.is_some()
                && let Surface::Cone { frame, .. } = &mut face.surface
            {
                let near_knot = edge.vertices.iter().any(|&i| {
                    let v = sub3(rec.vertices[i as usize].point, frame.origin);
                    dot3(v, frame.x_axis).abs().min(dot3(v, frame.y_axis).abs()) <= edge.tolerance
                });
                if near_knot {
                    orient(frame, edge, &rec.vertices);
                }
            }
        }
        let Some(u) = edge.uses.iter().find(|u| matches!(rec.faces[u.face as usize].surface, Surface::RationalSpline { .. })) else { continue };
        let face = &mut rec.faces[u.face as usize];
        if face.nurbs.is_some() {
            continue;
        }
        let Ok(net) = solidcore_convert::surface(&face.surface) else { continue };
        let Ok(Some(label)) = analytic_label(&kernel, &net, face.domain) else { continue };
        let Ok(mut surface) = solidcore_convert::record_surface(label) else { continue };
        let Surface::Torus { frame, major_radius, minor_radius, .. } = &mut surface else { continue };
        if *major_radius - *minor_radius <= rec.tolerance {
            continue;
        }
        orient(frame, edge, &rec.vertices);
        face.nurbs = Some(std::mem::replace(&mut face.surface, surface).into());
    }

    fn orient(frame: &mut b::Frame, edge: &b::Edge, vertices: &[Vertex]) {
        let (x, y) = (frame.x_axis, frame.y_axis);
        let [a, b] = edge.vertices.map(|i| {
            let v = sub3(vertices[i as usize].point, frame.origin);
            dot3(v, y).atan2(dot3(v, x))
        });
        // Bisect the larger gap between the endpoints modulo a quarter turn.
        let delta = (b - a + FRAC_PI_4).rem_euclid(FRAC_PI_2) - FRAC_PI_4;
        let (sin, cos) = (a + delta * 0.5 - FRAC_PI_4).sin_cos();
        frame.x_axis = std::array::from_fn(|i| x[i] * cos + y[i] * sin);
        frame.y_axis = std::array::from_fn(|i| y[i] * cos - x[i] * sin);
    }
}

/// Product data for AP242 / AP214IS / AP203 STEP export.
pub struct StepProductInput {
    pub name: String,
    pub bodies: Vec<(String, Arc<Brep>, Option<[f32; 3]>)>,
    /// (child_product_idx, 4x4 row-vector rigid placement, instance_name)
    pub children: Vec<(usize, [[f64; 4]; 4], String)>,
    pub pmi: ProductPmi,
}

/// Gives each product with no `PRODUCT.id` its name for one: some CAD systems show the id as the
/// part's name, and SolidCore leaves it blank where no part number was assigned.
fn name_product_ids(text: &str) -> String {
    // just past the string `s` starts with: its first quote that is not doubled
    fn past(s: &str) -> usize {
        let mut end = 1;
        while let Some(quote) = s[end..].find('\'') {
            end += quote + 1;
            if !s[end..].starts_with('\'') {
                return end;
            }
            end += 1;
        }
        s.len()
    }
    let mut out = String::with_capacity(text.len() + 4096);
    let mut rest = text;
    while let Some(quote) = rest.find('\'') {
        let (before, string) = rest.split_at(quote);
        let (string, after) = string.split_at(past(string));
        out.push_str(before);
        let name = after.strip_prefix(',').filter(|name| string == "''" && before.ends_with("=PRODUCT(") && name.starts_with('\''));
        out.push_str(name.map_or(string, |name| &name[..past(name)]));
        rest = after;
    }
    out.push_str(rest);
    out
}

#[test]
fn a_blank_product_id_takes_the_name() {
    for (given, named) in [
        ("#1=PRODUCT('','O''Ring ''','',(#2));\n", "#1=PRODUCT('O''Ring ''','O''Ring ''','',(#2));\n"),
        ("#3=PRODUCT('7','b','',(#2));\n", "#3=PRODUCT('7','b','',(#2));\n"),
        // what looks like a product inside a string is not one, on a line of its own or not
        ("#4=PRODUCT('','A=PRODUCT('',''B','',(#2));\n", "#4=PRODUCT('A=PRODUCT('',''B','A=PRODUCT('',''B','',(#2));\n"),
        ("#5=PRODUCT('','a\n#1=PRODUCT('',','',(#2));\n", "#5=PRODUCT('a\n#1=PRODUCT('',','a\n#1=PRODUCT('',','',(#2));\n"),
        ("FILE_DESCRIPTION(('x=PRODUCT('','),'2;1');\n", "FILE_DESCRIPTION(('x=PRODUCT('','),'2;1');\n"),
    ] {
        assert_eq!(name_product_ids(given), named);
    }
}

/// Write single-part or multi-part STEP in AP242DIS, AP214IS, or AP203 format.
pub fn write_step_products(products: &[StepProductInput], root: usize, schema: &str, file_name: &str, description: &str) -> Result<String, String> {
    let export_products: Vec<ExportProduct<'_>> = products
        .iter()
        .map(|p| ExportProduct {
            name: p.name.clone(),
            bodies: p
                .bodies
                .iter()
                .map(|(bname, rec, col)| ExportBody {
                    name: bname.clone(),
                    record: rec,
                    color: col.map(|rgb| Colour { rgb, opacity: 1.0, name: String::new() }),
                    faces: vec![],
                    layer: String::new(),
                    material: None,
                })
                .collect(),
            children: p.children.clone(),
            // Ink knows only names; one given here would be written as an assigned part number.
            part_number: String::new(),
            revision: String::new(),
        })
        .collect();

    let header = Header {
        file_name: file_name.to_string(),
        time_stamp: "2026-12-07T00:00:00".into(),
        author: "Ink".into(),
        organization: "Miracle Works".into(),
        description: description.to_string(),
        preprocessor_version: "ink-step (solidcore)".into(),
        originating_system: "Ink".into(),
        part_number: String::new(),
        revision: String::new(),
        edition: Default::default(),
    };

    let mut text = step_prod::products(&export_products, root, &header).map_err(|e| format!("STEP export failed: {e}"))?;

    text = name_product_ids(&text);

    // `solidcore-step::write::product` emits AP242 header by default.
    // When AP214IS or AP203 is requested, rewrite the header schema & protocol definition cleanly.
    match schema {
        "AP214IS" | "AP214" => {
            text = text
                .replace(
                    "FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));",
                    "FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));",
                )
                .replace("'ap242_managed_model_based_3d_engineering',2014", "'automotive_design',2000");
        }
        "AP203" => {
            text = text
                .replace("FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));", "FILE_SCHEMA(('CONFIG_CONTROL_DESIGN'));")
                .replace("'ap242_managed_model_based_3d_engineering',2014", "'config_control_design',1994");
        }
        "AP242DIS" | "AP242" => {
            // SolidCore writes reachable products once, in input order. Match by
            // that order even if names collide or only one sibling carries PMI.
            let mut reached = vec![false; products.len()];
            let mut pending = vec![root];
            while let Some(i) = pending.pop() {
                if !std::mem::replace(&mut reached[i], true) {
                    pending.extend(products[i].children.iter().map(|c| c.0));
                }
            }
            let pmi_entries: Vec<_> = products.iter().zip(reached).filter_map(|(p, used)| used.then_some(&p.pmi)).collect();
            text = pmi::append_ap242_pmi(&text, &pmi_entries)?;
        }
        _ => {}
    }

    Ok(text)
}
