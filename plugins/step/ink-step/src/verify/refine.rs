//! Wave 1 adaptive mass refinement and Wave 2 batched ray-casting, Newton isosurface projection,
//! and sign-change bisection.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::bvh::TriBvh;
use crate::ink_cli::{InkBoundsInfo, InkCtx, InkEvalResult, InkMesh, ink_eval, ink_ray};
use crate::math::{add3, scale3};
use crate::step_io::{ClosestPool, PlacedSolid, PlanarFaceOracle};

use super::VerifyOptions;
use super::prepare::{PreparedItem, UnresolvedProbes, exposed, keep_where};
use super::sampling::{Bx, build_grid_rays, sample_step_faces_in, sample_triangles};
use super::verdict::bbox_probe;

pub(super) struct Wave1Out {
    pub(super) b_info: Result<InkBoundsInfo, String>,
    pub(super) m_info: Result<super::volume::Volume, String>,
    pub(super) mesh: Result<InkMesh, String>,
    pub(super) batch_ev: Result<Option<InkEvalResult>, String>,
    pub(super) bvh: Arc<TriBvh>,
}

pub(super) struct Wave2In {
    pub(super) item_dir: PathBuf,
    pub(super) opts: VerifyOptions,
    pub(super) auto_res: f64,
    pub(super) all_rays: Vec<([f64; 3], [f64; 3])>,
    pub(super) n_grid_rays: usize,
    pub(super) cyl_ray_indices: Vec<[Option<usize>; 4]>,
    pub(super) i_pts: Vec<[f64; 3]>,
    /// The unit normal of the Ink mesh triangle each sample of `i_pts` lies on.
    pub(super) i_nrms: Vec<[f64; 3]>,
    pub(super) s2i_refine_pts: Vec<[f64; 3]>,
    pub(super) s2i_refine_orig_idx: Vec<usize>,
    /// Pairs of probes 2 um either side of a STEP sample, indexed by sample.
    pub(super) s2i_sides: Vec<[f64; 3]>,
    pub(super) s2i_sides_idx: Vec<usize>,
    /// Fitted evidence only: every STEP sample offset by each of `FREEFORM_BRACKETS` of the
    /// tolerance along its normal, `+` then `-`, sample-major.
    pub(super) s2i_bracket: Vec<[f64; 3]>,
    /// Where `ink bounds` stands off the STEP box but holds it: points on the STEP box grown by
    /// the tolerance, where Ink's field must be outside (Gate 4).
    pub(super) bbox_probe: Option<Vec<[f64; 3]>>,
    /// Edge samples Ink's field reads off but a ray from meets Ink's surface within the
    /// tolerance: each, and how near (an upper bound on its distance).
    pub(super) ray_cleared: Vec<(usize, f64)>,
}

/// Ink's field at the STEP side's points, read in one `ink eval` (each point's value is its
/// own, whatever is read beside it): the worst samples' exact projections, the 2 um side
/// probes, and the grown box's faces.
pub(super) struct S2iEval {
    pub(super) refine: Option<InkEvalResult>,
    pub(super) sides: Option<Vec<f64>>,
    pub(super) bbox: Option<Vec<f64>>,
    pub(super) bracket: Option<Vec<f64>>,
}

/// Wave 2's STEP-side points (`S2iEval`'s, in its order), read with the first Newton step.
fn s2i_points(w2i: &Wave2In) -> Vec<[f64; 3]> {
    [&w2i.s2i_refine_pts[..], &w2i.s2i_sides[..], w2i.bbox_probe.as_deref().unwrap_or(&[]), &w2i.s2i_bracket[..]].concat()
}

/// `S2iEval` from Ink's field at `s2i_points` (`None` where that read failed).
fn s2i_split(w2i: &Wave2In, ev: Option<InkEvalResult>) -> S2iEval {
    let lens = [w2i.s2i_refine_pts.len(), w2i.s2i_sides.len(), w2i.bbox_probe.as_ref().map_or(0, Vec::len), w2i.s2i_bracket.len()];
    let mut at = 0;
    let mut part = |n: usize| {
        let r = at..at + n;
        at += n;
        (n > 0).then_some(ev.as_ref()).flatten().map(|ev| InkEvalResult {
            values: ev.values[r.clone()].to_vec(),
            unit_grads: ev.unit_grads[r.clone()].to_vec(),
            signed_dists: ev.signed_dists[r].to_vec(),
        })
    };
    let refine = part(lens[0]);
    let sides = part(lens[1]).map(|e| e.values);
    let bbox = part(lens[2]).map(|e| e.values);
    let bracket = part(lens[3]).map(|e| e.values);
    S2iEval { refine, sides, bbox, bracket }
}

/// The first `n` rows of `ev`, and the rest.
fn split_rows(ev: InkEvalResult, n: usize) -> (InkEvalResult, InkEvalResult) {
    let InkEvalResult { mut values, mut unit_grads, mut signed_dists } = ev;
    let rest = InkEvalResult { values: values.split_off(n), unit_grads: unit_grads.split_off(n), signed_dists: signed_dists.split_off(n) };
    (InkEvalResult { values, unit_grads, signed_dists }, rest)
}

pub(super) type RayAndProjOut = (Result<Vec<Option<([f64; 3], [f64; 3])>>, String>, Vec<[f64; 3]>, Result<Vec<f64>, String>, (usize, usize), S2iEval);

/// Whether Ink's surface passes through wall point `wall` of a batch facing along the ray: its
/// field 0 there (within `tol_mm`) and rising toward the bore's axis, to point `inner` `inset`
/// mm in, at least cos 5 degrees a mm (the plane gate's angle): air from the wall back into
/// the bore, so no gap in the wall wider than the tolerance. Where Ink's field is a distance
/// bound (rising at most a mm a mm) only a wall square to the ray within 5 degrees passes.
/// Read across, not at the wall point, where the two cuts of a contact of no thickness tie
/// and Ink's gradient is theirs averaged (0).
pub(super) fn wall_touches_ray(ev: &InkEvalResult, wall: usize, inner: usize, inset: f64, tol_mm: f64) -> bool {
    let (Some(&f), Some(&fi)) = (ev.values.get(wall), ev.values.get(inner)) else {
        return false;
    };
    f.abs() <= tol_mm && fi - f >= inset * 5f64.to_radians().cos()
}

/// How far inside a bore of radius `r` its radial rays start: 0.1 mm (so a screw head seated
/// in a counterbore leaves room), or half the radius of a tiny bore.
pub(super) fn bore_ray_inset(r: f64) -> f64 {
    (0.5 * r).min(0.1)
}

/// A trimmed face near a shared joint can have hundreds of mesh samples outside the
/// requested chord error. Recheck every such distance on the exact faces, in both
/// directions. Within the mesh budget keep the usual 64 worst samples for accuracy.
pub(super) fn refinement_indices(dists: &[f64], tol_mm: f64) -> Vec<usize> {
    let budget = super::readback_chord(tol_mm).min(tol_mm);
    let mut indices: Vec<_> = (0..dists.len()).filter(|&i| dists[i] > 1e-4_f64.min(tol_mm)).collect();
    indices.sort_by(|&a, &b| dists[b].total_cmp(&dists[a]));
    let outside = indices.partition_point(|&i| dists[i] > budget);
    indices.truncate(outside.max(64));
    indices
}

/// A reading (mm) that puts a point on Ink's surface itself: ten times the 1e-8 mm a point is
/// written to for `ink eval`, which is as near as a step onto the surface lands. No field reads
/// so across a mouth: its value over its slope under a ten-thousandth of a micron all the way
/// means a value growing e-fold every such step, past any number within a tenth of a micron.
pub(super) const ON_SURFACE_MM: f64 = 1e-7;

/// Whether a point read `value`, with unit gradient `grad` and `value / slope` of `dist`, is
/// in Ink's material or on its surface.
pub(super) fn shown(value: f64, grad: [f64; 3], dist: f64) -> bool {
    value < 0.0 || (grad != [0.0; 3] && dist.abs() <= ON_SURFACE_MM)
}

/// How many STEP->Ink samples go where Ink's mesh may miss features (Gate 2C): five times the
/// faces' own.
pub(super) fn unresolved_samples(opts: &VerifyOptions) -> usize {
    5 * opts.samples
}

/// Phase 3 (main thread): extract s2i distances, exact B-rep projection, sign-change side
/// probes, batched grid+bore rays, and sampled Ink mesh points.
pub(super) fn build_wave2_input(ctx: &InkCtx, ink_path: &Path, p: &mut PreparedItem<'_>, w1: &Wave1Out, pool: &ClosestPool) -> Result<(Vec<f64>, Wave2In), String> {
    let b_info = w1.b_info.as_ref().map_err(Clone::clone)?;
    if let Err(e) = &w1.m_info {
        return Err(e.clone());
    }
    let mesh = w1.mesh.as_ref().map_err(Clone::clone)?;
    let batch_ev = w1.batch_ev.as_ref().map_err(Clone::clone)?.as_ref();

    let mut s2i_dists: Vec<f64> = match batch_ev {
        Some(ev) => ev.signed_dists[..p.s2i_end].iter().map(|v| v.abs()).collect(),
        None => Vec::new(),
    };
    // Gate 2C: where Ink's mesh may miss features, the STEP's faces read densely against Ink's
    // field. Those within the readback chord are on Ink's surface as near as any STEP sample
    // left unrefined is; the rest join the STEP samples, refined onto their exact faces (a
    // trimmed cylinder's tessellation can stand most of a millimetre off it), side-probed (and,
    // fitted, bracketed) and scored alike.
    if batch_ev.is_some() && !mesh.unresolved.is_empty() {
        let grow = p.auto_res;
        let boxes: Vec<Bx> = mesh.unresolved.iter().map(|r| r.bounds).map(|(lo, hi)| (lo.map(|v| v - grow), hi.map(|v| v + grow))).collect();
        let super::sampling::FacesRead { samples: (mut pts, mut nrms, mut sids, mut fids), mut centres, spacing, reach, whole } =
            sample_step_faces_in(&p.step.face_meshes, &boxes, unresolved_samples(&p.opts), p.opts.tol_mm);
        if p.step.bodies.len() > 1 {
            let keep = exposed(p.step, &pts, &nrms, &sids, p.opts.tol_mm);
            keep_where(&mut pts, &keep);
            keep_where(&mut nrms, &keep);
            keep_where(&mut sids, &keep);
            keep_where(&mut fids, &keep);
            keep_where(&mut centres, &keep);
        }
        let start = p.s_pts.len();
        let (mut read, mut read_max) = (Vec::new(), 0.0f64);
        let (mut material, mut unproven) = (Vec::new(), Vec::new());
        if !pts.is_empty() {
            let tol = p.opts.tol_mm;
            let eval = |points: &[[f64; 3]], name: &str| ink_eval(ctx, ink_path, points, &p.item_dir, name, p.opts.target.as_deref(), &p.opts.params);
            let ev = eval(&pts, "unresolved_probes")?;
            let mut d: Vec<f64> = ev.signed_dists.iter().map(|v| v.abs()).collect();
            let chord = super::readback_chord(tol).min(tol);
            let mut off: Vec<usize> = (0..d.len()).filter(|&i| !(d[i] <= chord)).collect();
            // As a STEP sample is: on Ink's boundary, to within 2 um, where Ink's field (no
            // distance across a fold or a `repeat-polar` wedge's wall) changes sign 2 um to
            // either side of it along its face's normal.
            if !off.is_empty() {
                let sides: Vec<[f64; 3]> = off.iter().flat_map(|&i| [-2e-3, 2e-3].map(|o| add3(pts[i], scale3(nrms[i], o)))).collect();
                let sv = eval(&sides, "unresolved_sides")?.values;
                for (k, &i) in off.iter().enumerate() {
                    if sv.len() == sides.len() && (sv[2 * k] > 0.0) != (sv[2 * k + 1] > 0.0) {
                        d[i] = d[i].min(2e-3);
                    }
                }
                off.retain(|&i| !(d[i] <= chord));
            }
            // A reading within the tolerance is the field's value over its slope: a distance only
            // where the field is one. A hole Ink cuts with a field that is not (`1 - exp(-c / k)`
            // of a cylinder's `c`) reads within `k` of its wall however deep in its mouth. A STEP
            // face bounds the STEP's material, so each such sample is also shown a point within
            // the tolerance of it that is in Ink's material or on its surface (`shown`): itself;
            // then where Newton's steps down the field take it (a sample on a curved face's
            // chord, or over a wall a tangent bore leaves no thickness); then under its face,
            // and in from its piece's edge toward the piece's middle; then a tolerance down the
            // field's slope (one in a mouth beside its wall), and round it. One in a missing
            // hole's mouth, more than the tolerance from its wall, has air all about it and none.
            let near = |i: usize, q: [f64; 3]| crate::math::norm3(crate::math::sub3(q, pts[i])) <= tol;
            let mut proof: Vec<Option<[f64; 3]>> = (0..d.len()).map(|i| shown(ev.values[i], ev.unit_grads[i], ev.signed_dists[i]).then_some(pts[i])).collect();
            let pending = |proof: &[Option<[f64; 3]>]| -> Vec<usize> { (0..d.len()).filter(|&i| proof[i].is_none() && d[i] <= tol).collect() };
            let mut steps: Vec<(usize, [f64; 3])> = pending(&proof)
                .into_iter()
                .map(|i| (i, add3(pts[i], scale3(ev.unit_grads[i], -ev.signed_dists[i]))))
                .filter(|&(i, q)| ev.unit_grads[i] != [0.0; 3] && near(i, q))
                .collect();
            for round in 0..3 {
                if steps.is_empty() {
                    break;
                }
                let at: Vec<[f64; 3]> = steps.iter().map(|q| q.1).collect();
                let read = eval(&at, &format!("unresolved_newton_{round}"))?;
                let mut next = Vec::new();
                for (k, &(i, q)) in steps.iter().enumerate() {
                    let (v, g, sd) = (read.values[k], read.unit_grads[k], read.signed_dists[k]);
                    if shown(v, g, sd) {
                        proof[i] = Some(q);
                    } else if g != [0.0; 3] {
                        next.push((i, add3(q, scale3(g, -sd))));
                    }
                }
                steps = next.into_iter().filter(|&(i, q)| near(i, q)).collect();
            }
            let prove = |proof: &mut Vec<Option<[f64; 3]>>, tries: Vec<(usize, [f64; 3])>, name: &str| -> Result<(), String> {
                let tries: Vec<(usize, [f64; 3])> = tries.into_iter().filter(|&(i, q)| near(i, q)).collect();
                if tries.is_empty() {
                    return Ok(());
                }
                let at: Vec<[f64; 3]> = tries.iter().map(|q| q.1).collect();
                let read = eval(&at, name)?;
                for (k, (i, q)) in tries.into_iter().enumerate() {
                    if proof[i].is_none() && shown(read.values[k], read.unit_grads[k], read.signed_dists[k]) {
                        proof[i] = Some(q);
                    }
                }
                Ok(())
            };
            let hair = 2e-3_f64.min(0.5 * tol);
            // `depth` under the face, `inward` toward the piece's middle (half way at most).
            let under = |i: usize, inward: f64, depth: f64| {
                let to = crate::math::sub3(centres[i], pts[i]);
                let far = crate::math::norm3(to);
                let step = if far > 0.0 { scale3(to, inward.min(0.5 * far) / far) } else { [0.0; 3] };
                add3(add3(pts[i], step), scale3(nrms[i], -depth))
            };
            // On the face itself too: beside a sample over a wall of no thickness (a bore tangent
            // to its face) the face is Ink's surface, with next to nothing under it.
            let ways = [
                (0.0, hair),
                (0.0, chord),
                (0.0, tol),
                (0.1 * tol, 0.0),
                (0.1 * tol, hair),
                (0.1 * tol, chord),
                (0.7 * tol, 0.0),
                (0.7 * tol, hair),
                (0.7 * tol, chord),
                (0.7 * tol, 0.7 * tol),
            ];
            let inward = pending(&proof).into_iter().flat_map(|i| ways.map(|(inward, depth)| (i, under(i, inward, depth)))).collect();
            prove(&mut proof, inward, "unresolved_inward")?;
            let down = pending(&proof)
                .into_iter()
                .filter(|&i| ev.unit_grads[i] != [0.0; 3])
                .map(|i| (i, add3(add3(pts[i], scale3(nrms[i], -0.03 * tol)), scale3(ev.unit_grads[i], -0.96 * tol))))
                .collect();
            prove(&mut proof, down, "unresolved_slope")?;
            let round = pending(&proof)
                .into_iter()
                .flat_map(|i| {
                    let (at, n) = (pts[i], nrms[i]);
                    let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
                    let u = crate::math::normalize3(crate::math::cross3(a, n));
                    let v = crate::math::cross3(n, u);
                    (0..32).map(move |k| {
                        let (sn, cs) = (std::f64::consts::TAU * (k / 2) as f64 / 16.0).sin_cos();
                        let depth = if k % 2 == 0 { 0.0 } else { 0.1 * tol };
                        (i, add3(add3(at, scale3(n, -depth)), add3(scale3(u, 0.99 * tol * cs), scale3(v, 0.99 * tol * sn))))
                    })
                })
                .collect();
            prove(&mut proof, round, "unresolved_round")?;
            unproven = pending(&proof).into_iter().map(|i| pts[i]).collect();
            let mut joins = vec![false; d.len()];
            for &i in &off {
                joins[i] = true;
                s2i_dists.push(d[i]);
                p.s_pts.push(pts[i]);
                p.s_nrms.push(nrms[i]);
                p.s_sids.push(sids[i]);
                p.s_fids.push(fids[i]);
            }
            for i in (0..d.len()).filter(|&i| !joins[i]) {
                read.push(pts[i]);
                read_max = read_max.max(d[i]);
            }
            material = proof.into_iter().flatten().collect();
        }
        p.unresolved = Some(UnresolvedProbes { boxes, start, spacing, reach, whole, read, read_max, material, unproven });
    }
    // An edge sample off by more than the tolerance stands where Ink's field may be no distance
    // (it jumps at a `repeat-polar` wedge's wall) and its tessellation the least faithful (a
    // sphere's triangles at its poles reach microns past its trimmed edge). Put on its exact
    // face, it is within the tolerance of Ink's surface where a ray from there, along its face's
    // normal, an axis or a cube diagonal, meets that surface within the tolerance. A ray's hit is
    // never nearer than the surface, so a feature the STEP lacks along its edge still reads off.
    // Many of these run along a face, so they pass over material thinner than a thousandth of the
    // tolerance: missing some can only leave a sample reading off.
    let tol = p.opts.tol_mm;
    let edges = p.s2i_end.saturating_sub(p.edge_samples.0)..p.s2i_end;
    let off: Vec<usize> = edges.filter(|&i| s2i_dists.get(i).is_some_and(|d| !(*d <= tol))).collect();
    let mut ray_cleared = Vec::new();
    if !off.is_empty() {
        let faces: Vec<[usize; 1]> = off.iter().map(|&i| [p.s_fids[i]]).collect();
        let queries: Vec<(&PlacedSolid, &[usize], [f64; 3])> = off.iter().zip(&faces).map(|(&i, f)| (&p.step.bodies[p.s_sids[i]], f.as_slice(), p.s_pts[i])).collect();
        let on: Vec<[f64; 3]> = off.iter().zip(pool.closest(&queries)).map(|(&i, r)| r.ok().flatten().map_or(p.s_pts[i], |(q, _)| q)).collect();
        let k = 1.0 / 3f64.sqrt();
        let mut dirs: Vec<[f64; 3]> = vec![[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];
        dirs.extend((0..8).map(|c| [if c & 1 == 0 { k } else { -k }, if c & 2 == 0 { k } else { -k }, if c & 4 == 0 { k } else { -k }]));
        let per = dirs.len() + 2;
        let rays: Vec<([f64; 3], [f64; 3])> =
            off.iter().zip(&on).flat_map(|(&i, &q)| dirs.iter().copied().chain([p.s_nrms[i], p.s_nrms[i].map(|v| -v)]).map(move |d| (q, d))).collect();
        let hits = ink_ray(ctx, ink_path, &rays, &p.item_dir, "edge_rays", p.opts.target.as_deref(), &p.opts.params, Some(1e-3 * tol))?;
        for (j, (&i, &q)) in off.iter().zip(&on).enumerate() {
            let nearest = hits[j * per..(j + 1) * per].iter().flatten().map(|(h, _)| crate::math::norm3(crate::math::sub3(*h, q))).fold(f64::INFINITY, f64::min);
            if nearest <= tol {
                ray_cleared.push((i, nearest));
            }
        }
    }
    // Fitted evidence must bracket points on the written faces, not their tessellation.
    let refine = if p.opts.freeform { (0..p.s_pts.len()).collect() } else { refinement_indices(&s2i_dists, p.opts.tol_mm) };
    let mut s2i_refine_pts = Vec::with_capacity(refine.len());
    let mut s2i_refine_orig_idx = Vec::with_capacity(refine.len());
    let mut planar_oracles: HashMap<(usize, usize), Option<PlanarFaceOracle>> = HashMap::new();
    let mut rem_refine: Vec<usize> = Vec::with_capacity(refine.len());
    for &idx in &refine {
        let key = (p.s_sids[idx], p.s_fids[idx]);
        let oracle = planar_oracles
            .entry(key)
            .or_insert_with(|| p.step.face_meshes.iter().find(|m| m.solid_idx == key.0 && m.face_idx == key.1 && m.tris.len() >= 64).and_then(PlanarFaceOracle::from_mesh));
        if let Some((to_pt, _)) = oracle.as_ref().and_then(|o| o.project_interior(p.s_pts[idx], 0.15)) {
            s2i_refine_pts.push(to_pt);
            s2i_refine_orig_idx.push(idx);
            if p.opts.freeform {
                p.s_pts[idx] = to_pt;
            }
        } else {
            rem_refine.push(idx);
        }
    }
    let faces: Vec<[usize; 1]> = rem_refine.iter().map(|&idx| [p.s_fids[idx]]).collect();
    let queries: Vec<(&PlacedSolid, &[usize], [f64; 3])> = rem_refine.iter().zip(&faces).map(|(&idx, f)| (&p.step.bodies[p.s_sids[idx]], f.as_slice(), p.s_pts[idx])).collect();
    for (&idx, r) in rem_refine.iter().zip(pool.closest(&queries)) {
        if let Ok(Some((to_pt, _))) = r {
            s2i_refine_pts.push(to_pt);
            s2i_refine_orig_idx.push(idx);
            if p.opts.freeform {
                p.s_pts[idx] = to_pt;
            }
        } else if p.opts.freeform {
            return Err(format!("Cannot project fitted sample {idx} onto its STEP face"));
        }
    }
    // Where Ink's field is no distance (it jumps across a fold, as round a serrated
    // washer's overlapping teeth), it need not be 0 on its solid's boundary: a STEP sample
    // is on that boundary, to within 2 um, where the field changes sign 2 um to either side
    // of it along the face normal.
    let mut s2i_sides = Vec::new();
    let mut s2i_sides_idx = Vec::new();
    for (idx, &d) in s2i_dists.iter().enumerate() {
        if d > 2e-3 {
            let (q, n) = (p.s_pts[idx], p.s_nrms[idx]);
            s2i_sides.push([q[0] + 2e-3 * n[0], q[1] + 2e-3 * n[1], q[2] + 2e-3 * n[2]]);
            s2i_sides.push([q[0] - 2e-3 * n[0], q[1] - 2e-3 * n[1], q[2] - 2e-3 * n[2]]);
            s2i_sides_idx.push(idx);
        }
    }

    // At a shoulder made by a discontinuous select, the face normal can
    // run along the adjacent wall. Bracket the projected point along the
    // four cube diagonals too, within the same 2 um ball. A sign change
    // along any diameter proves the boundary lies in that ball.
    let a = 2e-3 / 3f64.sqrt();
    for (&idx, &q) in s2i_refine_orig_idx.iter().zip(&s2i_refine_pts) {
        if s2i_dists[idx] > tol {
            for v in [[a, a, a], [a, a, -a], [a, -a, a], [a, -a, -a]] {
                s2i_sides.push(add3(q, v));
                s2i_sides.push(crate::math::sub3(q, v));
                s2i_sides_idx.push(idx);
            }
        }
    }

    let mut s2i_bracket = Vec::new();
    if p.opts.freeform {
        s2i_bracket.reserve(p.s_pts.len() * 2 * super::FREEFORM_BRACKETS.len());
        for (q, n) in p.s_pts.iter().zip(&p.s_nrms) {
            for f in super::FREEFORM_BRACKETS {
                let o = f * p.opts.tol_mm;
                s2i_bracket.push([q[0] + o * n[0], q[1] + o * n[1], q[2] + o * n[2]]);
                s2i_bracket.push([q[0] - o * n[0], q[1] - o * n[1], q[2] - o * n[2]]);
            }
        }
    }

    // Combine 6-face grid rays + all bore radial rays into ONE `ink_ray` batch!
    let mut all_rays = build_grid_rays(b_info.min_mm, b_info.max_mm);
    let n_grid_rays = all_rays.len();
    let mut cyl_ray_indices = Vec::with_capacity(p.cyl_specs.len());
    for cs in &p.cyl_specs {
        let mut slots = [None; 4];
        if cs.cyl.kind == "bore" {
            for (k, (foot, dir)) in cs.rays.iter().enumerate() {
                let origin = cs.ray_starts().enumerate().find_map(|(i, r)| {
                    let v = batch_ev?.values.get(cs.inner_start + i * 4 + k)?;
                    (*v > 1e-4).then(|| crate::math::add3(*foot, crate::math::scale3(*dir, r)))
                });
                if let Some(o) = origin {
                    slots[k] = Some(all_rays.len());
                    all_rays.push((o, *dir));
                }
            }
        }
        cyl_ray_indices.push(slots);
    }

    let (i_pts, i_nrms) = sample_triangles(&mesh.tris, p.opts.samples.min(2500), &mut p.rng);

    Ok((
        s2i_dists,
        Wave2In {
            item_dir: p.item_dir.clone(),
            opts: p.opts.clone(),
            auto_res: p.auto_res,
            all_rays,
            n_grid_rays,
            cyl_ray_indices,
            i_pts,
            i_nrms,
            s2i_refine_pts,
            s2i_refine_orig_idx,
            s2i_sides,
            s2i_sides_idx,
            s2i_bracket,
            bbox_probe: bbox_probe(p.step.bounds_min_mm, p.step.bounds_max_mm, b_info, p.opts.tol_mm),
            ray_cleared,
        },
    ))
}

// A flush cut can touch zero on the cutter cap without entering material.
// Look across exact zeros for opposite signs, including crossings on a grid node.
fn crossings(row: &[f64]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let nonzero = row.iter().copied().enumerate().filter(|&(_, v)| v != 0.0);
    nonzero.clone().zip(nonzero.skip(1)).filter_map(|((i, a), (j, b))| ((a < 0.0) != (b < 0.0)).then_some((i, j)))
}

#[test]
fn cutter_cap_is_not_a_boundary_but_the_countersink_is() {
    let row = [0.1, -0.0, 0.1, -0.1, 0.0, -0.1, 0.0, 0.1];
    assert_eq!(crossings(&row).collect::<Vec<_>>(), [(2, 3), (5, 7)]);
}

/// Scan along each sample's normal within `±2 * auto_res` and bisect to `< 1 µm` onto Ink's
/// zero crossing (for non-distance / folded fields where Newton stalls). For each input sample:
/// - `Some(pt)` = verified boundary point (either `current[i]` already brackets a sign change
///   within `±2 µm`, or bisected onto the nearest sign change along `dirs[i]`),
/// - `None` = no sign change within `±2 * auto_res` (non-boundary zero; caller counts toward
///   the 5% interior-sample cap).
///
/// Returns `None` if an `ink eval` call fails.
pub(super) fn bisect_samples_to_zero(
    ctx: &InkCtx,
    ink_path: &Path,
    item_dir: &Path,
    target: Option<&str>,
    params: &[String],
    auto_res: f64,
    current: &[[f64; 3]],
    origins: &[[f64; 3]],
    dirs: &[[f64; 3]],
    tag: &str,
) -> Option<Vec<Option<[f64; 3]>>> {
    if current.is_empty() {
        return Some(Vec::new());
    }
    let h = 2.0 * auto_res;
    let at = |i: usize, t: f64| -> [f64; 3] {
        let (o, n) = (origins[i], dirs[i]);
        [o[0] + t * n[0], o[1] + t * n[1], o[2] + t * n[2]]
    };
    let eval = |pts: &[[f64; 3]], name: &str| -> Option<Vec<f64>> {
        if pts.is_empty() {
            return Some(Vec::new());
        }
        ink_eval(ctx, ink_path, pts, item_dir, name, target, params).ok().filter(|ev| ev.values.len() == pts.len()).map(|ev| ev.values)
    };
    const K: usize = 24;
    let coarse = |k: usize| -h + 2.0 * h * k as f64 / K as f64;
    let fine = |k: usize| (-2.0 * h + 4.0 * h * k as f64 / K as f64) / K as f64;
    let mut scan = Vec::with_capacity(current.len() * (2 * K + 5));
    for i in 0..current.len() {
        let (q, n) = (current[i], dirs[i]);
        scan.push(q);
        scan.push([q[0] + 2e-3 * n[0], q[1] + 2e-3 * n[1], q[2] + 2e-3 * n[2]]);
        scan.push([q[0] - 2e-3 * n[0], q[1] - 2e-3 * n[1], q[2] - 2e-3 * n[2]]);
        for k in 0..=K {
            scan.push(at(i, coarse(k)));
        }
        for k in 0..=K {
            scan.push(at(i, fine(k)));
        }
    }
    let vs = eval(&scan, &format!("{tag}_scan"))?;
    let mut brackets: Vec<Option<(f64, f64)>> = vec![None; current.len()];
    let mut on_boundary = vec![false; current.len()];
    for (i, all) in vs.chunks(2 * K + 5).enumerate() {
        if all[0].abs() <= 1e-4 && crossings(&all[1..3]).next().is_some() {
            on_boundary[i] = true;
            continue;
        }
        let mut best: Option<(f64, f64)> = None;
        for (row, t) in [(&all[3..K + 4], &coarse as &dyn Fn(usize) -> f64), (&all[K + 4..], &fine as &dyn Fn(usize) -> f64)] {
            for (lo, hi) in crossings(row) {
                let (ta, tb) = (t(lo), t(hi));
                if best.is_none_or(|(a, b)| (ta + tb).abs() < (a + b).abs()) {
                    best = Some((ta, tb));
                }
            }
        }
        brackets[i] = best;
    }
    for round in 0..3 {
        let mut pts = Vec::new();
        for (i, b) in brackets.iter().enumerate() {
            if let Some((a, bb)) = *b {
                for k in 0..=9 {
                    pts.push(at(i, a + (bb - a) * k as f64 / 9.0));
                }
            }
        }
        let vs = eval(&pts, &format!("{tag}_bisect_{round}"))?;
        let mut it = vs.chunks(10);
        for b in brackets.iter_mut() {
            let Some((a, bb)) = *b else { continue };
            let (lo, hi) = crossings(it.next()?).next()?;
            *b = Some((a + (bb - a) * lo as f64 / 9.0, a + (bb - a) * hi as f64 / 9.0));
        }
    }
    let mut out = Vec::with_capacity(current.len());
    for i in 0..current.len() {
        if on_boundary[i] {
            out.push(Some(current[i]));
        } else if let Some((a, b)) = brackets[i] {
            out.push(Some(at(i, 0.5 * (a + b))));
        } else {
            out.push(None);
        }
    }
    Some(out)
}

/// Phase 4 worker task 0: batched `ink_ray`, 2-step Newton isosurface projection, BVH distance,
/// and sign-change scan/bisection fallback for folded/non-distance fields.
pub(super) fn run_wave2_rays_and_proj(ctx: &InkCtx, ink_path: &Path, w2i: &Wave2In, bvh: &TriBvh, mesh: &InkMesh) -> RayAndProjOut {
    let ray_res = if w2i.all_rays.is_empty() {
        Ok(Vec::new())
    } else {
        ink_ray(ctx, ink_path, &w2i.all_rays, &w2i.item_dir, "verify_rays", w2i.opts.target.as_deref(), &w2i.opts.params, None)
    };
    let mut i_pts = w2i.i_pts.clone();
    // Where each sample came from and which way its surface faces: a mesh triangle's
    // normal, or a grid ray's direction.
    let mut i_origin = w2i.i_pts.clone();
    let mut i_dir = w2i.i_nrms.clone();
    if let Ok(hits) = &ray_res {
        for (k, hit) in hits.iter().take(w2i.n_grid_rays).enumerate() {
            if let Some((pt, _)) = hit {
                i_pts.push(*pt);
                i_origin.push(*pt);
                i_dir.push(w2i.all_rays[k].1);
            }
        }
    }
    // A gap absent from both meshes can be unreachable by outside rays.
    // One region can merge many cells. Its witness may point at a nearby bore
    // instead of the missing cavity. Scan the field gradient in each octant
    // too, keeping only sign changes. At most 16 regions, in the same batch.
    // Extra crossings must not dilute the 5% limit on dropped samples.
    let probe_start = i_pts.len();
    if mesh.multiple_shells {
        i_pts.extend(super::sampling::shell_probes(&mesh.tris));
    }
    for region in &mesh.unresolved {
        i_pts.push(region.at);
        let (lo, hi) = region.bounds;
        for octant in 0..8 {
            i_pts.push(std::array::from_fn(|k| {
                let t = if octant & (1 << k) == 0 { 0.25 } else { 0.75 };
                lo[k] + t * (hi[k] - lo[k])
            }));
        }
    }
    i_origin.extend_from_slice(&i_pts[probe_start..]);
    // Project Ink samples onto exact Ink f = 0 isosurface (2 Newton steps; step 2 only on unconverged points)
    // The STEP side's reads of Ink's field ride along with the first step (one `ink` call:
    // each point's value is its own, whatever is read beside it).
    let s2i_pts = s2i_points(w2i);
    let mut s2i_ev: Option<InkEvalResult> = None;
    let mut proj_err: Option<String> = None;
    if i_pts.is_empty() && !s2i_pts.is_empty() {
        s2i_ev = ink_eval(ctx, ink_path, &s2i_pts, &w2i.item_dir, "step_to_ink", w2i.opts.target.as_deref(), &w2i.opts.params).ok();
    }
    if !i_pts.is_empty() {
        match ink_eval(ctx, ink_path, &[&i_pts[..], &s2i_pts[..]].concat(), &w2i.item_dir, "ink_proj_0", w2i.opts.target.as_deref(), &w2i.opts.params)
            .map(|ev| split_rows(ev, i_pts.len()))
        {
            Ok((ev0, rest)) => {
                s2i_ev = Some(rest);
                let mut step1_idxs = Vec::new();
                let mut step1_pts = Vec::new();
                i_dir.extend(ev0.unit_grads[probe_start..].iter().map(|&g| if g == [0.; 3] { [1., 0., 0.] } else { g }));
                for j in 0..probe_start {
                    let d = ev0.signed_dists[j];
                    let g = ev0.unit_grads[j];
                    if d.is_finite() && d.abs() < w2i.auto_res * 2.0 {
                        i_pts[j][0] -= d * g[0];
                        i_pts[j][1] -= d * g[1];
                        i_pts[j][2] -= d * g[2];
                        if d.abs() > 1e-5 {
                            step1_idxs.push(j);
                            step1_pts.push(i_pts[j]);
                        }
                    }
                }
                if !step1_pts.is_empty() {
                    match ink_eval(ctx, ink_path, &step1_pts, &w2i.item_dir, "ink_proj_1", w2i.opts.target.as_deref(), &w2i.opts.params) {
                        Ok(ev1) => {
                            for (k, &orig_j) in step1_idxs.iter().enumerate() {
                                let d = ev1.signed_dists[k];
                                let g = ev1.unit_grads[k];
                                if d.is_finite() && d.abs() < w2i.auto_res * 2.0 {
                                    i_pts[orig_j][0] -= d * g[0];
                                    i_pts[orig_j][1] -= d * g[1];
                                    i_pts[orig_j][2] -= d * g[2];
                                }
                            }
                        }
                        Err(e) => proj_err = Some(e),
                    }
                }
            }
            Err(e) => proj_err = Some(e),
        }
    }
    let i2s_dists: Result<Vec<f64>, String> = match proj_err {
        Some(e) => Err(e),
        None => Ok(i_pts.iter().map(|&pt| bvh.min_dist(pt)).collect()),
    };
    // Newton's step assumes a distance-like field. Where Ink's is not (folded belt and
    // pulley fields, zeros it touches inside its solid), a sample can stall off the surface
    // or land on a zero that bounds nothing. Every sample left off the STEP is instead put
    // on Ink's boundary by a sign change of its field along the sample's normal, bisected
    // to under a micron; a sample with no sign change within two mesh cells is no point of
    // Ink's boundary and is dropped (counted, and failing the gate past 5%).
    let (i_pts, i2s_dists, interior) = match i2s_dists {
        Ok(mut d) if i_origin.len() == i_pts.len() && i_dir.len() == i_pts.len() => {
            let far: Vec<usize> = (0..d.len()).filter(|&j| j >= probe_start || (d[j] > 2e-3 && i_dir[j] != [0.0; 3])).collect();
            let gather = |pts: &[[f64; 3]]| far.iter().map(|&j| pts[j]).collect::<Vec<_>>();
            let projected = bisect_samples_to_zero(
                ctx,
                ink_path,
                &w2i.item_dir,
                w2i.opts.target.as_deref(),
                &w2i.opts.params,
                w2i.auto_res,
                &gather(&i_pts),
                &gather(&i_origin),
                &gather(&i_dir),
                "ink",
            );
            let mut drop = HashSet::new();
            // A failed scan leaves the original distances in place for exact refinement.
            if let Some(points) = projected {
                for (j, point) in far.into_iter().zip(points) {
                    if let Some(pt) = point {
                        i_pts[j] = pt;
                        d[j] = bvh.min_dist(pt);
                    } else if j < w2i.i_pts.len() || j >= probe_start {
                        // A grid ray's hit is a crossing the ray caster found: never dropped.
                        drop.insert(j);
                    }
                }
            } else if probe_start < i_pts.len() {
                return (ray_res, Vec::new(), Err("Ink could not check a mesh shell or unresolved region".into()), (0, probe_start), s2i_split(w2i, s2i_ev));
            }
            let interior = drop.iter().filter(|&&j| j < probe_start).count();
            let keep: Vec<usize> = (0..i_pts.len()).filter(|j| !drop.contains(j)).collect();
            (keep.iter().map(|&j| i_pts[j]).collect::<Vec<_>>(), Ok(keep.iter().map(|&j| d[j]).collect()), interior)
        }
        other => (i_pts, other, 0),
    };
    (ray_res, i_pts, i2s_dists, (interior, probe_start), s2i_split(w2i, s2i_ev))
}
