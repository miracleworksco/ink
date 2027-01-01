//! A file's solids read and analyzed side by side.
//!
//! Each solid item is read as SolidCore's `topology::read_solids_with` reads it
//! (`topology::read_solid_with` in its representation's unit context, named by the product it
//! is the shape of where it has no name of its own), and as soon as it is read, its part is
//! analyzed and each turned copy of it bounded, all side by side: no solid waits for another to
//! be read. A file that order does not settle as simply (a surface model read as several bodies,
//! more solids or faces than the reader's file budgets) is read by `read_solids_with` itself,
//! then analyzed side by side the same way.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use solidcore_ops::Body;
use solidcore_ops::pcurve::complete_periodic_seams;
use solidcore_record::brep::{self as b, Brep, Curve, Curve2, EdgeUseRef, Frame, Loop, OrientedEdge, OrientedFace, Region, Shell, Surface};
use solidcore_step::p21::{Entity, Exchange, Param};
use solidcore_step::topology::{self, Failure, Solid, Solids};
use solidcore_step::units;

use crate::brep_ops::{mat_mul, mat_translate};

use super::analyze::{ProtoData, analyze_body_proto, is_analytic_kind};
use super::read::OpsTrims;
use super::{StepReadError, par_then};

/// Minimum face count before `build_body_from_record` partitions a single closed shell into
/// parallel `Body::from_record` chunks sewn via `solidcore_ops::stitch::sew` (avoiding the
/// O(F²) scaling of single-shot `Body::from_record` on 2,000–6,000+ face timing belts).
const CHUNK_FROM_RECORD_MIN_FACES: usize = 512;
const CHUNK_FROM_RECORD_SIZE: usize = 256;

/// Extract a self-contained open-shell `Brep` for a slice of oriented faces from `rec`,
/// remapping vertices, edges, `edge.uses`, and face loops in strict canonical order
/// (edges ordered by first appearance walking faces -> loops -> edges respecting `of.forward`;
/// vertices ordered by first appearance walking edges -> `[start, end]`, then vertex loops).
fn extract_face_chunk(rec: &Brep, chunk: &[OrientedFace]) -> Option<Brep> {
    let mut e_map: HashMap<u32, u32> = HashMap::new();
    let mut orig_edges: Vec<u32> = Vec::new();
    let mut edge_uses: Vec<Vec<EdgeUseRef>> = Vec::new();

    // Pass 1: discover edges and their uses in exact canonical walk order.
    for (local_fi, of) in chunk.iter().enumerate() {
        let orig_f = rec.faces.get(of.face as usize)?;
        for (li, lp) in orig_f.loops.iter().enumerate() {
            let Loop::Edges { edges: oes } = lp else {
                continue;
            };
            let n = oes.len();
            for k in 0..n {
                let p = if of.forward { k } else { n - 1 - k };
                let oe = &oes[p];
                let new_e_idx = if let Some(&ne) = e_map.get(&oe.edge) {
                    ne
                } else {
                    let ne = orig_edges.len() as u32;
                    orig_edges.push(oe.edge);
                    edge_uses.push(Vec::new());
                    e_map.insert(oe.edge, ne);
                    ne
                };
                edge_uses[new_e_idx as usize].push(EdgeUseRef { face: local_fi as u32, r#loop: li as u32, position: p as u32, upper: !oe.forward });
            }
        }
    }

    // Pass 2: discover vertices in exact canonical order (edge endpoints, then vertex loops).
    let mut v_map: HashMap<u32, u32> = HashMap::new();
    let mut vertices: Vec<b::Vertex> = Vec::new();
    let mut remap_v = |old_v: u32| -> Option<u32> {
        if let Some(&nv) = v_map.get(&old_v) {
            return Some(nv);
        }
        let v = rec.vertices.get(old_v as usize)?.clone();
        let nv = vertices.len() as u32;
        vertices.push(v);
        v_map.insert(old_v, nv);
        Some(nv)
    };
    let mut edges: Vec<b::Edge> = Vec::with_capacity(orig_edges.len());
    for (new_ei, &old_ei) in orig_edges.iter().enumerate() {
        let orig_e = rec.edges.get(old_ei as usize)?;
        let v0 = remap_v(orig_e.vertices[0])?;
        let v1 = remap_v(orig_e.vertices[1])?;
        edges.push(b::Edge {
            curve: orig_e.curve.clone(),
            nurbs: orig_e.nurbs.clone(),
            interval: orig_e.interval,
            vertices: [v0, v1],
            tolerance: orig_e.tolerance,
            uses: std::mem::take(&mut edge_uses[new_ei]),
        });
    }
    for of in chunk {
        let orig_f = rec.faces.get(of.face as usize)?;
        for lp in &orig_f.loops {
            if let Loop::Vertex { vertex } = lp {
                remap_v(*vertex)?;
            }
        }
    }

    // Pass 3: rebuild faces and oriented faces using `e_map` and `v_map`.
    let mut faces = Vec::with_capacity(chunk.len());
    let mut ofaces = Vec::with_capacity(chunk.len());
    for (local_fi, of) in chunk.iter().enumerate() {
        let orig_f = rec.faces.get(of.face as usize)?;
        let mut new_loops = Vec::with_capacity(orig_f.loops.len());
        for lp in &orig_f.loops {
            match lp {
                Loop::Edges { edges: oes } => {
                    let mut new_oes = Vec::with_capacity(oes.len());
                    for oe in oes {
                        let new_e_idx = *e_map.get(&oe.edge)?;
                        new_oes.push(OrientedEdge { edge: new_e_idx, forward: oe.forward, pcurve: oe.pcurve.clone() });
                    }
                    new_loops.push(Loop::Edges { edges: new_oes });
                }
                Loop::Vertex { vertex } => {
                    let nv = *v_map.get(vertex)?;
                    new_loops.push(Loop::Vertex { vertex: nv });
                }
            }
        }
        faces.push(b::Face { surface: orig_f.surface.clone(), nurbs: orig_f.nurbs.clone(), domain: orig_f.domain, loops: new_loops });
        ofaces.push(OrientedFace { face: local_fi as u32, forward: of.forward });
    }

    Some(Brep {
        version: rec.version,
        tolerance: rec.tolerance,
        regions: vec![Region { shells: vec![0], void: false }],
        shells: vec![Shell::Faces { faces: ofaces, wires: Vec::new() }],
        faces,
        edges,
        vertices,
    })
}

/// Build a SolidCore `Body` from `rec`. For large single-shell solids (`>= 512`
/// faces), builds ~256-face open-shell chunks in parallel and sews them via `solidcore_ops::stitch::sew`, verifying closedness, zero open edges, the record's exact face,
/// edge and vertex counts, and manifold solid status; falls back to single-shot
/// `Body::from_record` otherwise. Sewing joins whatever coincides within its tolerance, so only
/// the counts tell a sewn copy of the record's own topology from one that closed a gap the
/// record leaves open (two coincident edges with one face each), which must read as open.
/// Returns `(body, used_chunked)`.
pub(super) fn build_body_from_record(rec: &Brep, item: u64) -> Result<(Body, bool), StepReadError> {
    if rec.faces.len() >= CHUNK_FROM_RECORD_MIN_FACES
        && rec.shells.len() == 1
        && rec.regions.len() == 2
        && let Shell::Faces { faces: shell_faces, wires } = &rec.shells[0]
        && wires.is_empty()
        && shell_faces.len() == rec.faces.len()
    {
        let chunks: Vec<Brep> = shell_faces.chunks(CHUNK_FROM_RECORD_SIZE).filter_map(|c| extract_face_chunk(rec, c)).collect();
        if chunks.len() > 1 && chunks.iter().map(|c| c.faces.len()).sum::<usize>() == rec.faces.len() {
            let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(chunks.len()).min(16);
            let next = AtomicUsize::new(0);
            let slots: Vec<Mutex<Option<Option<Body>>>> = (0..chunks.len()).map(|_| Mutex::new(None)).collect();
            std::thread::scope(|s| {
                let run = || loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= chunks.len() {
                        break;
                    }
                    let built = Body::from_record(&chunks[i], false).ok().map(|(b, _)| b);
                    *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(built);
                };
                let handles: Vec<_> = (1..workers).map_while(|_| std::thread::Builder::new().spawn_scoped(s, run).ok()).collect();
                run();
                for h in handles {
                    let _ = h.join();
                }
            });
            let open_shells: Option<Vec<Body>> = slots.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).flatten()).collect();
            if let Some(open_shells) = open_shells {
                let refs: Vec<&Body> = open_shells.iter().collect();
                let sew_tol = rec.tolerance.clamp(1e-6, 1e-4);
                let sewn_res = solidcore_ops::stitch::sew(&refs, sew_tol);
                if let Ok(sewn) = sewn_res
                    && sewn.closed
                    && sewn.open_edges.is_empty()
                    && sewn.body.counts().ok() == Some([rec.faces.len(), rec.edges.len(), rec.vertices.len()])
                    && sewn.body.is_manifold_solid().unwrap_or(false)
                {
                    return Ok((sewn.body, true));
                }
            }
        }
    }
    Body::from_record(rec, false).map(|(b, _)| (b, false)).map_err(|e| StepReadError::Failed(format!("solid #{item}: Body::from_record: {e}")))
}

/// Builds `rec` and reads it. A chunked build keeps no record order to name a face by, and never
/// answers worse than the single build: that is asked where the sewn body fails its check, or
/// where a ball or ring face, cut into, came back as a spline only its record says is one.
pub(super) fn analyzed_from_record(rec: &Brep, item: u64, deflection_mm: f64) -> Result<ProtoData, StepReadError> {
    let (body, chunked) = build_body_from_record(rec, item)?;
    let proto = analyze_body_proto(body, (!chunked).then_some(rec), item, deflection_mm)?;
    let round = |f: &b::Face| matches!(f.surface, Surface::Sphere { .. } | Surface::BallPatch { .. } | Surface::Torus { .. });
    let unnamed = || rec.faces.iter().any(round) && proto.face_types.iter().any(|(kind, n)| *n > 0 && !is_analytic_kind(kind));
    if chunked && (!proto.geom_valid || unnamed()) {
        let (single, _) = Body::from_record(rec, false).map_err(|e| StepReadError::Failed(format!("solid #{item}: Body::from_record: {e}")))?;
        return analyze_body_proto(single, Some(rec), item, deflection_mm);
    }
    Ok(proto)
}

/// If `b` is an exact pure translation of `a` (`b == translate(a, d)` within `1e-10` mm on
/// every geometric coordinate, knot, parameter domain, tolerance, and topology table), return
/// `Some(d)`. Returns `None` conservatively for any difference or unsupported surface variant.
pub(super) fn brep_translation_delta(a: &Brep, b: &Brep) -> Option<[f64; 3]> {
    const PT_TOL: f64 = 1e-10;
    const DIR_TOL: f64 = 1e-11;

    #[inline]
    fn eq_f(x: f64, y: f64, tol: f64) -> bool {
        (x - y).abs() <= tol
    }
    #[inline]
    fn eq_pt(p: [f64; 3], q: [f64; 3], d: [f64; 3]) -> bool {
        eq_f(p[0] + d[0], q[0], PT_TOL) && eq_f(p[1] + d[1], q[1], PT_TOL) && eq_f(p[2] + d[2], q[2], PT_TOL)
    }
    #[inline]
    fn eq_homog(p: [f64; 4], q: [f64; 4], d: [f64; 3]) -> bool {
        let w = p[3];
        eq_f(w, q[3], DIR_TOL)
            && eq_f(p[0] + d[0] * w, q[0], PT_TOL * w.abs().max(1.0))
            && eq_f(p[1] + d[1] * w, q[1], PT_TOL * w.abs().max(1.0))
            && eq_f(p[2] + d[2] * w, q[2], PT_TOL * w.abs().max(1.0))
    }
    #[inline]
    fn eq_vec3(u: [f64; 3], v: [f64; 3]) -> bool {
        eq_f(u[0], v[0], DIR_TOL) && eq_f(u[1], v[1], DIR_TOL) && eq_f(u[2], v[2], DIR_TOL)
    }
    #[inline]
    fn eq_frame(fa: &Frame, fb: &Frame, d: [f64; 3]) -> bool {
        eq_pt(fa.origin, fb.origin, d) && eq_vec3(fa.x_axis, fb.x_axis) && eq_vec3(fa.y_axis, fb.y_axis)
    }
    fn eq_slice_f(a: &[f64], b: &[f64], tol: f64) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| eq_f(x, y, tol))
    }
    fn eq_curve2(a: &Curve2, b: &Curve2) -> bool {
        match (a, b) {
            (Curve2::Spline { knots: ka, points: pa }, Curve2::Spline { knots: kb, points: pb }) => {
                eq_slice_f(ka, kb, PT_TOL) && pa.len() == pb.len() && pa.iter().zip(pb).all(|(x, y)| eq_f(x[0], y[0], PT_TOL) && eq_f(x[1], y[1], PT_TOL))
            }
            (Curve2::RationalSpline { knots: ka, homogeneous: ha }, Curve2::RationalSpline { knots: kb, homogeneous: hb }) => {
                eq_slice_f(ka, kb, PT_TOL)
                    && ha.len() == hb.len()
                    && ha.iter().zip(hb).all(|(x, y)| eq_f(x[0], y[0], PT_TOL) && eq_f(x[1], y[1], PT_TOL) && eq_f(x[2], y[2], DIR_TOL))
            }
            _ => false,
        }
    }
    fn eq_curve(a: &Curve, b: &Curve, d: [f64; 3]) -> bool {
        match (a, b) {
            (Curve::Line { start: sa, end: ea }, Curve::Line { start: sb, end: eb }) => eq_pt(*sa, *sb, d) && eq_pt(*ea, *eb, d),
            (Curve::Circle { frame: fa, radius: ra }, Curve::Circle { frame: fb, radius: rb }) => eq_frame(fa, fb, d) && eq_f(*ra, *rb, PT_TOL),
            (Curve::Ellipse { frame: fa, radii: ra }, Curve::Ellipse { frame: fb, radii: rb }) => eq_frame(fa, fb, d) && eq_f(ra[0], rb[0], PT_TOL) && eq_f(ra[1], rb[1], PT_TOL),
            (Curve::Polyline { points: pa }, Curve::Polyline { points: pb }) => pa.len() == pb.len() && pa.iter().zip(pb).all(|(&x, &y)| eq_pt(x, y, d)),
            (Curve::Spline { knots: ka, points: pa }, Curve::Spline { knots: kb, points: pb }) => {
                eq_slice_f(ka, kb, PT_TOL) && pa.len() == pb.len() && pa.iter().zip(pb).all(|(&x, &y)| eq_pt(x, y, d))
            }
            (Curve::RationalSpline { knots: ka, homogeneous: ha }, Curve::RationalSpline { knots: kb, homogeneous: hb }) => {
                eq_slice_f(ka, kb, PT_TOL) && ha.len() == hb.len() && ha.iter().zip(hb).all(|(&x, &y)| eq_homog(x, y, d))
            }
            (Curve::SurfaceIntersection { surfaces: sa, leader: la, tolerance: ta }, Curve::SurfaceIntersection { surfaces: sb, leader: lb, tolerance: tb }) => {
                eq_f(*ta, *tb, DIR_TOL) && eq_surface(&sa[0], &sb[0], d) && eq_surface(&sa[1], &sb[1], d) && eq_curve(la, lb, d)
            }
            _ => false,
        }
    }
    fn eq_surface(a: &Surface, b: &Surface, d: [f64; 3]) -> bool {
        match (a, b) {
            (Surface::Plane { origin: oa, u_axis: ua, v_axis: va }, Surface::Plane { origin: ob, u_axis: ub, v_axis: vb }) => {
                eq_pt(*oa, *ob, d) && eq_vec3(*ua, *ub) && eq_vec3(*va, *vb)
            }
            (Surface::PlaneThrough { origin: oa, u_point: ua, v_point: va }, Surface::PlaneThrough { origin: ob, u_point: ub, v_point: vb }) => {
                eq_pt(*oa, *ob, d) && eq_pt(*ua, *ub, d) && eq_pt(*va, *vb, d)
            }
            (Surface::Cylinder { frame: fa, radius: ra }, Surface::Cylinder { frame: fb, radius: rb }) => eq_frame(fa, fb, d) && eq_f(*ra, *rb, PT_TOL),
            (Surface::Cone { frame: fa, radius_at_origin: ra, half_angle: ha }, Surface::Cone { frame: fb, radius_at_origin: rb, half_angle: hb }) => {
                eq_frame(fa, fb, d) && eq_f(*ra, *rb, PT_TOL) && eq_f(*ha, *hb, DIR_TOL)
            }
            (Surface::Sphere { frame: fa, radius: ra }, Surface::Sphere { frame: fb, radius: rb }) => eq_frame(fa, fb, d) && eq_f(*ra, *rb, PT_TOL),
            (Surface::BallPatch { center: ca, radius: ra }, Surface::BallPatch { center: cb, radius: rb }) => eq_pt(*ca, *cb, d) && eq_f(*ra, *rb, PT_TOL),
            (
                Surface::Torus { frame: fa, major_radius: mja, minor_radius: mna, tube_start: ta },
                Surface::Torus { frame: fb, major_radius: mjb, minor_radius: mnb, tube_start: tb },
            ) => eq_frame(fa, fb, d) && eq_f(*mja, *mjb, PT_TOL) && eq_f(*mna, *mnb, PT_TOL) && eq_f(*ta, *tb, DIR_TOL),
            (Surface::Spline { u_knots: uka, v_knots: vka, points: pa }, Surface::Spline { u_knots: ukb, v_knots: vkb, points: pb }) => {
                eq_slice_f(uka, ukb, PT_TOL)
                    && eq_slice_f(vka, vkb, PT_TOL)
                    && pa.len() == pb.len()
                    && pa.iter().zip(pb).all(|(ra, rb)| ra.len() == rb.len() && ra.iter().zip(rb).all(|(&x, &y)| eq_pt(x, y, d)))
            }
            (Surface::RationalSpline { u_knots: uka, v_knots: vka, homogeneous: ha }, Surface::RationalSpline { u_knots: ukb, v_knots: vkb, homogeneous: hb }) => {
                eq_slice_f(uka, ukb, PT_TOL)
                    && eq_slice_f(vka, vkb, PT_TOL)
                    && ha.len() == hb.len()
                    && ha.iter().zip(hb).all(|(ra, rb)| ra.len() == rb.len() && ra.iter().zip(rb).all(|(&x, &y)| eq_homog(x, y, d)))
            }
            _ => false,
        }
    }

    if a.version != b.version
        || !eq_f(a.tolerance, b.tolerance, DIR_TOL)
        || a.vertices.is_empty()
        || a.vertices.len() != b.vertices.len()
        || a.edges.len() != b.edges.len()
        || a.faces.len() != b.faces.len()
        || a.shells != b.shells
        || a.regions != b.regions
    {
        return None;
    }
    let d = [b.vertices[0].point[0] - a.vertices[0].point[0], b.vertices[0].point[1] - a.vertices[0].point[1], b.vertices[0].point[2] - a.vertices[0].point[2]];
    if !d.iter().all(|v| v.is_finite()) {
        return None;
    }
    for (va, vb) in a.vertices.iter().zip(&b.vertices) {
        if !eq_pt(va.point, vb.point, d) || !eq_f(va.tolerance, vb.tolerance, DIR_TOL) {
            return None;
        }
    }
    for (ea, eb) in a.edges.iter().zip(&b.edges) {
        if ea.vertices != eb.vertices
            || ea.uses != eb.uses
            || !eq_f(ea.tolerance, eb.tolerance, DIR_TOL)
            || !eq_f(ea.interval[0], eb.interval[0], PT_TOL)
            || !eq_f(ea.interval[1], eb.interval[1], PT_TOL)
            || !eq_curve(&ea.curve, &eb.curve, d)
        {
            return None;
        }
        match (&ea.nurbs, &eb.nurbs) {
            (None, None) => {}
            (Some(na), Some(nb)) if eq_curve(na, nb, d) => {}
            _ => return None,
        }
    }
    for (fa, fb) in a.faces.iter().zip(&b.faces) {
        if fa.loops.len() != fb.loops.len()
            || !eq_f(fa.domain[0][0], fb.domain[0][0], PT_TOL)
            || !eq_f(fa.domain[0][1], fb.domain[0][1], PT_TOL)
            || !eq_f(fa.domain[1][0], fb.domain[1][0], PT_TOL)
            || !eq_f(fa.domain[1][1], fb.domain[1][1], PT_TOL)
            || !eq_surface(&fa.surface, &fb.surface, d)
        {
            return None;
        }
        match (&fa.nurbs, &fb.nurbs) {
            (None, None) => {}
            (Some(na), Some(nb)) if eq_surface(na, nb, d) => {}
            _ => return None,
        }
        for (la, lb) in fa.loops.iter().zip(&fb.loops) {
            match (la, lb) {
                (Loop::Vertex { vertex: va }, Loop::Vertex { vertex: vb }) if va == vb => {}
                (Loop::Edges { edges: ea }, Loop::Edges { edges: eb }) if ea.len() == eb.len() => {
                    for (oa, ob) in ea.iter().zip(eb) {
                        if oa.edge != ob.edge || oa.forward != ob.forward || !eq_curve2(&oa.pcurve, &ob.pcurve) {
                            return None;
                        }
                    }
                }
                _ => return None,
            }
        }
    }
    Some(d)
}

/// Structural + quantized size signature for bucketing candidate translation-equivalent solids.
fn brep_shape_sig(rec: &Brep) -> Option<([usize; 5], [i64; 3])> {
    if rec.vertices.is_empty() {
        return None;
    }
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for v in &rec.vertices {
        for k in 0..3 {
            lo[k] = lo[k].min(v.point[k]);
            hi[k] = hi[k].max(v.point[k]);
        }
    }
    let q = |x: f64| (x * 1e4).round() as i64;
    Some(([rec.vertices.len(), rec.edges.len(), rec.faces.len(), rec.shells.len(), rec.regions.len()], [q(hi[0] - lo[0]), q(hi[1] - lo[1]), q(hi[2] - lo[2])]))
}

/// A placement's 4x4 matrix, bit for bit (a map key).
pub(super) type MatKey = [[u64; 4]; 4];

pub(super) fn mat_key(m: &[[f64; 4]; 4]) -> MatKey {
    m.map(|r| r.map(f64::to_bits))
}

/// A part's record with its periodic seams completed, as it is built and analyzed.
pub(super) fn completed(s: &Solid) -> Brep {
    match complete_periodic_seams(&s.brep) {
        Ok(Some((completed, _))) => completed,
        _ => s.brep.clone(),
    }
}

/// The exact bounds of `body` moved by `trsf` (the body is left moved).
pub(super) fn bounds_turned(body: &Body, trsf: &[[f64; 4]; 4]) -> Option<([f64; 3], [f64; 3])> {
    body.transform(trsf).ok().and_then(|_| body.bounds().ok())
}

/// What `read_parts` read: the solids (in `read_solids_with`'s order), each analyzed part by
/// solid item, the exact bounds of each turned copy by solid item and placement, and any solid
/// item proven to be an exact pure translation `(canonical_item, delta)` of an analyzed solid.
pub(super) struct ReadParts {
    pub(super) solids: Solids,
    pub(super) protos: HashMap<u64, Result<(Brep, ProtoData), StepReadError>>,
    pub(super) turned: HashMap<(u64, MatKey), Option<([f64; 3], [f64; 3])>>,
    pub(super) aliases: HashMap<u64, (u64, [f64; 3])>,
}

enum Then {
    Analyze,
    Turn([[f64; 4]; 4]),
}

enum Done {
    Analyzed(Result<(Brep, ProtoData), StepReadError>),
    Turned(MatKey, Option<([f64; 3], [f64; 3])>),
}

/// The solids of `ex` as `topology::read_solids_with(ex, &OpsTrims)` reads them, and for each,
/// as soon as it is read, what `wants` of its item: whether its part is analyzed (at chord
/// `deflection_mm`), and the placements whose copies of it are bounded. With `only`, no others need be read.
pub(super) fn read_parts(ex: &Exchange, deflection_mm: f64, only: Option<&HashSet<u64>>, wants: impl Fn(u64) -> (bool, Vec<[[f64; 4]; 4]>) + Sync) -> ReadParts {
    read_parts_mode(ex, deflection_mm, only, &wants, true)
}

/// What SolidCore says of geometry nested past its limit.
const TOO_DEEP: &str = "nested more than";

/// Every solid of `ex`, read one after another by one reader. SolidCore keeps to one thread
/// under a token that counts its polls; on several, it reads each solid alone.
fn read_in_order(ex: &Exchange) -> topology::Solids {
    solidcore_ops::cancel::within(&solidcore_ops::cancel::CancelToken::after_polls(u64::MAX), || topology::read_solids_with(ex, &OpsTrims))
}

fn read_parts_mode(ex: &Exchange, deflection_mm: f64, only: Option<&HashSet<u64>>, wants: &(impl Fn(u64) -> (bool, Vec<[[f64; 4]; 4]>) + Sync), allow_parallel: bool) -> ReadParts {
    let mut items: Vec<u64> = ex.entities.iter().filter(|(_, e)| topology::is_solid_item(e.name())).map(|(id, _)| *id).collect();
    items.sort_unstable();
    let faces = ex.entities.values().filter(|e| e.name().contains("FACE")).count();
    let total_shell_faces: usize = items.iter().map(|&i| shell_faces(ex, i)).sum();
    // A surface model of closed and open shells reads as several bodies; a file past the budgets
    // fails where they run out. Both are the serial reader's to settle.
    let plain = allow_parallel
        && items.len() >= 2
        && items.len() < topology::MAX_SOLIDS
        && faces < topology::MAX_FILE_FACES
        && total_shell_faces < topology::MAX_FILE_FACES
        && items.iter().all(|&i| topology::items(ex, i) == [i]);
    if plain && let Some(only) = only {
        items.retain(|i| only.contains(i));
    }
    let (index, mut failures, slots): (Option<Index>, Vec<Failure>, Vec<OnceLock<Result<Solid, String>>>) = if plain {
        (Some(Index::new(ex)), Vec::new(), items.iter().map(|_| OnceLock::new()).collect())
    } else {
        let mut read = if allow_parallel { topology::read_solids_with(ex, &OpsTrims) } else { read_in_order(ex) };
        if allow_parallel && read.failures.iter().any(|f| f.message.contains(TOO_DEEP)) {
            read = read_in_order(ex);
        }
        items = read.solids.iter().map(|s| s.item).collect();
        (None, read.failures, read.solids.into_iter().map(|s| OnceLock::from(Ok(s))).collect())
    };
    // The biggest solids first, so the last to finish is a small one.
    let size = |k: usize| slots[k].get().map_or_else(|| shell_faces(ex, items[k]), |s| s.as_ref().map_or(0, |s| s.brep.faces.len()));
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&k| std::cmp::Reverse(size(k)));

    // Phase A: read all solids from Part 21 in parallel (fast pure-Rust decoding).
    if let Some(index) = &index {
        par_then(
            &order,
            |&k| {
                let item = items[k];
                let context = index.context.get(&item).map(|&c| units::context(ex, c)).unwrap_or_default();
                let read = topology::read_solid_with(ex, item, context, &OpsTrims).map(|mut s| {
                    s.product = index.product.get(&item).cloned();
                    if s.name.is_empty()
                        && let Some(p) = &s.product
                    {
                        s.name = p.clone();
                    }
                    s
                });
                let _ = slots[k].set(read);
                ((), Vec::<()>::new())
            },
            |()| {},
        );
        // SolidCore's reader, on one thread, shares a geometry cache across solids in the same unit context
        // (e.g. deep SURFACE_REPLICA chains over a shared plane), so a solid that nests too deep on
        // its own may read there: retry via [`read_in_order`]. Any other failure is the
        // solid's own and fails there alike, after every solid is read again on one thread (575 of
        // them for one bad face, minutes on a 185 MB assembly).
        if slots.iter().any(|s| s.get().is_none_or(|r| r.as_ref().is_err_and(|e| e.contains(TOO_DEEP)))) {
            return read_parts_mode(ex, deflection_mm, only, wants, false);
        }
    }

    // Phase B: detect exact translation-equivalent `Brep`s among requested solids so repeated
    // translated solids (e.g. 1,275 mounting-tape stems or WAGO springs) are built, checked,
    // and tessellated once instead of N times.
    let mut want_info: Vec<(bool, Vec<[[f64; 4]; 4]>)> = Vec::with_capacity(items.len());
    for (k, &item) in items.iter().enumerate() {
        let info = match slots[k].get() {
            Some(Ok(_)) => wants(item),
            _ => (false, Vec::new()),
        };
        want_info.push(info);
    }
    let mut aliases: HashMap<u64, (u64, [f64; 3])> = HashMap::new();
    let mut alias_idx: HashMap<usize, (usize, [f64; 3])> = HashMap::new();
    let mut buckets: HashMap<([usize; 5], [i64; 3]), Vec<usize>> = HashMap::new();
    for k in 0..items.len() {
        if !want_info[k].0 {
            continue;
        }
        let Some(Ok(s)) = slots[k].get() else { continue };
        let Some(sig) = brep_shape_sig(&s.brep) else { continue };
        let canon_list = buckets.entry(sig).or_default();
        let mut matched = None;
        for &ck in canon_list.iter() {
            let Some(Ok(cs)) = slots[ck].get() else { continue };
            if let Some(d) = brep_translation_delta(&cs.brep, &s.brep) {
                matched = Some((ck, d));
                break;
            }
        }
        if let Some((ck, d)) = matched {
            aliases.insert(items[k], (items[ck], d));
            alias_idx.insert(k, (ck, d));
        } else {
            canon_list.push(k);
        }
    }

    // Phase C: analyze each canonical solid and compute exact turned bounds in parallel.
    let mut turns_by_canon: HashMap<usize, Vec<[[f64; 4]; 4]>> = HashMap::new();
    for (k, (analyze, turns)) in want_info.iter().enumerate() {
        if !*analyze {
            continue;
        }
        if let Some(&(ck, d)) = alias_idx.get(&k) {
            let shift = mat_translate(d[0], d[1], d[2]);
            let entry = turns_by_canon.entry(ck).or_default();
            for t in turns {
                let composed = mat_mul(&shift, t);
                if !entry.contains(&composed) {
                    entry.push(composed);
                }
            }
        } else if !turns.is_empty() {
            let entry = turns_by_canon.entry(k).or_default();
            for t in turns {
                if !entry.contains(t) {
                    entry.push(*t);
                }
            }
        }
    }
    let work_order: Vec<usize> = order.iter().copied().filter(|&k| want_info[k].0 && !alias_idx.contains_key(&k)).collect();
    let (_, done) = par_then(
        &work_order,
        |&k| {
            let mut follow = Vec::new();
            follow.push((k, Then::Analyze));
            if let Some(turns) = turns_by_canon.get(&k) {
                for &t in turns {
                    follow.push((k, Then::Turn(t)));
                }
            }
            ((), follow)
        },
        |(k, then): (usize, Then)| {
            let Some(Ok(s)) = slots[k].get() else { unreachable!("a follow-up of a solid read") };
            let rec = completed(s);
            match then {
                Then::Analyze => Done::Analyzed(analyzed_from_record(&rec, s.item, deflection_mm).map(|proto| (rec, proto))),
                // A body of its own, built as the part's is: its bounds are the part's turned
                // (`turned_copies_bound_as_their_part`).
                Then::Turn(t) => Done::Turned(mat_key(&t), build_body_from_record(&rec, s.item).ok().and_then(|(b, _)| bounds_turned(&b, &t))),
            }
        },
    );
    let mut out = ReadParts { solids: Solids::default(), protos: HashMap::new(), turned: HashMap::new(), aliases };
    for (&k, done) in work_order.iter().zip(done) {
        let item = items[k];
        for d in done {
            match d {
                Done::Analyzed(r) => {
                    out.protos.insert(item, r);
                }
                Done::Turned(key, b) => {
                    out.turned.insert((item, key), b);
                }
            }
        }
    }
    for (item, slot) in items.into_iter().zip(slots) {
        match slot.into_inner() {
            Some(Ok(s)) => out.solids.solids.push(s),
            Some(Err(message)) => failures.push(Failure { item, message }),
            None => failures.push(Failure { item, message: "not read".into() }),
        }
    }
    out.solids.failures = failures;
    out
}

/// How many faces a solid item's shells list (for ordering work only).
fn shell_faces(ex: &Exchange, item: u64) -> usize {
    let Some(e) = ex.get(item) else { return 0 };
    e.params()
        .iter()
        .flat_map(|p| match p {
            Param::List(l) => l.iter().filter_map(Param::as_ref_id).collect::<Vec<_>>(),
            other => other.as_ref_id().into_iter().collect(),
        })
        .filter_map(|s| ex.get(s))
        .filter(|s| s.name().ends_with("SHELL"))
        .map(|s| s.params().get(1).and_then(Param::as_list).map_or(0, <[Param]>::len))
        .sum()
}

/// Items and context of a representation entity (plain or complex), as the reader reads them.
fn representation(e: &Entity) -> Option<(Vec<u64>, Option<u64>)> {
    let p = if e.is_complex() {
        e.record("REPRESENTATION").or_else(|| e.records.iter().find(|r| r.name.ends_with("REPRESENTATION") && r.params.len() >= 3).map(|r| r.params.as_slice()))?
    } else if e.name().ends_with("REPRESENTATION") {
        e.params()
    } else {
        return None;
    };
    let items = p.get(1)?.as_list()?.iter().filter_map(Param::as_ref_id).collect();
    Some((items, p.get(2).and_then(Param::as_ref_id)))
}

/// Where each solid item sits, as the reader finds it: its representation's context, and the
/// product that representation (or one related to it) is the shape of.
struct Index {
    context: HashMap<u64, u64>,
    product: HashMap<u64, String>,
}

/// The units each representation item is in.
pub(super) fn contexts(ex: &Exchange) -> HashMap<u64, u64> {
    Index::new(ex).context
}

impl Index {
    fn new(ex: &Exchange) -> Index {
        let mut context = HashMap::new();
        let mut rep_of: HashMap<u64, u64> = HashMap::new();
        let mut shape_of: HashMap<u64, u64> = HashMap::new();
        let mut links: HashMap<u64, Vec<u64>> = HashMap::new();
        // `entities` is keyed by id: ascending, as the reader walks them.
        for (&id, e) in &ex.entities {
            if let Some((items, ctx)) = representation(e) {
                for item in items {
                    if let Some(c) = ctx {
                        context.entry(item).or_insert(c);
                    }
                    rep_of.entry(item).or_insert(id);
                }
            }
            let p = e.params();
            let rf = |i: usize| p.get(i).and_then(Param::as_ref_id);
            match e.name() {
                "SHAPE_DEFINITION_REPRESENTATION" => {
                    if let (Some(d), Some(r)) = (rf(0), rf(1)) {
                        shape_of.entry(r).or_insert(d);
                    }
                }
                "SHAPE_REPRESENTATION_RELATIONSHIP" | "REPRESENTATION_RELATIONSHIP" if !e.is_complex() => {
                    if let (Some(a), Some(b)) = (rf(2), rf(3)) {
                        links.entry(a).or_default().push(b);
                        links.entry(b).or_default().push(a);
                    }
                }
                _ => {}
            }
        }
        let name_of = |pds: u64| -> Option<String> {
            let pd = ex.get(pds)?.params().get(2)?.as_ref_id()?;
            let pdf = ex.get(pd)?.params().get(2)?.as_ref_id()?;
            let product = ex.get(pdf)?.params().get(2)?.as_ref_id()?;
            let p = ex.get(product)?;
            (p.name() == "PRODUCT").then(|| p.params().get(1).or(p.params().first())).flatten()?.as_str().map(str::to_string)
        };
        let mut product = HashMap::new();
        for (&item, &rep) in &rep_of {
            if !ex.get(item).is_some_and(|e| topology::is_solid_item(e.name())) {
                continue;
            }
            let direct = shape_of.get(&rep).copied();
            let linked = || links.get(&rep).into_iter().flatten().find_map(|r| shape_of.get(r).copied());
            if let Some(name) = direct.or_else(linked).and_then(name_of) {
                product.insert(item, name);
            }
        }
        Index { context, product }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink_eval::InkEvaluator;

    /// The STEP text of an assembly of four parts placed six ways, two of them turned off the
    /// axes (a bored post, a block with a spherical pocket, a knob).
    fn assembly_step(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("ink-step-par-read-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ink = dir.join("m.ink");
        std::fs::write(
            &ink,
            "(import \"std\")\n(body post (shape (subtract (cylinder-z 3 10) (cylinder-z 1 10))))\n\
             (body block (shape (subtract (box 8 8 8) (sphere 3))))\n(body knob (shape (extrude-z (circle-2d 4) 0 2)))\n\
             (body plate (shape (extrude-z (rounded-rect-2d 20 12 2) 0 3)))\n\
             (assembly root\n  (instance a post)\n  (instance b post (at (rot-x 30) (move 20 0 0)))\n  (instance c block (at (move 0 20 0)))\n\
               (instance d knob (at (rot-z 17) (move 5 5 5)))\n  (instance e plate (at (move -30 0 0)))\n  (instance f knob (at (move 0 -20 0))))\n",
        )
        .unwrap();
        let scene = InkEvaluator::new("refuse", &[]).unwrap().evaluate_file(&ink, None).unwrap_or_else(|e| panic!("{e}"));
        let _ = std::fs::remove_dir_all(&dir);
        crate::export::scene_step_text(&scene, "AP242DIS", "m.step").unwrap()
    }

    /// A dented 600-sided prism takes the chunked build; the same record with one side edge split into
    /// two coincident edges, one face each (a slit SolidCore's single build leaves open), must
    /// not come back sewn shut.
    #[test]
    fn chunked_build_never_sews_shut_a_slit_the_record_leaves_open() {
        let n = 600;
        let verts: Vec<(f64, f64, f64)> = (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                (20.0 * a.cos(), 20.0 * a.sin(), 0.0)
            })
            .collect();
        let regs = crate::brep_ops::polygon_2d(&verts).unwrap();
        let prism = crate::brep_ops::extrude_regions(&regs, 'z', 0.0, 5.0).unwrap();
        // A ball's dent in the middle of one end: a face of a sphere among the flat ones.
        let ball = crate::brep_ops::prim_sphere(3.0).unwrap();
        let body = crate::brep_ops::boolean_past_rims(&prism, &ball, solidcore_ops::boolean::BooleanOp::Subtract).unwrap().unwrap();
        let (rec, _) = body.to_record().unwrap();
        assert!(rec.faces.iter().any(|f| matches!(f.surface, Surface::Sphere { .. } | Surface::BallPatch { .. })), "a ball face");
        assert!(rec.faces.len() >= CHUNK_FROM_RECORD_MIN_FACES, "{} faces", rec.faces.len());
        let (whole, chunked) = build_body_from_record(&rec, 1).unwrap();
        assert!(chunked, "a closed 603-face solid must take the chunked build");
        assert!(whole.is_manifold_solid().unwrap());

        let mut slit = rec.clone();
        let e = (0..slit.edges.len()).find(|&e| matches!(&slit.edges[e].uses[..], [a, b] if a.face != b.face)).unwrap();
        let moved = slit.edges[e].uses.pop().unwrap();
        let mut twin = slit.edges[e].clone();
        twin.uses = vec![moved];
        slit.edges.push(twin);
        let Loop::Edges { edges } = &mut slit.faces[moved.face as usize].loops[moved.r#loop as usize] else {
            panic!("edge loop");
        };
        edges[moved.position as usize].edge = (slit.edges.len() - 1) as u32;

        fn closed<E>(b: Result<Body, E>) -> bool {
            b.is_ok_and(|b| b.is_manifold_solid().unwrap_or(false))
        }
        assert!(!closed(Body::from_record(&slit, false).map(|(b, _)| b)), "single build reads the slit open");
        assert!(!closed(build_body_from_record(&slit, 1).map(|(b, _)| b)), "the chunked build must not sew the slit shut");
    }

    #[test]
    fn solids_read_side_by_side_are_the_serial_readers() {
        let ex = solidcore_step::p21::parse(&assembly_step("serial")).unwrap();
        let serial = topology::read_solids_with(&ex, &OpsTrims);
        let par = read_parts(&ex, 0.01, None, |_| (false, Vec::new()));
        assert!(serial.solids.len() >= 4, "{} solids", serial.solids.len());
        assert_eq!(par.solids.failures, serial.failures);
        assert_eq!(par.solids.solids.len(), serial.solids.len());
        for (a, b) in par.solids.solids.iter().zip(&serial.solids) {
            assert_eq!((a.item, &a.name, &a.product, a.sheet), (b.item, &b.name, &b.product, b.sheet));
            assert!(a.brep == b.brep, "solid #{}'s record", a.item);
            assert_eq!((&a.face_origin, &a.edge_origin, &a.notes, &a.turned), (&b.face_origin, &b.edge_origin, &b.notes, &b.turned));
        }
        assert!(par.protos.is_empty() && par.turned.is_empty(), "nothing asked of them");
    }

    #[test]
    fn turned_copies_bound_as_their_part() {
        // A copy turned off the axes is bounded from a body read for it alone, as soon as the
        // solid is read: bit for bit the bounds of the analyzed part's copy, turned.
        let ex = solidcore_step::p21::parse(&assembly_step("turned")).unwrap();
        let (c, s) = (17f64.to_radians().cos(), 17f64.to_radians().sin());
        let turn = [[c, s, 0.0, 0.0], [-s * 0.6, c * 0.6, 0.8, 0.0], [s * 0.8, -c * 0.8, 0.6, 0.0], [5.0, -3.0, 2.0, 1.0]];
        let par = read_parts(&ex, 0.01, None, |_| (true, vec![turn]));
        assert!(!par.solids.solids.is_empty());
        for s in &par.solids.solids {
            let (_, proto) = par.protos[&s.item].as_ref().unwrap_or_else(|e| panic!("{e:?}"));
            let copy = proto.body.copy().unwrap();
            let want = bounds_turned(&copy, &turn).expect("bounds");
            assert_eq!(par.turned[&(s.item, mat_key(&turn))], Some(want), "solid #{}", s.item);
        }
    }

    #[test]
    fn parallel_read_falls_back_to_serial_for_shared_cache_replica_chains() {
        // Two boxes sharing a plane (#plane_id) where the second references it through 13 identity
        // SURFACE_REPLICA entities: SolidCore's serial reader resolves it via its shared geometry
        // cache (2 solids, 0 failures), whereas an independent per-solid cache hits the nesting
        // limit unless parallel readback falls back to the serial reader on failure.
        let dir = std::env::temp_dir().join(format!("ink-step-replica-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ink = dir.join("m.ink");
        std::fs::write(
            &ink,
            "(import \"std\")\n(body a (shape (box 4 4 4)))\n(body b (shape (box 4 4 4)))\n\
             (assembly root (instance a a) (instance b b (at (move 10 0 0))))\n",
        )
        .unwrap();
        let scene = InkEvaluator::new("refuse", &[]).unwrap().evaluate_file(&ink, None).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let base_step = crate::export::scene_step_text(&scene, "AP242DIS", "m.step").unwrap();
        let base_ex = solidcore_step::p21::parse(&base_step).unwrap();

        // Find the two MANIFOLD_SOLID_BREP items and one PLANE from the first solid + one ADVANCED_FACE from the second.
        let mut solid_ids: Vec<u64> = base_ex.entities.iter().filter(|(_, e)| e.name() == "MANIFOLD_SOLID_BREP").map(|(id, _)| *id).collect();
        solid_ids.sort_unstable();
        assert_eq!(solid_ids.len(), 2);
        let shell_faces_of = |sid: u64| -> Vec<u64> {
            let sh = base_ex.get(sid).unwrap().params()[1].as_ref_id().unwrap();
            base_ex.get(sh).unwrap().params()[1].as_list().unwrap().iter().filter_map(Param::as_ref_id).collect()
        };
        let f1_faces = shell_faces_of(solid_ids[0]);
        let f2_faces = shell_faces_of(solid_ids[1]);
        let plane1 = base_ex.get(f1_faces[0]).unwrap().params()[2].as_ref_id().unwrap();
        let target_face2 = f2_faces[0];
        let plane2 = base_ex.get(target_face2).unwrap().params()[2].as_ref_id().unwrap();

        let max_id = *base_ex.entities.keys().max().unwrap();
        let id_xform = max_id + 1;
        let id_origin = max_id + 2;
        let id_dir_x = max_id + 3;
        let id_dir_y = max_id + 4;
        let id_dir_z = max_id + 5;
        let mut extra = format!(
            "#{id_origin}=CARTESIAN_POINT('',(0.,0.,0.));\n\
             #{id_dir_x}=DIRECTION('',(1.,0.,0.));\n\
             #{id_dir_y}=DIRECTION('',(0.,1.,0.));\n\
             #{id_dir_z}=DIRECTION('',(0.,0.,1.));\n\
             #{id_xform}=CARTESIAN_TRANSFORMATION_OPERATOR_3D('','',#{id_dir_x},#{id_dir_y},#{id_origin},1.,#{id_dir_z});\n"
        );
        let mut cur = plane1;
        for step in 0..13u64 {
            let next_id = max_id + 6 + step;
            extra.push_str(&format!("#{next_id}=SURFACE_REPLICA('',#{cur},#{id_xform});\n"));
            cur = next_id;
        }
        // Rewrite target_face2's surface reference from #plane2 to the 13-deep replica chain #cur.
        let needle = format!("#{target_face2}=");
        let mut patched = String::with_capacity(base_step.len() + extra.len() + 64);
        for line in base_step.lines() {
            if line.starts_with(&needle) {
                patched.push_str(&line.replacen(&format!("#{plane2}"), &format!("#{cur}"), 1));
            } else if line.trim() == "ENDSEC;" && patched.contains("DATA;") && !patched.contains("SURFACE_REPLICA") {
                patched.push_str(&extra);
                patched.push_str(line);
            } else {
                patched.push_str(line);
            }
            patched.push('\n');
        }
        let ex = solidcore_step::p21::parse(&patched).unwrap();
        let idx = Index::new(&ex);
        let ctx2 = idx.context.get(&solid_ids[1]).map(|&c| units::context(&ex, c)).unwrap_or_default();
        assert!(
            topology::read_solid_with(&ex, solid_ids[1], ctx2, &OpsTrims).is_err(),
            "independent per-solid read must fail on 13-deep SURFACE_REPLICA chain so the fallback path is exercised"
        );
        let serial = read_in_order(&ex);
        let par = read_parts(&ex, 0.01, None, |_| (false, Vec::new()));
        assert_eq!(par.solids.solids.len(), serial.solids.len(), "parallel readback must match serial solid count");
        assert_eq!(par.solids.failures, serial.failures, "parallel readback must match serial failures");
        assert_eq!(serial.solids.len(), 2);
        assert!(serial.failures.is_empty());
    }

    #[test]
    fn brep_translation_delta_matches_exact_translation_and_rejects_perturbation() {
        let body = crate::brep_ops::prim_box(6.0, 4.0, 2.0).unwrap();
        let (a, _) = body.to_record().unwrap();
        let mut b = a.clone();
        let shift = [12.5, -3.25, 7.0];
        assert!(crate::step_io::translate_brep(&mut b, shift));
        let got = brep_translation_delta(&a, &b).expect("exact translation must match");
        for k in 0..3 {
            assert!((got[k] - shift[k]).abs() < 1e-12, "axis {k}: {got:?}");
        }
        b.vertices[1].point[0] += 1e-4;
        assert!(brep_translation_delta(&a, &b).is_none(), "perturbed vertex must not alias");
    }

    #[test]
    fn planar_face_oracle_matches_interior_and_skips_near_rim() {
        let dir = std::env::temp_dir().join(format!("ink-step-planar-oracle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ink = dir.join("b.ink");
        let step = dir.join("b.step");
        std::fs::write(&ink, "(import \"std\")\n(body plate (shape (box 20 20 4)))\n").unwrap();
        let scene = InkEvaluator::new("refuse", &[]).unwrap().evaluate_file(&ink, None).unwrap();
        std::fs::write(&step, crate::export::scene_step_text(&scene, "AP242DIS", "b.step").unwrap()).unwrap();
        let loaded = crate::step_io::read_step(&step, None, 0.01).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let top = loaded.face_meshes.iter().find(|fm| fm.stype == "plane" && fm.tris.iter().flatten().all(|p| (p[2] - 2.0).abs() < 1e-5)).expect("top face");
        let oracle = crate::step_io::PlanarFaceOracle::from_mesh(top).expect("planar oracle");
        let (q, d) = oracle.project_interior([0.0, 0.0, 2.35], 0.15).expect("interior hit");
        assert!((d - 0.35).abs() < 1e-9, "dist {d}");
        assert!((q[2] - 2.0).abs() < 1e-9, "proj {q:?}");
        assert!(oracle.project_interior([9.95, 0.0, 2.0], 0.15).is_none(), "point near rim must defer to SolidCore");
        assert!(oracle.project_interior([15.0, 0.0, 2.0], 0.15).is_none(), "point outside face must return None");
    }
}
