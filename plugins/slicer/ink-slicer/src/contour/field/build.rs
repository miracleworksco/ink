//! Construction of [`SliceField2D`] from a 3D SDF slice (contour extraction, adaptive curvature
//! refinement, hidden-air resolution, primitive fitting, and BVH build).

use super::SliceField2D;
use super::bvh::{PrimBbox, PrimBvh, PrimGeom};
use crate::arc_fit::{
    ContourPrimitive, arc_cardinal_extrema, arc_sweep_angle, fit_loop_primitives,
};
use crate::contour::ContourLoop;
use crate::contour::geom::hypot2;
use crate::contour::hidden::resolve_hidden;
use crate::contour::iso::extract_iso_contours_in_bounds;
use crate::sdf::SdfField;
use ink_core::V3;
use ink_core::eval::{eval_grads, eval_points};
use ink_core::tape::Tape;
use ink_kernel::query::focus;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, OnceLock};

impl SliceField2D {
    /// Extract the exact 0-level boundary `C_0(z_bed)` from the 3D Ink SDF and construct
    /// the exact 2D horizontal signed distance field on slice plane `z_bed`.
    pub fn from_slice(sdf: &SdfField, slice_tape: Arc<Tape>, z_bed: f64, h: f64) -> Self {
        let (bed_lo, bed_hi) = sdf.bed_bounds();
        let mut hidden_air = Vec::new();
        let mut c0_loops = extract_iso_contours_in_bounds(
            sdf,
            &slice_tape,
            z_bed,
            0.0,
            h,
            [bed_lo[0], bed_lo[1]],
            [bed_hi[0], bed_hi[1]],
            Some(&mut hidden_air),
        );
        // Adaptively refine compact high-curvature C_0 loops (e.g., miniature gear splines)
        // whose chord midpoints deviate from the exact 3D SDF by more than 0.004 mm.
        let h_fine = (0.35 * h).clamp(0.025, 0.05);
        if h_fine < h * 0.8 {
            refine_curved_loops(sdf, &slice_tape, z_bed, h, h_fine, &mut c0_loops);
        }
        // Air narrower than the grid that dual contouring bridged as solid (a slit between two
        // faces that barely part): re-extract the loops around it until it is resolved.
        if !hidden_air.is_empty() {
            // Never coarser than the curvature refinement above, whose loops it may replace.
            let first_step = (0.5 * h).min(h_fine);
            c0_loops = resolve_hidden(
                h,
                first_step,
                c0_loops,
                hidden_air,
                false,
                |win, step, found| {
                    extract_iso_contours_in_bounds(
                        sdf,
                        &slice_tape,
                        z_bed,
                        0.0,
                        step,
                        win.0,
                        win.1,
                        Some(found),
                    )
                },
            );
        }

        let mut prims = Vec::new();
        let mut blo = [f64::INFINITY; 2];
        let mut bhi = [f64::NEG_INFINITY; 2];

        let off = sdf.bed_offset();
        let z_model = z_bed - off[2];
        for (loop_id, lp) in c0_loops.iter().enumerate() {
            let mut llo = [f64::INFINITY; 2];
            let mut lhi = [f64::NEG_INFINITY; 2];
            for &p in &lp.pts {
                llo[0] = llo[0].min(p[0]);
                llo[1] = llo[1].min(p[1]);
                lhi[0] = lhi[0].max(p[0]);
                lhi[1] = lhi[1].max(p[1]);
                blo[0] = blo[0].min(p[0]);
                blo[1] = blo[1].min(p[1]);
                bhi[0] = bhi[0].max(p[0]);
                bhi[1] = bhi[1].max(p[1]);
            }
            // Fit exact SDF-verified arcs on C_0 using a tape narrowed to this loop's bbox.
            let is_hole = lp.is_hole();
            let loop_tape = if slice_tape.len() > 64 && llo[0].is_finite() {
                let pad = 0.5;
                focus(
                    &slice_tape,
                    sdf.ctx(),
                    [llo[0] - pad - off[0], llo[1] - pad - off[1], z_model],
                    [lhi[0] + pad - off[0], lhi[1] + pad - off[1], z_model],
                )
            } else {
                slice_tape.clone()
            };
            let fitted = fit_loop_primitives(lp, sdf, &loop_tape, z_bed, true, 0.004);
            for fp in fitted {
                let pb = match fp {
                    ContourPrimitive::Line { start, end } => {
                        let lo = [start[0].min(end[0]), start[1].min(end[1])];
                        let hi = [start[0].max(end[0]), start[1].max(end[1])];
                        PrimBbox {
                            prim: PrimGeom::Line { a: start, b: end },
                            lo,
                            hi,
                            is_hole,
                            loop_id,
                        }
                    }
                    ContourPrimitive::Arc {
                        start,
                        end,
                        center,
                        radius,
                        ccw,
                    } => {
                        let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
                        let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
                        let sweep = arc_sweep_angle(a0, a1, ccw);
                        // A short arc can have a huge supporting circle. Index only the
                        // swept part, including its interior coordinate extrema.
                        let mut lo = start;
                        let mut hi = start;
                        for p in std::iter::once(end)
                            .chain(arc_cardinal_extrema(start, end, center, radius, ccw))
                        {
                            for k in 0..2 {
                                lo[k] = lo[k].min(p[k]);
                                hi[k] = hi[k].max(p[k]);
                            }
                        }
                        // Cover the 1e-9 angular slack in closest_point_on_arc_sq and
                        // roundoff in the ray's square root near a vertical extremum.
                        let pad = 8.0
                            * f64::EPSILON.sqrt()
                            * (radius + center[0].abs().max(center[1].abs()) + 1.0);
                        for k in 0..2 {
                            lo[k] -= pad;
                            hi[k] += pad;
                        }
                        PrimBbox {
                            prim: PrimGeom::Arc {
                                start,
                                end,
                                center,
                                radius,
                                a0,
                                sweep,
                                ccw,
                            },
                            lo,
                            hi,
                            is_hole,
                            loop_id,
                        }
                    }
                };
                pb.extend_grid_bounds(&mut blo, &mut bhi);
                prims.push(pb);
            }
        }

        if !blo[0].is_finite() {
            let (s_lo, s_hi) = sdf.bed_bounds();
            blo = [s_lo[0], s_lo[1]];
            bhi = [s_hi[0], s_hi[1]];
        }

        let bvh = PrimBvh::build(&prims);
        let c0_grid = super::C0Grid::new(blo, bhi, prims.len());
        Self {
            z_bed,
            blo,
            bhi,
            c0_loops,
            prims,
            bvh,
            c0_grid,
            slice_tape,
            ctx: sdf.ctx().clone(),
            bed_offset: sdf.bed_offset(),
            signs: OnceLock::new(),
            sign_queries: AtomicUsize::new(0),
        }
    }
}

fn refine_curved_loops(
    sdf: &SdfField,
    slice_tape: &Arc<Tape>,
    z_bed: f64,
    h: f64,
    h_fine: f64,
    c0_loops: &mut [ContourLoop],
) {
    let off = sdf.bed_offset();
    let z_model = z_bed - off[2];
    let ctx = sdf.ctx();
    // Snapshot original bboxes/centroids so refined replacements can match by bbox +
    // overlap and can never duplicate or steal a sibling/concentric loop (e.g., a
    // concentric gear and shaft sharing the same centroid).
    let orig_meta: Vec<(bool, [f64; 2], [f64; 2], [f64; 2], f64)> = c0_loops
        .iter()
        .map(|l| {
            let (lo, hi) = l.bbox();
            (l.is_hole(), lo, hi, l.centroid(), l.signed_area.abs())
        })
        .collect();
    let bbox_diff = |a_lo: [f64; 2], a_hi: [f64; 2], b_lo: [f64; 2], b_hi: [f64; 2]| {
        (a_lo[0] - b_lo[0]).abs()
            + (a_lo[1] - b_lo[1]).abs()
            + (a_hi[0] - b_hi[0]).abs()
            + (a_hi[1] - b_hi[1]).abs()
    };
    let mut claimed: Vec<([f64; 2], [f64; 2], [f64; 2])> = Vec::new();
    for (loop_idx, lp) in c0_loops.iter_mut().enumerate() {
        let n = lp.pts.len();
        if n < 3 {
            continue;
        }
        let mids: Vec<V3> = (0..n)
            .map(|i| {
                let a = lp.pts[i];
                let b = lp.pts[(i + 1) % n];
                [
                    0.5 * (a[0] + b[0]) - off[0],
                    0.5 * (a[1] + b[1]) - off[1],
                    z_model,
                ]
            })
            .collect();
        let mut vals = Vec::with_capacity(n);
        eval_points(slice_tape, ctx, &mids, &mut vals);
        // Fast pre-filter: since horizontal slope is clamped at >= 0.1, raw `|f| <= 0.0004`
        // guarantees horizontal deviation `|f| / |grad_xy| <= 0.004`.
        let suspect_mids: Vec<V3> = mids
            .iter()
            .zip(&vals)
            .filter_map(|(&m, &v)| (v.abs() > 0.0004).then_some(m))
            .collect();
        if suspect_mids.is_empty() {
            continue;
        }
        let max_dev = eval_grads(slice_tape, ctx, &suspect_mids)
            .into_iter()
            .map(|g| g[0].abs() / g[1].hypot(g[2]).max(0.1))
            .fold(0.0f64, f64::max);
        if max_dev <= 0.004 {
            continue;
        }
        let (orig_hole, lo, hi, orig_c, orig_area) = orig_meta[loop_idx];
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        if !(span <= 40.0) {
            continue;
        }
        // Pad generously (6*h) so acute needle tips clipped off on the coarse grid
        // stay completely inside the refined box instead of hitting its border.
        let ref_pad = 6.0 * h;
        let refined = extract_iso_contours_in_bounds(
            sdf,
            slice_tape,
            z_bed,
            0.0,
            h_fine,
            [lo[0] - ref_pad, lo[1] - ref_pad],
            [hi[0] + ref_pad, hi[1] + ref_pad],
            None,
        );
        let score = |r: &ContourLoop| -> Option<f64> {
            if r.is_hole() != orig_hole {
                return None;
            }
            let (rlo, rhi) = r.bbox();
            // Refined loop must overlap the original loop's bbox and stay inside
            // the padded refinement box.
            if rhi[0] < lo[0]
                || rlo[0] > hi[0]
                || rhi[1] < lo[1]
                || rlo[1] > hi[1]
                || rlo[0] < lo[0] - ref_pad - h
                || rhi[0] > hi[0] + ref_pad + h
                || rlo[1] < lo[1] - ref_pad - h
                || rhi[1] > hi[1] + ref_pad + h
            {
                return None;
            }
            let rc = r.centroid();
            let bd = bbox_diff(lo, hi, rlo, rhi);
            let cd = hypot2(rc, orig_c);
            // Reject concentric or unrelated loops whose bbox is far closer to
            // another original loop of the same orientation or already claimed.
            let my_err = bd + cd;
            if orig_meta
                .iter()
                .enumerate()
                .any(|(j, &(oh, olo, ohi, oc, _))| {
                    j != loop_idx
                        && oh == orig_hole
                        && bbox_diff(olo, ohi, rlo, rhi) + hypot2(rc, oc) < my_err
                })
            {
                return None;
            }
            if claimed.iter().any(|&(clo, chi, cc)| {
                bbox_diff(clo, chi, rlo, rhi) + hypot2(rc, cc) < 2.0 * h_fine
            }) {
                return None;
            }
            // Area sanity: a refined loop cannot shrink by >50% or explode by
            // >6x relative to the coarse loop (acute needle tips add area, never
            // swap a small shaft for an enclosing outer ring).
            let ra = r.signed_area.abs();
            if ra < 0.5 * orig_area || (orig_area > 0.2 && ra > 6.0 * orig_area) {
                return None;
            }
            (cd < 4.0 * h && bd < 2.0 * ref_pad + 4.0 * h).then_some(my_err)
        };
        if let Some((best, _)) = refined
            .into_iter()
            .filter_map(|r| score(&r).map(|s| (r, s)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            let (blo_r, bhi_r) = best.bbox();
            claimed.push((blo_r, bhi_r, best.centroid()));
            *lp = best;
        }
    }
}
