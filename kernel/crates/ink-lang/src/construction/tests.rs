use super::*;
use crate::{Doc, Given, Registry};
use ink_core::eval::{Ctx, eval_point};
use ink_core::tape::Tape;
use std::path::Path;

static CORE: Registry = Registry::new(&[]);

fn load_rec(src: &str) -> Doc {
    Doc::load_str_with_construction(&CORE, &format!("(import \"std\")\n{src}"), "test.ink", Path::new("."), &[]).unwrap_or_else(|e| panic!("load failed: {e:?}"))
}

fn load_rec_with(src: &str, overrides: &[(&str, f64)]) -> Doc {
    let ov: Vec<(String, Given)> = overrides.iter().map(|(k, v)| ((*k).to_string(), Given::from(*v))).collect();
    Doc::load_str_with_construction(&CORE, &format!("(import \"std\")\n{src}"), "test.ink", Path::new("."), &ov).unwrap_or_else(|e| panic!("load failed: {e:?}"))
}

fn body_shape(src: &str) -> ShapeNode {
    let doc = load_rec(src);
    let ctx = doc.ctx(&[], 0.0).unwrap();
    doc.body_construction("p", &ctx).expect("body p").shape
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

// ---------------------------------------------------------------------------
// Record-to-field verifier: rebuilds a fresh Ink field strictly from the
// JSON-roundtripped ShapeNode / Profile2D IR and compares every sample point
// against the original compiled field tape.
// ---------------------------------------------------------------------------

fn fmt_f(v: f64) -> String {
    if v == 0.0 {
        "0".into()
    } else if v < 0.0 {
        format!("(neg {:.17e})", -v)
    } else {
        format!("{:.17e}", v)
    }
}

fn invert_mat3(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    let inv_det = 1.0 / det;
    let a00 = m[1][1] * inv_det;
    let a01 = -m[0][1] * inv_det;
    let a10 = -m[1][0] * inv_det;
    let a11 = m[0][0] * inv_det;
    let tx = -(a00 * m[0][2] + a01 * m[1][2]);
    let ty = -(a10 * m[0][2] + a11 * m[1][2]);
    [[a00, a01, tx], [a10, a11, ty], [0.0, 0.0, 1.0]]
}

fn invert_mat4(m: &Mat4) -> Mat4 {
    let a = [[m[0][0], m[0][1], m[0][2]], [m[1][0], m[1][1], m[1][2]], [m[2][0], m[2][1], m[2][2]]];
    let b = [m[0][3], m[1][3], m[2][3]];
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    let inv_det = 1.0 / det;
    let inv = [
        [(a[1][1] * a[2][2] - a[1][2] * a[2][1]) * inv_det, (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * inv_det, (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * inv_det],
        [(a[1][2] * a[2][0] - a[1][0] * a[2][2]) * inv_det, (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * inv_det, (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * inv_det],
        [(a[1][0] * a[2][1] - a[1][1] * a[2][0]) * inv_det, (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * inv_det, (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * inv_det],
    ];
    let t = [
        -(inv[0][0] * b[0] + inv[0][1] * b[1] + inv[0][2] * b[2]),
        -(inv[1][0] * b[0] + inv[1][1] * b[1] + inv[1][2] * b[2]),
        -(inv[2][0] * b[0] + inv[2][1] * b[1] + inv[2][2] * b[2]),
    ];
    [[inv[0][0], inv[0][1], inv[0][2], t[0]], [inv[1][0], inv[1][1], inv[1][2], t[1]], [inv[2][0], inv[2][1], inv[2][2], t[2]], [0.0, 0.0, 0.0, 1.0]]
}

fn lin3_expr(row: [f64; 4]) -> String {
    format!("(+ (* {} x) (* {} y) (* {} z) {})", fmt_f(row[0]), fmt_f(row[1]), fmt_f(row[2]), fmt_f(row[3]))
}

fn lin2_expr(row: [f64; 3]) -> String {
    format!("(+ (* {} x) (* {} y) {})", fmt_f(row[0]), fmt_f(row[1]), fmt_f(row[2]))
}

fn profile_to_ink(p: &Profile2D) -> Option<String> {
    Some(match p {
        Profile2D::Rect { width, height } => format!("(rect-2d {} {})", fmt_f(*width), fmt_f(*height)),
        Profile2D::Circle { radius } => format!("(circle-2d {})", fmt_f(*radius)),
        Profile2D::RoundedRect { width, height, radius } => format!("(rounded-rect-2d {} {} {})", fmt_f(*width), fmt_f(*height), fmt_f(*radius)),
        Profile2D::Ring { inner_radius, outer_radius } => format!("(ring-2d {} {})", fmt_f(*inner_radius), fmt_f(*outer_radius)),
        Profile2D::Hexagon { across_flats } => format!("(hexagon-2d {})", fmt_f(*across_flats)),
        Profile2D::Slot { width, length } => format!("(slot-2d {} {})", fmt_f(*width), fmt_f(*length)),
        Profile2D::Polygon { vertices, draft } => {
            let pts: Vec<String> = vertices.iter().map(|v| format!("(vec {} {} {} {})", fmt_f(v.x), fmt_f(v.y), fmt_f(v.bulge), fmt_f(v.round))).collect();
            match draft {
                None => format!("(polygon (vec {}))", pts.join(" ")),
                Some(d) => {
                    let angs: Vec<String> = d.angles_deg.iter().map(|&a| fmt_f(a)).collect();
                    let base = format!("(polygon (vec {}) (vec {}) {} {})", pts.join(" "), angs.join(" "), fmt_f(d.z0 - d.z_ref), fmt_f(d.z1 - d.z_ref));
                    if d.z_ref != 0.0 { format!("(move {base} 0 0 {})", fmt_f(d.z_ref)) } else { base }
                }
            }
        }
        Profile2D::HalfPlane { normal, offset } => format!("(half-space {} {} 0 {})", fmt_f(normal[0]), fmt_f(normal[1]), fmt_f(*offset)),
        Profile2D::Slab { axis, lo, hi } => {
            let op = if *axis == Axis::X { "slab-x" } else { "slab-y" };
            format!("({op} {} {})", fmt_f(*lo), fmt_f(*hi))
        }
        Profile2D::Translate { child, offset } => format!("(move {} {} {} 0)", profile_to_ink(child)?, fmt_f(offset[0]), fmt_f(offset[1])),
        Profile2D::Rotate { child, angle_deg } => format!("(rotate-z {} {})", profile_to_ink(child)?, fmt_f(*angle_deg)),
        Profile2D::Scale { child, factor } => format!("(scale {} {})", profile_to_ink(child)?, fmt_f(*factor)),
        Profile2D::Mirror { child, axis } => {
            let op = if *axis == Axis::X { "mirror-x" } else { "mirror-y" };
            format!("({op} {})", profile_to_ink(child)?)
        }
        Profile2D::Transform2d { child, matrix } => {
            let inv = invert_mat3(matrix);
            format!("(warp {} {} {} z)", profile_to_ink(child)?, lin2_expr(inv[0]), lin2_expr(inv[1]))
        }
        Profile2D::Symmetric { child, axis } => {
            let op = if *axis == Axis::X { "symmetric-x" } else { "symmetric-y" };
            format!("({op} {})", profile_to_ink(child)?)
        }
        Profile2D::Union { children } => {
            let cs: Option<Vec<String>> = children.iter().map(profile_to_ink).collect();
            format!("(min {})", cs?.join(" "))
        }
        Profile2D::Intersect { children, euclidean } => {
            let cs: Option<Vec<String>> = children.iter().map(profile_to_ink).collect();
            let op = if *euclidean { "emax" } else { "max" };
            format!("({op} {})", cs?.join(" "))
        }
        Profile2D::Subtract { base, tools } => {
            let ts: Option<Vec<String>> = tools.iter().map(profile_to_ink).collect();
            format!("(subtract {} {})", profile_to_ink(base)?, ts?.join(" "))
        }
        Profile2D::SmoothUnion { a, b, radius } => format!("(smooth-union {} {} {})", profile_to_ink(a)?, profile_to_ink(b)?, fmt_f(*radius)),
        Profile2D::SmoothIntersect { a, b, radius } => format!("(smooth-intersect {} {} {})", profile_to_ink(a)?, profile_to_ink(b)?, fmt_f(*radius)),
        Profile2D::SmoothSubtract { a, b, radius } => format!("(smooth-subtract {} {} {})", profile_to_ink(a)?, profile_to_ink(b)?, fmt_f(*radius)),
        Profile2D::Fillet { boolean, a, b, radius, angle_deg, cap } => {
            let op = if *boolean == BlendBoolean::Union { "fillet-union" } else { "fillet-intersect" };
            match cap {
                Some(c) => format!("({op} {} {} {} {} {})", profile_to_ink(a)?, profile_to_ink(b)?, fmt_f(*radius), fmt_f(*angle_deg), profile_to_ink(c)?),
                None => format!("({op} {} {} {} {})", profile_to_ink(a)?, profile_to_ink(b)?, fmt_f(*radius), fmt_f(*angle_deg)),
            }
        }
        Profile2D::Chamfer { boolean, a, b, radius, cap } => {
            let op = if *boolean == BlendBoolean::Union { "chamfer-union" } else { "chamfer-intersect" };
            match cap {
                Some(c) => format!("({op} {} {} {} {})", profile_to_ink(a)?, profile_to_ink(b)?, fmt_f(*radius), profile_to_ink(c)?),
                None => format!("({op} {} {} {})", profile_to_ink(a)?, profile_to_ink(b)?, fmt_f(*radius)),
            }
        }
        Profile2D::Offset { child, radius } => format!("(offset-shape {} {})", profile_to_ink(child)?, fmt_f(*radius)),
        Profile2D::FieldShift { child, delta } => format!("(+ {} {})", profile_to_ink(child)?, fmt_f(*delta)),
        Profile2D::Opening { child, radius, cell } => match cell {
            Some(h) => format!("(opening-2d {} {} {})", profile_to_ink(child)?, fmt_f(*radius), fmt_f(*h)),
            None => format!("(opening-2d {} {})", profile_to_ink(child)?, fmt_f(*radius)),
        },
        Profile2D::Tag { child, .. } => profile_to_ink(child)?,
        Profile2D::OpaqueField { .. } => return None,
    })
}

fn vec3_ink(v: [f64; 3]) -> String {
    format!("(vec {} {} {})", fmt_f(v[0]), fmt_f(v[1]), fmt_f(v[2]))
}

fn shape_to_ink(s: &ShapeNode) -> Option<String> {
    Some(match s {
        ShapeNode::Box { size, center } => {
            let b = format!("(box {} {} {})", fmt_f(size[0]), fmt_f(size[1]), fmt_f(size[2]));
            if *center == [0.0, 0.0, 0.0] { b } else { format!("(move {b} {} {} {})", fmt_f(center[0]), fmt_f(center[1]), fmt_f(center[2])) }
        }
        ShapeNode::RoundedBox { size, radius } => format!("(rounded-box {} {} {} {})", fmt_f(size[0]), fmt_f(size[1]), fmt_f(size[2]), fmt_f(*radius)),
        ShapeNode::Cylinder { axis, radius, height } => {
            let op = match axis {
                Axis::X => "cylinder-x",
                Axis::Y => "cylinder-y",
                Axis::Z => "cylinder-z",
            };
            format!("({op} {} {})", fmt_f(*radius), fmt_f(*height))
        }
        ShapeNode::Sphere { radius } => format!("(sphere {})", fmt_f(*radius)),
        ShapeNode::Cone { r0, r1, z0, z1, .. } => format!("(cone-z {} {} {} {})", fmt_f(*r0), fmt_f(*r1), fmt_f(*z0), fmt_f(*z1)),
        ShapeNode::Torus { major_radius, minor_radius, .. } => format!("(torus-z {} {})", fmt_f(*major_radius), fmt_f(*minor_radius)),
        ShapeNode::Capsule { height, radius, .. } => format!("(capsule-z {} {})", fmt_f(*height), fmt_f(*radius)),
        ShapeNode::HalfSpace { normal, offset } => format!("(half-space {} {} {} {})", fmt_f(normal[0]), fmt_f(normal[1]), fmt_f(normal[2]), fmt_f(*offset)),
        ShapeNode::Slab { axis, lo, hi } => {
            let op = match axis {
                Axis::X => "slab-x",
                Axis::Y => "slab-y",
                Axis::Z => "slab-z",
            };
            format!("({op} {} {})", fmt_f(*lo), fmt_f(*hi))
        }
        ShapeNode::Extrude { profile, axis, start, end, end_treatment } => {
            let p = profile_to_ink(profile)?;
            match end_treatment {
                None => {
                    let op = match axis {
                        Axis::X => "extrude-x",
                        Axis::Y => "extrude-y",
                        Axis::Z => "extrude-z",
                    };
                    format!("({op} {p} {} {})", fmt_f(*start), fmt_f(*end))
                }
                Some(ExtrudeEndTreatment::TopRound { radius }) => format!("(extrude-z-round {p} {} {} {})", fmt_f(*start), fmt_f(*end), fmt_f(*radius)),
                Some(ExtrudeEndTreatment::TopChamfer { size }) => format!("(extrude-z-chamfer {p} {} {} {})", fmt_f(*start), fmt_f(*end), fmt_f(*size)),
                Some(ExtrudeEndTreatment::ChamferEnds { start: c0, end: c1 }) => {
                    format!("(extrude-z-chamfer-ends {p} {} {} {} {})", fmt_f(*start), fmt_f(*end), fmt_f(*c0), fmt_f(*c1))
                }
            }
        }
        ShapeNode::InfinitePrism { profile } => profile_to_ink(profile)?,
        ShapeNode::Revolve { profile, .. } => format!("(revolve-z {})", profile_to_ink(profile)?),
        ShapeNode::Loft { profile0, profile1, z0, z1 } => format!("(loft-z {} {} {} {})", profile_to_ink(profile0)?, profile_to_ink(profile1)?, fmt_f(*z0), fmt_f(*z1)),
        ShapeNode::Sweep { profile, path, up, section_kind } => {
            let pts: Vec<String> = path.iter().copied().map(vec3_ink).collect();
            let path_s = format!("(vec {})", pts.join(" "));
            match section_kind {
                SweepKind::Profile => format!("(sweep {} {path_s} {})", profile_to_ink(profile.as_ref()?)?, vec3_ink((*up)?)),
                SweepKind::Tube { radius } => format!("(tube {path_s} {})", fmt_f(*radius)),
                SweepKind::Pipe { outer_radius, wall } => format!("(pipe {path_s} {} {})", fmt_f(*outer_radius), fmt_f(*wall)),
            }
        }
        ShapeNode::RoutedCable { pieces, section } => {
            let ps: Vec<String> = pieces
                .iter()
                .map(|p| match *p {
                    CablePiece::Line { start, end } => format!("(path-line {} {})", vec3_ink(start), vec3_ink(end)),
                    CablePiece::Arc { center, axis, radius, start_dir, sweep_rad } => {
                        format!("(path-arc {} {} {} {} {})", vec3_ink(center), vec3_ink(axis), fmt_f(radius), vec3_ink(start_dir), fmt_f(sweep_rad))
                    }
                    CablePiece::Helix { center, axis, radius, start_dir, sweep_rad, climb } => {
                        format!("(path-helix {} {} {} {} {} {})", vec3_ink(center), vec3_ink(axis), fmt_f(radius), vec3_ink(start_dir), fmt_f(sweep_rad), fmt_f(climb))
                    }
                })
                .collect();
            match *section {
                CableSection::Round { radius } => format!("(routed-wire (vec (vec {})) {})", ps.join(" "), fmt_f(radius)),
                CableSection::Ribbon { width, thickness, initial_row, end_row, folded } => {
                    let path_expr = format!("(cable-path (vec {}) {} 0)", ps.join(" "), vec3_ink(initial_row));
                    if folded {
                        format!("(folded-sweep {path_expr} {} {})", fmt_f(width), fmt_f(thickness))
                    } else {
                        let er = end_row.unwrap_or(initial_row);
                        format!("(nth (ribbon-sweep {path_expr} {} {} {}) 1)", vec3_ink(er), fmt_f(width), fmt_f(thickness))
                    }
                }
            }
        }
        ShapeNode::Translate { child, offset } => format!("(move {} {} {} {})", shape_to_ink(child)?, fmt_f(offset[0]), fmt_f(offset[1]), fmt_f(offset[2])),
        ShapeNode::Rotate { child, axis, angle_deg } => {
            let op = match axis {
                Axis::X => "rotate-x",
                Axis::Y => "rotate-y",
                Axis::Z => "rotate-z",
            };
            format!("({op} {} {})", shape_to_ink(child)?, fmt_f(*angle_deg))
        }
        ShapeNode::Scale { child, factor } => format!("(scale {} {})", shape_to_ink(child)?, fmt_f(*factor)),
        ShapeNode::Mirror { child, axis } => {
            let op = match axis {
                Axis::X => "mirror-x",
                Axis::Y => "mirror-y",
                Axis::Z => "mirror-z",
            };
            format!("({op} {})", shape_to_ink(child)?)
        }
        ShapeNode::Transform4x4 { child, matrix } => {
            let inv = invert_mat4(matrix);
            format!("(warp {} {} {} {})", shape_to_ink(child)?, lin3_expr(inv[0]), lin3_expr(inv[1]), lin3_expr(inv[2]))
        }
        ShapeNode::Symmetric { child, axis } => {
            let op = match axis {
                Axis::X => "symmetric-x",
                Axis::Y => "symmetric-y",
                Axis::Z => "symmetric-z",
            };
            format!("({op} {})", shape_to_ink(child)?)
        }
        ShapeNode::RepeatLinear { child, count, step } => {
            format!("(repeat-linear {} {} {} {} {})", shape_to_ink(child)?, count, fmt_f(step[0]), fmt_f(step[1]), fmt_f(step[2]))
        }
        ShapeNode::RepeatPolar { child, count } => format!("(repeat-polar {} {})", shape_to_ink(child)?, count),
        ShapeNode::Union { children } => {
            let cs: Option<Vec<String>> = children.iter().map(shape_to_ink).collect();
            format!("(min {})", cs?.join(" "))
        }
        ShapeNode::Intersect { children, euclidean } => {
            let cs: Option<Vec<String>> = children.iter().map(shape_to_ink).collect();
            let op = if *euclidean { "emax" } else { "max" };
            format!("({op} {})", cs?.join(" "))
        }
        ShapeNode::Subtract { base, tools } => {
            let ts: Option<Vec<String>> = tools.iter().map(shape_to_ink).collect();
            format!("(subtract {} {})", shape_to_ink(base)?, ts?.join(" "))
        }
        ShapeNode::SmoothUnion { a, b, radius } => format!("(smooth-union {} {} {})", shape_to_ink(a)?, shape_to_ink(b)?, fmt_f(*radius)),
        ShapeNode::SmoothIntersect { a, b, radius } => format!("(smooth-intersect {} {} {})", shape_to_ink(a)?, shape_to_ink(b)?, fmt_f(*radius)),
        ShapeNode::SmoothSubtract { a, b, radius } => format!("(smooth-subtract {} {} {})", shape_to_ink(a)?, shape_to_ink(b)?, fmt_f(*radius)),
        ShapeNode::Offset { child, radius } => format!("(offset-shape {} {})", shape_to_ink(child)?, fmt_f(*radius)),
        ShapeNode::FieldShift { child, delta } => format!("(+ {} {})", shape_to_ink(child)?, fmt_f(*delta)),
        ShapeNode::Shell { child, thickness } => format!("(shell {} {})", shape_to_ink(child)?, fmt_f(*thickness)),
        ShapeNode::Fillet { boolean, a, b, radius, angle_deg, cap } => {
            let op = if *boolean == BlendBoolean::Union { "fillet-union" } else { "fillet-intersect" };
            match cap {
                Some(c) => format!("({op} {} {} {} {} {})", shape_to_ink(a)?, shape_to_ink(b)?, fmt_f(*radius), fmt_f(*angle_deg), shape_to_ink(c)?),
                None => format!("({op} {} {} {} {})", shape_to_ink(a)?, shape_to_ink(b)?, fmt_f(*radius), fmt_f(*angle_deg)),
            }
        }
        ShapeNode::Chamfer { boolean, a, b, radius, cap } => {
            let op = if *boolean == BlendBoolean::Union { "chamfer-union" } else { "chamfer-intersect" };
            match cap {
                Some(c) => format!("({op} {} {} {} {})", shape_to_ink(a)?, shape_to_ink(b)?, fmt_f(*radius), shape_to_ink(c)?),
                None => format!("({op} {} {} {})", shape_to_ink(a)?, shape_to_ink(b)?, fmt_f(*radius)),
            }
        }
        ShapeNode::Opening { child, radius, cell } => match cell {
            Some(h) => format!("(opening {} {} {})", shape_to_ink(child)?, fmt_f(*radius), fmt_f(*h)),
            None => format!("(opening {} {})", shape_to_ink(child)?, fmt_f(*radius)),
        },
        ShapeNode::Complement { child } => format!("(neg {})", shape_to_ink(child)?),
        ShapeNode::Tag { child, .. } => shape_to_ink(child)?,
        ShapeNode::OpaqueField { .. } => return None,
    })
}

fn eval_tape_at(tape: &Tape, ctx: &Ctx, p: [f64; 3]) -> f64 {
    eval_point(tape, ctx, p)
}

/// Round-trip a non-opaque `ShapeNode` through JSON -> fresh standalone Ink -> compiled tape,
/// and assert exact numerical SDF agreement with `orig_doc`'s body `body_name` across a 3D grid.
fn assert_record_matches_field(orig_doc: &Doc, body_name: &str, ctx: &Ctx, shape: &ShapeNode, tol: f64) {
    assert!(!shape.contains_opaque(), "body {body_name} unexpectedly contains OpaqueField: {shape:?}");
    let json = serde_json::to_value(shape).expect("serialize shape");
    let roundtrip: ShapeNode = serde_json::from_value(json).expect("deserialize shape");
    assert_eq!(roundtrip, *shape, "body {body_name}: JSON round-trip mismatch");

    let rebuilt_expr = shape_to_ink(&roundtrip).unwrap_or_else(|| panic!("body {body_name}: cannot emit ink for {roundtrip:?}"));
    let rebuilt_src = format!("(import \"std\")\n(body rebuilt (shape {rebuilt_expr}))");
    let rebuilt_doc = Doc::load_str_in(&CORE, &rebuilt_src, "rebuilt.ink", Path::new("."), &[])
        .unwrap_or_else(|e| panic!("body {body_name}: failed to load rebuilt ink: {e:?}\nsrc:\n{rebuilt_src}"));
    let rebuilt_ctx = rebuilt_doc.ctx(&[], 0.0).unwrap();

    let orig_id = orig_doc.body(body_name).expect("body exists").shape;
    let rebuilt_id = rebuilt_doc.body("rebuilt").unwrap().shape;
    let orig_tape = Tape::new(&orig_doc.g, orig_id);
    let rebuilt_tape = Tape::new(&rebuilt_doc.g, rebuilt_id);

    // Sample a rich 5x5x5 grid covering origin, corners, negative/positive octants, and wide extents.
    let coords = [-27.3, -9.1, -1.7, 0.4, 5.2, 14.8, 31.6];
    let mut max_err = 0.0f64;
    let mut worst_p = [0.0; 3];
    let mut worst_pair = (0.0, 0.0);
    for &x in &coords {
        for &y in &coords {
            for &z in &coords {
                let p = [x, y, z];
                let a = eval_tape_at(&orig_tape, ctx, p);
                let b = eval_tape_at(&rebuilt_tape, &rebuilt_ctx, p);
                let err = (a - b).abs();
                if !(a.is_nan() && b.is_nan()) && (err > max_err || err.is_nan()) {
                    max_err = err;
                    worst_p = p;
                    worst_pair = (a, b);
                }
            }
        }
    }
    assert!(
        max_err <= tol,
        "body {body_name}: record-to-field mismatch max_err={max_err:.3e} > tol={tol:.3e} at {worst_p:?}: orig={} vs rebuilt={}\nshape={shape:#?}",
        worst_pair.0,
        worst_pair.1
    );
}

fn check_src_matches_field(src: &str, tol: f64) -> ShapeNode {
    let doc = load_rec(src);
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let shape = doc.body_construction("p", &ctx).expect("body p").shape;
    assert_record_matches_field(&doc, "p", &ctx, &shape, tol);
    shape
}

#[test]
fn captures_basic_3d_primitives() {
    // 1. Box
    assert_eq!(check_src_matches_field("(body p (shape (box 10 20 30)))", 1e-9), ShapeNode::Box { size: [10.0, 20.0, 30.0], center: [0.0, 0.0, 0.0] });

    // 2. Box-bounds (centered off-origin, including reversed endpoints)
    assert_eq!(check_src_matches_field("(body p (shape (box-bounds 10 -2 0 8 4 14)))", 1e-9), ShapeNode::Box { size: [12.0, 8.0, 10.0], center: [4.0, 4.0, 9.0] });

    // 3. Rounded box
    assert_eq!(check_src_matches_field("(body p (shape (rounded-box 40 20 10 2.5)))", 1e-9), ShapeNode::RoundedBox { size: [40.0, 20.0, 10.0], radius: 2.5 });

    // 4. Cylinders along X, Y, Z & rod-z
    assert_eq!(check_src_matches_field("(body p (shape (cylinder-x 4 12)))", 1e-9), ShapeNode::Cylinder { axis: Axis::X, radius: 4.0, height: 12.0 });
    assert_eq!(check_src_matches_field("(body p (shape (cylinder-y 5 15)))", 1e-9), ShapeNode::Cylinder { axis: Axis::Y, radius: 5.0, height: 15.0 });
    assert_eq!(check_src_matches_field("(body p (shape (cylinder-z 6 18)))", 1e-9), ShapeNode::Cylinder { axis: Axis::Z, radius: 6.0, height: 18.0 });
    assert_eq!(
        check_src_matches_field("(body p (shape (rod-z 3 10 30 5 -2)))", 1e-9),
        ShapeNode::Translate { child: Box::new(ShapeNode::Cylinder { axis: Axis::Z, radius: 3.0, height: 20.0 }), offset: [5.0, -2.0, 20.0] }
    );

    // 5. Sphere
    assert_eq!(check_src_matches_field("(body p (shape (sphere 12.5)))", 1e-9), ShapeNode::Sphere { radius: 12.5 });

    // 6. Cone / frustum
    assert_eq!(check_src_matches_field("(body p (shape (cone-z 10 4 0 25)))", 1e-9), ShapeNode::Cone { axis: Axis::Z, r0: 10.0, r1: 4.0, z0: 0.0, z1: 25.0 });

    // 7. Torus
    assert_eq!(check_src_matches_field("(body p (shape (torus-z 20 3.5)))", 1e-9), ShapeNode::Torus { axis: Axis::Z, major_radius: 20.0, minor_radius: 3.5 });

    // 8. Capsule (positive and negative height)
    assert_eq!(check_src_matches_field("(body p (shape (capsule-z 15 4)))", 1e-9), ShapeNode::Capsule { axis: Axis::Z, height: 15.0, radius: 4.0 });
    assert_eq!(check_src_matches_field("(body p (shape (capsule-z -10 3)))", 1e-9), ShapeNode::Capsule { axis: Axis::Z, height: -10.0, radius: 3.0 });

    // 9. Half-space & slabs
    assert_eq!(
        check_src_matches_field("(body p (shape (max (box 20 20 20) (half-space 0 0 1 5))))", 1e-9),
        ShapeNode::Intersect {
            children: vec![ShapeNode::Box { size: [20.0, 20.0, 20.0], center: [0.0, 0.0, 0.0] }, ShapeNode::HalfSpace { normal: [0.0, 0.0, 1.0], offset: 5.0 }],
            euclidean: false,
        }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (max (slab-x -5 5) (slab-y -3 3) (slab-z 0 10))))", 1e-9),
        ShapeNode::Intersect {
            children: vec![
                ShapeNode::Slab { axis: Axis::X, lo: -5.0, hi: 5.0 },
                ShapeNode::Slab { axis: Axis::Y, lo: -3.0, hi: 3.0 },
                ShapeNode::Slab { axis: Axis::Z, lo: 0.0, hi: 10.0 },
            ],
            euclidean: false,
        }
    );
}

#[test]
fn captures_extrusions_and_all_2d_profiles() {
    // 10. Extrude with rect, circle, rounded-rect, ring, hexagon, slot
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-z (rect-2d 30 20) 0 5)))", 1e-9),
        ShapeNode::Extrude { profile: Profile2D::Rect { width: 30.0, height: 20.0 }, axis: Axis::Z, start: 0.0, end: 5.0, end_treatment: None }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-x (circle-2d 8) -4 4)))", 1e-9),
        ShapeNode::Extrude { profile: Profile2D::Circle { radius: 8.0 }, axis: Axis::X, start: -4.0, end: 4.0, end_treatment: None }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-y (rounded-rect-2d 24 16 3) 0 10)))", 1e-9),
        ShapeNode::Extrude { profile: Profile2D::RoundedRect { width: 24.0, height: 16.0, radius: 3.0 }, axis: Axis::Y, start: 0.0, end: 10.0, end_treatment: None }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-z (ring-2d 5 10) 0 4)))", 1e-9),
        ShapeNode::Extrude { profile: Profile2D::Ring { inner_radius: 5.0, outer_radius: 10.0 }, axis: Axis::Z, start: 0.0, end: 4.0, end_treatment: None }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-z (hexagon-2d 12.7) 0 6)))", 1e-9),
        ShapeNode::Extrude { profile: Profile2D::Hexagon { across_flats: 12.7 }, axis: Axis::Z, start: 0.0, end: 6.0, end_treatment: None }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-z (slot-2d 6 20) 0 3)))", 1e-9),
        ShapeNode::Extrude { profile: Profile2D::Slot { width: 6.0, length: 20.0 }, axis: Axis::Z, start: 0.0, end: 3.0, end_treatment: None }
    );

    // 11. Extrude end treatments (round, chamfer, chamfer-ends)
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-z-round (rect-2d 20 10) 0 8 1.5)))", 1e-9),
        ShapeNode::Extrude {
            profile: Profile2D::Rect { width: 20.0, height: 10.0 },
            axis: Axis::Z,
            start: 0.0,
            end: 8.0,
            end_treatment: Some(ExtrudeEndTreatment::TopRound { radius: 1.5 }),
        }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-z-chamfer (circle-2d 10) 0 12 1.0)))", 1e-9),
        ShapeNode::Extrude {
            profile: Profile2D::Circle { radius: 10.0 },
            axis: Axis::Z,
            start: 0.0,
            end: 12.0,
            end_treatment: Some(ExtrudeEndTreatment::TopChamfer { size: 1.0 }),
        }
    );
    assert_eq!(
        check_src_matches_field("(body p (shape (extrude-z-chamfer-ends (circle-2d 10) 0 12 0.5 1.5)))", 1e-9),
        ShapeNode::Extrude {
            profile: Profile2D::Circle { radius: 10.0 },
            axis: Axis::Z,
            start: 0.0,
            end: 12.0,
            end_treatment: Some(ExtrudeEndTreatment::ChamferEnds { start: 0.5, end: 1.5 }),
        }
    );
}

#[test]
fn captures_polygons_with_bulges_rounds_cutouts_and_draft() {
    // 12. CNC plate: polygon with arc bulge + corner round, minus moved circular holes
    let plate = check_src_matches_field(
        r#"(body p (shape
            (extrude-z
              (subtract
                (polygon (vec (vec 0 0 0 2) (vec 60 0 0.25) (vec 60 40) (vec 0 40)))
                (move (circle-2d 3.2) 15 20 0)
                (move (circle-2d 3.2) 45 20 0))
              -2.5 2.5)))"#,
        1e-9,
    );
    let ShapeNode::Extrude { profile, axis: Axis::Z, start, end, .. } = plate else {
        panic!("expected Extrude, got {plate:?}");
    };
    assert_eq!((start, end), (-2.5, 2.5));
    let Profile2D::Subtract { base, tools } = profile else {
        panic!("expected 2D Subtract, got {profile:?}");
    };
    let Profile2D::Polygon { vertices, draft } = *base else {
        panic!("expected Polygon, got {base:?}");
    };
    assert!(draft.is_none());
    assert_eq!(vertices.len(), 4);
    assert_eq!(vertices[0], PolygonVertex { x: 0.0, y: 0.0, bulge: 0.0, round: 2.0 });
    assert_eq!(vertices[1], PolygonVertex { x: 60.0, y: 0.0, bulge: 0.25, round: 0.0 });
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0], Profile2D::Translate { child: Box::new(Profile2D::Circle { radius: 3.2 }), offset: [15.0, 20.0] });

    // 13. Bare drafted polygon is an InfinitePrism (straight beyond [z0, z1], uncapped)
    let drafted = check_src_matches_field("(body p (shape (polygon (vec (vec -10 -10) (vec 10 -10) (vec 10 10) (vec -10 10)) 3 0 15)))", 1e-9);
    match drafted {
        ShapeNode::InfinitePrism { profile: Profile2D::Polygon { draft: Some(d), .. } } => {
            assert_eq!((d.z0, d.z1, d.z_ref), (0.0, 15.0, 0.0));
            assert_eq!(d.angles_deg, vec![3.0; 4]);
        }
        other => panic!("expected InfinitePrism(drafted Polygon), got {other:?}"),
    }
}

#[test]
fn captures_lettering_as_its_glyphs_outlines() {
    // Counters (B, 8), a dot apart (i), a glyph drawn twice and a space: engraved in a plate, and round a rim.
    for text in ["(lettering-2d (lettering \"Bi8 i\" (font \"sans\" (wght 600)) 9))", "(lettering-around-2d (lettering \"R8\" (font \"serif\") 5) 20 90 true)"] {
        let plate = check_src_matches_field(&format!("(body p (shape (subtract (extrude-z (circle-2d 30) -3 0) (extrude-z {text} -0.4 1))))"), 1e-6);
        assert!(!plate.contains_opaque(), "{text}: {plate:?}");
    }
}

#[test]
fn captures_revolve_loft_sweep_tube_and_pipe() {
    // 14. Flanged bushing: revolve-z wrapped in place
    let bushing = check_src_matches_field(
        r#"(body p (shape
            (place
              (revolve-z (polygon (vec (vec 9.525 3.175) (vec 9.525 4.7625) (vec 6.35 4.7625) (vec 6.35 -3.175) (vec 7.9375 -3.175) (vec 7.9375 3.175))))
              (at (rot-z 90) (move 10 20 30)))))"#,
        1e-9,
    );
    match bushing {
        ShapeNode::Transform4x4 { child, matrix } => {
            assert!(approx(matrix[0][3], 10.0) && approx(matrix[1][3], 20.0) && approx(matrix[2][3], 30.0));
            assert!(approx(matrix[0][1], -1.0) && approx(matrix[1][0], 1.0));
            assert!(matches!(*child, ShapeNode::Revolve { axis: Axis::Z, profile: Profile2D::Polygon { .. } }));
        }
        other => panic!("expected Transform4x4(Revolve), got {other:?}"),
    }

    // 14b. 2D half-plane in extrude & 3D InfinitePrism from bare circle-2d clipped by slabs
    let half_plane_prism =
        check_src_matches_field("(body p (shape (max (slab-z 0 10) (place (circle-2d 5) (at (move 2 3 0))) (extrude-z (max (half-space 1 0 0 8) (slab-y -4 4)) 0 10))))", 1e-9);
    match half_plane_prism {
        ShapeNode::Intersect { children, euclidean: false } => {
            assert!(matches!(children[1], ShapeNode::Transform4x4 { ref child, .. } if matches!(**child, ShapeNode::InfinitePrism { profile: Profile2D::Circle { radius: 5.0 } })));
            assert!(matches!(children[2], ShapeNode::Extrude { profile: Profile2D::Intersect { .. }, .. }));
        }
        other => panic!("expected Intersect with InfinitePrism and HalfPlane Extrude, got {other:?}"),
    }

    // 15. Loft
    let loft = check_src_matches_field("(body p (shape (loft-z (rect-2d 20 20) (circle-2d 6) 0 30)))", 1e-9);
    assert_eq!(loft, ShapeNode::Loft { profile0: Profile2D::Rect { width: 20.0, height: 20.0 }, profile1: Profile2D::Circle { radius: 6.0 }, z0: 0.0, z1: 30.0 });

    // 16. Sweep, tube, pipe
    let swept = check_src_matches_field("(body p (shape (sweep (rect-2d 4 2) (vec (vec 0 0 0) (vec 30 0 0) (vec 30 30 0)) (vec 0 0 1))))", 1e-9);
    match swept {
        ShapeNode::Sweep { profile: Some(Profile2D::Rect { width: 4.0, height: 2.0 }), path, up: Some([0.0, 0.0, 1.0]), section_kind: SweepKind::Profile } => {
            assert_eq!(path, vec![[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [30.0, 30.0, 0.0]]);
        }
        other => panic!("expected Sweep, got {other:?}"),
    }

    let tube = check_src_matches_field("(body p (shape (tube (vec (vec 0 0 0) (vec 0 0 40)) 3)))", 1e-9);
    assert_eq!(tube, ShapeNode::Sweep { profile: None, path: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 40.0]], up: None, section_kind: SweepKind::Tube { radius: 3.0 } });

    let pipe = check_src_matches_field("(body p (shape (pipe (vec (vec 0 0 0) (vec 0 0 50)) 6 1.5)))", 1e-9);
    assert_eq!(pipe, ShapeNode::Sweep { profile: None, path: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 50.0]], up: None, section_kind: SweepKind::Pipe { outer_radius: 6.0, wall: 1.5 } });
}

#[test]
fn captures_transforms_booleans_and_modifiers() {
    // 17. Transforms: move, rotate-x/y/z, scale, mirror-x/y/z, symmetric, repeat, affine warp
    let tr = check_src_matches_field("(body p (shape (move (rotate-z (scale (mirror-x (box 10 20 30)) 2) 45) 5 -3 7)))", 1e-9);
    assert_eq!(
        tr,
        ShapeNode::Translate {
            offset: [5.0, -3.0, 7.0],
            child: Box::new(ShapeNode::Rotate {
                axis: Axis::Z,
                angle_deg: 45.0,
                child: Box::new(ShapeNode::Scale {
                    factor: 2.0,
                    child: Box::new(ShapeNode::Mirror { axis: Axis::X, child: Box::new(ShapeNode::Box { size: [10.0, 20.0, 30.0], center: [0.0, 0.0, 0.0] }) }),
                }),
            }),
        }
    );

    let rep = check_src_matches_field("(body p (shape (repeat-polar (repeat-linear (cylinder-z 2 10) 4 10 0 0) 6)))", 1e-9);
    assert_eq!(
        rep,
        ShapeNode::RepeatPolar {
            count: 6,
            child: Box::new(ShapeNode::RepeatLinear { count: 4, step: [10.0, 0.0, 0.0], child: Box::new(ShapeNode::Cylinder { axis: Axis::Z, radius: 2.0, height: 10.0 }) }),
        }
    );

    // Affine warp resolves to exact Transform4x4 and preserves field values identically
    let warped = check_src_matches_field("(body p (shape (warp (box 10 10 10) (- x 3) (* 0.5 y) (+ z 4))))", 1e-9);
    match warped {
        ShapeNode::Transform4x4 { child, matrix } => {
            assert_eq!(*child, ShapeNode::Box { size: [10.0, 10.0, 10.0], center: [0.0, 0.0, 0.0] });
            assert!(approx(matrix[0][0], 1.0) && approx(matrix[0][3], 3.0));
            assert!(approx(matrix[1][1], 2.0) && approx(matrix[1][3], 0.0));
            assert!(approx(matrix[2][2], 1.0) && approx(matrix[2][3], -4.0));
        }
        other => panic!("expected Transform4x4 for affine warp, got {other:?}"),
    }

    // 18. Booleans: min, max, emax, subtract, raw (max a (neg b))
    let csg = check_src_matches_field("(body p (shape (subtract (min (box 30 30 10) (sphere 10)) (cylinder-z 4 20) (move (cylinder-z 3 20) 10 0 0))))", 1e-9);
    match csg {
        ShapeNode::Subtract { base, tools } => {
            assert!(matches!(*base, ShapeNode::Union { ref children } if children.len() == 2));
            assert_eq!(tools.len(), 2);
        }
        other => panic!("expected Subtract, got {other:?}"),
    }

    let raw_sub = check_src_matches_field("(body p (shape (max (box 20 20 20) (neg (cylinder-z 5 30)))))", 1e-9);
    assert_eq!(
        raw_sub,
        ShapeNode::Subtract {
            base: Box::new(ShapeNode::Box { size: [20.0, 20.0, 20.0], center: [0.0, 0.0, 0.0] }),
            tools: vec![ShapeNode::Cylinder { axis: Axis::Z, radius: 5.0, height: 30.0 }],
        }
    );

    // 19. Smooth booleans, fillets, chamfers
    assert!(matches!(check_src_matches_field("(body p (shape (smooth-union (box 10 10 10) (sphere 7) 2.5)))", 1e-9), ShapeNode::SmoothUnion { radius: 2.5, .. }));
    assert!(matches!(check_src_matches_field("(body p (shape (smooth-subtract (box 10 10 10) (sphere 7) 1.5)))", 1e-9), ShapeNode::SmoothSubtract { radius: 1.5, .. }));
    assert!(matches!(check_src_matches_field("(body p (shape (smooth-intersect (box 10 10 10) (sphere 7) 1.0)))", 1e-9), ShapeNode::SmoothIntersect { radius: 1.0, .. }));
    assert!(matches!(
        check_src_matches_field("(body p (shape (fillet-union (box 20 20 4) (cylinder-z 4 20) 2 90)))", 1e-9),
        ShapeNode::Fillet { boolean: BlendBoolean::Union, radius: 2.0, angle_deg: 90.0, cap: None, .. }
    ));
    assert!(matches!(
        check_src_matches_field("(body p (shape (chamfer-union (box 20 20 4) (cylinder-z 4 20) 1.5)))", 1e-9),
        ShapeNode::Chamfer { boolean: BlendBoolean::Union, radius: 1.5, cap: None, .. }
    ));

    // 20. Offset-shape vs FieldShift vs shell
    assert_eq!(
        check_src_matches_field("(body p (shape (offset-shape (box 10 10 10) 1.5)))", 1e-9),
        ShapeNode::Offset { child: Box::new(ShapeNode::Box { size: [10.0, 10.0, 10.0], center: [0.0, 0.0, 0.0] }), radius: 1.5 }
    );
    assert_eq!(check_src_matches_field("(body p (shape (- (sphere 8) 2)))", 1e-9), ShapeNode::FieldShift { child: Box::new(ShapeNode::Sphere { radius: 8.0 }), delta: -2.0 });
    assert_eq!(check_src_matches_field("(body p (shape (+ (sphere 8) 1.5)))", 1e-9), ShapeNode::FieldShift { child: Box::new(ShapeNode::Sphere { radius: 8.0 }), delta: 1.5 });
    assert_eq!(
        check_src_matches_field("(body p (shape (shell (box 30 20 15) 2.0)))", 1e-9),
        ShapeNode::Shell { child: Box::new(ShapeNode::Box { size: [30.0, 20.0, 15.0], center: [0.0, 0.0, 0.0] }), thickness: 2.0 }
    );
}

#[test]
fn shell_requires_exact_distance_and_rounded_box_guards_impossible_radius() {
    // Exact box shell records Shell { thickness: 2.0 } and matches the field identically.
    assert_eq!(
        check_src_matches_field("(body p (shape (shell (box 10 10 10) 2)))", 1e-9),
        ShapeNode::Shell { child: Box::new(ShapeNode::Box { size: [10.0, 10.0, 10.0], center: [0.0, 0.0, 0.0] }), thickness: 2.0 }
    );

    // Non-exact shells MUST emit OpaqueField with real NodeId, NOT Shell { thickness: 2 }!
    for src in [
        "(body p (shape (shell (max (box 20 20 20) (half-space 2 0 0 5)) 2)))",
        "(body p (shape (shell (warp (box 10 10 10) (* 0.5 x) y z) 2)))",
        "(body p (shape (extrude-z (shell (half-space 2 0 0 5) 2) 0 10)))",
        "(body p (shape (shell (box 10 10 10) -2)))",
    ] {
        let doc = load_rec(src);
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let shape = doc.body_construction("p", &ctx).unwrap().shape;
        assert!(shape.contains_opaque(), "non-exact or negative shell must fall back to OpaqueField: {src}\ngot: {shape:?}");
        match &shape {
            ShapeNode::OpaqueField { node_id: Some(nid), .. } => assert!(doc.g.depends_on_spatial(*nid)),
            ShapeNode::Extrude { profile: Profile2D::OpaqueField { node_id: Some(nid), .. }, .. } => assert!(doc.g.depends_on_spatial(*nid)),
            other => panic!("expected OpaqueField(Some(nid)) for {src}, got {other:?}"),
        }
    }

    // Impossible rounded-box / rounded-rect-2d where radius > min(size)/2 must fall back to OpaqueField.
    for src in ["(body p (shape (rounded-box 4 4 4 3)))", "(body p (shape (extrude-z (rounded-rect-2d 4 10 3) 0 5)))"] {
        let doc = load_rec(src);
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let shape = doc.body_construction("p", &ctx).unwrap().shape;
        assert!(shape.contains_opaque(), "impossible rounded-box/rect must fall back to OpaqueField: {src}\ngot: {shape:?}");
    }
}

#[test]
fn captures_routed_cables_wire_bundle_and_ribbon() {
    // 21. Routed wire-bundle with obstacle avoidance
    let src = r##"
        (body wall (shape (move (box 4 40 40) 0 0 20)))
        (def port-a (vec (vec -30 0 10) (vec 1 0 0) 5 (vec 0 1 0)))
        (def port-b (vec (vec 30 0 10) (vec -1 0 0) 5 (vec 0 1 0)))
        (def harness (wire-bundle port-a port-b (shape-of wall) 3 0.8 1 6 (vec "#cc2222" "#222222")))
        (body cable (shape (cable-shape harness)))
    "##;
    let doc = load_rec(src);
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let bc = doc.body_construction("cable", &ctx).unwrap();
    assert!(bc.is_routed_cable, "expected is_routed_cable=true: {bc:?}");
    assert_record_matches_field(&doc, "cable", &ctx, &bc.shape, 1e-9);
    assert!(bc.shape.has_tag("routed-cable"));
    match &bc.shape {
        ShapeNode::Union { children } => {
            assert_eq!(children.len(), 2);
            for ch in children {
                match ch {
                    ShapeNode::Tag { name, child, .. } => {
                        assert_eq!(name, "routed-cable");
                        match child.as_ref() {
                            ShapeNode::RoutedCable { pieces, section: CableSection::Round { radius } } => {
                                assert!(approx(*radius, 0.8));
                                assert!(!pieces.is_empty());
                            }
                            other => panic!("expected RoutedCable, got {other:?}"),
                        }
                    }
                    other => panic!("expected Tag(routed-cable), got {other:?}"),
                }
            }
        }
        other => panic!("expected Union of 2 wires, got {other:?}"),
    }

    // 22. Ribbon cable
    let ribbon_src = r##"
        (def port-a (vec (vec 0 0 0) (vec 1 0 0) 6 (vec 0 1 0)))
        (def port-b (vec (vec 60 0 20) (vec -1 0 0) 6 (vec 0 1 0)))
        (def rib (ribbon-cable port-a port-b inf 10 1.2 1 6 "#888888"))
        (body ribbon (shape (cable-shape rib)))
    "##;
    let rdoc = load_rec(ribbon_src);
    let rctx = rdoc.ctx(&[], 0.0).unwrap();
    let rbc = rdoc.body_construction("ribbon", &rctx).unwrap();
    assert!(rbc.is_routed_cable);
    assert_record_matches_field(&rdoc, "ribbon", &rctx, &rbc.shape, 1e-9);
    match &rbc.shape {
        ShapeNode::Tag { name, child, .. } => {
            assert_eq!(name, "routed-cable");
            match child.as_ref() {
                ShapeNode::RoutedCable { pieces, section: CableSection::Ribbon { width, thickness, folded, .. } } => {
                    assert!(approx(*width, 10.0) && approx(*thickness, 1.2) && !folded);
                    assert!(!pieces.is_empty());
                }
                other => panic!("expected Ribbon RoutedCable, got {other:?}"),
            }
        }
        other => panic!("expected Tag(routed-cable), got {other:?}"),
    }

    // P2: A bare `(tag "routed-cable" (box ...))` must NOT set is_routed_cable!
    let fake_cable = load_rec(r#"(body fake (shape (tag "routed-cable" (box 10 10 10))))"#);
    let fctx = fake_cable.ctx(&[], 0.0).unwrap();
    let fbc = fake_cable.body_construction("fake", &fctx).unwrap();
    assert!(!fbc.is_routed_cable, "plain tagged box must not be marked is_routed_cable");
    assert!(fbc.shape.has_tag("routed-cable"));
}

#[test]
fn captures_assemblies_time_params_frames_threads_and_materials() {
    // 23. Full assembly with param override, time-varying motion, frames, threads, and material
    let src = r##"
        (param width 40)
        (t-span 0 2s)
        (body plate
          (shape (subtract (box width 30 6) (move (cylinder-z 2.5 10) 10 0 0)))
          (frame mount (at (move 10 0 3)))
          (attr threads "mount=M6x1-6H ↧6")
          (attr material "aluminum-6061")
          (attr color "#b8c0c8"))
        (body arm
          (shape (move (box 20 6 4) 10 0 0))
          (frame tip (at (move 20 0 0)))
          (attr density 1.24g/cm3))
        (assembly other
          (instance solo arm (at (move 100 0 0))))
        (assembly root
          (instance base plate (at (move 0 0 10)))
          (instance swing arm (frame-of base mount) (turn z (* 90deg/s t))))
    "##;
    let mut doc = load_rec_with(src, &[("width", 55.0)]);

    // Evaluate at t = 0
    let ctx0 = doc.ctx(&[("width".into(), Given::from(55.0))], 0.0).unwrap();
    let c0 = doc.construction_for("root", &ctx0).unwrap();
    assert_eq!(c0.schema_version, CONSTRUCTION_SCHEMA_VERSION);
    assert_eq!(c0.units, "mm");
    assert_eq!(c0.pose_s, 0.0);
    assert_eq!(c0.bodies.len(), 2);
    assert_eq!(c0.instances.len(), 2);
    // P2: construction_for scopes assemblies to the requested target ("root", NOT "other")!
    assert_eq!(c0.assemblies.len(), 1);
    assert_eq!(c0.assemblies[0].name, "root");
    assert_eq!(c0.assemblies[0].children.len(), 2);
    assert_eq!(c0.assemblies[0].children[0].name, "base");
    assert_eq!(c0.assemblies[0].children[0].child, "plate");
    assert!(c0.warnings.is_empty());

    let plate = c0.body("plate").unwrap();
    assert!(plate.threads_error.is_none());
    assert_eq!(plate.threads.len(), 1);
    assert_eq!(plate.threads[0].frame, "mount");
    assert_eq!(plate.threads[0].metric, Some(MetricThreadInfo { major_mm: 6.0, pitch_mm: 1.0, depth_mm: Some(6.0), thru: false }));
    let mat = plate.material.as_ref().unwrap();
    assert_eq!(mat.name.as_deref(), Some("aluminum-6061"));
    assert!(mat.density.unwrap() > 0.002 && mat.density.unwrap() < 0.003);
    match &plate.shape {
        ShapeNode::Subtract { base, .. } => {
            assert_eq!(**base, ShapeNode::Box { size: [55.0, 30.0, 6.0], center: [0.0, 0.0, 0.0] });
        }
        other => panic!("expected Subtract(Box(55,...)), got {other:?}"),
    }

    // Evaluate at t = 1s (swing rotated 90 deg around Z at (10, 0, 13))
    let ctx1 = doc.ctx(&[("width".into(), Given::from(55.0))], 1.0).unwrap();
    let c1 = doc.construction_for("root", &ctx1).unwrap();
    let swing1 = c1.instance("root/swing").unwrap();
    assert!(approx(swing1.transform[0][3], 10.0) && approx(swing1.transform[1][3], 0.0) && approx(swing1.transform[2][3], 13.0));
    assert!(approx(swing1.transform[0][0], 0.0) && approx(swing1.transform[1][0], 1.0));
    let tip = swing1.frames.iter().find(|f| f.name == "tip").unwrap();
    assert!(approx(tip.world[0][3], 10.0) && approx(tip.world[1][3], 20.0) && approx(tip.world[2][3], 13.0));

    // Targetting a single body yields zero assemblies.
    let plate_only = doc.construction_for("plate", &ctx0).unwrap();
    assert!(plate_only.assemblies.is_empty());

    // JSON round-trip
    let json = c1.to_json();
    assert_eq!(json["schema_version"], CONSTRUCTION_SCHEMA_VERSION);
    assert_eq!(json["units"], "mm");
    let parsed: DocConstruction = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, c1);
}

#[test]
fn p0_1_space_varying_scalars_fall_back_to_opaque_with_real_node_id() {
    let cases = [
        "(body p (shape (rotate-z (box 10 10 10) (* 4.5 z))))",
        "(body p (shape (cylinder-z (+ 5 (* 0.2 z)) 20)))",
        "(body p (shape (move (box 10 10 10) (* 0.5 z) 0 0)))",
        "(body p (shape (fillet-union (box 20 6 5) (box 6 20 5) 3 (+ 90 (* 3 x)))))",
        "(body p (shape (max (hexagon-2d (+ 4 (* 10 x))) (box 2 2 1))))",
        "(body p (shape (scale (box 10 10 10) (+ 1 (* 0.05 z)))))",
        "(body p (shape (sphere (+ 5 (* 0.2 z)))))",
    ];
    for src in cases {
        let doc = load_rec(src);
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let shape = doc.body_construction("p", &ctx).unwrap().shape;
        assert!(shape.contains_opaque(), "space-varying op must fall back to OpaqueField: {src}\ngot: {shape:?}");
        // Verify node_id is present and actually points to a real spatial node in doc.g.
        let check_opaque = |nid: Option<u32>| {
            let nid = nid.expect("opaque node must preserve actual NodeId");
            assert!(doc.g.depends_on_spatial(nid), "node_id {nid} must reference a spatial node for {src}");
        };
        match &shape {
            ShapeNode::OpaqueField { node_id, .. } => check_opaque(*node_id),
            ShapeNode::Intersect { children, .. } => {
                let op = children.iter().find_map(|c| match c {
                    ShapeNode::OpaqueField { node_id, .. } => Some(*node_id),
                    _ => None,
                });
                check_opaque(op.expect("expected OpaqueField child"));
            }
            other => panic!("unexpected shape for {src}: {other:?}"),
        }
    }
}

#[test]
fn p0_2_z_transforms_on_drafted_2d_profiles_never_drop_z() {
    // Z-shifted drafted polygon inside extrude-z: shifts z0, z1, and z_ref faithfully!
    let shifted = check_src_matches_field("(body p (shape (extrude-z (move (polygon (vec (vec -10 -10) (vec 10 -10) (vec 10 10) (vec -10 10)) 10 0 15) 0 0 5) 5 20)))", 1e-9);
    match shifted {
        ShapeNode::Extrude { profile: Profile2D::Polygon { draft: Some(d), .. }, start, end, .. } => {
            assert_eq!((start, end), (5.0, 20.0));
            assert_eq!((d.z0, d.z1, d.z_ref), (5.0, 20.0, 5.0));
        }
        other => panic!("expected Extrude with Z-shifted PolygonDraft, got {other:?}"),
    }

    // Combined XY + Z move on drafted polygon inside extrude-z
    let shifted_xyz = check_src_matches_field("(body p (shape (extrude-z (move (polygon (vec (vec -8 -8) (vec 8 -8) (vec 8 8) (vec -8 8)) 8 0 12) 3 -4 6) 6 18)))", 1e-9);
    assert!(!shifted_xyz.contains_opaque());

    // Place with Z translation + Z rotation on drafted polygon inside extrude-z
    let placed_draft =
        check_src_matches_field("(body p (shape (extrude-z (place (polygon (vec (vec -8 -8) (vec 8 -8) (vec 8 8) (vec -8 8)) 8 0 12) (at (rot-z 30) (move 2 3 5))) 5 17)))", 1e-9);
    assert!(!placed_draft.contains_opaque());

    // 3D scale on drafted polygon inside extrude-z: must fall back to OpaqueField with real node_id!
    let scaled_draft_doc = load_rec("(body p (shape (extrude-z (scale (polygon (vec (vec -10 -10) (vec 10 -10) (vec 10 10) (vec -10 10)) 10 0 15) 2) 0 30)))");
    let ctx = scaled_draft_doc.ctx(&[], 0.0).unwrap();
    let scaled_draft = scaled_draft_doc.body_construction("p", &ctx).unwrap().shape;
    match scaled_draft {
        ShapeNode::Extrude { profile: Profile2D::OpaqueField { node_id: Some(nid), .. }, .. } => {
            assert!(scaled_draft_doc.g.depends_on_spatial(nid));
        }
        other => panic!("expected Extrude with OpaqueField(Some(nid)) for 3D-scaled drafted polygon, got {other:?}"),
    }

    // Flat 2D profile with a harmless Z move still resolves cleanly without opaque fallback.
    let flat_z_move = check_src_matches_field("(body p (shape (extrude-z (move (circle-2d 5) 2 3 99) 0 10)))", 1e-9);
    assert_eq!(
        flat_z_move,
        ShapeNode::Extrude {
            profile: Profile2D::Translate { child: Box::new(Profile2D::Circle { radius: 5.0 }), offset: [2.0, 3.0] },
            axis: Axis::Z,
            start: 0.0,
            end: 10.0,
            end_treatment: None,
        }
    );
}

#[test]
fn p0_3_fillet_and_chamfer_union_preserve_optional_cap() {
    // Structured cap (half-space): 100% structured AND matches field identically!
    let capped_fillet = check_src_matches_field("(body p (shape (fillet-union (box 40 6 5) (box 6 40 5) 4 90 (half-space 0 0 1 2.5))))", 1e-9);
    match capped_fillet {
        ShapeNode::Fillet { boolean: BlendBoolean::Union, radius: 4.0, angle_deg: 90.0, cap: Some(cap), .. } => {
            assert_eq!(*cap, ShapeNode::HalfSpace { normal: [0.0, 0.0, 1.0], offset: 2.5 });
        }
        other => panic!("expected capped Fillet, got {other:?}"),
    }

    let capped_chamfer = check_src_matches_field("(body p (shape (chamfer-union (box 40 6 5) (box 6 40 5) 3 (half-space 0 0 1 2.5))))", 1e-9);
    match capped_chamfer {
        ShapeNode::Chamfer { boolean: BlendBoolean::Union, radius: 3.0, cap: Some(cap), .. } => {
            assert_eq!(*cap, ShapeNode::HalfSpace { normal: [0.0, 0.0, 1.0], offset: 2.5 });
        }
        other => panic!("expected capped Chamfer, got {other:?}"),
    }

    // Raw math cap `(- z 2.5)`: cap is preserved as OpaqueField with real node_id (never silently dropped!).
    let raw_cap_doc = load_rec("(body p (shape (fillet-union (box 40 6 5) (box 6 40 5) 4 90 (- z 2.5))))");
    let ctx = raw_cap_doc.ctx(&[], 0.0).unwrap();
    let raw_cap = raw_cap_doc.body_construction("p", &ctx).unwrap().shape;
    assert!(raw_cap.contains_opaque(), "raw math cap must surface as OpaqueField: {raw_cap:?}");
    match raw_cap {
        ShapeNode::Fillet { cap: Some(cap), .. } => match *cap {
            ShapeNode::OpaqueField { node_id: Some(nid), .. } => assert!(raw_cap_doc.g.depends_on_spatial(nid)),
            other => panic!("expected OpaqueField(Some(nid)) cap, got {other:?}"),
        },
        other => panic!("expected Fillet with Some(cap), got {other:?}"),
    }
}

#[test]
fn p0_4_field_shift_is_distinct_from_rounded_offset_shape() {
    // 1. Non-unit half-space field shift: `(- (half-space 2 0 0 5) 1)` shifts 0.5 mm (NOT 1 mm).
    let hs_shift = check_src_matches_field("(body p (shape (- (half-space 2 0 0 5) 1)))", 1e-9);
    assert_eq!(hs_shift, ShapeNode::FieldShift { child: Box::new(ShapeNode::HalfSpace { normal: [2.0, 0.0, 0.0], offset: 5.0 }), delta: -1.0 });

    // 2. Non-unit `(offset-shape (half-space 2 0 0 5) 1)` is NOT exact distance -> FieldShift, not Offset!
    let hs_off = check_src_matches_field("(body p (shape (offset-shape (half-space 2 0 0 5) 1)))", 1e-9);
    assert_eq!(hs_off, ShapeNode::FieldShift { child: Box::new(ShapeNode::HalfSpace { normal: [2.0, 0.0, 0.0], offset: 5.0 }), delta: -1.0 });

    // 3. Sharp `(- (max slabs...) 2)` vs rounded `(offset-shape (max slabs...) 2)` vs rounded `(- (emax slabs...) 2)`!
    let sharp_shift = check_src_matches_field("(body p (shape (- (max (slab-x -5 5) (slab-y -5 5) (slab-z -5 5)) 2)))", 1e-9);
    assert!(matches!(sharp_shift, ShapeNode::FieldShift { delta: -2.0, .. }));

    let rounded_offset = check_src_matches_field("(body p (shape (offset-shape (max (slab-x -5 5) (slab-y -5 5) (slab-z -5 5)) 2)))", 1e-9);
    assert!(matches!(rounded_offset, ShapeNode::Offset { radius: 2.0, .. }));

    let emax_shift = check_src_matches_field("(body p (shape (- (emax (slab-x -5 5) (slab-y -5 5) (slab-z -5 5)) 2)))", 1e-9);
    match &emax_shift {
        ShapeNode::FieldShift { delta: -2.0, child } => {
            assert!(matches!(**child, ShapeNode::Intersect { euclidean: true, .. }));
        }
        other => panic!("expected FieldShift(Intersect(euclidean=true)), got {other:?}"),
    }

    // Confirm sharp shift and rounded offset actually differ at the corner (6.5, 6.5, 6.5) while each matches its own tape!
    let d_sharp = load_rec("(body p (shape (- (max (slab-x -5 5) (slab-y -5 5) (slab-z -5 5)) 2)))");
    let d_round = load_rec("(body p (shape (offset-shape (max (slab-x -5 5) (slab-y -5 5) (slab-z -5 5)) 2)))");
    let t_sharp = Tape::new(&d_sharp.g, d_sharp.body("p").unwrap().shape);
    let t_round = Tape::new(&d_round.g, d_round.body("p").unwrap().shape);
    let c_s = d_sharp.ctx(&[], 0.0).unwrap();
    let c_r = d_round.ctx(&[], 0.0).unwrap();
    let v_sharp = eval_tape_at(&t_sharp, &c_s, [6.5, 6.5, 6.5]);
    let v_round = eval_tape_at(&t_round, &c_r, [6.5, 6.5, 6.5]);
    assert!(v_sharp < 0.0 && v_round > 0.0, "corner (6.5,6.5,6.5) must be inside sharp shift ({v_sharp}) and outside rounded offset ({v_round})");
}

#[test]
fn p1_p2_error_surfacing_reversed_extrusions_and_deep_unions() {
    // P1-4a: Invalid thread annotation is surfaced via threads_error and DocConstruction::warnings (never dropped silently).
    let mut bad_thread = load_rec(
        r##"
        (body p
          (shape (box 10 10 10))
          (attr threads "nonexistent=M6x1-6H"))
    "##,
    );
    let ctx = bad_thread.ctx(&[], 0.0).unwrap();
    let c = bad_thread.construction(&ctx).unwrap();
    let p = c.body("p").unwrap();
    assert!(p.threads.is_empty());
    assert!(p.threads_error.as_deref().is_some_and(|m| m.contains("nonexistent")), "expected threads_error, got {:?}", p.threads_error);
    assert_eq!(c.warnings.len(), 1);

    // P1-4b: Document with no bodies/assemblies returns Err from construction() instead of silently returning empty instances.
    let mut empty_doc = load_rec("(param width 5)");
    let ectx = empty_doc.ctx(&[], 0.0).unwrap();
    assert!(empty_doc.construction(&ectx).is_err(), "Doc::construction must propagate default_items error");

    // P2: Reversed/empty extrusions and lofts fall back to OpaqueField with real node_id (never emit an inverted solid!).
    for src in ["(body p (shape (extrude-z (circle-2d 5) 10 0)))", "(body p (shape (extrude-z (circle-2d 5) 5 5)))", "(body p (shape (loft-z (circle-2d 5) (circle-2d 3) 10 0)))"] {
        let doc = load_rec(src);
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let shape = doc.body_construction("p", &ctx).unwrap().shape;
        match shape {
            ShapeNode::OpaqueField { node_id: Some(nid), .. } => assert!(doc.g.depends_on_spatial(nid)),
            other => panic!("expected OpaqueField(Some(nid)) for {src}, got {other:?}"),
        }
    }

    // P2: Non-zero node_id on 3D-op-as-2D-profile fallback (never hardcoded 0).
    let bad2d = load_rec("(body p (shape (extrude-z (sphere 5) 0 10)))");
    let ctx2d = bad2d.ctx(&[], 0.0).unwrap();
    match bad2d.body_construction("p", &ctx2d).unwrap().shape {
        ShapeNode::Extrude { profile: Profile2D::OpaqueField { node_id: Some(nid), .. }, .. } => {
            assert!(bad2d.g.depends_on_spatial(nid));
        }
        other => panic!("expected OpaqueField with real node_id, got {other:?}"),
    }

    // P2: Deep 3,000-element left-folded union chain must not blow a 2 MB thread stack!
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let src = r#"
                (body p (shape
                  (fold (lambda (acc i) (min acc (move (sphere 1) (* i 3) 0 0)))
                        (sphere 1)
                        (range 1 3000))))
            "#;
            let doc = load_rec(src);
            let ctx = doc.ctx(&[], 0.0).unwrap();
            let shape = doc.body_construction("p", &ctx).unwrap().shape;
            assert!(!shape.contains_opaque());
            match shape {
                ShapeNode::Union { children } => assert_eq!(children.len(), 3000),
                other => panic!("expected flat 3000-child Union, got {other:?}"),
            }
        })
        .unwrap();
    handle.join().expect("deep union chain overflowed 2 MB thread stack");
}

#[test]
fn custom_math_fields_and_nonlinear_warps_fall_back_to_opaque() {
    // 24. Pure custom gyroid math -> single OpaqueField
    let gyroid = body_shape("(body p (shape (- (+ (* (sin x) (cos y)) (* (sin y) (cos z)) (* (sin z) (cos x))) 0.2)))");
    assert!(gyroid.is_opaque(), "expected OpaqueField for gyroid, got {gyroid:?}");

    // Clipped gyroid -> Intersect([Box, OpaqueField])
    let clipped = body_shape("(body p (shape (max (box 20 20 20) (- (+ (* (sin x) (cos y)) (* (sin y) (cos z))) 0.2))))");
    match clipped {
        ShapeNode::Intersect { children, euclidean: false } => {
            assert_eq!(children.len(), 2);
            assert_eq!(children[0], ShapeNode::Box { size: [20.0, 20.0, 20.0], center: [0.0, 0.0, 0.0] });
            assert!(children[1].is_opaque());
        }
        other => panic!("expected Intersect([Box, OpaqueField]), got {other:?}"),
    }

    // Nonlinear warp -> OpaqueField
    let twisted = body_shape("(body p (shape (twist-z (box 10 10 40) 3)))");
    assert!(twisted.is_opaque(), "expected OpaqueField for twist-z, got {twisted:?}");
}

#[test]
fn parallel_imports_and_warm_cache_preserve_construction() {
    let dir = std::env::temp_dir().join(format!("ink-construction-par-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    std::fs::write(dir.join("a.ink"), "(import \"std\")\n(body part (shape (box 12 8 4)) (attr material \"6061-T6\"))\n").unwrap();
    std::fs::write(dir.join("b.ink"), "(import \"std\")\n(body part (shape (extrude-z (circle-2d 5) 0 15)))\n").unwrap();
    std::fs::write(dir.join("c.ink"), "(import \"std\")\n(body part (shape (subtract (rounded-box 20 20 6 2) (cylinder-z 3 10))))\n").unwrap();
    let root_path = dir.join("root.ink");
    std::fs::write(
        &root_path,
        "(import \"a.ink\" as a)\n(import \"b.ink\" as b)\n(import \"c.ink\" as c)\n\
         (assembly root\n  (instance p1 a.part (at (move 0 0 0)))\n  (instance p2 b.part (at (move 20 0 0)))\n  (instance p3 c.part (at (move 40 0 0))))\n",
    )
    .unwrap();

    // First load WITHOUT construction (populates warm cache)
    let plain = Doc::load_file_in(&CORE, &root_path, &[]).unwrap();
    assert!(!plain.has_construction());
    let plain_ctx = plain.ctx(&[], 0.0).unwrap();
    assert!(plain.body_construction("a.part", &plain_ctx).unwrap().shape.is_opaque());

    // Second load WITH construction (must NOT reuse non-recording warm cache entry!)
    let mut rec = Doc::load_file_with_construction(&CORE, &root_path, &[]).unwrap();
    assert!(rec.has_construction());
    let rec_ctx = rec.ctx(&[], 0.0).unwrap();
    let c = rec.construction_for("root", &rec_ctx).unwrap();
    assert_eq!(c.instances.len(), 3);
    assert_eq!(c.body("a.part").unwrap().shape, ShapeNode::Box { size: [12.0, 8.0, 4.0], center: [0.0, 0.0, 0.0] });
    assert_eq!(c.body("b.part").unwrap().shape, ShapeNode::Extrude { profile: Profile2D::Circle { radius: 5.0 }, axis: Axis::Z, start: 0.0, end: 15.0, end_treatment: None });
    assert!(!c.body("c.part").unwrap().shape.contains_opaque());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn record_to_field_agrees_across_all_kernel_benchmarks_and_examples() {
    let kernel_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["benchmarks", "examples"] {
        let p = kernel_root.join(dir);
        if let Ok(rd) = std::fs::read_dir(&p) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "ink") {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    assert!(!files.is_empty(), "expected benchmark/example .ink files");

    let mut checked_bodies = 0usize;
    let mut structured_bodies = 0usize;
    for path in &files {
        let Ok(mut doc) = Doc::load_file_with_construction(&CORE, path, &[]) else {
            continue;
        };
        let Ok(ctx) = doc.ctx(&[], 0.0) else {
            continue;
        };
        let Ok(c) = doc.construction(&ctx) else {
            continue;
        };
        for b in &c.bodies {
            checked_bodies += 1;
            if !b.shape.contains_opaque() {
                structured_bodies += 1;
                assert_record_matches_field(&doc, &b.name, &ctx, &b.shape, 1e-6);
            }
        }
    }
    assert!(checked_bodies >= 20, "expected >= 20 bodies across benchmarks/examples, got {checked_bodies}");
    assert!(structured_bodies >= 10, "expected >= 10 fully structured bodies, got {structured_bodies}");
}

#[test]
fn construction_diagnoses_scalar_domains_in_shapes_and_placements() {
    for expr in [
        "(sqrt -4)",
        "(acos 2)",
        "(/ 80 0)",
        "(/ 80 n)",
        "(* n (pow n -1))",
        "(* 0 (ln 0))",
        "(* 0mm (pow 0 -1))",
        "(* 0 (pow 0 -1) 1 1)",
        "(* 0 1 1 (ln 0))",
        "(dot (vec 0 0) (vec (pow 0 -1) 0))",
        "(* 0 (* 1e200 1e200 1 1))",
        "(- h h)",
        "(gear-pair-turn 40 n 30)",
        "(trapezoid-position 1 4 n 8)",
        "(curve-at (vec (vec 0 0) (vec n 8)) 3)",
    ] {
        let mut doc = load_rec(&format!(
            "(param n 0) (def h inf)
            (body bad (shape (move (box 4 4 4) (min 5 {expr}) 20 0)))
            (body good (shape (box 4 4 4)))
            (assembly root (instance p good (at (move (min 5 {expr}) 30 0))))"
        ));
        let ctx = doc.ctx(&[], 0.).unwrap();
        let bad = doc.construction_for("bad", &ctx).unwrap();
        assert!(!bad.warnings.is_empty() && bad.bodies[0].shape.is_opaque(), "{expr}: {bad:?}");
        let good = doc.construction_for("good", &ctx).unwrap();
        assert!(good.warnings.is_empty() && !good.bodies[0].shape.is_opaque(), "{expr}: {good:?}");
        for target in ["root", "root/p"] {
            let placed = doc.construction_for(target, &ctx).unwrap();
            assert!(!placed.warnings.is_empty(), "{expr}: {placed:?}");
        }
        assert!(!doc.construction(&ctx).unwrap().warnings.is_empty());
    }
}

#[test]
fn construction_checks_only_the_selected_arm_at_each_pose() {
    let mut doc = load_rec(
        "(param n 0) (body b (shape (box (select (- n 1) 5 (/ 20 n)) (select (- n 1) 5 (sqrt (- n 1))) 4)))
        (assembly root (instance p b (at (move (select (- n 1) 0 (sqrt -4)) 0 0))))",
    );
    let ctx = doc.ctx(&[], 0.).unwrap();
    let valid = doc.construction_for("root", &ctx).unwrap();
    assert!(valid.warnings.is_empty(), "{valid:?}");
    assert_eq!(valid.to_json()["warnings"], serde_json::json!([]));
    assert!(matches!(valid.bodies[0].shape, ShapeNode::Box { size: [5., 5., 4.], .. }));
    let ctx = doc.ctx(&[("n".into(), Given::from(2.))], 0.).unwrap();
    let invalid = doc.construction_for("root", &ctx).unwrap();
    assert!(!invalid.warnings.is_empty());
    assert!(matches!(invalid.bodies[0].shape, ShapeNode::Box { size: [10., 1., 4.], .. }));
}

#[test]
fn construction_refuses_nonfinite_constants_and_graph_results() {
    for size in ["inf", "(exp 1000)", "(exp n)", "(pow 0 -1)", "(* 1e200 1e200 1 1)"] {
        let mut doc = load_rec(&format!("(param n 1000) (body b (shape (box {size} 2 4)))"));
        let ctx = doc.ctx(&[], 0.).unwrap();
        let record = doc.construction_for("b", &ctx).unwrap();
        assert!(record.bodies[0].shape.is_opaque(), "{size}: {record:?}");
        assert!(record.warnings.iter().any(|w| w.contains("non-finite")), "{size}: {record:?}");
    }
    // Literal poles and overflows must not fold into the same +inf node as written `inf`:
    // active cuts refuse with warnings, while inactive select arms allow intentional `inf`.
    for bad in ["(pow 0 -1)", "(exp 1000)", "(neg (ln 0))", "(* 1e200 1e200 1 1)"] {
        let mut doc = load_rec(&format!(
            "(param on 0)
            (body active (shape (subtract (box 4 4 4) {bad})))
            (body chosen (shape (subtract (box 4 4 4) (select on inf {bad}))))
            (body guarded (shape (subtract (box 4 4 4) (select on {bad} inf))))"
        ));
        let ctx = doc.ctx(&[], 0.).unwrap();
        for target in ["active", "chosen"] {
            let record = doc.construction_for(target, &ctx).unwrap();
            assert!(record.bodies[0].shape.is_opaque(), "{bad} {target}: {record:?}");
            assert!(record.warnings.iter().any(|w| w.contains("non-finite")), "{bad} {target}: {record:?}");
        }
        let guarded = doc.construction_for("guarded", &ctx).unwrap();
        assert!(guarded.warnings.is_empty(), "{bad} guarded: {guarded:?}");
        let ShapeNode::Subtract { tools, .. } = &guarded.bodies[0].shape else { panic!("{bad}: {guarded:?}") };
        assert!(matches!(tools.as_slice(), [ShapeNode::OpaqueField { analytic: Some(f), .. }] if matches!(**f, AnalyticField::PositiveInfinity)), "{bad}: {tools:?}");
    }
}

#[test]
fn analytic_leaves_match_the_original_graph_at_each_pose() {
    fn ink(f: &AnalyticField) -> String {
        use AnalyticField::*;
        match f {
            Constant(k) => fmt_f(*k),
            PositiveInfinity => "inf".into(),
            Coordinate(a) => format!("{a:?}").to_lowercase(),
            Radius(a) => format!(
                "(len2 {})",
                match a {
                    Axis::X => "y z",
                    Axis::Y => "z x",
                    Axis::Z => "x y",
                }
            ),
            Neg(a) => format!("(neg {})", ink(a)),
            Abs(a) => format!("(abs {})", ink(a)),
            Scale(k, a) => format!("(* {} {})", fmt_f(*k), ink(a)),
            Divide(a, k) => format!("(/ {} {})", ink(a), fmt_f(*k)),
            VaryingRect { width, height } => format!("(rect-2d {} {})", ink(width), ink(height)),
            Add(a, b) => format!("(+ {} {})", ink(a), ink(b)),
            Sub(a, b) => format!("(- {} {})", ink(a), ink(b)),
            Min(a, b) => format!("(min {} {})", ink(a), ink(b)),
            Max(a, b) => format!("(max {} {})", ink(a), ink(b)),
            CornerFillet { u, v, radius } => format!("(corner-fillet {} {} {})", ink(u), ink(v), fmt_f(*radius)),
            ThreadIso { diameter, pitch, .. } => format!("(thread-iso {} {})", fmt_f(*diameter), fmt_f(*pitch)),
        }
    }
    for expr in [
        "(* (cos 45deg) (+ (- (len2 x y) 3) (- 0.5 (min z (- h z)))))",
        "(- (abs (- x 1)) (- 3 (* .25 z)))",
        "(max (- (len2 z x) h) (neg y))",
        "(corner-fillet (- h (abs y)) (- z 3) .75)",
        "(thread-iso h .5)",
        "(rect-2d (+ 4 (* .5 z)) (+ 3 (/ (- z 1) h)))",
        "1000000",
        "inf",
    ] {
        let mut doc = load_rec(&format!("(param h 5) (body p (shape (subtract (box 10 10 10) {expr})))"));
        for h in [5., 8.] {
            let ctx = doc.ctx(&[("h".into(), Given::from(h))], 0.).unwrap();
            let json = doc.construction_for("p", &ctx).unwrap().to_json();
            let c: DocConstruction = serde_json::from_value(json).unwrap();
            assert!(c.warnings.is_empty(), "{c:?}");
            let ShapeNode::Subtract { tools, .. } = &c.bodies[0].shape else { panic!("{expr}: {c:?}") };
            let [ShapeNode::OpaqueField { analytic: Some(f), node_id: Some(id), .. }] = tools.as_slice() else { panic!("{expr}: {tools:?}") };
            let rebuilt = load_rec(&format!("(body p (shape {}))", ink(f)));
            let want = Tape::new(&doc.g, *id);
            let got = Tape::new(&rebuilt.g, rebuilt.body("p").unwrap().shape);
            let pose = rebuilt.ctx(&[], 0.).unwrap();
            for x in [-6.3, 0., 3.2, h - 0.3] {
                for y in [-5.2, 0., 2.5, h - 0.4] {
                    for z in [-1.1, 0., 3.25, h + 0.1] {
                        let p = [x, y, z];
                        let (a, b) = (eval_tape_at(&want, &ctx, p), eval_tape_at(&got, &pose, p));
                        assert!(a == b || (a - b).abs() < 1e-12, "{expr} {p:?}: {a} vs {b}");
                    }
                }
            }
        }
    }
}
