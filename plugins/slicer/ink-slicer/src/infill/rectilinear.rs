mod boundary;
mod order;

use self::boundary::{extract_boundary_loops, extract_parallel_walls, trim_narrow_channels};
use self::order::{ScanSeg, emit_monotonic_islands};
use super::FillPolyline;
use super::segments::{project_box_uv, scan_row_intervals};
use crate::contour::{hypot2, point_to_segment_distance};
use crate::contour::{union_join, union_root};
use std::f64::consts::SQRT_2;

/// One raw scanline interval inside `in_region`, `lo`/`hi` at ascending `u`.
struct RowSeg {
    u_lo: f64,
    u_hi: f64,
    lo: [f64; 2],
    hi: [f64; 2],
}

/// PCA principal-axis check for constant-width high-aspect-ratio ribs (3–6 mm strips at any
/// rotation angle), excluding tapered wedges whose walls already meet ±45° scanlines cleanly.
fn pca_rib_axis(
    raw_segs: &[RowSeg],
    raw_row_start: &[usize],
    dir: [f64; 2],
    spacing: f64,
) -> Option<([f64; 2], [f64; 2])> {
    if raw_segs.len() < 8 {
        return None;
    }
    let n_rows = raw_row_start.len().saturating_sub(1);
    let mut parent: Vec<usize> = (0..raw_segs.len()).collect();
    for r in 0..n_rows.saturating_sub(1) {
        for a in raw_row_start[r]..raw_row_start[r + 1] {
            for b in raw_row_start[r + 1]..raw_row_start[r + 2] {
                if raw_segs[a].u_lo <= raw_segs[b].u_hi + spacing
                    && raw_segs[b].u_lo <= raw_segs[a].u_hi + spacing
                {
                    union_join(&mut parent, a, b);
                }
            }
        }
    }
    let r0 = union_root(&mut parent, 0);
    if !(1..raw_segs.len()).all(|i| union_root(&mut parent, i) == r0) {
        return None;
    }
    let (mut sum_len, mut max_len) = (0.0, 0.0f64);
    for s in raw_segs {
        let l = s.u_hi - s.u_lo;
        sum_len += l;
        max_len = max_len.max(l);
    }
    if sum_len / raw_segs.len() as f64 >= 13.0 * spacing || max_len >= 14.0 * spacing {
        return None;
    }
    let long_thresh = 0.75 * max_len;
    let long_rows: Vec<&RowSeg> = raw_segs
        .iter()
        .filter(|s| s.u_hi - s.u_lo >= long_thresh)
        .collect();
    if long_rows.len() < 4 || long_rows.len() * 2 < raw_segs.len() {
        return None;
    }
    let lf = long_rows.len() as f64;
    let pmx = long_rows
        .iter()
        .map(|s| 0.5 * (s.lo[0] + s.hi[0]))
        .sum::<f64>()
        / lf;
    let pmy = long_rows
        .iter()
        .map(|s| 0.5 * (s.lo[1] + s.hi[1]))
        .sum::<f64>()
        / lf;
    let (mut cxx, mut cxy, mut cyy) = (0.0, 0.0, 0.0);
    for s in &long_rows {
        let (dx, dy) = (
            0.5 * (s.lo[0] + s.hi[0]) - pmx,
            0.5 * (s.lo[1] + s.hi[1]) - pmy,
        );
        cxx += dx * dx;
        cxy += dx * dy;
        cyy += dy * dy;
    }
    let tr = cxx + cyy;
    let disc = ((cxx - cyy).powi(2) + 4.0 * cxy * cxy).sqrt();
    let (lam_max, lam_min) = (0.5 * (tr + disc), (0.5 * (tr - disc)).max(0.0));
    let (ax, ay) = if cxy.abs() > 1e-12 {
        (lam_max - cyy, cxy)
    } else if cxx >= cyy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    let al = ax.hypot(ay);
    if al <= 1e-12 || lam_max <= 16.0 * lam_min.max(1e-6) {
        return None;
    }
    let axis_dir = [ax / al, ay / al];
    let (mut t_min, mut t_max) = (f64::INFINITY, f64::NEG_INFINITY);
    for s in raw_segs {
        let t = 0.5 * (s.lo[0] + s.hi[0]) * axis_dir[0] + 0.5 * (s.lo[1] + s.hi[1]) * axis_dir[1];
        t_min = t_min.min(t);
        t_max = t_max.max(t);
    }
    if (t_max - t_min) >= 4.0 * max_len
        && (axis_dir[0] * dir[0] + axis_dir[1] * dir[1]).abs() < 0.95
    {
        Some((axis_dir, [-axis_dir[1], axis_dir[0]]))
    } else {
        None
    }
}

/// Fill a region given by `in_region` using **True Monotonic Line**:
///
/// 1. Extract oriented closed skin perimeter loops `Gamma_0 = partial Omega_0` (exact 15% wall
///    overlap, sharp-corner apex snapped, subdivided to `<= 0.85 mm`, zero 180° backtracks, zero
///    corner or bore pinholes by construction).
/// 2. Collapse narrow channels (`W < 1.12 p`, e.g. 2.5–3.0 mm strips and tapered wedge tips) cleanly
///    out of `Gamma_0` and raw rows so the shared medial graph fills them with a single exact-width
///    variable medial bead.
/// 3. Erode `Omega_0` inward along each scanline by `du = min(0.47 p / sin(theta), 0.47 * sqrt(2) * p)`
///    and emit **unconnected monotonic scanlines** inside `Omega_1` (alternating boustrophedon
///    direction, ~0.53 mm non-extruding step-overs, zero extruded turnarounds, zero doubled rim
///    ridges). Long parallel edges clip overlapping rows and size the adjacent row to its exact
///    Voronoi coverage territory (phase-invariant volume and zero pinholes).
/// 4. Order island-by-island (nearest-first), rotating outer `Gamma_0` loops to touch the first
///    scanline and emitting hole `Gamma_0` loops inline when the cursor arrives beside them.
#[allow(clippy::too_many_arguments)]
pub(super) fn generate_rectilinear_region<F: Fn([f64; 2]) -> bool>(
    blo: [f64; 3],
    bhi: [f64; 3],
    roi: Option<([f64; 2], [f64; 2])>,
    dir: [f64; 2],
    perp: [f64; 2],
    bead_width_mm: f64,
    spacing_mm: f64,
    min_var_width_mm: f64,
    max_var_width_mm: f64,
    in_region: F,
) -> Vec<FillPolyline> {
    generate_rectilinear_core(
        blo,
        bhi,
        roi,
        dir,
        perp,
        bead_width_mm,
        spacing_mm,
        min_var_width_mm,
        max_var_width_mm,
        true,
        &in_region,
    )
}

#[allow(clippy::too_many_arguments)]
fn generate_rectilinear_core<F: Fn([f64; 2]) -> bool>(
    blo: [f64; 3],
    bhi: [f64; 3],
    roi: Option<([f64; 2], [f64; 2])>,
    dir: [f64; 2],
    perp: [f64; 2],
    bead_width_mm: f64,
    spacing_mm: f64,
    min_var_width_mm: f64,
    max_var_width_mm: f64,
    allow_realign: bool,
    in_region: &F,
) -> Vec<FillPolyline> {
    let spacing = spacing_mm;
    let (u_min, u_max, v_min, v_max) = project_box_uv(blo, bhi, dir, perp);
    let at = |u: f64, v: f64| [u * dir[0] + v * perp[0], u * dir[1] + v * perp[1]];
    let u_of = |p: [f64; 2]| p[0] * dir[0] + p[1] * dir[1];
    let v_of = |p: [f64; 2]| p[0] * perp[0] + p[1] * perp[1];

    // 1. Scan raw rows on `Omega_0` (`in_region`) at fused stadium pitch, keeping exact grid phase
    //    anchored to `(u_min, v_min)` while skipping rows and U ranges outside `roi`.
    let (sample_step, min_raw_len) = (0.5 * spacing, 0.25 * spacing);
    let (roi_u0, roi_u1, roi_v0, roi_v1) = if let Some((rlo, rhi)) = roi {
        let (ru0, ru1, rv0, rv1) = project_box_uv(
            [rlo[0], rlo[1], blo[2]],
            [rhi[0], rhi[1], bhi[2]],
            dir,
            perp,
        );
        // Snap U bounds outward onto exact `u_min + k * sample_step` lattice points so every
        // transition bracket `(prev_p, cur_p)` stays identical to scanning `[u_min, u_max]`.
        let k0 = (((ru0 - u_min) / sample_step).floor() - 1.0).max(0.0);
        let k1 = (((ru1 - u_min) / sample_step).ceil() + 1.0).max(k0);
        (
            (u_min + k0 * sample_step).max(u_min),
            (u_min + k1 * sample_step).min(u_max),
            rv0 - spacing,
            rv1 + spacing,
        )
    } else {
        (u_min, u_max, v_min, v_max)
    };
    let mut raw_segs: Vec<RowSeg> = Vec::new();
    let mut raw_row_start: Vec<usize> = Vec::new();
    let mut row = 0usize;
    let mut v = v_min + 0.5 * spacing;
    while v <= v_max {
        raw_row_start.push(raw_segs.len());
        if v >= roi_v0 && v <= roi_v1 && roi_u0 < roi_u1 {
            scan_row_intervals(
                roi_u0,
                roi_u1,
                v,
                sample_step,
                dir,
                perp,
                in_region,
                |lo, hi| {
                    if hypot2(lo, hi) >= min_raw_len {
                        raw_segs.push(RowSeg {
                            u_lo: u_of(lo),
                            u_hi: u_of(hi),
                            lo,
                            hi,
                        });
                    }
                },
            );
        }
        row += 1;
        v = v_min + (row as f64 + 0.5) * spacing;
    }
    raw_row_start.push(raw_segs.len());
    if raw_segs.is_empty() {
        return Vec::new();
    }

    // 2. Align constant-width 3–6 mm ribs longitudinally for rotation-invariant volume & quality.
    if allow_realign
        && let Some((axis_dir, axis_perp)) = pca_rib_axis(&raw_segs, &raw_row_start, dir, spacing)
    {
        return generate_rectilinear_core(
            blo,
            bhi,
            roi,
            axis_dir,
            axis_perp,
            bead_width_mm,
            spacing_mm,
            min_var_width_mm,
            max_var_width_mm,
            false,
            in_region,
        );
    }

    // 3. Extract `Gamma_0 = partial Omega_0` loops on the tight occupied AABB, collapse narrow
    //    channels (`W < 1.12 p`), and collect long parallel `Gamma_0` runs.
    let n_raw_rows = raw_row_start.len().saturating_sub(1);
    let (mut occ_u_min, mut occ_u_max) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut occ_v_min, mut occ_v_max) = (f64::INFINITY, f64::NEG_INFINITY);
    for s in &raw_segs {
        occ_u_min = occ_u_min.min(s.u_lo);
        occ_u_max = occ_u_max.max(s.u_hi);
        let sv = v_of(s.lo);
        occ_v_min = occ_v_min.min(sv);
        occ_v_max = occ_v_max.max(sv);
    }
    let pad = 1.2 * spacing;
    let raw_loops = extract_boundary_loops(
        (occ_u_min - pad).max(u_min),
        (occ_u_max + pad).min(u_max),
        (occ_v_min - pad).max(v_min),
        (occ_v_max + pad).min(v_max),
        u_min,
        v_min + 0.5 * spacing,
        v_min,
        spacing,
        &raw_segs,
        &raw_row_start,
        dir,
        perp,
        0.45 * spacing,
        0.004,
        0.85,
        in_region,
    );
    if raw_loops.is_empty() {
        return Vec::new();
    }
    let (perims, edge_kept_all) = trim_narrow_channels(&raw_loops, spacing, in_region);
    if perims.is_empty() {
        return Vec::new();
    }
    let par_walls = extract_parallel_walls(&perims, dir, perp);

    // Bucket raw `Gamma_0` edges by `v` row index for O(1) endpoint tangent angle lookup, and
    // record sharp `±u` corner apexes so the 2 rows straddling a 90° `±u` corner cap pullback.
    struct GammaEdge {
        a: [f64; 2],
        b: [f64; 2],
        sin_th: f64,
        kept: bool,
    }
    let mut g_edges: Vec<GammaEdge> = Vec::new();
    let mut row_edges: Vec<Vec<usize>> = vec![Vec::new(); n_raw_rows];
    let mut u_corners: Vec<[f64; 2]> = Vec::new();
    for (li, lp) in raw_loops.iter().enumerate() {
        let m = lp.len();
        let kept_flags = &edge_kept_all[li];
        for i in 0..m {
            let (p_prev, a, b) = (lp[(i + m - 1) % m], lp[i], lp[(i + 1) % m]);
            let (l_prev, len) = (hypot2(p_prev, a), hypot2(a, b));
            if l_prev > 1e-5 && len > 1e-5 {
                let t1 = [(a[0] - p_prev[0]) / l_prev, (a[1] - p_prev[1]) / l_prev];
                let t2 = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
                if t1[0] * t2[0] + t1[1] * t2[1] < 0.50
                    && (t1[0] * dir[0] + t1[1] * dir[1]) * (t2[0] * dir[0] + t2[1] * dir[1]) < -0.15
                {
                    u_corners.push(a);
                }
            }
            if len < 1e-6 {
                continue;
            }
            let sin_th = (((b[0] - a[0]) * perp[0] + (b[1] - a[1]) * perp[1]) / len)
                .abs()
                .clamp(0.0, 1.0);
            let (va, vb) = (v_of(a), v_of(b));
            let e_idx = g_edges.len();
            g_edges.push(GammaEdge {
                a,
                b,
                sin_th,
                kept: kept_flags.get(i).copied().unwrap_or(true),
            });
            let r_lo = (((va.min(vb) - v_min) / spacing - 1.5).floor().max(0.0) as usize)
                .min(n_raw_rows.saturating_sub(1));
            let r_hi = (((va.max(vb) - v_min) / spacing + 1.5).ceil().max(0.0) as usize)
                .min(n_raw_rows.saturating_sub(1));
            for bucket in &mut row_edges[r_lo..=r_hi] {
                bucket.push(e_idx);
            }
        }
    }

    // 4. Erode raw rows into `Omega_1` with exact angle-capped pullback
    //    `du = min(0.47 p / sin(theta), 0.47 * sqrt(2) * p)`, dropping any row whose endpoint
    //    meets a collapsed narrow-channel edge, plus parallel-wall clipping & Voronoi sizing.
    let d_erode = 0.47 * spacing;
    let du_max = SQRT_2 * d_erode;
    let (d_par_clip, min_seg_len) = (0.48 * spacing, 0.15 * spacing);
    let narrow_row_max = 1.60 * spacing;
    let narrow_perp_half = 0.60 * spacing;

    let mut scan_segs: Vec<ScanSeg> = Vec::new();
    for r in 0..n_raw_rows {
        let v_r = v_min + (r as f64 + 0.5) * spacing;
        let nearby = &row_edges[r];
        let endpoint_du = |pt: [f64; 2]| -> (f64, bool) {
            let (mut best_d, mut best_sin, mut best_kept) = (f64::INFINITY, 1.0, true);
            for &ei in nearby {
                let e = &g_edges[ei];
                let d = point_to_segment_distance(pt, e.a, e.b);
                if d < best_d {
                    (best_d, best_sin, best_kept) = (d, e.sin_th, e.kept);
                }
            }
            if !best_kept {
                // No `Gamma_0` perimeter bead sits on a collapsed edge, so if this row survives
                // (e.g. a wide basin meeting a narrow neck beside a bore), extend cleanly to the
                // exact 15%-overlap boundary (`du = 0`) rather than leaving a gap.
                return (0.0, false);
            }
            let mut du = if best_sin > 1e-4 {
                (d_erode / best_sin).min(du_max)
            } else {
                du_max
            };
            if u_corners.iter().any(|&c| hypot2(pt, c) <= 0.85 * spacing) {
                du = du.min(0.50 * spacing);
            }
            (du, true)
        };

        for s in &raw_segs[raw_row_start[r]..raw_row_start[r + 1]] {
            let (du_lo, kept_lo) = endpoint_du(s.lo);
            let (du_hi, kept_hi) = endpoint_du(s.hi);
            // Drop a row ONLY when BOTH endpoints lie in a collapsed narrow channel AND the row
            // itself is narrow (so a wide basin / dome ring whose edge pinches beside a bore never
            // drops an entire multi-mm row and leaves a stacked pinhole).
            if !kept_lo && !kept_hi {
                let mid = [0.5 * (s.lo[0] + s.hi[0]), 0.5 * (s.lo[1] + s.hi[1])];
                let narrow_span = s.u_hi - s.u_lo < narrow_row_max;
                let narrow_perp = !in_region([
                    mid[0] + narrow_perp_half * perp[0],
                    mid[1] + narrow_perp_half * perp[1],
                ]) && !in_region([
                    mid[0] - narrow_perp_half * perp[0],
                    mid[1] - narrow_perp_half * perp[1],
                ]);
                if narrow_span || narrow_perp {
                    continue;
                }
            }
            let (mut e_lo, mut e_hi) = (s.u_lo + du_lo, s.u_hi - du_hi);
            if e_hi - e_lo < min_seg_len {
                if s.u_hi - s.u_lo >= 0.68 * spacing {
                    let mid = 0.5 * (s.u_lo + s.u_hi);
                    (e_lo, e_hi) = (mid - 0.5 * min_seg_len, mid + 0.5 * min_seg_len);
                } else {
                    continue;
                }
            }

            // Clip out any sub-interval overlapping a long parallel `Gamma_0` edge (`dv < 0.48 p`),
            // enforcing the gap-free invariant: if `dv > bead_width - spacing` (so `Gamma_0` and
            // the next row do NOT already touch without widening), only clip when the adjacent
            // interior row will actually be Voronoi-widened across `pw` (or when no adjacent row
            // exists inside a narrow channel, handled by the zero-row fallback below).
            let safe_unwidened_dv = (bead_width_mm - spacing - 0.005).max(0.0);
            let mut spans = vec![(e_lo, e_hi)];
            for pw in &par_walls {
                let dv = (v_r - pw.v) * pw.in_sign;
                if dv >= -0.20 * spacing && dv < d_par_clip {
                    if dv > safe_unwidened_dv {
                        let adj_r = if pw.in_sign > 0.0 {
                            r.checked_add(1).filter(|&nr| nr < n_raw_rows)
                        } else {
                            r.checked_sub(1)
                        };
                        if let Some(ar) = adj_r {
                            let adj_segs = &raw_segs[raw_row_start[ar]..raw_row_start[ar + 1]];
                            let adj_blocks_widening = adj_segs.iter().any(|asg| {
                                let ov = asg.u_hi.min(pw.u_hi) - asg.u_lo.max(pw.u_lo);
                                ov > 0.0 && ov < 0.5 * (asg.u_hi - asg.u_lo)
                            });
                            if adj_blocks_widening {
                                continue;
                            }
                        }
                    }
                    let (cut_lo, cut_hi) = (pw.u_lo - 0.5 * spacing, pw.u_hi + 0.5 * spacing);
                    let mut next = Vec::with_capacity(spans.len());
                    for (a, b) in spans {
                        if b <= cut_lo || a >= cut_hi {
                            next.push((a, b));
                        } else {
                            if a < cut_lo {
                                next.push((a, cut_lo));
                            }
                            if b > cut_hi {
                                next.push((cut_hi, b));
                            }
                        }
                    }
                    spans = next;
                    if spans.is_empty() {
                        break;
                    }
                }
            }

            for (a_u, b_u) in spans {
                let seg_len = b_u - a_u;
                if seg_len < min_seg_len {
                    continue;
                }
                let (mut par_lo, mut par_hi): (Option<f64>, Option<f64>) = (None, None);
                for pw in &par_walls {
                    if b_u.min(pw.u_hi) - a_u.max(pw.u_lo) < 0.5 * seg_len {
                        continue;
                    }
                    let dv = (v_r - pw.v) * pw.in_sign;
                    if dv >= d_par_clip - 1e-6 && dv < d_par_clip + spacing {
                        if pw.in_sign > 0.0 {
                            par_lo = Some(par_lo.map_or(pw.v, |c| c.max(pw.v)));
                        } else {
                            par_hi = Some(par_hi.map_or(pw.v, |c| c.min(pw.v)));
                        }
                    }
                }
                let (v_emit, w_emit) = if par_lo.is_none() && par_hi.is_none() {
                    (v_r, bead_width_mm)
                } else {
                    let lo_e = par_lo.map_or(v_r - 0.5 * spacing - 0.005, |vl| {
                        vl + 0.5 * bead_width_mm - 0.005
                    });
                    let hi_e = par_hi.map_or(v_r + 0.5 * spacing + 0.005, |vh| {
                        vh - 0.5 * bead_width_mm + 0.005
                    });
                    (
                        0.5 * (lo_e + hi_e),
                        (hi_e - lo_e).clamp(min_var_width_mm, max_var_width_mm),
                    )
                };
                scan_segs.push(ScanSeg {
                    row: r,
                    u_lo: a_u,
                    u_hi: b_u,
                    lo: at(a_u, v_emit),
                    hi: at(b_u, v_emit),
                    width: w_emit,
                });
            }
        }
    }

    // Zero-row parallel channel fallback for widths `[1.10 p, 2.05 p]` falling between grid rows.
    for a in par_walls.iter().filter(|w| w.in_sign > 0.0) {
        for b in par_walls.iter().filter(|w| w.in_sign < 0.0) {
            let gap = b.v - a.v;
            let (u0, u1) = (a.u_lo.max(b.u_lo), a.u_hi.min(b.u_hi));
            if !(1.10 * spacing..=2.05 * spacing).contains(&gap) || u1 - u0 < 1.5 {
                continue;
            }
            let has_row = scan_segs.iter().any(|s| {
                let sv = v_of(s.lo);
                sv > a.v && sv < b.v && s.u_hi > u0 && s.u_lo < u1
            });
            if !has_row && (u1 - u0) - 2.0 * d_erode >= min_seg_len {
                let v_mid = 0.5 * (a.v + b.v);
                let mid_row = ((v_mid - v_min) / spacing).round().max(0.0) as usize;
                let (a_u, b_u) = (u0 + d_erode, u1 - d_erode);
                scan_segs.push(ScanSeg {
                    row: mid_row.min(n_raw_rows.saturating_sub(1)),
                    u_lo: a_u,
                    u_hi: b_u,
                    lo: at(a_u, v_mid),
                    hi: at(b_u, v_mid),
                    width: (gap - bead_width_mm + 0.010).clamp(min_var_width_mm, max_var_width_mm),
                });
            }
        }
    }

    // 5. Build connected islands, monotonic DAG, and emit island-by-island.
    emit_monotonic_islands(
        &scan_segs,
        &perims,
        n_raw_rows,
        spacing,
        bead_width_mm,
        in_region,
    )
}
