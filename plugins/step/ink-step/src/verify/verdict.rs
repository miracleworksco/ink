//! Phase 5 (main thread): exact i2s B-rep refinement, Gates 2–5 evaluation, and JSON verdict.

use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};

use crate::brep_ops::{Mat4, apply_dir, apply_point};
use crate::bvh::TriBvh;
use crate::frames::{FrameProbePlan, PLANE_PROBES, score_mounting_frame_probes};
use crate::ink_cli::{InkBoundsInfo, InkCtx, ink_eval};
use crate::math::{add3, dot3, norm3, normalize3, round2, round3, round4, round5, round6, scale3, sub3};
use crate::step_io::{ClosestPool, LoadedStep, PlacedSolid, PlanarFaceOracle, StepReadError};

use super::VerifyOptions;
use super::prepare::{PreparedItem, ray_starts};
use super::refine::{RayAndProjOut, S2iEval, Wave1Out, Wave2In, bore_ray_inset, run_wave2_rays_and_proj, wall_touches_ray};
use super::sampling::{Bx, Rng, bbox_face_points, build_grid_rays, dist_stats, sample_step_faces, sample_triangles};

#[derive(Clone)]
pub(super) struct WitnessCyl {
    pub(super) kind: String,
    pub(super) diameter_mm: f64,
    pub(super) radius_mm: f64,
    pub(super) center_mm: [f64; 3],
    pub(super) axis: [f64; 3],
    pub(super) wall_pts: [[f64; 3]; 4],
    /// Where a bore's wall is read from (`CylSpec::rays`).
    pub(super) rays: [([f64; 3], [f64; 3]); 4],
}

#[derive(Clone)]
pub(super) struct WitnessPlane {
    pub(super) area_mm2: f64,
    pub(super) centroid_mm: [f64; 3],
    pub(super) probe_mm: [f64; 3],
    pub(super) normal: [f64; 3],
    pub(super) probes: [[f64; 3]; PLANE_PROBES],
}

/// Verified geometric witness captured from a canonical instance `A` that passed all 5 gates.
/// It holds only what the STEP solid says (where its faces, edges, bores, planes and frames are to be read), rigidly
/// transformed to a prototype-sharing replica `B`. Everything asked of Ink is asked of `Ink(target_B)`, as
/// `score_item` asks it, with the full pipeline on any discrepancy.
#[derive(Clone)]
pub(super) struct ProtoWitness {
    pub(super) s_pts: Vec<[f64; 3]>,
    /// Which of `s_pts` are on the STEP's exact faces, not its tessellation.
    pub(super) s_exact: Vec<bool>,
    pub(super) s2i_had_sign_changes: bool,
    pub(super) sign_probes: Vec<[f64; 3]>,
    pub(super) sign_expected_inside: Vec<bool>,
    pub(super) buried_solids: Vec<usize>,
    pub(super) cyls: Vec<WitnessCyl>,
    pub(super) planes: Vec<WitnessPlane>,
    pub(super) frame_plan: FrameProbePlan,
    /// Where the canonical's Ink mesh may miss features (`InkMesh::unresolved`, grown by a cell), whose STEP faces
    /// `s_pts` read densely (Gate 2C).
    pub(super) unresolved: Vec<Bx>,
    /// Which of `s_pts` are along the STEP's edges (from, to) and how far apart.
    pub(super) edges: (usize, usize, f64),
    /// Where Gate 2C's samples that read off start in `s_pts`, their spacing and how many boxes
    /// they read.
    pub(super) probes: Option<(usize, f64, Option<f64>, usize)>,
    /// Gate 2C's samples that read within the chord, each read again on a replica.
    pub(super) probe_read: Vec<[f64; 3]>,
    /// A point in Ink's material or on its surface by each Gate 2C sample
    /// (`UnresolvedProbes::material`): each must be so on a replica too, its placement's
    /// rounding aside.
    pub(super) probe_material: Vec<[f64; 3]>,
}

/// Exact inverse of a verified proper rigid isometry `M` (`p_B = p_A * M`, row-vector convention).
#[inline]
fn rigid_inverse(m: &Mat4) -> Mat4 {
    let t = [m[3][0], m[3][1], m[3][2]];
    let r0 = [m[0][0], m[1][0], m[2][0]];
    let r1 = [m[0][1], m[1][1], m[2][1]];
    let r2 = [m[0][2], m[1][2], m[2][2]];
    let ti = [-(t[0] * r0[0] + t[1] * r1[0] + t[2] * r2[0]), -(t[0] * r0[1] + t[1] * r1[1] + t[2] * r2[1]), -(t[0] * r0[2] + t[1] * r1[2] + t[2] * r2[2])];
    [[r0[0], r0[1], r0[2], 0.0], [r1[0], r1[1], r1[2], 0.0], [r2[0], r2[1], r2[2], 0.0], [ti[0], ti[1], ti[2], 1.0]]
}

#[inline]
fn aabb_dist(pt: [f64; 3], lo: [f64; 3], hi: [f64; 3]) -> f64 {
    let dx = (lo[0] - pt[0]).max(0.0).max(pt[0] - hi[0]);
    let dy = (lo[1] - pt[1]).max(0.0).max(pt[1] - hi[1]);
    let dz = (lo[2] - pt[2]).max(0.0).max(pt[2] - hi[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Gate 4's probe where `ink bounds` stands farther off the STEP box (`lo..hi`) than the
/// tolerance but holds it: points on the STEP box grown by `tol_mm`, where Ink's field must be
/// outside. `ink bounds` is a conservative proof: on fields that only bound the distance past
/// some rim (sweeps), it can stand a few cells off the shape.
pub(super) fn bbox_probe(lo: [f64; 3], hi: [f64; 3], b_info: &InkBoundsInfo, tol_mm: f64) -> Option<Vec<[f64; 3]>> {
    let bbox_tol = tol_mm.max(b_info.cell_mm * 1.5);
    let diff = (0..3).map(|k| (lo[k] - b_info.min_mm[k]).abs().max((hi[k] - b_info.max_mm[k]).abs())).fold(0.0f64, f64::max);
    let held = (0..3).all(|k| lo[k] >= b_info.min_mm[k] - bbox_tol && hi[k] <= b_info.max_mm[k] + bbox_tol);
    (!(diff <= bbox_tol) && held).then(|| bbox_face_points(lo, hi, tol_mm, 24))
}

/// Puts each of Ink's samples `i_pts`, `i2s_dists` from the STEP's tessellation, at its distance from the STEP's exact
/// faces where that is wanted (`refinement_indices`; of a fitted part, all).
fn measure_to_step(step: &LoadedStep, opts: &VerifyOptions, i_pts: &[[f64; 3]], i2s_dists: &mut [f64], pool: &ClosestPool) -> Result<(), StepReadError> {
    let refine = if opts.freeform { (0..i_pts.len()).collect() } else { super::refine::refinement_indices(i2s_dists, opts.tol_mm) };
    let total_faces: usize = step.bodies.iter().map(PlacedSolid::n_faces).sum();
    if step.bodies.len() <= 4 && total_faces <= 64 {
        let all_face_idxs: Vec<Vec<usize>> = step.bodies.iter().map(|b| (0..b.n_faces()).collect()).collect();
        let queries: Vec<(&PlacedSolid, &[usize], [f64; 3])> = refine
            .iter()
            .flat_map(|&idx| {
                let pt = i_pts[idx];
                step.bodies.iter().zip(all_face_idxs.iter()).map(move |(solid, fidxs)| (solid, fidxs.as_slice(), pt))
            })
            .collect();
        let found = pool.closest(&queries);
        let n = step.bodies.len();
        for (k, &idx) in refine.iter().enumerate() {
            let exact_best = found[k * n..(k + 1) * n].iter().filter_map(|r| r.as_ref().ok().copied().flatten().map(|(_, d)| d)).fold(f64::INFINITY, f64::min);
            if exact_best.is_finite() {
                i2s_dists[idx] = exact_best;
            } else if opts.freeform {
                return Err(StepReadError::Failed(format!("No STEP boundary projection for Ink sample {idx}")));
            }
        }
    } else {
        // Exact per-body + per-face AABB branch-and-bound pruning for multi-solid or high-face
        // parts (e.g. 1,276 mounting-tape stems or 6,172-face timing belts). Each face's mesh
        // AABB is padded by `FACE_PAD` (> max tessellation chord 0.1 mm) so it strictly encloses
        // the true B-rep face; a self-verifying second pass checks any skipped body/face whose
        // lower bound could beat `exact_best`, guaranteeing identical exact distances.
        const FACE_PAD: f64 = 0.25;
        let n_bodies = step.bodies.len();
        let mut face_bounds: Vec<Vec<([f64; 3], [f64; 3])>> = step.bodies.iter().enumerate().map(|(sid, b)| vec![step.solid_bounds[sid]; b.n_faces()]).collect();
        for fm in &step.face_meshes {
            if fm.tris.is_empty() {
                continue;
            }
            if let Some(slot) = face_bounds.get_mut(fm.solid_idx).and_then(|v| v.get_mut(fm.face_idx)) {
                let mut lo = [f64::INFINITY; 3];
                let mut hi = [f64::NEG_INFINITY; 3];
                for tri in &fm.tris {
                    for v in tri {
                        for c in 0..3 {
                            lo[c] = lo[c].min(v[c]);
                            hi[c] = hi[c].max(v[c]);
                        }
                    }
                }
                if lo[0].is_finite() {
                    *slot = ([lo[0] - FACE_PAD, lo[1] - FACE_PAD, lo[2] - FACE_PAD], [hi[0] + FACE_PAD, hi[1] + FACE_PAD, hi[2] + FACE_PAD]);
                }
            }
        }

        let mut planar_oracles: HashMap<(usize, usize), Option<PlanarFaceOracle>> = HashMap::new();
        let mut face_mesh_idx: HashMap<(usize, usize), usize> = HashMap::new();
        for (mi, fm) in step.face_meshes.iter().enumerate() {
            if fm.stype == "plane" && fm.tris.len() >= 64 {
                face_mesh_idx.insert((fm.solid_idx, fm.face_idx), mi);
            }
        }

        let mut exact_best = vec![f64::INFINITY; refine.len()];
        let mut cutoffs: Vec<f64> = Vec::with_capacity(refine.len());
        let mut pass1_specs: Vec<(usize, usize, Vec<usize>, [f64; 3])> = Vec::new();
        for (k, &idx) in refine.iter().enumerate() {
            let pt = i_pts[idx];
            let mut min_body_box = f64::INFINITY;
            let mut body_d = Vec::with_capacity(n_bodies);
            for &(blo, bhi) in &step.solid_bounds {
                let d = aabb_dist(pt, blo, bhi);
                min_body_box = min_body_box.min(d);
                body_d.push(d);
            }
            let cutoff = if i2s_dists[idx].is_finite() { (i2s_dists[idx] + 0.15).max(min_body_box + 0.05) } else { f64::INFINITY };
            let mut any_added = false;
            for (sid, &bd) in body_d.iter().enumerate() {
                if bd > cutoff {
                    continue;
                }
                let fbs = &face_bounds[sid];
                let mut near_faces: Vec<usize> = Vec::new();
                for fi in 0..fbs.len() {
                    if aabb_dist(pt, fbs[fi].0, fbs[fi].1) > cutoff {
                        continue;
                    }
                    if let Some(&mi) = face_mesh_idx.get(&(sid, fi)) {
                        let oracle = planar_oracles.entry((sid, fi)).or_insert_with(|| PlanarFaceOracle::from_mesh(&step.face_meshes[mi]));
                        if let Some((_, d)) = oracle.as_ref().and_then(|o| o.project_interior(pt, 0.15)) {
                            exact_best[k] = exact_best[k].min(d);
                            any_added = true;
                            continue;
                        }
                    }
                    near_faces.push(fi);
                }
                if !near_faces.is_empty() {
                    any_added = true;
                    pass1_specs.push((k, sid, near_faces, pt));
                }
            }
            if !any_added {
                // Always seed with the nearest body's nearest face so Pass 1 establishes a bound.
                let mut best_sf = (0usize, 0usize, f64::INFINITY);
                for (sid, fbs) in face_bounds.iter().enumerate() {
                    for (fi, &(flo, fhi)) in fbs.iter().enumerate() {
                        let d = aabb_dist(pt, flo, fhi);
                        if d < best_sf.2 {
                            best_sf = (sid, fi, d);
                        }
                    }
                }
                if best_sf.2.is_finite() {
                    pass1_specs.push((k, best_sf.0, vec![best_sf.1], pt));
                }
            }
            cutoffs.push(cutoff);
        }
        let pass1_queries: Vec<(&PlacedSolid, &[usize], [f64; 3])> = pass1_specs.iter().map(|(_, sid, fids, pt)| (&step.bodies[*sid], fids.as_slice(), *pt)).collect();
        for ((k, ..), r) in pass1_specs.iter().zip(pool.closest(&pass1_queries)) {
            if let Ok(Some((_, d))) = r {
                exact_best[*k] = exact_best[*k].min(d);
            }
        }

        // Self-verifying Pass 2: if `exact_best[k]` exceeded `cutoffs[k]`, check every remaining
        // face whose padded AABB lower bound is strictly closer than `exact_best[k]`.
        let mut pass2_specs: Vec<(usize, usize, Vec<usize>, [f64; 3])> = Vec::new();
        for (k, &idx) in refine.iter().enumerate() {
            if exact_best[k] > cutoffs[k] {
                let pt = i_pts[idx];
                let limit = exact_best[k];
                let old_cut = cutoffs[k];
                for (sid, &(blo, bhi)) in step.solid_bounds.iter().enumerate() {
                    let bd = aabb_dist(pt, blo, bhi);
                    if bd >= limit {
                        continue;
                    }
                    let fbs = &face_bounds[sid];
                    let extra_faces: Vec<usize> = (0..fbs.len())
                        .filter(|&fi| {
                            let fd = aabb_dist(pt, fbs[fi].0, fbs[fi].1);
                            fd < limit && (bd > old_cut || fd > old_cut)
                        })
                        .collect();
                    if !extra_faces.is_empty() {
                        pass2_specs.push((k, sid, extra_faces, pt));
                    }
                }
            }
        }
        if !pass2_specs.is_empty() {
            let pass2_queries: Vec<(&PlacedSolid, &[usize], [f64; 3])> = pass2_specs.iter().map(|(_, sid, fids, pt)| (&step.bodies[*sid], fids.as_slice(), *pt)).collect();
            for ((k, ..), r) in pass2_specs.iter().zip(pool.closest(&pass2_queries)) {
                if let Ok(Some((_, d))) = r {
                    exact_best[*k] = exact_best[*k].min(d);
                }
            }
        }
        for (k, &idx) in refine.iter().enumerate() {
            if exact_best[k].is_finite() {
                i2s_dists[idx] = exact_best[k];
            } else if opts.freeform {
                return Err(StepReadError::Failed(format!("No STEP boundary projection for Ink sample {idx}")));
            }
        }
    }
    Ok(())
}

pub(super) fn score_item(
    ctx: &InkCtx,
    ink_path: &Path,
    p: &mut PreparedItem<'_>,
    w1: &Wave1Out,
    w2i: &Wave2In,
    s2i_dists: &mut [f64],
    ray_and_proj: RayAndProjOut,
    pool: &ClosestPool,
    t0: Instant,
    capture_witness: bool,
) -> Result<(Value, Option<ProtoWitness>), StepReadError> {
    let b_info = w1.b_info.as_ref().unwrap();
    let m_info = w1.m_info.as_ref().unwrap();
    let batch_ev = w1.batch_ev.as_ref().unwrap().as_ref();
    let (ray_res, i_pts, i2s_res, (interior_samples, surface_samples), s2i_ev) = ray_and_proj;

    let mut i2s_dists = i2s_res.map_err(StepReadError::Failed)?;
    let ray_hits = match ray_res {
        Ok(h) => Some(h),
        Err(e) => {
            // Only fatal if bore rays were actually requested (matches original behavior where grid_ray errors are ignored)
            if w2i.cyl_ray_indices.iter().any(|s| s.iter().any(Option::is_some)) {
                return Err(StepReadError::Failed(e));
            }
            None
        }
    };

    // Gate 4: Bounding box
    let mut max_bbox_diff = 0.0f64;
    for k in 0..3 {
        max_bbox_diff = max_bbox_diff.max((p.step.bounds_min_mm[k] - b_info.min_mm[k]).abs()).max((p.step.bounds_max_mm[k] - b_info.max_mm[k]).abs());
    }
    let bbox_tol = p.opts.tol_mm.max(b_info.cell_mm * 1.5);
    let mut bbox_ok = max_bbox_diff <= bbox_tol;
    let mut bbox_probe = Value::Null;
    if let Some(probe) = &w2i.bbox_probe {
        // Read in wave 2 (with the first Newton step); here again only where that read failed.
        let values = s2i_ev.bbox.clone().or_else(|| ink_eval(ctx, ink_path, probe, &w2i.item_dir, "bbox_faces", p.opts.target.as_deref(), &p.opts.params).ok().map(|ev| ev.values));
        if let Some(values) = values {
            let min_field = values.iter().copied().fold(f64::INFINITY, f64::min);
            bbox_ok = values.len() == probe.len() && min_field > 0.0;
            bbox_probe = json!({
                "ink_bounds_conservative_by_mm": round6(max_bbox_diff),
                "face_points": probe.len(),
                "min_ink_field_mm": round6(min_field),
                "passed": bbox_ok,
            });
        }
    }
    if !bbox_ok {
        p.reasons.push(format!("Bounding box differs by {:.4} mm (tol {:.4} mm)", max_bbox_diff, bbox_tol));
    }

    // Gate 3: Volume balance
    if m_info.failed() {
        p.reasons.push(m_info.reason());
    }

    // Gate 2A: STEP -> Ink + exact projection overwrite
    let S2iEval { refine: s2i_ref_ev, sides: s2i_sides, bracket: s2i_bracket, .. } = s2i_ev;
    let freeform_bracket = p.opts.freeform.then(|| boundary_witnesses(ctx, ink_path, p, &w2i.item_dir, s2i_bracket)).transpose()?;
    if let Some(ref_ev) = s2i_ref_ev {
        for (orig_i, sd) in w2i.s2i_refine_orig_idx.iter().copied().zip(ref_ev.signed_dists) {
            s2i_dists[orig_i] = sd.abs();
        }
    }
    let mut s2i_sign_changes = 0usize;
    if let Some(vs) = s2i_sides {
        for (k, &idx) in w2i.s2i_sides_idx.iter().enumerate() {
            if (vs[2 * k] > 0.0) != (vs[2 * k + 1] > 0.0) && s2i_dists[idx] > 2e-3 {
                s2i_dists[idx] = 2e-3;
                s2i_sign_changes += 1;
            }
        }
    }
    for &(i, d) in &w2i.ray_cleared {
        s2i_dists[i] = s2i_dists[i].min(d);
    }
    let (s2i_max, s2i_p99, s2i_rms, s2i_worst_pt) = if p.s_pts.is_empty() { (f64::INFINITY, f64::INFINITY, f64::INFINITY, [0.0; 3]) } else { dist_stats(s2i_dists, &p.s_pts) };
    // Where the samples along the STEP's edges and on its faces where Ink's mesh may miss
    // features are (`s_pts`: the faces' areas, then their edges, then Gate 2C's).
    let probed = p.unresolved.as_ref().map_or(p.s_pts.len(), |u| u.start);
    let edges = probed.saturating_sub(p.edge_samples.0)..probed;
    if s2i_max > p.opts.tol_mm {
        let worst = (0..s2i_dists.len()).max_by(|&a, &b| s2i_dists[a].total_cmp(&s2i_dists[b])).unwrap_or(0);
        let why = if worst >= probed {
            format!(
                ", on a STEP face where Ink's mesh at res {} mm may miss features: Ink has a feature there the STEP lacks (a hole, slot or pocket under the mesh's resolution)",
                round4(p.auto_res)
            )
        } else if edges.contains(&worst) {
            " beside a STEP edge: Ink has a feature along it the STEP lacks (a chamfer, round or step)".to_string()
        } else {
            String::new()
        };
        p.reasons.push(format!(
            "STEP->Ink max distance {:.4} mm exceeds tol {:.4} mm at [{:.4}, {:.4}, {:.4}]{why}",
            s2i_max, p.opts.tol_mm, s2i_worst_pt[0], s2i_worst_pt[1], s2i_worst_pt[2]
        ));
    }
    if let Some(u) = p.unresolved.as_ref().filter(|u| !u.whole) {
        p.reasons.push(format!(
            "The STEP's faces where Ink's mesh at res {} mm may miss features were read only in part: sampling stopped at its cap of {} samples (more fragments of faces than that, or slivers), so a feature of Ink's the STEP lacks there may be unread. Raise --samples past an eighth of that",
            round4(p.auto_res),
            p.s_pts.len() - u.start + u.read.len()
        ));
    }
    if let Some(at) = p.unresolved.as_ref().and_then(|u| u.unproven.first()) {
        let n = p.unresolved.as_ref().map_or(0, |u| u.unproven.len());
        p.reasons.push(format!(
            "{n} STEP->Ink sample{} where Ink's mesh at res {} mm may miss features read{} within tol {:.4} mm by the slope of Ink's field, with none of Ink's material or surface found within the tolerance of {}, first at [{:.4}, {:.4}, {:.4}]: Ink is air there, where the STEP has a face. Ink has a feature the STEP lacks (a hole, slot or pocket under the mesh's resolution) cut by a field that is no distance",
            if n == 1 { "" } else { "s" },
            round4(p.auto_res),
            if n == 1 { "s" } else { "" },
            p.opts.tol_mm,
            if n == 1 { "it" } else { "them" },
            at[0],
            at[1],
            at[2]
        ));
    }
    let max_of = |r: std::ops::Range<usize>| s2i_dists.get(r).map_or(0.0, |d| d.iter().copied().fold(0.0, f64::max));
    let edge_json = json!({"samples": edges.len(), "spacing_mm": round4(p.edge_samples.1), "max_mm": round6(max_of(edges.clone()))});
    let unresolved_json = p.unresolved.as_ref().map(|u| {
        json!({
            "ink_mesh_res_mm": round4(p.auto_res),
            "regions": u.boxes.len(),
            "samples": p.s_pts.len() - u.start + u.read.len(),
            "spacing_mm": round4(u.spacing),
            // Sure only where every sample was shown on Ink's surface or read off it.
            "smallest_hole_mm": u.reach.filter(|_| u.unproven.is_empty()).map(|r| round4(2.0 * (p.opts.tol_mm + r))),
            "unproven": u.unproven.len(),
            "read_whole": u.whole,
            "max_mm": round6(max_of(u.start..s2i_dists.len()).max(u.read_max)),
        })
    });

    // Inside/outside sign check
    let mut sign_mismatches = 0usize;
    let mut sign_checked = 0usize;
    let mut active_sign_probes = Vec::new();
    let mut active_sign_expected = Vec::new();
    if let Some(ev) = batch_ev {
        let min_clearance = p.opts.tol_mm * 1.05;
        for ((&probe_pt, &val), &expect_in) in p.sign_probes.iter().zip(ev.values[p.sign_start..p.sign_end].iter()).zip(p.sign_expected_inside.iter()) {
            if w1.bvh.min_dist(probe_pt) <= min_clearance {
                continue;
            }
            if capture_witness {
                active_sign_probes.push(probe_pt);
                active_sign_expected.push(expect_in);
            }
            sign_checked += 1;
            let ink_in = val < 0.0;
            if ink_in != expect_in && val.abs() > 1e-4 {
                sign_mismatches += 1;
            }
        }
    }
    if sign_mismatches > 0 {
        p.reasons.push(format!("Inside/outside sign check: {sign_mismatches}/{sign_checked} probe(s) disagreed (inverted solid or missing cavity)"));
    }

    // Gate 2B: Ink -> STEP + exact SolidCore B-rep refinement
    if 20 * interior_samples > surface_samples {
        p.reasons.push(format!("Ink->STEP: {interior_samples} sample(s) of Ink's mesh had no sign change of its field within two cells (no boundary there), over 5% of all",));
    }
    if i_pts.is_empty() {
        p.reasons.push("Ink->STEP: 0 surface samples produced from Ink model".into());
    }
    measure_to_step(p.step, &p.opts, &i_pts, &mut i2s_dists, pool)?;
    let (i2s_max, i2s_p99, i2s_rms, i2s_worst_pt) = if i_pts.is_empty() { (f64::INFINITY, f64::INFINITY, f64::INFINITY, [0.0; 3]) } else { dist_stats(&i2s_dists, &i_pts) };
    if i2s_max > p.opts.tol_mm {
        p.reasons.push(format!(
            "Ink->STEP max distance {:.4} mm exceeds tol {:.4} mm at [{:.4}, {:.4}, {:.4}]",
            i2s_max, p.opts.tol_mm, i2s_worst_pt[0], i2s_worst_pt[1], i2s_worst_pt[2]
        ));
    }

    let hausdorff_mm = s2i_max.max(i2s_max);
    let hausdorff_um = round2(hausdorff_mm * 1000.0);

    // Gate 5: Critical Interfaces (Cylinders + Planes + Mounting Frames)
    let mut cyl_checks = Vec::with_capacity(p.cyl_specs.len());
    let mut interfaces_ok = true;
    for (ci, cs) in p.cyl_specs.iter().enumerate() {
        let cyl = cs.cyl;
        let ax = cyl.axis;
        let mut ray_r_measured: Option<f64> = None;
        let mut ray_max_err: Option<f64> = None;
        let mut ray_missed = 0usize;
        let mut ray_touching = 0usize;
        let w0 = p.cyl_wall_start + ci * 4;

        if let Some(hits) = ray_hits.as_ref() {
            let mut launched = 0usize;
            let mut rs = Vec::new();
            for (k, &slot) in w2i.cyl_ray_indices[ci].iter().enumerate() {
                let Some(ray_idx) = slot else {
                    continue;
                };
                launched += 1;
                let hit = &hits[ray_idx];
                let radius = hit.map(|(hp, _)| {
                    let diff = sub3(hp, cyl.center_mm);
                    let proj = dot3(diff, ax);
                    norm3([diff[0] - proj * ax[0], diff[1] - proj * ax[1], diff[2] - proj * ax[2]])
                });
                let past_wall = radius.is_none_or(|rr| rr > cyl.radius_mm + p.opts.tol_mm);
                let (wall, inner) = (w0 + k, cs.inner_start + k);
                if past_wall && batch_ev.is_some_and(|ev| wall_touches_ray(ev, wall, inner, bore_ray_inset(cyl.radius_mm), p.opts.tol_mm)) {
                    ray_touching += 1;
                    rs.push(cyl.radius_mm);
                    continue;
                }
                match radius {
                    Some(rr) => rs.push(rr),
                    None => ray_missed += 1,
                }
            }
            if ray_missed > 0 {
                interfaces_ok = false;
                p.reasons.push(format!("Cylinder {} R={:.4}mm: {ray_missed}/{launched} radial bore ray(s) missed Ink surface", cyl.kind, cyl.radius_mm,));
            }
            if !rs.is_empty() {
                let mean_r = rs.iter().sum::<f64>() / (rs.len() as f64);
                let max_err = rs.iter().map(|r| (r - cyl.radius_mm).abs()).fold(0.0f64, f64::max);
                ray_r_measured = Some(round5(mean_r));
                ray_max_err = Some(round5(max_err));
                if max_err > p.opts.tol_mm {
                    interfaces_ok = false;
                    p.reasons.push(format!(
                        "Cylinder {} R={:.4}mm mismatch: worst ray err {:.4}mm (mean {:.4}mm > tol {:.4}mm)",
                        cyl.kind, cyl.radius_mm, max_err, mean_r, p.opts.tol_mm
                    ));
                }
            }
        }

        let wall_err = batch_ev.map(|ev| ev.signed_dists[w0..w0 + 4].iter().map(|v| v.abs()).fold(0.0, f64::max)).unwrap_or(0.0);
        let cyl_ok = wall_err <= p.opts.tol_mm && ray_missed == 0 && ray_max_err.is_none_or(|me| me <= p.opts.tol_mm);
        if !cyl_ok {
            interfaces_ok = false;
            if wall_err > p.opts.tol_mm {
                p.reasons.push(format!("Cylinder {} R={:.4}mm wall max err {:.4}mm exceeds tol {:.4}mm", cyl.kind, cyl.radius_mm, wall_err, p.opts.tol_mm));
            }
        }
        cyl_checks.push(json!({
            "kind": cyl.kind,
            "diameter_mm": cyl.diameter_mm,
            "radius_mm": cyl.radius_mm,
            "ray_measured_radius_mm": ray_r_measured,
            "ray_max_err_mm": ray_max_err,
            "ray_missed": ray_missed,
            "ray_touching": ray_touching,
            "wall_max_err_mm": round5(wall_err),
            "passed": cyl_ok,
        }));
    }

    let mut plane_checks = Vec::with_capacity(p.major_planes.len());
    if let Some(ev) = batch_ev {
        for (idx, pl) in p.major_planes.iter().enumerate() {
            let b_idx = p.plane_start + crate::frames::PLANE_PROBES * idx;
            let (err, ang_deg) = crate::frames::plane_error(pl.normal, &ev.unit_grads[b_idx..], &ev.signed_dists[b_idx..], p.opts.tol_mm);
            let pl_ok = err <= p.opts.tol_mm && ang_deg <= 5.0;
            if !pl_ok {
                interfaces_ok = false;
                p.reasons
                    .push(format!("Plane interface (area {:.1}mm²) failed: dist={:.4}mm (tol {:.4}mm), normal_angle={:.2}° (max 5.0°)", pl.area_mm2, err, p.opts.tol_mm, ang_deg));
            }
            plane_checks.push(json!({
                "area_mm2": pl.area_mm2,
                "centroid_mm": pl.centroid_mm,
                "probe_mm": pl.probe_mm,
                "dist_err_mm": round5(err),
                "normal_angle_deg": round3(ang_deg),
                "passed": pl_ok,
            }));
        }
    }

    let mf_check = if p.frame_plan.probes.is_empty() {
        json!({
            "checked": 0,
            "all_passed": true,
            "frames": []
        })
    } else if let Some(ev) = batch_ev {
        score_mounting_frame_probes(&p.frame_plan, &ev.signed_dists[p.frame_start..p.frame_end], &ev.unit_grads[p.frame_start..p.frame_end], p.opts.tol_mm)
    } else {
        json!({
            "checked": 0,
            "all_passed": false,
            "error": "missing batch evaluation for mounting frames"
        })
    };
    if !mf_check.get("all_passed").and_then(Value::as_bool).unwrap_or(false) {
        p.reasons.push(format!(
            "Mounting frames verification failed: {}",
            mf_check.get("error").and_then(Value::as_str).unwrap_or("one or more mounting frames exceeded surface tolerance")
        ));
    }

    if p.opts.freeform
        && (!(0.0 < p.opts.tol_mm && p.opts.tol_mm <= super::FREEFORM_TOL_MM)
            || s2i_dists.is_empty()
            || i2s_dists.is_empty()
            || s2i_dists.iter().chain(&i2s_dists).any(|d| !d.is_finite()))
    {
        p.reasons.push("Fitted verification requires finite measurements both ways within the tolerance cap".into());
    }
    let ok = p.reasons.is_empty();
    let verdict = if ok { "PASS" } else { "FAIL" };

    let mut report = json!({
        "ok": ok,
        "passed": ok,
        "verdict": verdict,
        "backend": "solidcore",
        "alignment": "none",
        "ink": ink_path.display().to_string(),
        "step": p.step.path,
        "step_sha256": p.step.sha256,
        "target": p.opts.target,
        "tol_mm": p.opts.tol_mm,
        "freeform": p.opts.freeform,
        "vol_tol_pct": p.opts.vol_tol_pct,
        "reasons": p.reasons,
        "structural": {
            "valid": p.step.valid,
            "n_solids": p.step.solid_summaries.len(),
            "all_closed": p.step.all_closed,
            "orphan_shells": p.step.orphan_shells,
            "untessellated_faces": p.step.untessellated_faces,
            "buried_solids": p.buried_solids,
            "face_types": p.step.face_types,
            "analytic_area_fraction": p.step.analytic_area_fraction,
            "faceted_warning": p.step.faceted_warning,
        },
        "surface": {
            "hausdorff_mm": round6(hausdorff_mm),
            "hausdorff_um": hausdorff_um,
            "step_to_ink": {
                "samples": p.s_pts.len(),
                "on_sign_change": s2i_sign_changes,
                "max_mm": round6(s2i_max),
                "p99_mm": round6(s2i_p99),
                "rms_mm": round6(s2i_rms),
                "worst_point_mm": s2i_worst_pt,
                "along_edges": edge_json,
                "where_ink_mesh_may_miss_features": unresolved_json,
            },
            "ink_to_step": {
                "samples": i_pts.len(),
                "off_boundary_samples_dropped": interior_samples,
                "max_mm": round6(i2s_max),
                "p99_mm": round6(i2s_p99),
                "rms_mm": round6(i2s_rms),
                "worst_point_mm": i2s_worst_pt,
            },
            "inside_outside": {
                "probes": sign_checked,
                "mismatches": sign_mismatches,
            },
            "freeform_bracket": freeform_bracket.map(|(worst, unbracketed)| json!({
                "samples": p.s_pts.len(),
                "unbracketed": unbracketed,
                "max_mm": (unbracketed == 0).then(|| round6(worst)),
                "offsets_mm": super::FREEFORM_BRACKETS.iter().map(|f| round6(f * p.opts.tol_mm)).collect::<Vec<_>>(),
            })),
        },
        "volume": m_info.report(),
        "bounds": {
            "step_min_mm": p.step.bounds_min_mm,
            "step_max_mm": p.step.bounds_max_mm,
            "ink_min_mm": b_info.min_mm,
            "ink_max_mm": b_info.max_mm,
            "max_diff_mm": round5(max_bbox_diff),
            "passed": bbox_ok,
            "field_probe": bbox_probe,
        },
        "interfaces": {
            "all_passed": interfaces_ok,
            "cylinders": cyl_checks,
            "planes": plane_checks,
        },
        "mounting_frames": mf_check,
        "seconds": round3(t0.elapsed().as_secs_f64()),
    });
    if let Some((worst, missing)) = freeform_bracket {
        report["fitted"] = json!({
            "tier": "sampled-fitted",
            "tol_mm": p.opts.tol_mm,
            "step_to_ink_max_mm": round6(s2i_max),
            "ink_to_step_max_mm": round6(i2s_max),
            "bracket_max_mm": (missing == 0).then(|| round6(worst)),
            "ok": ok,
        });
    }
    let witness = (capture_witness && ok && !p.opts.freeform).then(|| {
        let (mut s_pts_exact, mut s_exact) = (p.s_pts.clone(), vec![false; p.s_pts.len()]);
        for (&orig_i, &to_pt) in w2i.s2i_refine_orig_idx.iter().zip(&w2i.s2i_refine_pts) {
            if let Some(slot) = s_pts_exact.get_mut(orig_i) {
                (*slot, s_exact[orig_i]) = (to_pt, true);
            }
        }
        let cyls: Vec<WitnessCyl> = p
            .cyl_specs
            .iter()
            .map(|cs| {
                let r = cs.cyl.radius_mm;
                let mut wall_it = cs.at(r);
                let wall_pts = std::array::from_fn(|_| wall_it.next().unwrap_or([0.0; 3]));
                WitnessCyl { kind: cs.cyl.kind.clone(), diameter_mm: cs.cyl.diameter_mm, radius_mm: r, center_mm: cs.cyl.center_mm, axis: cs.cyl.axis, wall_pts, rays: cs.rays }
            })
            .collect();
        let planes: Vec<WitnessPlane> = p
            .major_planes
            .iter()
            .map(|pl| WitnessPlane {
                area_mm2: pl.area_mm2,
                centroid_mm: pl.centroid_mm,
                probe_mm: pl.probe_mm,
                normal: pl.normal,
                probes: crate::frames::plane_probes(pl.probe_mm, pl.normal, p.opts.tol_mm),
            })
            .collect();
        ProtoWitness {
            s_pts: s_pts_exact,
            s_exact,
            s2i_had_sign_changes: s2i_sign_changes > 0,
            sign_probes: active_sign_probes,
            sign_expected_inside: active_sign_expected,
            buried_solids: p.buried_solids.clone(),
            cyls,
            planes,
            frame_plan: p.frame_plan.clone(),
            unresolved: w1.mesh.as_ref().unwrap().unresolved.iter().map(|b| grown(&b.bounds, p.auto_res)).collect(),
            edges: (edges.start, edges.end, p.edge_samples.1),
            probes: p.unresolved.as_ref().map(|u| (u.start, u.spacing, u.reach, u.boxes.len())),
            probe_read: p.unresolved.as_ref().map_or_else(Vec::new, |u| u.read.clone()),
            probe_material: p.unresolved.as_ref().map_or_else(Vec::new, |u| u.material.clone()),
        }
    });
    Ok((report, witness))
}

/// `b` with `by` more on every side.
fn grown(b: &Bx, by: f64) -> Bx {
    (b.0.map(|v| v - by), b.1.map(|v| v + by))
}

/// Verifies a rigid-isometry replica `step_b` (`B = M(A)`) against `Ink(target_B)`, read where canonical `A`'s STEP was
/// (its witness: STEP samples, sign probes, bore walls, planes, mounting frames), and by samples and rays of
/// `Ink(target_B)`'s own surface (`mesh`, its mesh at `auto_res`), put on it and measured to `step_b` as
/// `score_item`'s are. Returns `Some(report)` ONLY if every single gate passes with zero tolerance weakening, and `None` on
/// ANY failure or discrepancy so the caller runs the full independent verification for `B`.
pub(super) fn verify_replica_from_witness(
    ctx: &InkCtx,
    ink_path: &Path,
    step_b: &LoadedStep,
    opts_b: &VerifyOptions,
    item_dir: &Path,
    witness: &ProtoWitness,
    m: &Mat4,
    b_info: &InkBoundsInfo,
    m_info: &super::volume::Volume,
    mesh: &crate::ink_cli::InkMesh,
    auto_res: f64,
    replica_of: Option<&str>,
    pool: &ClosestPool,
    t0: Instant,
) -> Option<Value> {
    if opts_b.freeform || witness.s2i_had_sign_changes || witness.s_pts.is_empty() {
        return None;
    }
    // Gate 2C read the STEP's faces densely only where the canonical's Ink mesh may miss
    // features: where B's own may and the canonical's (mapped onto B) did not, run B in full.
    let m_inv_box = rigid_inverse(m);
    let covered = |b: &Bx| {
        let corners =
            (0..8).map(|c| apply_point(&m_inv_box, [if c & 1 == 0 { b.0[0] } else { b.1[0] }, if c & 2 == 0 { b.0[1] } else { b.1[1] }, if c & 4 == 0 { b.0[2] } else { b.1[2] }]));
        let (lo, hi) =
            corners.fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k]))));
        let slack = 1e-6 + 1e-9 * (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max);
        witness.unresolved.iter().any(|w| (0..3).all(|k| w.0[k] - slack <= lo[k] && hi[k] <= w.1[k] + slack))
    };
    if !mesh.unresolved.iter().map(|b| grown(&b.bounds, auto_res)).all(|b| covered(&b)) {
        return None;
    }
    // Gate 1: Structural & Analyticity on B itself
    if !step_b.valid || !step_b.all_closed || step_b.orphan_shells > 0 || (!opts_b.allow_untessellated && step_b.untessellated_faces > 0) || !witness.buried_solids.is_empty() {
        return None;
    }
    if opts_b.require_analytic {
        if step_b.faceted_warning.is_some() {
            return None;
        }
        if step_b.face_types.iter().any(|(k, n)| *n > 0 && !crate::step_io::is_analytic_kind(k)) {
            return None;
        }
    }

    // Gate 3: Volume balance against Ink(target_B)'s own certified mass
    if m_info.failed() {
        return None;
    }

    // Gate 4: Bounding box against Ink(target_B)'s own bounds
    let mut max_bbox_diff = 0.0f64;
    for k in 0..3 {
        max_bbox_diff = max_bbox_diff.max((step_b.bounds_min_mm[k] - b_info.min_mm[k]).abs()).max((step_b.bounds_max_mm[k] - b_info.max_mm[k]).abs());
    }
    let bbox_tol = opts_b.tol_mm.max(b_info.cell_mm * 1.5);
    let mut bbox_ok = max_bbox_diff <= bbox_tol;
    let bbox_probe_pts = bbox_probe(step_b.bounds_min_mm, step_b.bounds_max_mm, b_info, opts_b.tol_mm);
    if !bbox_ok && bbox_probe_pts.is_none() {
        return None;
    }

    // Transform witness probes by rigid isometry M into B's world frame and pack into ONE eval batch.
    let s_pts_b: Vec<[f64; 3]> = witness.s_pts.iter().map(|&p| apply_point(m, p)).collect();
    let sign_probes_b: Vec<[f64; 3]> = witness.sign_probes.iter().map(|&p| apply_point(m, p)).collect();
    let frame_plan_b = witness.frame_plan.transformed(m);

    let mut batch_pts: Vec<[f64; 3]> = Vec::with_capacity(
        s_pts_b.len()
            + sign_probes_b.len()
            + witness.cyls.len() * 16
            + witness.planes.len() * PLANE_PROBES
            + frame_plan_b.probes.len()
            + bbox_probe_pts.as_ref().map_or(0, Vec::len),
    );
    batch_pts.extend_from_slice(&s_pts_b);
    let s2i_end = batch_pts.len();

    let sign_start = batch_pts.len();
    batch_pts.extend_from_slice(&sign_probes_b);
    let sign_end = batch_pts.len();

    let cyl_wall_start = batch_pts.len();
    for c in &witness.cyls {
        for &p in &c.wall_pts {
            batch_pts.push(apply_point(m, p));
        }
    }
    // Just inside each bore's wall and on toward its axis: its rays start where B's Ink is air (`CylSpec::ray_starts`).
    let rays_b: Vec<[([f64; 3], [f64; 3]); 4]> = witness.cyls.iter().map(|c| c.rays.map(|(foot, dir)| (apply_point(m, foot), normalize3(apply_dir(m, dir))))).collect();
    let mut cyl_inner_start = Vec::with_capacity(witness.cyls.len());
    for (c, rays) in witness.cyls.iter().zip(&rays_b) {
        cyl_inner_start.push(batch_pts.len());
        for r in ray_starts(c.radius_mm).filter(|_| c.kind == "bore") {
            batch_pts.extend(rays.map(|(foot, dir)| add3(foot, scale3(dir, r))));
        }
    }

    let plane_start = batch_pts.len();
    for pl in &witness.planes {
        for &p in &pl.probes {
            batch_pts.push(apply_point(m, p));
        }
    }

    let frame_start = batch_pts.len();
    batch_pts.extend_from_slice(&frame_plan_b.probes);
    let frame_end = batch_pts.len();

    let bbox_start = batch_pts.len();
    if let Some(pts) = &bbox_probe_pts {
        batch_pts.extend_from_slice(pts);
    }

    let probe_start = batch_pts.len();
    batch_pts.extend(witness.probe_read.iter().map(|&q| apply_point(m, q)));
    let material_start = batch_pts.len();
    batch_pts.extend(witness.probe_material.iter().map(|&q| apply_point(m, q)));

    let (target, params) = (opts_b.target.as_deref(), &opts_b.params);
    let ev = ink_eval(ctx, ink_path, &batch_pts, item_dir, "replica_eval", target, params).ok()?;
    // Gate 2C's samples that read within the chord on the canonical read so on B, or B in full.
    let chord_b = super::readback_chord(opts_b.tol_mm).min(opts_b.tol_mm);
    let probe_read_max = ev.signed_dists[probe_start..probe_start + witness.probe_read.len()].iter().fold(0.0f64, |m, d| m.max(d.abs()));
    if !(probe_read_max <= chord_b) {
        return None;
    }
    // And each has B's material or surface by it where the canonical's was: placed on B, a
    // point on the surface reads within the rounding of the placement (a thousandth of a
    // micron: still no reading a field has across a mouth).
    let on_b = |k: usize| ev.values[k] < 0.0 || (ev.unit_grads[k] != [0.0; 3] && ev.signed_dists[k].abs() <= 1e-6);
    if !(material_start..material_start + witness.probe_material.len()).all(on_b) {
        return None;
    }

    // Gate 2B: B's own Ink surface, whose samples and rays say what A's cannot (a loose island, a void, a boss away from
    // every point A was read at): sampled as in the full pipeline, with its generator where STEP sampling left it, put on
    // Ink's boundary, and measured to B's exact faces.
    let mut rng = Rng::new(opts_b.seed);
    let _ = sample_step_faces(step_b, opts_b.samples, opts_b.per_face_min, &mut rng);
    let (own_pts, own_nrms) = sample_triangles(&mesh.tris, opts_b.samples.min(2500), &mut rng);
    let mut all_rays = build_grid_rays(b_info.min_mm, b_info.max_mm);
    let n_grid_rays = all_rays.len();
    let mut cyl_ray_indices: Vec<[Option<usize>; 4]> = Vec::with_capacity(witness.cyls.len());
    for ((c, rays), &inner) in witness.cyls.iter().zip(&rays_b).zip(&cyl_inner_start) {
        cyl_ray_indices.push(std::array::from_fn(|k| {
            let (foot, dir) = rays[k];
            let from = (c.kind == "bore").then(|| ray_starts(c.radius_mm).enumerate().find(|(i, _)| ev.values[inner + i * 4 + k] > 1e-4)).flatten()?.1;
            all_rays.push((add3(foot, scale3(dir, from)), dir));
            Some(all_rays.len() - 1)
        }));
    }
    let own = Wave2In {
        item_dir: item_dir.to_path_buf(),
        opts: opts_b.clone(),
        auto_res,
        all_rays,
        n_grid_rays,
        cyl_ray_indices,
        i_pts: own_pts,
        i_nrms: own_nrms,
        s2i_refine_pts: Vec::new(),
        s2i_refine_orig_idx: Vec::new(),
        s2i_sides: Vec::new(),
        s2i_sides_idx: Vec::new(),
        s2i_bracket: Vec::new(),
        bbox_probe: None,
        ray_cleared: Vec::new(),
    };
    let bvh = TriBvh::build(step_b.face_meshes.iter().flat_map(|f| f.tris.iter().copied()).collect());
    let (ray_res, i_pts, i2s_res, (interior_samples, surface_samples), _) = run_wave2_rays_and_proj(ctx, ink_path, &own, &bvh, mesh);
    let ray_hits = ray_res.ok()?;
    let mut i2s_dists = i2s_res.ok()?;
    if i_pts.is_empty() || 20 * interior_samples > surface_samples {
        return None;
    }
    measure_to_step(step_b, opts_b, &i_pts, &mut i2s_dists, pool).ok()?;
    let (i2s_max, i2s_p99, i2s_rms, i2s_worst_pt) = dist_stats(&i2s_dists, &i_pts);
    if !i2s_max.is_finite() || i2s_max > opts_b.tol_mm {
        return None;
    }

    // Gate 4 conservative bbox probe
    let mut bbox_probe_json = Value::Null;
    if let Some(pts) = &bbox_probe_pts {
        let values = &ev.values[bbox_start..bbox_start + pts.len()];
        let min_field = values.iter().copied().fold(f64::INFINITY, f64::min);
        bbox_ok = values.len() == pts.len() && min_field > 0.0;
        if !bbox_ok {
            return None;
        }
        bbox_probe_json = json!({
            "ink_bounds_conservative_by_mm": round6(max_bbox_diff),
            "face_points": pts.len(),
            "min_ink_field_mm": round6(min_field),
            "passed": bbox_ok,
        });
    }

    // Gate 2A: STEP -> Ink on B
    let s2i_dists_b: Vec<f64> = ev.signed_dists[..s2i_end].iter().map(|v| v.abs()).collect();
    let (s2i_max, s2i_p99, s2i_rms, s2i_worst_pt) = dist_stats(&s2i_dists_b, &s_pts_b);
    let max_b = |r: std::ops::Range<usize>| s2i_dists_b.get(r).map_or(0.0, |d| d.iter().copied().fold(0.0, f64::max));
    if !s2i_max.is_finite() || s2i_max > opts_b.tol_mm {
        return None;
    }
    // One read off its face, on the tessellation, by more than that may be off is put on the face first, as A's were.
    if s2i_dists_b.iter().zip(&witness.s_exact).any(|(d, exact)| !exact && *d > chord_b) {
        return None;
    }

    // Inside/outside sign check on B
    let mut sign_checked = 0usize;
    for (&val, &expect_in) in ev.values[sign_start..sign_end].iter().zip(&witness.sign_expected_inside) {
        sign_checked += 1;
        let ink_in = val < 0.0;
        if ink_in != expect_in && val.abs() > 1e-4 {
            return None;
        }
    }

    let hausdorff_mm = s2i_max.max(i2s_max);
    let hausdorff_um = round2(hausdorff_mm * 1000.0);

    // Gate 5: Cylinders on B
    let mut cyl_checks = Vec::with_capacity(witness.cyls.len());
    for (ci, c) in witness.cyls.iter().enumerate() {
        let ax = normalize3(apply_dir(m, c.axis));
        let center_b = apply_point(m, c.center_mm);
        let w0 = cyl_wall_start + ci * 4;
        let in0 = cyl_inner_start[ci];
        let mut ray_r_measured: Option<f64> = None;
        let mut ray_max_err: Option<f64> = None;
        let mut ray_touching = 0usize;
        let mut rs = Vec::new();
        for (k, &slot) in own.cyl_ray_indices[ci].iter().enumerate() {
            let Some(ray_idx) = slot else { continue };
            let hit = &ray_hits[ray_idx];
            let radius = hit.map(|(hp, _)| {
                let diff = sub3(hp, center_b);
                let proj = dot3(diff, ax);
                norm3([diff[0] - proj * ax[0], diff[1] - proj * ax[1], diff[2] - proj * ax[2]])
            });
            let past_wall = radius.is_none_or(|rr| rr > c.radius_mm + opts_b.tol_mm);
            if past_wall && wall_touches_ray(&ev, w0 + k, in0 + k, bore_ray_inset(c.radius_mm), opts_b.tol_mm) {
                ray_touching += 1;
                rs.push(c.radius_mm);
                continue;
            }
            rs.push(radius?);
        }
        if !rs.is_empty() {
            let mean_r = rs.iter().sum::<f64>() / (rs.len() as f64);
            let max_err = rs.iter().map(|r| (r - c.radius_mm).abs()).fold(0.0f64, f64::max);
            if max_err > opts_b.tol_mm {
                return None;
            }
            ray_r_measured = Some(round5(mean_r));
            ray_max_err = Some(round5(max_err));
        }
        let wall_err = ev.signed_dists[w0..w0 + 4].iter().map(|v| v.abs()).fold(0.0, f64::max);
        if wall_err > opts_b.tol_mm {
            return None;
        }
        cyl_checks.push(json!({
            "kind": c.kind,
            "diameter_mm": c.diameter_mm,
            "radius_mm": c.radius_mm,
            "ray_measured_radius_mm": ray_r_measured,
            "ray_max_err_mm": ray_max_err,
            "ray_missed": 0,
            "ray_touching": ray_touching,
            "wall_max_err_mm": round5(wall_err),
            "passed": true,
        }));
    }

    // Gate 5: Planes on B
    let mut plane_checks = Vec::with_capacity(witness.planes.len());
    for (idx, pl) in witness.planes.iter().enumerate() {
        let b_idx = plane_start + PLANE_PROBES * idx;
        let n_b = normalize3(apply_dir(m, pl.normal));
        let (err, ang_deg) = crate::frames::plane_error(n_b, &ev.unit_grads[b_idx..], &ev.signed_dists[b_idx..], opts_b.tol_mm);
        if err > opts_b.tol_mm || ang_deg > 5.0 {
            return None;
        }
        plane_checks.push(json!({
            "area_mm2": pl.area_mm2,
            "centroid_mm": apply_point(m, pl.centroid_mm).map(round5),
            "probe_mm": apply_point(m, pl.probe_mm),
            "dist_err_mm": round5(err),
            "normal_angle_deg": round3(ang_deg),
            "passed": true,
        }));
    }

    // Gate 5: Mounting frames on B
    let mf_check = if frame_plan_b.probes.is_empty() {
        json!({
            "checked": 0,
            "all_passed": true,
            "frames": []
        })
    } else {
        score_mounting_frame_probes(&frame_plan_b, &ev.signed_dists[frame_start..frame_end], &ev.unit_grads[frame_start..frame_end], opts_b.tol_mm)
    };
    if !mf_check.get("all_passed").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }

    Some(json!({
        "ok": true,
        "passed": true,
        "verdict": "PASS",
        "backend": "solidcore",
        "alignment": "none",
        "replica_of": replica_of,
        "ink": ink_path.display().to_string(),
        "step": step_b.path,
        "step_sha256": step_b.sha256,
        "target": opts_b.target,
        "tol_mm": opts_b.tol_mm,
        "freeform": false,
        "vol_tol_pct": opts_b.vol_tol_pct,
        "reasons": Vec::<String>::new(),
        "structural": {
            "valid": step_b.valid,
            "n_solids": step_b.solid_summaries.len(),
            "all_closed": step_b.all_closed,
            "orphan_shells": step_b.orphan_shells,
            "untessellated_faces": step_b.untessellated_faces,
            "buried_solids": witness.buried_solids,
            "face_types": step_b.face_types,
            "analytic_area_fraction": step_b.analytic_area_fraction,
            "faceted_warning": step_b.faceted_warning,
        },
        "surface": {
            "hausdorff_mm": round6(hausdorff_mm),
            "hausdorff_um": hausdorff_um,
            "step_to_ink": {
                "samples": s_pts_b.len(),
                "on_sign_change": 0,
                "max_mm": round6(s2i_max),
                "p99_mm": round6(s2i_p99),
                "rms_mm": round6(s2i_rms),
                "worst_point_mm": s2i_worst_pt,
                "along_edges": json!({"samples": witness.edges.1 - witness.edges.0, "spacing_mm": round4(witness.edges.2), "max_mm": round6(max_b(witness.edges.0..witness.edges.1))}),
                "where_ink_mesh_may_miss_features": witness.probes.map(|(start, spacing, reach, regions)| json!({
                    "ink_mesh_res_mm": round4(auto_res),
                    "regions": regions,
                    "samples": s_pts_b.len() - start + witness.probe_read.len(),
                    "spacing_mm": round4(spacing),
                    "smallest_hole_mm": reach.map(|r| round4(2.0 * (opts_b.tol_mm + r))),
                    "unproven": 0,
                    "read_whole": true,
                    "max_mm": round6(max_b(start..s_pts_b.len()).max(probe_read_max)),
                })),
            },
            "ink_to_step": {
                "samples": i_pts.len(),
                "off_boundary_samples_dropped": interior_samples,
                "max_mm": round6(i2s_max),
                "p99_mm": round6(i2s_p99),
                "rms_mm": round6(i2s_rms),
                "worst_point_mm": i2s_worst_pt,
            },
            "inside_outside": {
                "probes": sign_checked,
                "mismatches": 0,
            },
            "freeform_bracket": Value::Null,
        },
        "volume": m_info.report(),
        "bounds": {
            "step_min_mm": step_b.bounds_min_mm,
            "step_max_mm": step_b.bounds_max_mm,
            "ink_min_mm": b_info.min_mm,
            "ink_max_mm": b_info.max_mm,
            "max_diff_mm": round5(max_bbox_diff),
            "passed": true,
            "field_probe": bbox_probe_json,
        },
        "interfaces": {
            "all_passed": true,
            "cylinders": cyl_checks,
            "planes": plane_checks,
        },
        "mounting_frames": mf_check,
        "seconds": round3(t0.elapsed().as_secs_f64()),
    }))
}

fn boundary_witnesses(ctx: &InkCtx, ink_path: &Path, p: &mut PreparedItem<'_>, dir: &Path, s2i_bracket: Option<Vec<f64>>) -> Result<(f64, usize), StepReadError> {
    // A sign change inside the tolerance ball witnesses a boundary in it.
    // Near a trim the face normal can miss both sides of a sharp corner.
    // Probe the remaining points in all octants, still inside the same ball.

    let tol = p.opts.tol_mm;
    let fractions = super::FREEFORM_BRACKETS;
    let stride = 2 * fractions.len();
    let vs = s2i_bracket
        .filter(|v| v.len() == p.s_pts.len() * stride && v.iter().all(|x| x.is_finite()))
        .ok_or_else(|| StepReadError::Failed("Missing or non-finite fitted evidence".into()))?;
    let mut worst = 0.0f64;
    let offsets = corner_offsets(tol);
    let mut corners = Vec::new();
    for (q, row) in p.s_pts.iter().zip(vs.chunks_exact(stride)) {
        if let Some(j) = row.as_chunks::<2>().0.iter().position(|pair| (pair[0] < 0. && pair[1] > 0.) || (pair[0] > 0. && pair[1] < 0.)) {
            worst = worst.max(tol * fractions[j]);
            continue;
        }
        corners.extend(offsets.iter().map(|&d| crate::math::add3(*q, d)));
    }
    let mut missing = 0;
    if !corners.is_empty() {
        let ev = ink_eval(ctx, ink_path, &corners, dir, "corners", p.opts.target.as_deref(), &p.opts.params).map_err(StepReadError::Failed)?;
        if ev.values.len() != corners.len() || !ev.values.iter().all(|v| v.is_finite()) {
            return Err(StepReadError::Failed("Incomplete corner evidence".into()));
        }
        missing = ev.values.chunks_exact(offsets.len()).filter(|row| !row.iter().any(|x| *x > 0.) || !row.iter().any(|x| *x < 0.)).count();
        worst = tol;
    }
    if missing > 0 {
        p.reasons.push(format!("Freeform STEP->Ink: {missing}/{} samples lack a boundary witness within {tol} mm", p.s_pts.len()));
    }
    Ok((worst, missing))
}

fn corner_offsets(tol: f64) -> Vec<[f64; 3]> {
    let mut offsets = Vec::with_capacity(27 + 6 * 4);
    for i in 0..27 {
        let d = [(i % 3) as f64 - 1., ((i / 3) % 3) as f64 - 1., (i / 9) as f64 - 1.];
        let scale = tol / norm3(d).max(1.);
        offsets.push(d.map(|v| v * scale));
    }
    // A rounded edge tangent to a flat wall leaves a gap that opens
    // quadratically. Probe just off each axis at the smallest bracket
    // fraction, normalizing each direction to stay in the same ball.
    let tilt = super::FREEFORM_BRACKETS[0];
    let reach = tol / tilt.hypot(1.);
    for axis in 0..3 {
        for side in [(axis + 1) % 3, (axis + 2) % 3] {
            for along in [-reach, reach] {
                for offset in [-reach * tilt, reach * tilt] {
                    let mut d = [0.; 3];
                    d[axis] = along;
                    d[side] = offset;
                    offsets.push(d);
                }
            }
        }
    }
    offsets
}

#[test]
fn corner_probes_find_air_between_a_cylinder_and_its_tangent_plane() {
    let tol = super::FREEFORM_TOL_MM;
    let probes = corner_offsets(tol);
    assert!(probes.iter().all(|&d| norm3(d) <= tol));
    // Union of z <= 0 and a unit cylinder centred at z = 1.
    assert!(probes.iter().any(|&[x, _, z]| z.min(x.hypot(z - 1.) - 1.) > 0.));
}
