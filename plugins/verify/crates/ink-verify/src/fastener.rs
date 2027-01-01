//! Automatic fastener seating and thread contact zones: verify's adapter onto [`ink::fastener`], the one
//! source of truth shared with `ink interfere` (see its module doc for the rules).

use crate::rigid::{IntervalRigid, RigidTransform};
use crate::scene::AssemblyScene;
use crate::types::{Aabb, PrecisionPreset};
pub use ink::fastener::{AnnularCylZ, AutoFastenerZone, FastenerKind, FastenerSpec, axis_offset, has_nylon_insert_tag};
pub(crate) use ink::fastener::{Bore, Groove, drawn_width_mm, read_groove, thread_axis, thread_off_mm, thread_play_mm, thread_pose, thread_width_mm};
use ink::fastener::{FastenerPart, contact_zone};
use ink_core::V3;
use ink_core::eval::{Ctx, ParamSpans, eval_interval_in};
use ink_core::graph::UnOp;
use ink_core::interval::{self, I};
use ink_core::v3::{cross, dot};
use rustc_hash::FxHashMap;
use std::marker::PhantomData;
use std::sync::Mutex;

/// Precision-respecting axial half-thickness (mm) of the planar bearing-face seating micro-band.
/// At `Standard` (10 µm) / `Draft` (25 µm), absorbs nominal flush-face contact tolerances while
/// catching any real mis-seating; at `Fine`/`PressFit`/`Metrology`, tightens below solver tol so
/// micron-level interference tests (e.g. 3 µm press-fits) are never masked.
#[inline]
pub(crate) fn seat_band_mm(precision: PrecisionPreset) -> f64 {
    match precision {
        PrecisionPreset::Draft => 0.025,
        PrecisionPreset::Standard => 0.010,
        PrecisionPreset::Fine => 0.001,
        PrecisionPreset::PressFit => 0.0005,
        PrecisionPreset::Metrology => 0.0001,
    }
}

/// A catalog fastener body's spec from its record, source file and local box; `None` for anything else.
pub fn extract_fastener_spec(rec: &serde_json::Value, source_file: Option<&str>, local_aabb: &Aabb, has_nylon_tag: bool, has_seat_frame: bool) -> Option<FastenerSpec> {
    let data = ink::lang::Data::new(rec.clone());
    ink::fastener::extract_fastener_spec(&data, source_file, (local_aabb.lo, local_aabb.hi), has_nylon_tag, has_seat_frame)
}

/// The automatic contact zone for scene parts `i` and `j` at their poses, if they are a valid fastener mate.
pub fn auto_fastener_contact_zone(
    scene: &AssemblyScene,
    i: usize,
    j: usize,
    pose_i: &RigidTransform,
    pose_j: &RigidTransform,
    ctx: &Ctx,
    overlap_region: &Aabb,
    witness_world: Option<V3>,
    precision: PrecisionPreset,
) -> Option<AutoFastenerZone> {
    let part = |k: usize, pose: &RigidTransform| FastenerPart { index: k, name: &scene.parts[k].name, pose: pose.to_kernel(), spec: scene.parts[k].fastener.as_ref() };
    let eval_mate = |k: usize, p: V3| scene.shapes[scene.parts[k].shape_id].eval_world(p, if k == i { pose_i } else { pose_j }, ctx);
    contact_zone(&part(i, pose_i), &part(j, pose_j), &eval_mate, (overlap_region.lo, overlap_region.hi), witness_world, seat_band_mm(precision))
}

/// ISO 228-1 G 1/4 (BSPP): major diameter and pitch, mm.
const G14_MAJOR_MM: f64 = 13.157;
const G14_PITCH_MM: f64 = 25.4 / 19.0;
/// Its basic thread depth (`0.640327 p`), mm.
const G14_DEPTH_MM: f64 = 0.856;
/// How far outside the stud's major radius the band of thread engagement reaches, mm: to the
/// root of a catalog port's female thread (its cut is the thread grown by 0.025 mm).
const BAND_OUTSIDE_MM: f64 = 0.025;
/// How far inside the minor radius a stud is sampled solid, to recognize it, mm.
const STUD_CORE_MM: f64 = 0.25;
/// How far the clearance rings reach inside the band (into the stud's core, where the port
/// must be proven absent) and outside it (where the stud must be), mm. They forgive nothing,
/// and stand the zone's faces off both threads' tips by most of a thread depth, which is what
/// lets a swept proof cross them in a few large cells: a helical thread's field has loose
/// bounds over a box spanning its pitch, so a face a hair from a crest is crossed only by
/// boxes a hair wide.
const CLEAR_INNER_MM: f64 = 0.75;
const CLEAR_OUTER_MM: f64 = 0.5;
/// How far above the sealing face the zone reaches (where the port is proven absent), mm.
const ABOVE_FACE_MM: f64 = 0.25;
/// How far short of the stud's tip the port must be proven clear of its core, mm.
const CORE_TIP_MM: f64 = 0.05;
/// How far past the stud's tip the band runs, mm (a catalog screw's `0.05`, rounded up).
const TIP_MM: f64 = 0.06;
/// The seat's half-thickness about the sealing face, in contact floors: under a half, so a point in
/// it is within the floor of space free of the port above it.
const SEAT_FLOOR: f64 = 0.49;
/// Step and reach of the outward scan for a stud's widest point just behind the face, mm.
const SEAT_SCAN_MM: f64 = 0.25;
const SEAT_SCAN_STEPS: usize = 60;
/// How far outside the major radius a threaded port's wall is sampled, mm.
const PORT_WALL_MM: f64 = 0.12;
/// Boxes one absence proof may evaluate before it gives up (not proven, never "absent").
const ABSENCE_EVALS: usize = 200_000;
/// Most a stud may move off its own axis, relative to its port, over a straight pull that gets
/// the zone, mm: a straight pull along the axis to rounding (a part's own axes, a world axis
/// it is set square to). A thread comes out along its axis or not at all.
pub(crate) const STUD_MAX_DRIFT_MM: f64 = 1e-6;

/// A catalog G 1/4 BSPP male stud (a water-cooling fitting screwed into a port): in the part's
/// own frame, `frame` is its thread frame, on the sealing face with `+Z` into the port, and the
/// stud runs from `z = 0` to `z = length_mm` along it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadStud {
    pub frame: RigidTransform,
    pub length_mm: f64,
}

/// True iff `p` is a finite, right-handed rigid transform within `1e-9` of orthonormal.
pub(crate) fn proper_rigid(p: &RigidTransform) -> bool {
    p.is_finite() && p.det() > 0.5 && p.orthogonality_error() <= 1e-9
}

/// Re-orthonormalize a proper rigid frame's rotation via Gram-Schmidt starting from its `+Z` axis
/// so zone membership, drift, and absence proofs all share an orthonormal frame to machine precision.
pub(crate) fn orthonormalize_frame(frame: &RigidTransform) -> Option<RigidTransform> {
    if !proper_rigid(frame) {
        return None;
    }
    let col = |j: usize| [frame.r[0][j], frame.r[1][j], frame.r[2][j]];
    let unit = |v: V3| -> Option<V3> {
        let n = dot(v, v).sqrt();
        (n.is_finite() && n > 0.5).then(|| [v[0] / n, v[1] / n, v[2] / n])
    };
    let c2 = unit(col(2))?;
    let c0_raw = col(0);
    let proj = dot(c0_raw, c2);
    let c0 = unit([c0_raw[0] - proj * c2[0], c0_raw[1] - proj * c2[1], c0_raw[2] - proj * c2[2]])?;
    let c1 = cross(c2, c0);
    let r = [[c0[0], c1[0], c2[0]], [c0[1], c1[1], c2[1]], [c0[2], c1[2], c2[2]]];
    let q = RigidTransform::from_rt(r, frame.t);
    (q.det() > 0.5 && q.orthogonality_error() <= 1e-12).then_some(q)
}

pub(crate) fn mat_mul_vec(a: &[[I; 3]; 3], v: &[I; 3]) -> [I; 3] {
    std::array::from_fn(|i| (0..3).fold(I::point(0.0), |acc, k| interval::add_o(acc, interval::mul_o(a[i][k], v[k]))))
}

pub(crate) fn mat_mul_t_vec(a: &[[I; 3]; 3], v: &[I; 3]) -> [I; 3] {
    std::array::from_fn(|i| (0..3).fold(I::point(0.0), |acc, k| interval::add_o(acc, interval::mul_o(a[k][i], v[k]))))
}

fn mat_mul_t_a(a: &[[I; 3]; 3], b: &[[I; 3]; 3]) -> [[I; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).fold(I::point(0.0), |acc, k| interval::add_o(acc, interval::mul_o(a[k][i], b[k][j])))))
}

fn transpose(a: &[[I; 3]; 3]) -> [[I; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| a[j][i]))
}

fn neg_vec(v: [I; 3]) -> [I; 3] {
    std::array::from_fn(|i| I::new(-v[i].hi, -v[i].lo))
}

/// Outward-rounded zone anchor in `search` (matching `Pair::new`'s `StationaryZone`) and exact
/// forward maps `z(q) = A * q + c` from each part's local space to zone coordinates, subtracting
/// world translations before rotating so large-coordinate offsets never cancel.
pub(crate) fn stud_zone_maps(
    pose_stud: &RigidTransform,
    pose_port: &RigidTransform,
    local_q: &RigidTransform,
    search: &RigidTransform,
) -> (IntervalRigid, ([[I; 3]; 3], [I; 3]), ([[I; 3]; 3], [I; 3])) {
    let base_in_search = if *search == RigidTransform::IDENTITY { IntervalRigid::from_rigid(pose_stud) } else { IntervalRigid::relative(pose_stud, search) };
    let local_ir = IntervalRigid::from_rigid(local_q);
    let anchor = base_in_search.compose(&local_ir);
    let a_stud = mat_mul_t_a(&anchor.r, &base_in_search.r);
    let c_stud = neg_vec(mat_mul_vec(&a_stud, &local_ir.t));
    let (a_port, c_port) = if *search == RigidTransform::IDENTITY {
        let port_ir = IntervalRigid::from_rigid(pose_port);
        let stud_ir = IntervalRigid::from_rigid(pose_stud);
        let a_port = mat_mul_t_a(&anchor.r, &port_ir.r);
        let dt_ps: [I; 3] = std::array::from_fn(|i| interval::sub_o(I::point(pose_port.t[i]), I::point(pose_stud.t[i])));
        let r_stud_lt = mat_mul_vec(&stud_ir.r, &local_ir.t);
        let d_port: [I; 3] = std::array::from_fn(|i| interval::sub_o(dt_ps[i], r_stud_lt[i]));
        (a_port, mat_mul_t_vec(&anchor.r, &d_port))
    } else {
        (transpose(&anchor.r), neg_vec(mat_mul_t_vec(&anchor.r, &anchor.t)))
    };
    (anchor, (a_stud, c_stud), (a_port, c_port))
}

/// Outward-rounded upper bound on a stud's initial Z coordinate in its zone frame.
pub(crate) fn stud_deepest_z(a_stud: &[[I; 3]; 3], c_stud: &[I; 3], local_aabb: &Aabb) -> f64 {
    let z = mat_mul_vec(a_stud, &local_aabb.to_intervals())[2];
    interval::add_o(z, c_stud[2]).hi
}

/// A catalog part's G 1/4 male stud, from its record (a `G1/4` or `G 1/4 BSPP` tag and a
/// positive `thread-length`) and its `thread` frame; `None` for anything else. Water-cooling
/// blocks, radiators and reservoirs are tagged `G1/4` for their female ports but have neither.
pub fn extract_thread_stud(rec: &serde_json::Value, thread_frame: RigidTransform) -> Option<ThreadStud> {
    let tagged = rec.get("tags").and_then(|t| t.as_array()).is_some_and(|tags| {
        tags.iter().filter_map(|t| t.as_str()).any(|t| {
            let t: String = t.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
            t == "g1/4" || t == "g1/4bspp"
        })
    });
    fn find(v: &serde_json::Value) -> Option<f64> {
        let o = v.as_object()?;
        o.get("thread-length").and_then(|x| x.as_f64()).or_else(|| o.values().find_map(find))
    }
    let length_mm = find(rec).filter(|l| l.is_finite() && *l > 0.0 && *l <= 20.0)?;
    let frame = orthonormalize_frame(&thread_frame)?;
    tagged.then_some(ThreadStud { frame, length_mm })
}

/// Is part `k` (whose local points `q` map to zone coordinates `z = a * q + c`) proven absent,
/// by outward-rounded interval arithmetic, from the solid ring `r0 <= r <= r1`, `z0 <= z <= z1`
/// about the zone's Z axis, within [`ABSENCE_EVALS`] box evaluations? Not proven is never absent.
fn absent_from_ring(scene: &AssemblyScene, k: usize, (a, c): (&[[I; 3]; 3], &[I; 3]), (r0, r1): (f64, f64), (z0, z1): (f64, f64), ctx: &Ctx) -> bool {
    let shape = &scene.shapes[scene.parts[k].shape_id];
    // For any q in shape.local_aabb with z = A q + c in b:
    //   A^T (b - c) = (A^T A) q = q + (A^T A - I) q
    //   => q in A^T (b - c) - (A^T A - I) * local_aabb
    // This encloses the exact pre-image with zero orthogonality assumption on A.
    let ata = mat_mul_t_a(a, a);
    let err_mat: [[I; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| interval::sub_o(ata[i][j], I::point(if i == j { 1.0 } else { 0.0 }))));
    let err_box = mat_mul_vec(&err_mat, &shape.local_aabb.to_intervals());
    if !err_box.iter().chain(c.iter()).all(|v| v.lo.is_finite() && v.hi.is_finite()) {
        return false;
    }
    let mut slots = Vec::new();
    let mut budget = ABSENCE_EVALS;
    let mut stack = vec![Aabb::new([-r1, -r1, z0], [r1, r1, z1])];
    // Distance from the axis to the nearest and farthest points of a box, outward-rounded.
    let near = |lo: f64, hi: f64| if lo <= 0.0 && hi >= 0.0 { 0.0 } else { lo.abs().min(hi.abs()) };
    let far = |lo: f64, hi: f64| lo.abs().max(hi.abs());
    let radius = |x: f64, y: f64| interval::un(UnOp::Sqrt, interval::add_o(interval::mul_o(I::point(x), I::point(x)), interval::mul_o(I::point(y), I::point(y))));
    while let Some(b) = stack.pop() {
        if radius(near(b.lo[0], b.hi[0]), near(b.lo[1], b.hi[1])).lo > r1 || radius(far(b.lo[0], b.hi[0]), far(b.lo[1], b.hi[1])).hi < r0 {
            continue;
        }
        let b_iv = b.to_intervals();
        let bc: [I; 3] = std::array::from_fn(|i| interval::sub_o(b_iv[i], c[i]));
        let q_approx = mat_mul_t_vec(a, &bc);
        let q_iv: [I; 3] = std::array::from_fn(|i| interval::sub_o(q_approx[i], err_box[i]));
        if !q_iv.iter().all(|v| v.lo.is_finite() && v.hi.is_finite()) {
            return false;
        }
        let q_aabb = Aabb::new(q_iv.map(|v| v.lo), q_iv.map(|v| v.hi));
        // The solid lies inside the shape's certified bounds.
        let Some(inside) = q_aabb.intersect(&shape.local_aabb) else { continue };
        if budget == 0 {
            return false;
        }
        budget -= 1;
        if eval_interval_in(&shape.tape, ctx, inside.to_intervals(), None, &mut slots).lo > 0.0 {
            continue;
        }
        // Split across the axis before along it: the ring's faces are round, its length is not,
        // and a thread's field is bounded by its radius whatever the height.
        let ext = b.extents();
        let weight = [ext[0], ext[1], ext[2] / 50.0];
        let axis = (0..3).max_by(|&i, &j| weight[i].total_cmp(&weight[j])).unwrap_or(0);
        let mid = b.lo[axis] + 0.5 * ext[axis];
        if !(ext[axis] > 1e-4 && b.lo[axis] < mid && mid < b.hi[axis]) {
            return false;
        }
        let (mut l, mut h) = (b, b);
        (l.hi[axis], h.lo[axis]) = (mid, mid);
        stack.extend([h, l]);
    }
    true
}

/// The seated-thread zone of a G 1/4 stud on part `stud` screwed into a threaded port of part
/// `port`, at their poses, in the stud's thread frame `frame` (on the sealing face, `+Z` into the
/// port), held to the port; `None` unless it is a stud in a threaded port. The stud is pulled
/// straight out along its axis relative to the port (by `travel` mm at most), within
/// [`STUD_MAX_DRIFT_MM`] of it.
///
/// What it forgives is what a catalog screw's zone does in a tapped hole: overlap in the band of
/// thread engagement, from the stud's minor radius to [`BAND_OUTSIDE_MM`] past its major one,
/// along the stud from the sealing face to just past its tip. Where the port is proven absent
/// nearby, a little more, none of it deeper than a pass allows: the band reaches the contact
/// floor inside the minor radius where the port is proven clear of the core, and a seat slab
/// under half the floor thick each way about the face where the port is proven absent above
/// it. The stud's core is never forgiven, nor anything at the face deeper than the floor: a
/// smaller or misaligned bore, a ledge or a bottom the stud runs into, or a lug pressing on its
/// collar still blocks.
///
/// It is a stud in a threaded port only when interval arithmetic proves the port absent from
/// the stud's core (inside the band, out to the clearance ring below) along its thread, from
/// the face to just short of its tip: otherwise nothing is forgiven and the thread's crests
/// block. Sampling then recognizes the stud and the thread, at three stations along the stud and
/// eight directions round it: the stud is solid inside its minor radius at every station, and at
/// two or more the port has wall just outside the major radius all round and material inside it
/// to thread depth within half a pitch in four directions (a helical thread's crest moves with
/// the angle). A tap-drill bore counts, as for a catalog screw; a clearance hole does not. An
/// elbow's outlet, opened on one side deep down by its flow passage, still passes.
///
/// Around the band come clearance rings, each only where one of the two is proven absent by
/// interval arithmetic over the whole of it, so they forgive nothing: the core just proven and,
/// above the face, the port (both fixed to the port, as the zone is); outside the band below
/// the face, the stud wherever any of it can come from (all of it further in, widened by the
/// drift). They overlap rather than meet, since a box is inside a union of rings only when it is
/// inside one of them. A ring not proven is left out, which costs time, never soundness.
pub fn threaded_port_zone<'a>(
    scene: &'a AssemblyScene,
    stud: usize,
    port: usize,
    local_frame: &RigidTransform,
    pose_stud: &RigidTransform,
    pose_port: &RigidTransform,
    ctx: &Ctx,
    precision: PrecisionPreset,
    zones: &ThreadZones<'a>,
) -> Option<AutoFastenerZone> {
    let local_q = orthonormalize_frame(local_frame)?;
    if !proper_rigid(pose_stud) || !proper_rigid(pose_port) {
        return None;
    }
    // Destructure every field of `Ctx` so nothing it reads can be left out of the cache key.
    let Ctx { t, params, t_span, p_spans } = ctx;
    let can_cache = zones.scene_addr == (scene as *const AssemblyScene as usize) && *p_spans == ParamSpans::NONE;
    if !can_cache {
        return port_zone(scene, stud, port, &local_q, pose_stud, pose_port, ctx, precision);
    }
    let bits = |p: &RigidTransform| p.r.iter().flatten().chain(&p.t).map(|v| v.to_bits()).collect::<Vec<u64>>();
    let key = ZoneKey {
        stud,
        port,
        stud_shape: scene.parts[stud].shape_id,
        port_shape: scene.parts[port].shape_id,
        poses: [bits(pose_stud), bits(pose_port), bits(&local_q)].concat(),
        t: t.to_bits(),
        params: params.iter().map(|v| v.to_bits()).collect(),
        t_span: t_span.map(|(a, b)| (a.to_bits(), b.to_bits())),
        precision: std::mem::discriminant(&precision),
    };
    if let Some(zone) = zones.map.lock().ok().and_then(|z| z.get(&key).cloned()) {
        return zone;
    }
    let zone = port_zone(scene, stud, port, &local_q, pose_stud, pose_port, ctx, precision);
    if let Ok(mut z) = zones.map.lock() {
        z.insert(key, zone.clone());
    }
    zone
}

/// Seated-thread zones worked out within one request, bound to the immutable scene it borrows
/// and keyed by every pose, frame, shape and evaluation-context input their proofs read.
pub struct ThreadZones<'a> {
    scene_addr: usize,
    map: Mutex<FxHashMap<ZoneKey, Option<AutoFastenerZone>>>,
    _borrow: PhantomData<&'a AssemblyScene>,
}

impl<'a> ThreadZones<'a> {
    pub fn new(scene: &'a AssemblyScene) -> Self {
        Self { scene_addr: scene as *const AssemblyScene as usize, map: Mutex::new(FxHashMap::default()), _borrow: PhantomData }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ZoneKey {
    stud: usize,
    port: usize,
    stud_shape: usize,
    port_shape: usize,
    poses: Vec<u64>,
    t: u64,
    params: Vec<u64>,
    t_span: Option<(u64, u64)>,
    precision: std::mem::Discriminant<PrecisionPreset>,
}

fn port_zone(
    scene: &AssemblyScene,
    stud: usize,
    port: usize,
    local_q: &RigidTransform,
    pose_stud: &RigidTransform,
    pose_port: &RigidTransform,
    ctx: &Ctx,
    precision: PrecisionPreset,
) -> Option<AutoFastenerZone> {
    let spec = scene.parts[stud].thread_stud?;
    let search = crate::swept::search_frame(pose_port);
    let (_, (a_stud, c_stud), (a_port, c_port)) = stud_zone_maps(pose_stud, pose_port, local_q, &search);
    let port_from_zone = IntervalRigid::relative(pose_stud, pose_port).compose(&IntervalRigid::from_rigid(local_q)).mid_rigid();
    let eval_stud = |r: f64, dir: [f64; 2], z: f64| scene.shapes[scene.parts[stud].shape_id].eval_local(local_q.apply_point([r * dir[0], r * dir[1], z]), ctx);
    let eval_port = |r: f64, dir: [f64; 2], z: f64| scene.shapes[scene.parts[port].shape_id].eval_local(port_from_zone.apply_point([r * dir[0], r * dir[1], z]), ctx);
    let solid = |v: f64| v.is_finite() && v < 0.0;
    let (major, minor, pitch) = (0.5 * G14_MAJOR_MM, 0.5 * G14_MAJOR_MM - G14_DEPTH_MM, G14_PITCH_MM);
    const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
    const DIRS: [[f64; 2]; 8] = [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0], [H, H], [-H, H], [H, -H], [-H, -H]];
    let l = spec.length_mm;
    let stud_core = |z: f64| DIRS.iter().all(|&d| solid(eval_stud(minor - STUD_CORE_MM, d, z)));
    let threaded_port = |z: f64| {
        DIRS.iter().all(|&d| solid(eval_port(major + PORT_WALL_MM, d, z)))
            && DIRS[..4].iter().all(|&d| [0.0, 0.25, -0.25, 0.5, -0.5].iter().any(|&f| solid(eval_port(0.5 * (minor + major), d, z + f * pitch))))
    };
    let stations = [0.2, 0.5, 0.8].map(|f| f * l);
    if !stations.iter().all(|&z| stud_core(z)) || stations.iter().filter(|&&z| threaded_port(z)).count() < 2 {
        return None;
    }
    // The contact floor: a pass allows a point this deep in both bodies.
    let floor = precision.tol_mm() / 4.0;
    // The port is proven absent strictly within the floor inside the minor radius (rounded up):
    // any point of the band nearer the axis than `minor` is then strictly within the floor of
    // space free of the port (a port cut to the stud's own profile touches the minor radius).
    let core = interval::sub_o(I::point(minor), I::point(0.99 * floor)).hi;
    let crest = major + BAND_OUTSIDE_MM;
    let (inner, outer) = (minor - CLEAR_INNER_MM, major + CLEAR_OUTER_MM);
    let (threaded, tip) = (l - CORE_TIP_MM, l + TIP_MM);
    // The seat: a slab about the sealing face under half the floor thick each way, where the port
    // is proven absent just above it, so any point in it is within the floor of space free of the
    // port. It forgives the collar parting from the face no deeper than a pass allows.
    let seat = SEAT_FLOOR * floor;
    let port_absent = |r, z| absent_from_ring(scene, port, (&a_port, &c_port), r, z, ctx);
    if !port_absent((inner, core), (-seat, threaded)) {
        return None;
    }
    // Out to the stud's widest point just behind the face (sampled), past the clearance ring.
    let seat_r =
        DIRS.iter().filter_map(|&d| (0..=SEAT_SCAN_STEPS).rev().map(|k| outer + k as f64 * SEAT_SCAN_MM).find(|&r| solid(eval_stud(r, d, -0.5 * seat)))).fold(outer, f64::max)
            + SEAT_SCAN_MM;
    let above = port_absent((inner, seat_r), (-ABOVE_FACE_MM, -seat));
    // The stud moves out (-Z) relative to the port: whatever of it reaches the ring below the face
    // comes from further in, anywhere down to its deepest point, and up to the drift off axis.
    let deepest = stud_deepest_z(&a_stud, &c_stud, &scene.shapes[scene.parts[stud].shape_id].local_aabb);
    if !deepest.is_finite() {
        return None;
    }
    let below = 0.5 * seat;
    let beside = absent_from_ring(scene, stud, (&a_stud, &c_stud), (crest - STUD_MAX_DRIFT_MM, outer + STUD_MAX_DRIFT_MM), (below, deepest.max(tip)), ctx);
    let ring = |r_in: f64, r_out: f64, z_lo: f64, z_hi: f64| AnnularCylZ { r_in, r_out, z_lo, z_hi };
    let reach = if beside { outer } else { crest };
    let pieces = vec![
        // Above the face and the seat (port proven absent above `-seat`), or without that never
        // above `z = 0` so an unproven collar clash above the face is never forgiven.
        if above { ring(inner, seat_r, -ABOVE_FACE_MM, seat) } else { ring(inner, crest, 0.0, seat) },
        // Below it: core, band and (proven) clear ring, then the band past the core's proof.
        ring(inner, reach, below, threaded),
        ring(minor, reach, below, tip),
    ];
    Some(AutoFastenerZone { anchor_part: port, pieces })
}
