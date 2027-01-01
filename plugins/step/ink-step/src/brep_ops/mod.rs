//! SolidCore B-rep construction primitives, 2D planar region ops, 3D booleans,
//! transforms, extrusions, revolves, and 2D/3D edge blends (fillets & chamfers).

mod drafted;
mod profiles;
mod solids;

use solidcore_ops::Body;
use solidcore_ops::affine;
use solidcore_ops::boolean::{self, BooleanOp};

pub use self::drafted::drafted_polygon_3d;
pub use self::profiles::{
    bool_2d, circle_2d, halfspace_2d, halfspace_2d_with_reach, hexagon_2d, hexagon_corners, polygon_2d, rect_2d, reverse_loop2, ring_2d, rounded_rect_2d, scale_regions,
    stadium_2d, transform_regions, transform_regions_scaled,
};
pub use self::solids::{
    apply_top_round, blend_3d_bodies, blend_error, extrude_on, extrude_regions, extrude_z_bevel, extrude_z_round, make_halfspace_box, make_halfspace_box_with_reach, make_slab_box,
    mm, prim_box, prim_capped_cyl_z, prim_capsule_z, prim_cone_z, prim_cylinder, prim_rounded_box, prim_rounded_disc_z, prim_rounded_disc_z_clipped, prim_sphere, prim_torus_z,
    prim_torus_z_sector, revolve_z_regions, revolve_z_regions_angle,
};

/// `a op b` with every face's parameter box widened by rounding slack first, for operands
/// SolidCore's boolean stops on at a face's rim.
///
/// Where two faces cross along a curve, SolidCore's boolean drops points of the curve onto
/// each face's surface and takes a foot only inside the face's parameter box, compared to
/// the last bit (`cap_centre_samples`, tangency-labs/solidcore). A plane lying on the rim of
/// a hole (a board against the ceiling its screw holes open in, a screw head on its seat)
/// crosses the hole's wall on that box's edge; rounding leaves a foot a bit or two outside
/// it, and the point goes to a solve SolidCore has not ported ("SmFace handle of a surface's
/// face"). A box widened by SolidCore's own scaled zero, 1e-12 of its size and never past
/// where its surface ends, moves no surface, edge or trim: the boolean reads a point on a
/// rim as on its face.
pub fn boolean_slack(a: Body, b: Body, op: BooleanOp) -> Result<Option<Body>, String> {
    for body in [&a, &b] {
        widen_face_boxes(body)?;
    }
    boolean::boolean(a, b, op).map_err(|e| e.to_string())
}

/// `a op b`, and where SolidCore fails on a rim or near-coincident feature:
/// - for an unported face-surface drop (`Unported`), retry once with widened face UV boxes
///   ([`boolean_slack`]);
/// - for a generic kernel failure (such as `MergedVertexReaches` when a feature lies just
///   outside the default 1e-5 body tolerance, e.g. a V-groove 14 nm below a chamfer shoulder)
///   or a refuted empty result, retry with both operands tightened to a finer zone tolerance
///   (1e-6, then 1e-7) when both operands pass `CheckLevel::Level2` at that zone and the
///   result passes `CheckLevel::Geometry`.
///
/// A boolean that fails either way fails as it first did.
pub fn boolean_past_rims(a: &Body, b: &Body, op: BooleanOp) -> Result<Option<Body>, String> {
    let copy = |x: &Body| x.copy().map_err(|e| e.to_string());
    match boolean::boolean(copy(a)?, copy(b)?, op) {
        Err(e @ solidcore_ops::Error::Unported(_)) => boolean_slack(copy(a)?, copy(b)?, op).map_err(|_| too_close(&e)),
        Err(e) if e.is_generic_kernel_failure() || matches!(e, solidcore_ops::Error::EmptyRefuted { .. }) => {
            if let Some(res) = boolean_finer(a, b, op) {
                Ok(res)
            } else {
                Err(too_close(&e))
            }
        }
        other => other.map_err(|e| e.to_string()),
    }
}

/// What stopped a boolean, and what an author can do about it.
pub(crate) fn too_close(e: &solidcore_ops::Error) -> String {
    format!("SolidCore could not join or cut two solids whose faces touch or all but coincide ({e}). Make them overlap by 0.01 mm or more, or draw both faces from one number")
}

/// Retries `a op b` at progressively finer kernel zone tolerances when both operands are
/// strictly valid at the finer zone. Never loosens any tolerance.
fn boolean_finer(a: &Body, b: &Body, op: BooleanOp) -> Option<Option<Body>> {
    for zone in [1e-6, 1e-7] {
        let (Ok(ca), Ok(cb)) = (a.copy(), b.copy()) else {
            return None;
        };
        let (ta, tb) = (ca.kernel().tolerance(), cb.kernel().tolerance());
        if !(ta > zone || tb > zone) {
            continue;
        }
        if !tighten_body(&ca, zone) || !tighten_body(&cb, zone) {
            continue;
        }
        match boolean::boolean(ca, cb, op) {
            Ok(Some(res)) if res.is_manifold_solid().is_ok_and(|closed| closed) && res.check(solidcore_ops::CheckLevel::Geometry).is_ok_and(|c| c.is_valid()) => {
                return Some(Some(res));
            }
            Ok(None) => return Some(None),
            _ => continue,
        }
    }
    None
}

/// Tightens every face, edge, vertex and body tolerance above `zone` down to `zone`, updates
/// entity tolerances to cover their own exact gaps, and returns true iff the body passes
/// `CheckLevel::Level2`.
fn tighten_body(body: &Body, zone: f64) -> bool {
    use solidcore::topology::brep::validation::{CheckLevel, check_brep, update_tolerances_after_boolean};
    use solidcore::topology::{edge, face, vertex};

    let mut k = solidcore::kernel::Kernel::default();
    let mut b = body.kernel();
    if b.tolerance() <= zone {
        return true;
    }
    for f in b.faces().ids().collect::<Vec<_>>() {
        if b.face(f).is_ok_and(|x| x.tolerance > zone) && face::p3::set_tolerance(&mut b, f, zone, false, false).is_err() {
            return false;
        }
    }
    for e in b.edges().ids().collect::<Vec<_>>() {
        if b.edge(e).is_ok_and(|x| x.tolerance > zone) && edge::set_tolerance(&mut b, e, zone, false, false).is_err() {
            return false;
        }
    }
    for v in b.vertices().ids().collect::<Vec<_>>() {
        if b.vertex(v).is_ok_and(|x| x.tolerance > zone) && vertex::set_tolerance(&mut b, v, zone, false, false).is_err() {
            return false;
        }
    }
    b.set_tolerance(zone);
    if update_tolerances_after_boolean(&mut k, &mut b).is_err() {
        return false;
    }
    check_brep(&mut k, &mut b, CheckLevel::Level2).is_ok_and(|c| c.is_valid())
}

/// Widens each face's parameter box by its scaled zero, within its surface's own extent.
fn widen_face_boxes(body: &Body) -> Result<(), String> {
    use solidcore::geom::tol::ScaledZero;
    use solidcore::topology::brep::p1::faces;
    use solidcore::topology::face::p2::{set_uv_domain, surface, uv_domain};
    let err = |e: solidcore::SolidError| e.to_string();
    let mut brep = body.kernel();
    for face in faces(&brep, None).map_err(err)? {
        let mut uv = uv_domain(&brep, face).map_err(err)?;
        let Some(whole) = surface(&brep, face).map_err(err)?.map(|s| s.natural_uv_domain_if_built()) else {
            continue;
        };
        // A surface whose extent is not known yet keeps its face's box as it is.
        if !(whole.min.x <= uv.min.x && uv.max.x <= whole.max.x && whole.min.y <= uv.min.y && uv.max.y <= whole.max.y) {
            continue;
        }
        let slack = uv.scaled_zero();
        uv.min.x = (uv.min.x - slack).max(whole.min.x);
        uv.min.y = (uv.min.y - slack).max(whole.min.y);
        uv.max.x = (uv.max.x + slack).min(whole.max.x);
        uv.max.y = (uv.max.y + slack).min(whole.max.y);
        set_uv_domain(&mut brep, face, &uv).map_err(err)?;
    }
    Ok(())
}

pub type Mat4 = [[f64; 4]; 4];

pub const IDENTITY: Mat4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// Compose two row-vector 4x4 matrices: apply `first` then `second` (`p' = (p * first) * second`).
pub fn mat_mul(first: &Mat4, second: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            out[r][c] = first[r][0] * second[0][c] + first[r][1] * second[1][c] + first[r][2] * second[2][c] + first[r][3] * second[3][c];
        }
    }
    out
}

pub fn mat_translate(dx: f64, dy: f64, dz: f64) -> Mat4 {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [dx, dy, dz, 1.0]]
}

pub fn mat_rotate_axis(axis: [f64; 3], deg: f64) -> Result<Mat4, String> {
    // Coordinate-axis quarter turns are signed permutations. Avoid introducing
    // a fictitious tilt from sin(pi) without snapping nearby authored angles.
    let quarter_turn = deg % 90.0 == 0.0 && axis.iter().filter(|&&a| a != 0.0).count() == 1;
    let angle = if quarter_turn { deg % 360.0 } else { deg };
    let mut m = affine::rotation([0.0; 3], axis, angle.to_radians()).map_err(|e| format!("rotation: {e}"))?;
    if quarter_turn {
        for row in &mut m[..3] {
            for x in &mut row[..3] {
                *x = x.round();
            }
        }
    }
    Ok(m)
}

pub fn mat_mirror_axis(axis: usize) -> Result<Mat4, String> {
    let n = match axis {
        0 => [1.0, 0.0, 0.0],
        1 => [0.0, 1.0, 0.0],
        _ => [0.0, 0.0, 1.0],
    };
    affine::reflection([0.0; 3], n).map_err(|e| format!("mirror: {e}"))
}

pub fn mat_scale(s: f64) -> Result<Mat4, String> {
    affine::scaling([0.0; 3], s).map_err(|e| format!("scale: {e}"))
}

pub fn mat_inverse(m: &Mat4) -> Result<Mat4, String> {
    affine::inverse(m).map_err(|e| format!("inverse: {e}"))
}

pub fn apply_point(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    [
        p[0] * m[0][0] + p[1] * m[1][0] + p[2] * m[2][0] + m[3][0],
        p[0] * m[0][1] + p[1] * m[1][1] + p[2] * m[2][1] + m[3][1],
        p[0] * m[0][2] + p[1] * m[1][2] + p[2] * m[2][2] + m[3][2],
    ]
}

pub fn apply_dir(m: &Mat4, d: [f64; 3]) -> [f64; 3] {
    [d[0] * m[0][0] + d[1] * m[1][0] + d[2] * m[2][0], d[0] * m[0][1] + d[1] * m[1][1] + d[2] * m[2][1], d[0] * m[0][2] + d[1] * m[1][2] + d[2] * m[2][2]]
}

pub fn mat_det3(m: &Mat4) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}
