//! Phase 1 (main thread): STEP structural gate, buried-solid filter, surface/sign/interface
//! probe collection, and Phase-1 batch packing.

use std::path::PathBuf;

use solidcore_ops::measure::PointClass;

use crate::bvh::TriBvh;
use crate::frames::{CylWall, FrameProbePlan, collect_mounting_frame_probes};
use crate::math::{add3, cross3, norm3, normalize3, scale3, sub3};
use crate::step_io::{ClosestPool, CylinderFeature, LoadedStep, PlacedSolid, PlanarFaceOracle, PlaneFeature};

use super::VerifyOptions;
use super::refine::bore_ray_inset;
use super::sampling::{Bx, Rng, sample_step_edges, sample_step_faces};

pub(super) struct CylSpec<'a> {
    pub(super) cyl: &'a CylinderFeature,
    pub(super) inner_start: usize,
    /// Four (foot on the axis, unit radial direction) stations where the STEP has this wall,
    /// one per quarter turn ([`CylWall::stations`]); a quarter without one is read from the
    /// cylinder's centre along its middle.
    pub(super) rays: [([f64; 3], [f64; 3]); 4],
}

/// How far from the axis of a bore of radius `r` its rays may start. A seal gap can be narrower than the usual
/// inset: toward the wall, down to the air test's resolution, before the axis.
pub(super) fn ray_starts(r: f64) -> impl Iterator<Item = f64> {
    std::iter::successors(Some(bore_ray_inset(r)), |d| Some(d * 0.5)).take_while(|d| *d > 1e-4).map(move |d| r - d).chain([0.0])
}

impl CylSpec<'_> {
    pub(super) fn ray_starts(&self) -> impl Iterator<Item = f64> {
        ray_starts(self.cyl.radius_mm)
    }

    /// The point `rr` from the axis along each ray.
    pub(super) fn at(&self, rr: f64) -> impl Iterator<Item = [f64; 3]> + '_ {
        self.rays.iter().map(move |&(foot, d)| add3(foot, scale3(d, rr)))
    }
}

pub(super) struct PreparedItem<'a> {
    pub(super) step: &'a LoadedStep,
    pub(super) opts: VerifyOptions,
    pub(super) item_dir: PathBuf,
    pub(super) rng: Rng,
    pub(super) reasons: Vec<String>,
    pub(super) buried_solids: Vec<usize>,
    pub(super) s_pts: Vec<[f64; 3]>,
    pub(super) s_nrms: Vec<[f64; 3]>,
    pub(super) s_sids: Vec<usize>,
    pub(super) s_fids: Vec<usize>,
    pub(super) sign_probes: Vec<[f64; 3]>,
    pub(super) sign_expected_inside: Vec<bool>,
    pub(super) cyl_specs: Vec<CylSpec<'a>>,
    pub(super) major_planes: Vec<&'a PlaneFeature>,
    pub(super) frame_plan: FrameProbePlan,
    pub(super) s2i_end: usize,
    pub(super) sign_start: usize,
    pub(super) sign_end: usize,
    pub(super) cyl_wall_start: usize,
    pub(super) plane_start: usize,
    pub(super) frame_start: usize,
    pub(super) frame_end: usize,
    pub(super) auto_res: f64,
    /// How many of `s_pts` are along faces' boundaries (`sample_step_edges`), and how far apart.
    pub(super) edge_samples: (usize, f64),
    /// Gate 2C, where Ink's mesh may miss features (`unresolved_probes`): its region boxes, its
    /// samples (the last of `s_pts`, from the first index) and their spacing.
    pub(super) unresolved: Option<UnresolvedProbes>,
}

/// STEP->Ink samples on the STEP's faces within the boxes where Ink's mesh may miss features
/// (`ink mesh`'s `unresolved.regions`, grown by a mesh cell): Ink's surface is not sampled there,
/// so a feature of Ink's the mesh left out (a hole under its resolution through a face) is seen
/// from the STEP's side, more than the tolerance inside its mouth.
#[derive(Clone)]
pub(super) struct UnresolvedProbes {
    pub(super) boxes: Vec<Bx>,
    /// Where those that read Ink off the STEP by more than the readback chord start in `s_pts`:
    /// they are refined (put on their exact faces) and scored as every STEP sample is.
    pub(super) start: usize,
    pub(super) spacing: f64,
    /// How near a sample every point of the faces read is, where all are planes
    /// (`sample_step_faces_in`).
    pub(super) reach: Option<f64>,
    /// Every piece of the faces in the boxes was read (`FacesRead::whole`): the sampling's caps
    /// were not met.
    pub(super) whole: bool,
    /// The rest, read within the chord, and the most any of them read.
    pub(super) read: Vec<[f64; 3]>,
    pub(super) read_max: f64,
    /// For each sample that reads within the tolerance, a point within the tolerance of it in
    /// Ink's material or on its surface (`refine::shown`: by the field's sign, or a reading no
    /// field has across a mouth).
    pub(super) material: Vec<[f64; 3]>,
    /// The samples that read within the tolerance with no such point found: in air all about,
    /// read near by a field that is no distance (a hole the STEP lacks, cut by one).
    pub(super) unproven: Vec<[f64; 3]>,
}

pub(super) struct Wave1In {
    pub(super) opts: VerifyOptions,
    pub(super) item_dir: PathBuf,
    pub(super) step_volume_mm3: f64,
    pub(super) diag: f64,
    pub(super) auto_res: f64,
    pub(super) batch_pts: Vec<[f64; 3]>,
    pub(super) all_step_tris: Vec<[[f64; 3]; 3]>,
}

pub(super) fn prepare_item<'a>(step: &'a LoadedStep, opts: &VerifyOptions, item_dir: PathBuf, pool: &ClosestPool) -> (PreparedItem<'a>, Wave1In) {
    let mut rng = Rng::new(opts.seed);
    let mut reasons: Vec<String> = Vec::new();

    // Gate 1: Structural & Analyticity
    if !step.valid {
        reasons.push("Structural: SolidCore geometry validity check failed".into());
    }
    if !step.all_closed {
        reasons.push("Structural: one or more STEP solids are not closed".into());
    }
    if step.orphan_shells > 0 {
        reasons.push(format!("Structural: {} orphan open shell(s) / surface model(s)", step.orphan_shells));
    }
    if !opts.allow_untessellated && step.untessellated_faces > 0 {
        reasons.push(format!("Structural: {} untessellated face(s)", step.untessellated_faces));
    }
    if opts.require_analytic {
        if let Some(warn) = &step.faceted_warning {
            reasons.push(format!("Analytic fidelity: {warn}"));
        }
        // Smooth is not enough: a B-spline, revolution or any other support is not one of the
        // five elementary surfaces, however well it fits.
        let other: Vec<String> = step.face_types.iter().filter(|(k, n)| **n > 0 && !crate::step_io::is_analytic_kind(k)).map(|(k, n)| format!("{n} {k}")).collect();
        if !other.is_empty() {
            reasons.push(format!("Analytic fidelity: non-elementary face(s) {} (only plane, cylinder, cone, sphere and torus are analytic)", other.join(", ")));
        }
    }

    // Gate 2A: STEP -> Ink stratified surface sampling, and samples along every face's boundary
    // (each B-rep edge), where a feature Ink has along an edge the STEP lacks reads farthest off.
    let (mut s_pts, mut s_nrms, mut s_sids, mut s_fids) = sample_step_faces(step, opts.samples, opts.per_face_min, &mut rng);
    if s_pts.is_empty() {
        reasons.push("STEP->Ink: 0 surface samples produced from STEP model".into());
    }
    let n_area = s_pts.len();
    let ((e_pts, e_nrms, e_sids, e_fids), edge_spacing) = sample_step_edges(step, edge_samples(opts), 0.2 * opts.tol_mm);
    s_pts.extend(e_pts);
    s_nrms.extend(e_nrms);
    s_sids.extend(e_sids);
    s_fids.extend(e_fids);
    let mut is_edge: Vec<bool> = (0..s_pts.len()).map(|i| i >= n_area).collect();

    // Filter internal buried faces on multi-solid STEPs and reject completely buried solids!
    let mut buried_solids: Vec<usize> = Vec::new();
    if step.bodies.len() > 1 {
        let mut exposed_per_solid = vec![0usize; step.bodies.len()];
        let mut total_per_solid = vec![0usize; step.bodies.len()];
        let keep = exposed(step, &s_pts, &s_nrms, &s_sids, opts.tol_mm);
        for i in 0..s_pts.len() {
            total_per_solid[s_sids[i]] += 1;
            if keep[i] {
                exposed_per_solid[s_sids[i]] += 1;
            }
        }
        for sid in 0..step.bodies.len() {
            if total_per_solid[sid] > 0 && exposed_per_solid[sid] == 0 {
                buried_solids.push(sid);
            }
        }
        if !buried_solids.is_empty() {
            reasons.push(format!("Structural: buried interior solid(s) detected: {buried_solids:?}"));
        }
        keep_where(&mut s_pts, &keep);
        keep_where(&mut s_nrms, &keep);
        keep_where(&mut s_sids, &keep);
        keep_where(&mut s_fids, &keep);
        keep_where(&mut is_edge, &keep);
    }
    let edge_count = is_edge.iter().filter(|e| **e).count();

    // Inside/outside sign probes
    // Read off the faces' areas only: an edge sample's normal is one face's of two.
    let area_idx: Vec<usize> = (0..s_pts.len()).filter(|&i| !is_edge[i]).collect();
    let sign_n = area_idx.len().min(120);
    let mut sign_probes = Vec::with_capacity(sign_n * 2);
    let mut sign_expected_inside = Vec::with_capacity(sign_n * 2);
    let sign_eps = (opts.tol_mm * 2.0).max(0.05);
    let stride = (area_idx.len() / sign_n.max(1)).max(1);
    let picked: Vec<usize> = area_idx.iter().copied().step_by(stride).take(sign_n).collect();
    let at = |i: usize, d: f64| {
        let (p, n) = (s_pts[i], s_nrms[i]);
        [p[0] + d * n[0], p[1] + d * n[1], p[2] + d * n[2]]
    };
    // Each solid classifies only probes near its AABB (points outside its box are guaranteed Outside).
    let both: Vec<[f64; 3]> = picked.iter().flat_map(|&i| [at(i, -sign_eps), at(i, sign_eps)]).collect();
    let mut any_in = vec![false; both.len()];
    let mut all_out = vec![true; both.len()];
    let mut both_by_x: Vec<(f64, usize)> = (0..both.len()).map(|j| (both[j][0], j)).collect();
    both_by_x.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    for (sid, b) in step.bodies.iter().enumerate() {
        let (blo, bhi) = step.solid_bounds[sid];
        let start = both_by_x.partition_point(|&(x, _)| x < blo[0] - 1e-3);
        let end = both_by_x.partition_point(|&(x, _)| x <= bhi[0] + 1e-3);
        let near_idx: Vec<usize> = both_by_x[start..end]
            .iter()
            .map(|&(_, j)| j)
            .filter(|&j| {
                let p = both[j];
                p[1] >= blo[1] - 1e-3 && p[1] <= bhi[1] + 1e-3 && p[2] >= blo[2] - 1e-3 && p[2] <= bhi[2] + 1e-3
            })
            .collect();
        if near_idx.is_empty() {
            continue;
        }
        let near_pts: Vec<[f64; 3]> = near_idx.iter().map(|&j| both[j]).collect();
        for (&j, c) in near_idx.iter().zip(b.classify_points(&near_pts)) {
            if c == Some(PointClass::Inside) {
                any_in[j] = true;
            }
            if c != Some(PointClass::Outside) {
                all_out[j] = false;
            }
        }
    }
    for k in 0..picked.len() {
        let (p_in, p_out) = (both[2 * k], both[2 * k + 1]);
        if any_in[2 * k] {
            sign_probes.push(p_in);
            sign_expected_inside.push(true);
        }
        if all_out[2 * k + 1] {
            sign_probes.push(p_out);
            sign_expected_inside.push(false);
        }
    }

    // Gate 5 cylinder specs (batched centers + walls)
    let mut cyl_specs: Vec<CylSpec<'_>> = Vec::new();
    for cyl in &step.features.cylinders {
        if cyl.angular_span_deg < 340.0 || cyl.length_mm < 0.2 {
            continue;
        }
        let ax = cyl.axis;
        let up = if ax[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let u = normalize3(cross3(up, ax));
        let wall = CylWall {
            solid_idx: cyl.solid_idx,
            start: add3(cyl.axis_origin_mm, scale3(ax, cyl.axial_span_mm[0])),
            depth: ax,
            len: cyl.length_mm,
            r: cyl.radius_mm,
            bore: cyl.kind == "bore",
            u,
            v: normalize3(cross3(ax, u)),
        };
        let stations = wall.stations(step, 4, 1);
        let rays = std::array::from_fn(|k| stations[k].unwrap_or((cyl.center_mm, wall.sector_dir(k, 4))));
        cyl_specs.push(CylSpec { cyl, rays, inner_start: 0 });
    }

    // Gate 5 planar mounting faces (top 16 with area >= 10 mm^2 whose centroid lies on the STEP face)
    let mut major_planes_all: Vec<&PlaneFeature> = step.features.planes.iter().filter(|pl| pl.area_mm2 >= 10.0).collect();
    major_planes_all.sort_by(|a, b| b.area_mm2.total_cmp(&a.area_mm2));
    major_planes_all.truncate(16);
    let mut major_planes: Vec<&PlaneFeature> = Vec::with_capacity(major_planes_all.len());
    let on_solid: Vec<(&PlaneFeature, Option<usize>)> = major_planes_all.into_iter().map(|pl| (pl, (pl.solid_idx < step.bodies.len()).then_some(pl.solid_idx))).collect();
    // Each face is read at its probe, on its own face (not a neighbour's: a bent face's
    // centroid can lie on the face it meets at a shallow angle). For planar faces whose probe is
    // strictly inside the tessellation (> 0.15 mm from every rim edge), the exact planar oracle
    // proves dist == 0 directly without triggering SMLib's O(E²) boundary search on multi-thousand
    // edge belt faces.
    let plane_tol = opts.tol_mm.min(0.05);
    let mut needs_closest: Vec<(usize, usize, usize)> = Vec::new();
    let mut plane_accepted = vec![false; on_solid.len()];
    for (idx, &(pl, sid_opt)) in on_solid.iter().enumerate() {
        let Some(sid) = sid_opt else {
            plane_accepted[idx] = true;
            continue;
        };
        let fm = step.face_meshes.iter().find(|m| m.solid_idx == sid && m.face_idx == pl.face_idx);
        if let Some((_, dist)) = fm.and_then(PlanarFaceOracle::from_mesh).and_then(|o| o.project_interior(pl.probe_mm, 0.15))
            && dist <= plane_tol
        {
            plane_accepted[idx] = true;
        } else {
            needs_closest.push((idx, sid, pl.face_idx));
        }
    }
    if !needs_closest.is_empty() {
        let own_faces: Vec<[usize; 1]> = needs_closest.iter().map(|&(_, _, fi)| [fi]).collect();
        let queries: Vec<(&PlacedSolid, &[usize], [f64; 3])> =
            needs_closest.iter().zip(&own_faces).map(|(&(idx, sid, _), f)| (&step.bodies[sid], f.as_slice(), on_solid[idx].0.probe_mm)).collect();
        for (&(idx, ..), res) in needs_closest.iter().zip(pool.closest(&queries)) {
            let closest = res.ok().flatten();
            if closest.is_none_or(|(_, dist)| dist <= plane_tol) {
                plane_accepted[idx] = true;
            }
        }
    }
    for ((pl, _), accepted) in on_solid.into_iter().zip(plane_accepted) {
        if accepted {
            major_planes.push(pl);
        }
    }

    // Mounting frame probes
    let frame_plan = collect_mounting_frame_probes(step, opts.tol_mm);

    // Pack all Phase-1 probes into a SINGLE `ink_eval` batch per item!
    let total_batch = s_pts.len() + sign_probes.len() + cyl_specs.len() * 12 + 3 * major_planes.len() + frame_plan.probes.len();
    let mut batch_pts = Vec::with_capacity(total_batch);
    batch_pts.extend_from_slice(&s_pts);
    let s2i_end = batch_pts.len();
    let sign_start = batch_pts.len();
    batch_pts.extend_from_slice(&sign_probes);
    let sign_end = batch_pts.len();

    let cyl_wall_start = batch_pts.len();
    for cs in &cyl_specs {
        batch_pts.extend(cs.at(cs.cyl.radius_mm));
    }
    // Just inside each bore's wall: rays start there when it is air, so a bore seen past
    // other material from its axis (a bearing's shield recess beyond its inner ring) is
    // measured at its own wall.
    for cs in cyl_specs.iter_mut().filter(|c| c.cyl.kind == "bore") {
        cs.inner_start = batch_pts.len();
        for r in cs.ray_starts() {
            batch_pts.extend(cs.at(r));
        }
    }
    let plane_start = batch_pts.len();
    for pl in &major_planes {
        batch_pts.extend(crate::frames::plane_probes(pl.probe_mm, pl.normal, opts.tol_mm));
    }
    let frame_start = batch_pts.len();
    batch_pts.extend_from_slice(&frame_plan.probes);
    let frame_end = batch_pts.len();

    let diag = step_diag(step);
    let auto_res = mesh_res(opts, diag);
    let all_step_tris: Vec<[[f64; 3]; 3]> = step.face_meshes.iter().flat_map(|fm| fm.tris.iter().copied()).collect();

    let w1_in = Wave1In { opts: opts.clone(), item_dir: item_dir.clone(), step_volume_mm3: step.volume_mm3, diag, auto_res, batch_pts, all_step_tris };
    let item = PreparedItem {
        step,
        opts: opts.clone(),
        item_dir,
        rng,
        reasons,
        buried_solids,
        s_pts,
        s_nrms,
        s_sids,
        s_fids,
        sign_probes,
        sign_expected_inside,
        cyl_specs,
        major_planes,
        frame_plan,
        s2i_end,
        sign_start,
        sign_end,
        cyl_wall_start,
        plane_start,
        frame_start,
        frame_end,
        auto_res,
        edge_samples: (edge_count, edge_spacing),
        unresolved: None,
    };
    (item, w1_in)
}

/// The STEP box's diagonal (mm), at least 1.
pub(super) fn step_diag(step: &LoadedStep) -> f64 {
    norm3(sub3(step.bounds_max_mm, step.bounds_min_mm)).max(1.0)
}

/// The resolution Ink's mesh is asked for: `--mesh-res`, else a 120th of the diagonal.
pub(super) fn mesh_res(opts: &VerifyOptions, diag: f64) -> f64 {
    opts.mesh_res_mm.unwrap_or_else(|| (diag / 120.0).clamp(0.15, 2.0))
}

/// `v` without the items `keep` does not keep (one flag an item).
pub(super) fn keep_where<T>(v: &mut Vec<T>, keep: &[bool]) {
    let mut flags = keep.iter();
    v.retain(|_| flags.next().copied().unwrap_or(false));
}

/// How many samples go along the STEP's faces' boundaries (`sample_step_edges`): half as many
/// as on their areas.
pub(super) fn edge_samples(opts: &VerifyOptions) -> usize {
    opts.samples / 2
}

/// Three times the most a STEP read for verification is meshed off its faces
/// (`readback_chord`, at most 0.01 mm).
const CLEAR_OF_MESH: f64 = 0.03;

/// Which STEP samples (`pts` on solids `sids`, faces facing `nrms`) are exposed: on a
/// multi-solid STEP, a sample is buried where another solid holds both its probe (`tol_mm / 2`
/// off its face, 0.01 to 0.05 mm) and a point 1 um off its face. Each other solid classifies all
/// the probes near it at once, then the 1 um points of those it holds. X-sort once and
/// binary-search per solid so multi-thousand solid assemblies (e.g. 1,276 mounting-tape stems)
/// avoid O(N_solids * N_pts) scans.
pub(super) fn exposed(step: &LoadedStep, pts: &[[f64; 3]], nrms: &[[f64; 3]], sids: &[usize], tol_mm: f64) -> Vec<bool> {
    let mut keep = vec![true; pts.len()];
    if step.bodies.len() <= 1 {
        return keep;
    }
    let probe_off = (tol_mm * 0.5).clamp(0.01, 0.05);
    let off = |i: usize, d: f64| {
        let (p, n) = (pts[i], nrms[i]);
        [p[0] + d * n[0], p[1] + d * n[1], p[2] + d * n[2]]
    };
    let off_pts: Vec<[f64; 3]> = (0..pts.len()).map(|i| off(i, probe_off)).collect();
    let mut by_x: Vec<(f64, usize)> = (0..pts.len()).map(|i| (off_pts[i][0], i)).collect();
    by_x.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    for (other_sid, other_solid) in step.bodies.iter().enumerate() {
        let ss = &step.solid_summaries[other_sid];
        let lo_x = ss.bounds_min_mm[0] - 0.1;
        let hi_x = ss.bounds_max_mm[0] + 0.1;
        let start = by_x.partition_point(|&(x, _)| x < lo_x);
        let end = by_x.partition_point(|&(x, _)| x <= hi_x);
        let idx: Vec<usize> = by_x[start..end]
            .iter()
            .map(|&(_, i)| i)
            .filter(|&i| {
                let q = off_pts[i];
                keep[i]
                    && sids[i] != other_sid
                    && q[1] >= ss.bounds_min_mm[1] - 0.1
                    && q[1] <= ss.bounds_max_mm[1] + 0.1
                    && q[2] >= ss.bounds_min_mm[2] - 0.1
                    && q[2] <= ss.bounds_max_mm[2] + 0.1
            })
            .collect();
        // Clear of the other solid by its mesh, and off that by more than any mesh stands from its
        // face (`CLEAR_OF_MESH`): outside. Inside, or near, is classified on the exact faces.
        let mesh = (idx.len() > 64 && step.solid_untessellated.get(other_sid) == Some(&0))
            .then(|| TriBvh::build(step.face_meshes.iter().filter(|m| m.solid_idx == other_sid).flat_map(|m| m.tris.iter().copied()).collect()));
        let idx: Vec<usize> = match &mesh {
            Some(m) => idx.into_iter().filter(|&i| m.point_inside(off_pts[i]) || m.min_dist(off_pts[i]) <= CLEAR_OF_MESH).collect(),
            None => idx,
        };
        if idx.is_empty() {
            continue;
        }
        let probes: Vec<[f64; 3]> = idx.iter().map(|&i| off_pts[i]).collect();
        let inside: Vec<usize> = idx.iter().zip(other_solid.classify_points(&probes)).filter(|(_, c)| *c == Some(PointClass::Inside)).map(|(&i, _)| i).collect();
        if inside.is_empty() {
            continue;
        }
        let tiny: Vec<[f64; 3]> = inside.iter().map(|&i| off(i, 1e-3)).collect();
        for (&i, c) in inside.iter().zip(other_solid.classify_points(&tiny)) {
            if c == Some(PointClass::Inside) {
                keep[i] = false;
            }
        }
    }
    keep
}
