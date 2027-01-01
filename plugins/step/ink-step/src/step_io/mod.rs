//! Pure-Rust SolidCore STEP reader, structural and analytic surface checks,
//! exact (mirror- and negative-scale-aware) assembly placement, and AP242/AP214/AP203 writer.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::TAU;
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};
use solidcore::geom::step_matrix::{concat, frame_matrix, inverse};
use solidcore_ops::check::CheckLevel;
use solidcore_ops::measure::PointClass;
use solidcore_ops::pcurve::{TrimFace, Trims};
use solidcore_ops::{Body, Order};
use solidcore_record::brep::{self as b, Brep, Curve2, EdgeUseRef, Loop, OrientedEdge, OrientedFace, Region, Shell, Surface, Vertex};
use solidcore_record::step::product::{self, Colour as StepColour, MAX_ASSEMBLY_DEPTH, MAX_VISITS, ProductStructure};
use solidcore_step::p21;
use solidcore_step::write::product::{self as step_prod, Colour, ExportBody, ExportProduct, Header};
use solidcore_tess::MeshTolerance;

use crate::brep_ops::{apply_dir, apply_point};
use crate::math::{cross3, dot3, norm3, normalize3, round3, round4, round5, round6, scale3, sub3};

mod analyze;
pub(crate) use analyze::is_analytic_kind;
mod canonical;
mod par_read;
mod placement;
pub(crate) use placement::is_rigid_isometry;
pub(crate) mod pmi;
mod read;
pub(crate) use read::{PlanarFaceOracle, deepest_point};
mod write;

pub use self::pmi::{DatumPmi, ProductPmi, StepPmiSummary, ThreadPmi};
use self::{analyze::*, canonical::*, placement::*};

/// Where each of `ps` lies against `body`: one classification of the body for all of them, or
/// point by point where that call fails as a whole; a point it cannot classify is `None`.
pub(crate) fn classify_each(body: &Body, ps: &[[f64; 3]]) -> Vec<Option<PointClass>> {
    if ps.is_empty() {
        return Vec::new();
    }
    match body.classify_points(ps) {
        Ok(cs) => cs.into_iter().map(Result::ok).collect(),
        Err(_) => ps.iter().map(|&p| body.classify_point(p).ok()).collect(),
    }
}

/// Runs `work(w)` for workers `w` in `0..n` side by side: worker 0 on the calling thread, the
/// others on threads of their own as far as the system starts them. Each `work` claims items
/// until none are left, so the calling thread finishes what a thread not started would have done.
pub(crate) fn run_workers(n: usize, work: impl Fn(usize) + Sync) {
    std::thread::scope(|s| {
        let work = &work;
        for w in 1..n {
            if std::thread::Builder::new().spawn_scoped(s, move || work(w)).is_err() {
                break;
            }
        }
        work(0);
    });
}

/// `first` of each of `items`, and `then` of each follow-up a `first` returns, on up to as many
/// threads as the machine has cores (`jobs::run_jobs`): a follow-up is taken up as soon as the
/// item that made it is done, ahead of items not yet begun. Returns each item's result and its
/// follow-ups', in order.
pub(crate) fn par_then<T: Sync, R: Send, F: Send, S: Send>(items: &[T], first: impl Fn(&T) -> (R, Vec<F>) + Sync, then: impl Fn(F) -> S + Sync) -> (Vec<R>, Vec<Vec<S>>) {
    use std::sync::Mutex;
    enum Job<F> {
        First(usize),
        Then(usize, usize, F),
    }
    let put = |m: &Mutex<_>, v| *m.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
    let firsts: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    let slots: Vec<Mutex<Vec<Option<S>>>> = items.iter().map(|_| Mutex::new(Vec::new())).collect();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    crate::jobs::run_jobs(workers, (0..items.len()).map(Job::First).collect(), |job| match job {
        Job::First(i) => {
            let (r, follow) = first(&items[i]);
            put(&firsts[i], r);
            *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = follow.iter().map(|_| None).collect();
            follow.into_iter().enumerate().map(|(k, f)| Job::Then(i, k, f)).collect()
        }
        Job::Then(i, k, f) => {
            let s = then(f);
            slots[i].lock().unwrap_or_else(|e| e.into_inner())[k] = Some(s);
            Vec::new()
        }
    });
    let firsts = firsts.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).expect("every item done")).collect();
    let thens = slots.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().map(|s| s.expect("every follow-up done")).collect()).collect();
    (firsts, thens)
}

pub(crate) use self::canonical::canonicalize_brep_surfaces;
pub(crate) use self::read::{ParsedStep, analytic_fraction, load_step, parse_step, read_step};
pub(crate) use self::write::{StepProductInput, orient_rim_arcs, safe_to_record, translate_brep, write_step_products};

#[cfg(test)]
mod tests;

/// A STEP read failure: I/O, Part 21 parse, malformed or unreadable STEP.
#[derive(Clone, Debug)]
pub enum StepReadError {
    Failed(String),
}

impl std::fmt::Display for StepReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(message) => f.write_str(message),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CylinderFeature {
    pub solid_idx: usize,
    pub kind: String, // "bore" | "boss"
    pub diameter_mm: f64,
    pub radius_mm: f64,
    pub axis: [f64; 3],
    pub axis_origin_mm: [f64; 3],
    pub center_mm: [f64; 3],
    pub axial_span_mm: [f64; 2],
    pub length_mm: f64,
    pub angular_span_deg: f64,
    pub area_mm2: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlaneFeature {
    pub solid_idx: usize,
    pub normal: [f64; 3],
    pub offset_mm: f64,
    pub origin_mm: [f64; 3],
    pub centroid_mm: [f64; 3],
    pub bounds_min_mm: [f64; 3],
    pub bounds_max_mm: [f64; 3],
    pub area_mm2: f64,
    /// The face's index in its solid.
    #[serde(skip)]
    pub face_idx: usize,
    /// A point of the face as far from its edges as its tessellation's triangle centroids reach
    /// (where a check of the face reads it, clear of the seams where neighbours take over;
    /// the centroid of a bent or holed face can lie off it).
    #[serde(skip)]
    pub probe_mm: [f64; 3],
}

#[derive(Clone, Debug, Serialize)]
pub struct ConeFeature {
    pub solid_idx: usize,
    pub axis: [f64; 3],
    pub origin_mm: [f64; 3],
    pub radius_at_origin_mm: f64,
    pub half_angle_deg: f64,
    pub area_mm2: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SphereFeature {
    pub solid_idx: usize,
    pub center_mm: [f64; 3],
    pub radius_mm: f64,
    pub area_mm2: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct TorusFeature {
    pub solid_idx: usize,
    pub center_mm: [f64; 3],
    pub axis: [f64; 3],
    pub major_radius_mm: f64,
    pub minor_radius_mm: f64,
    pub area_mm2: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FeatureInventory {
    pub cylinders: Vec<CylinderFeature>,
    pub planes: Vec<PlaneFeature>,
    pub cones: Vec<ConeFeature>,
    pub spheres: Vec<SphereFeature>,
    pub tori: Vec<TorusFeature>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SolidSummary {
    pub solid_idx: usize,
    pub name: String,
    pub valid: bool,
    pub closed: bool,
    pub n_faces: usize,
    pub n_edges: usize,
    pub n_vertices: usize,
    pub volume_mm3: f64,
    pub area_mm2: f64,
    pub bounds_min_mm: [f64; 3],
    pub bounds_max_mm: [f64; 3],
}

#[derive(Clone, Debug, Serialize)]
pub struct AssemblyTreeNode {
    pub name: String,
    pub prototype: String,
    pub is_assembly: bool,
    pub translation_mm: [f64; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_rgb: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<AssemblyTreeNode>,
}

/// One face's tessellated triangles & exact surface metadata for verification.
#[derive(Clone)]
pub struct FaceMesh {
    pub solid_idx: usize,
    pub face_idx: usize,
    pub stype: String,
    pub area_mm2: f64,
    pub tris: Vec<[[f64; 3]; 3]>,
    pub normals: Vec<[f64; 3]>,
}

/// A live SolidCore body placed in world space via a rigid orthogonal transform
/// (allowing multiple assembly instances to share one prototype `Arc<Body>` without
/// deep-copying or re-tessellating B-rep geometry).
#[derive(Clone)]
pub struct PlacedSolid {
    pub body: Arc<Body>,
    pub order: Arc<Order>,
    pub(crate) face_oracles: Arc<HashMap<usize, self::analyze::ExactFaceOracle>>,
    pub from_proto: [[f64; 4]; 4],
    pub to_proto: [[f64; 4]; 4],
    pub is_identity: bool,
}

impl PlacedSolid {
    pub fn n_faces(&self) -> usize {
        self.order.faces.len()
    }

    /// Where each of `ps` (world coordinates) lies against the solid, through one classification
    /// of the body for all of them (its search structures made once, not once a point); a
    /// point the call cannot classify is `None`.
    pub fn classify_points(&self, ps: &[[f64; 3]]) -> Vec<Option<PointClass>> {
        if ps.is_empty() {
            return Vec::new();
        }
        let qs: Vec<[f64; 3]> = if self.is_identity { ps.to_vec() } else { ps.iter().map(|&p| apply_point(&self.to_proto, p)).collect() };
        // A body answers one caller at a time, so each thread of a large batch asks a copy of its
        // own; past some 500 faces the copy takes longer than the asking.
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(qs.len() / 64);
        if workers < 2 || self.n_faces() >= 512 {
            return classify_each(&self.body, &qs);
        }
        std::thread::scope(|s| {
            let ask = |c| self.body.copy().map_or_else(|_| classify_each(&self.body, c), |own| classify_each(&own, c));
            let parts: Vec<_> = qs.chunks(qs.len().div_ceil(workers)).map(|c| s.spawn(move || ask(c))).collect();
            parts.into_iter().flat_map(|p| p.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        })
    }

    pub fn closest_to_point(&self, faces: &[usize], p: [f64; 3]) -> Result<Option<([f64; 3], f64)>, String> {
        self.closest_on(&self.body, &self.order, faces, p)
    }

    /// [`Self::closest_to_point`] measured on `body` with record order `order`: this solid's
    /// body or a copy of it. Exact analytic faces (`face_oracles`: planar faces and untrimmed
    /// axial cylinders) are evaluated directly in microseconds without invoking SMLib's
    /// full-body closest-point search.
    fn closest_on(&self, body: &Body, order: &Order, faces: &[usize], p: [f64; 3]) -> Result<Option<([f64; 3], f64)>, String> {
        let q = if self.is_identity { p } else { apply_point(&self.to_proto, p) };
        let mut best: Option<([f64; 3], f64)> = None;
        let rem_owned: Vec<usize>;
        let rem_faces: &[usize] = if !self.face_oracles.is_empty() && faces.iter().any(|fi| self.face_oracles.contains_key(fi)) {
            let mut rem = Vec::new();
            for &fi in faces {
                if let Some(oracle) = self.face_oracles.get(&fi) {
                    let (cp, d) = oracle.closest(q);
                    if best.is_none_or(|(_, bd)| d < bd) {
                        best = Some((cp, d));
                    }
                } else {
                    rem.push(fi);
                }
            }
            rem_owned = rem;
            &rem_owned
        } else {
            faces
        };
        if !rem_faces.is_empty() {
            match body.closest_to_point(order, rem_faces, &[], q) {
                Ok(Some(cl)) => {
                    if best.is_none_or(|(_, bd)| cl.distance < bd) {
                        best = Some((cl.to, cl.distance));
                    }
                }
                Ok(None) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(best.map(|(cp, d)| {
            let to_world = if self.is_identity { cp } else { apply_point(&self.from_proto, cp) };
            (to_world, d)
        }))
    }
}

/// Closest-point queries side by side. SolidCore answers one body's queries one at a time (each
/// holds the body), so each worker thread queries a copy of its own of each body, kept for the
/// pool's life, with the record order mapped onto the copy (`Body::copy_with_order`).
/// Per-solid pool of `(Body, Order)` copies for parallel exact closest-point refinement without
/// cross-solid lock contention or redundant copies of multi-thousand-face solids.
pub struct ClosestPool {
    solids: std::sync::Mutex<HashMap<usize, Arc<std::sync::Mutex<Vec<(Body, Order)>>>>>,
    max_copies: usize,
}

impl Default for ClosestPool {
    fn default() -> Self {
        let n = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
        Self { solids: std::sync::Mutex::new(HashMap::new()), max_copies: n }
    }
}

impl ClosestPool {
    fn slot_for(&self, key: usize) -> Arc<std::sync::Mutex<Vec<(Body, Order)>>> {
        let mut map = self.solids.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(std::sync::Mutex::new(Vec::new()))))
    }

    /// [`PlacedSolid::closest_to_point`] of each query (solid, record faces, world point), in order.
    pub fn closest(&self, queries: &[(&PlacedSolid, &[usize], [f64; 3])]) -> Vec<Result<Option<([f64; 3], f64)>, String>> {
        if queries.len() <= 1 {
            return queries.iter().map(|(s, f, p)| s.closest_to_point(f, *p)).collect();
        }
        let all_oracle = |s: &PlacedSolid, f: &[usize]| !s.face_oracles.is_empty() && f.iter().all(|fi| s.face_oracles.contains_key(fi));
        // Copying a 500+ face SolidCore body takes seconds, whereas queries answered by exact
        // analytic oracles or small batches on large solids run directly with zero body copies.
        let max_faces = queries.iter().map(|(s, ..)| s.n_faces()).max().unwrap_or(0);
        if (max_faces >= 512 && queries.len() <= 256) || queries.iter().all(|(s, f, _)| all_oracle(s, f)) {
            return queries.iter().map(|(s, f, p)| s.closest_to_point(f, *p)).collect();
        }
        // Only spawn workers proportional to actual query volume so tiny batches never pay
        // redundant `copy_with_order` overhead.
        let workers = (queries.len() / 8).clamp(1, self.max_copies);
        if workers <= 1 {
            return queries.iter().map(|(s, f, p)| s.closest_to_point(f, *p)).collect();
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let out: Vec<std::sync::Mutex<Option<Result<Option<([f64; 3], f64)>, String>>>> = queries.iter().map(|_| std::sync::Mutex::new(None)).collect();
        run_workers(workers, |_| {
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((solid, faces, p)) = queries.get(i) else { break };
                let r = if all_oracle(solid, faces) || (solid.n_faces() >= 512 && queries.len() <= 256) {
                    solid.closest_to_point(faces, *p)
                } else {
                    let key = Arc::as_ptr(&solid.body) as usize;
                    let slot = self.slot_for(key);
                    let popped = slot.lock().unwrap_or_else(|e| e.into_inner()).pop();
                    let owned = match popped {
                        Some(pair) => Some(pair),
                        None => solid.body.copy_with_order(&solid.order).ok(),
                    };
                    match owned {
                        Some((body, order)) => {
                            let res = solid.closest_on(&body, &order, faces, *p);
                            let mut pool = slot.lock().unwrap_or_else(|e| e.into_inner());
                            if pool.len() < self.max_copies {
                                pool.push((body, order));
                            }
                            res
                        }
                        None => solid.closest_to_point(faces, *p),
                    }
                };
                *out[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            }
        });
        out.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| Err("not measured".into()))).collect()
    }
}

/// Loaded SolidCore STEP model with live `PlacedSolid` handles, tessellation, and extracted features.
pub struct LoadedStep {
    pub path: String,
    pub sha256: String,
    pub declared_unit: String,
    pub valid: bool,
    pub all_closed: bool,
    pub orphan_shells: usize,
    pub max_brep_tol_mm: f64,
    pub volume_mm3: f64,
    pub area_mm2: f64,
    pub bounds_min_mm: [f64; 3],
    pub bounds_max_mm: [f64; 3],
    pub face_types: BTreeMap<String, usize>,
    pub face_type_areas_mm2: BTreeMap<String, f64>,
    pub analytic_area_fraction: f64,
    pub untessellated_faces: usize,
    pub faceted_warning: Option<String>,
    pub solid_summaries: Vec<SolidSummary>,
    pub features: FeatureInventory,
    pub assembly_tree: Vec<AssemblyTreeNode>,
    pub pmi: StepPmiSummary,
    pub bodies: Vec<PlacedSolid>,
    pub face_meshes: Vec<FaceMesh>,
    // Per-solid exact metadata so `slice_solids` needs zero STEP re-reads.
    /// Why each solid of the file that could not be read was not; the rest of this lacks them.
    pub read_failures: Vec<String>,
    pub solid_volumes: Vec<f64>,
    pub solid_areas: Vec<f64>,
    pub solid_analytic_areas: Vec<f64>,
    pub solid_bounds: Vec<([f64; 3], [f64; 3])>,
    pub solid_tols: Vec<f64>,
    pub solid_untessellated: Vec<usize>,
    pub solid_faceted_warnings: Vec<Option<String>>,
}

impl LoadedStep {
    /// Extract a contiguous slice of solids (`start..end`), re-indexing `solid_idx` to `0..(end - start)`
    /// while sharing the underlying `Arc<Body>` handles with zero disk I/O or re-tessellation.
    pub fn slice_solids(&self, range: Range<usize>) -> LoadedStep {
        let start = range.start.min(self.bodies.len());
        let end = range.end.min(self.bodies.len()).max(start);

        let bodies = self.bodies[start..end].to_vec();
        let solid_summaries: Vec<SolidSummary> = self.solid_summaries[start..end]
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut ns = s.clone();
                ns.solid_idx = i;
                ns
            })
            .collect();

        let valid = self.read_failures.is_empty() && solid_summaries.iter().all(|s| s.valid);
        let all_closed = solid_summaries.iter().all(|s| s.closed);
        let solid_volumes = self.solid_volumes[start..end].to_vec();
        let solid_areas = self.solid_areas[start..end].to_vec();
        let solid_analytic_areas = self.solid_analytic_areas[start..end].to_vec();
        let solid_bounds = self.solid_bounds[start..end].to_vec();
        let solid_tols = self.solid_tols[start..end].to_vec();
        let solid_untessellated = self.solid_untessellated[start..end].to_vec();
        let solid_faceted_warnings = self.solid_faceted_warnings[start..end].to_vec();

        let total_vol: f64 = solid_volumes.iter().sum();
        let total_area: f64 = solid_areas.iter().sum();
        let max_tol = solid_tols.iter().copied().fold(1e-7_f64, f64::max);
        let mut gmin = [f64::INFINITY; 3];
        let mut gmax = [f64::NEG_INFINITY; 3];
        for &(bmin, bmax) in &solid_bounds {
            for k in 0..3 {
                gmin[k] = gmin[k].min(bmin[k]);
                gmax[k] = gmax[k].max(bmax[k]);
            }
        }
        if !gmin[0].is_finite() {
            gmin = [0.0; 3];
            gmax = [0.0; 3];
        }

        let untessellated_faces: usize = solid_untessellated.iter().sum();
        let faceted_warning = solid_faceted_warnings.iter().find_map(|w| w.clone());

        let mut face_meshes = Vec::new();
        let mut face_types: BTreeMap<String, usize> = BTreeMap::new();
        let mut face_type_areas: BTreeMap<String, f64> = BTreeMap::new();
        let mut analytic_area = 0.0;
        for fm in &self.face_meshes {
            if fm.solid_idx >= start && fm.solid_idx < end {
                let mut nfm = fm.clone();
                nfm.solid_idx -= start;
                *face_types.entry(nfm.stype.clone()).or_insert(0) += 1;
                *face_type_areas.entry(nfm.stype.clone()).or_insert(0.0) += nfm.area_mm2;
                if is_analytic_kind(&nfm.stype) {
                    analytic_area += nfm.area_mm2;
                }
                face_meshes.push(nfm);
            }
        }
        let analytic_area_fraction = if total_area > 0.0 { (analytic_area / total_area).min(1.0) } else { 0.0 };

        fn slice_feats<T: Clone>(items: &[T], start: usize, end: usize, mut get: impl FnMut(&T) -> usize, mut set: impl FnMut(&mut T, usize)) -> Vec<T> {
            items
                .iter()
                .filter_map(|f| {
                    let sid = get(f);
                    if sid >= start && sid < end {
                        let mut nf = f.clone();
                        set(&mut nf, sid - start);
                        Some(nf)
                    } else {
                        None
                    }
                })
                .collect()
        }
        let cylinders = slice_feats(&self.features.cylinders, start, end, |f| f.solid_idx, |f, i| f.solid_idx = i);
        let planes = slice_feats(&self.features.planes, start, end, |f| f.solid_idx, |f, i| f.solid_idx = i);
        let cones = slice_feats(&self.features.cones, start, end, |f| f.solid_idx, |f, i| f.solid_idx = i);
        let spheres = slice_feats(&self.features.spheres, start, end, |f| f.solid_idx, |f, i| f.solid_idx = i);
        let tori = slice_feats(&self.features.tori, start, end, |f| f.solid_idx, |f, i| f.solid_idx = i);

        LoadedStep {
            path: self.path.clone(),
            sha256: self.sha256.clone(),
            declared_unit: self.declared_unit.clone(),
            valid,
            all_closed,
            orphan_shells: self.orphan_shells,
            max_brep_tol_mm: max_tol,
            volume_mm3: total_vol,
            area_mm2: round4(total_area),
            bounds_min_mm: [round4(gmin[0]), round4(gmin[1]), round4(gmin[2])],
            bounds_max_mm: [round4(gmax[0]), round4(gmax[1]), round4(gmax[2])],
            face_types,
            face_type_areas_mm2: face_type_areas.into_iter().map(|(k, v)| (k, round4(v))).collect(),
            analytic_area_fraction: round6(analytic_area_fraction),
            untessellated_faces,
            faceted_warning,
            solid_summaries,
            features: FeatureInventory { cylinders, planes, cones, spheres, tori },
            assembly_tree: Vec::new(),
            pmi: self.pmi.clone(),
            bodies,
            face_meshes,
            read_failures: self.read_failures.clone(),
            solid_volumes,
            solid_areas,
            solid_analytic_areas,
            solid_bounds,
            solid_tols,
            solid_untessellated,
            solid_faceted_warnings,
        }
    }
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

/// Decode ISO-10303-21 STEP bytes as UTF-8, falling back cleanly to ISO-8859-1 (Latin-1)
/// so real vendor CAD files containing `Ø`, `±`, or European author names never crash on read.
pub fn decode_step_bytes(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(err) => err.into_bytes().into_iter().map(|b| b as char).collect(),
    }
}

fn find_ascii_icase(haystack: &[u8], needle_upper: &[u8]) -> Option<usize> {
    if needle_upper.is_empty() || needle_upper.len() > haystack.len() {
        return None;
    }
    let first = needle_upper[0];
    let limit = haystack.len() - needle_upper.len();
    let mut i = 0;
    while i <= limit {
        if haystack[i].to_ascii_uppercase() == first && haystack[i..i + needle_upper.len()].iter().zip(needle_upper.iter()).all(|(h, n)| h.to_ascii_uppercase() == *n) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn contains_ascii_icase(haystack: &[u8], needle_upper: &[u8]) -> bool {
    find_ascii_icase(haystack, needle_upper).is_some()
}

pub fn detect_step_units(text: &str) -> String {
    let bytes = text.as_bytes();
    let data_start = find_ascii_icase(bytes, b"DATA;").unwrap_or(0);
    let body = &bytes[data_start..];

    // Check CONVERSION_BASED_UNIT statements first (e.g. 'INCH', 'FOOT').
    let mut pos = 0;
    while let Some(rel) = find_ascii_icase(&body[pos..], b"CONVERSION_BASED_UNIT") {
        let start = pos + rel;
        let end = body[start..].iter().position(|&b| b == b';').map(|e| start + e).unwrap_or(body.len());
        let stmt = &body[start..end];
        if contains_ascii_icase(stmt, b"'INCH'") {
            return "in (converted to mm by SolidCore)".into();
        }
        if contains_ascii_icase(stmt, b"'FOOT'") {
            return "ft (converted to mm by SolidCore)".into();
        }
        pos = end.saturating_add(1).min(body.len());
    }

    // Check SI_UNIT statements scoped to each entity record.
    let mut pos = 0;
    let mut saw_metre_unprefixed = false;
    while let Some(rel) = find_ascii_icase(&body[pos..], b"SI_UNIT") {
        let start = pos + rel;
        let end = body[start..].iter().position(|&b| b == b';').map(|e| start + e).unwrap_or(body.len());
        let stmt = &body[start..end];
        if contains_ascii_icase(stmt, b".METRE.") {
            if contains_ascii_icase(stmt, b".MILLI.") {
                return "mm".into();
            }
            if contains_ascii_icase(stmt, b".CENTI.") {
                return "cm (converted to mm by SolidCore)".into();
            }
            if contains_ascii_icase(stmt, b".MICRO.") {
                return "um (converted to mm by SolidCore)".into();
            }
            if stmt.contains(&b'$') {
                saw_metre_unprefixed = true;
            }
        }
        pos = end.saturating_add(1).min(body.len());
    }
    if saw_metre_unprefixed {
        return "m (converted to mm by SolidCore)".into();
    }
    "unspecified (assumed mm by SolidCore)".into()
}

/// True when the STEP header names Open CASCADE as the writer (`FILE_DESCRIPTION` /
/// `FILE_NAME` carry "Open CASCADE"). OCCT writes scaled `CARTESIAN_TRANSFORMATION_OPERATOR_3D`s
/// in its own convention (see [`eval_operator`]).
pub fn is_occt_step_header(text: &str) -> bool {
    let bytes = text.as_bytes();
    let header_end = find_ascii_icase(bytes, b"DATA;").unwrap_or(bytes.len().min(8192));
    contains_ascii_icase(&bytes[..header_end], b"OPEN CASCADE")
}
