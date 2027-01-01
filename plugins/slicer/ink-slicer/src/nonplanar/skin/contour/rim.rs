//! Fill missing raster rows and relax their spacing along the conformal perimeter.

use super::{certify_uv_spans, closed_perimeter_loops_uv};
use crate::error::Result;
use crate::nonplanar::config::{NonPlanarConfig, Resolved};
use crate::nonplanar::footprint::{Footprint, MIN_PIECE_MM};
use crate::sdf::SdfField;
use crate::toolhead::ClearanceChecker;
use rayon::prelude::*;

/// Exact even-odd scanline intervals `[u0, u1]` where horizontal line `v` lies inside `loops`.
fn scanline_intervals_in_loops(v: f64, loops: &[Vec<[f64; 2]>]) -> Vec<[f64; 2]> {
    let mut xs = Vec::new();
    for lp in loops {
        let n = lp.len();
        for i in 0..n {
            let a = lp[i];
            let b = lp[(i + 1) % n];
            if (a[1] > v) != (b[1] > v) {
                let u = a[0] + (v - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if u.is_finite() {
                    xs.push(u);
                }
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    let mut out = Vec::with_capacity(xs.len() / 2);
    for &[u0, u1] in xs.as_chunks::<2>().0 {
        if u1 - u0 >= MIN_PIECE_MM {
            out.push([u0, u1]);
        }
    }
    out
}

/// Fill missing rows and distribute spacing errors across rows parallel to a straight rim.
pub(in crate::nonplanar::skin) fn complete_and_relax_rim_rows(
    rows_by_v: &mut Vec<(f64, Vec<Vec<[f64; 3]>>)>,
    perim_chains: &[Vec<[f64; 3]>],
    perim_segs_uv: &[([f64; 2], [f64; 2])],
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    cfg: &NonPlanarConfig,
    r: &Resolved,
) -> Result<()> {
    let closed_loops = closed_perimeter_loops_uv(perim_chains, fp);
    if closed_loops.is_empty() {
        return Ok(());
    }

    // Keep a half-pitch between new grid rows and parallel rim edges.
    let grid_min_clear = 0.5 * r.spacing;
    let certify_row = |v| {
        let interior = scanline_intervals_in_loops(v, &closed_loops);
        certify_uv_spans(
            v,
            &interior,
            grid_min_clear,
            perim_segs_uv,
            fp,
            placed,
            checker,
            cfg,
            r,
        )
    };
    let empty_indices: Vec<_> = (0..rows_by_v.len())
        .filter(|&j| rows_by_v[j].1.is_empty())
        .collect();
    let grid_fills: Vec<_> = empty_indices
        .into_par_iter()
        .map(|j| certify_row(rows_by_v[j].0).map(|runs| (j, runs)))
        .collect::<Result<_>>()?;
    for (j, runs) in grid_fills {
        if !runs.is_empty() {
            rows_by_v[j].1 = runs;
        }
    }

    // Step 2: Cluster straight parallel perimeter edges into distinct rim bands
    // `(v_rim, inward_sign, u_lo, u_hi, total_span)`.
    struct RimSeg {
        v: f64,
        inward_sign: f64,
        u_lo: f64,
        u_hi: f64,
        len: f64,
    }
    let mut segs: Vec<RimSeg> = Vec::new();
    for lp in &closed_loops {
        let n = lp.len();
        for i in 0..n {
            let a = lp[i];
            let b = lp[(i + 1) % n];
            let du = b[0] - a[0];
            let dv = b[1] - a[1];
            if du.abs() < MIN_PIECE_MM || dv.abs() > 0.05 * du.abs() {
                continue;
            }
            // Closed perimeter loops keep the skin interior on the left, so `du > 0` means the
            // interior lies toward `+v` and `du < 0` means it lies toward `-v`.
            segs.push(RimSeg {
                v: 0.5 * (a[1] + b[1]),
                inward_sign: if du > 0.0 { 1.0 } else { -1.0 },
                u_lo: a[0].min(b[0]),
                u_hi: a[0].max(b[0]),
                len: du.abs(),
            });
        }
    }
    segs.sort_by(|a, b| {
        a.inward_sign
            .total_cmp(&b.inward_sign)
            .then_with(|| a.v.total_cmp(&b.v))
    });

    struct RimBand {
        v_rim: f64,
        inward_sign: f64,
        u_lo: f64,
        u_hi: f64,
    }
    let mut bands: Vec<RimBand> = Vec::new();
    let mut c_start = 0usize;
    while c_start < segs.len() {
        let mut c_end = c_start + 1;
        while c_end < segs.len()
            && segs[c_end].inward_sign == segs[c_start].inward_sign
            && segs[c_end].v - segs[c_end - 1].v <= 0.05
            && segs[c_end].v - segs[c_start].v <= 0.5 * r.spacing
        {
            c_end += 1;
        }
        let span_u: f64 = segs[c_start..c_end].iter().map(|s| s.len).sum();
        if span_u >= 6.0 * r.width {
            let v_rim = segs[c_start..c_end]
                .iter()
                .map(|s| s.v * s.len)
                .sum::<f64>()
                / span_u;
            let (mut u_lo, mut v_lo) = (f64::INFINITY, v_rim);
            let (mut u_hi, mut v_hi) = (f64::NEG_INFINITY, v_rim);
            for s in &segs[c_start..c_end] {
                if s.u_lo < u_lo {
                    u_lo = s.u_lo;
                    v_lo = s.v;
                }
                if s.u_hi > u_hi {
                    u_hi = s.u_hi;
                    v_hi = s.v;
                }
            }
            // Reject curved circular/elliptical caps (whose tangent only briefly satisfies
            // `|dv| <= 0.05 |du|`): every segment on a genuinely straight parallel rim lies within
            // 0.02 mm of the chord connecting its two ends.
            let chord_u = (u_hi - u_lo).max(1e-9);
            let straight = segs[c_start..c_end].iter().all(|s| {
                let t = ((0.5 * (s.u_lo + s.u_hi) - u_lo) / chord_u).clamp(0.0, 1.0);
                let v_line = v_lo + t * (v_hi - v_lo);
                (s.v - v_line).abs() <= 0.02
            });
            if straight {
                bands.push(RimBand {
                    v_rim,
                    inward_sign: segs[c_start].inward_sign,
                    u_lo,
                    u_hi,
                });
            }
        }
        c_start = c_end;
    }
    if bands.is_empty() {
        return Ok(());
    }

    // Compute per-row UV extents `[u_lo, u_hi]` for every non-empty row.
    let row_extents: Vec<Option<(f64, f64)>> = rows_by_v
        .iter()
        .map(|(_, runs)| {
            if runs.is_empty() {
                return None;
            }
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for pts in runs {
                for p in pts {
                    let u = fp.xy_to_uv([p[0], p[1]])[0];
                    lo = lo.min(u);
                    hi = hi.max(u);
                }
            }
            lo.is_finite().then_some((lo, hi))
        })
        .collect();

    let max_gap_no_relax = r.width - 0.02;
    let min_gap_no_relax = 0.90 * r.spacing;
    let max_relaxable_gap = 1.55 * r.spacing;
    let max_bridgeable_gap = 2.2 * r.spacing;

    let mut claimed_rows = vec![false; rows_by_v.len()];
    let mut relax_jobs: Vec<(usize, f64)> = Vec::new();
    let mut extra_vs: Vec<f64> = Vec::new();

    for band in &bands {
        // Gather all non-empty rows on the inward side overlapping this rim band's `u` span,
        // sorted by distance inward from `band.v_rim`.
        let mut inward: Vec<(usize, f64)> = (0..rows_by_v.len())
            .filter_map(|idx| {
                let (rlo, rhi) = row_extents[idx]?;
                if rhi < band.u_lo - r.width || rlo > band.u_hi + r.width {
                    return None;
                }
                let signed = (rows_by_v[idx].0 - band.v_rim) * band.inward_sign;
                (signed > 1e-4).then_some((idx, signed))
            })
            .collect();
        inward.sort_by(|a, b| a.1.total_cmp(&b.1));
        let Some(&(_, gap)) = inward.first() else {
            continue;
        };

        if gap > max_relaxable_gap && gap <= max_bridgeable_gap {
            // Wide missing-row gap (> 1.55 * spacing): safe to insert a full centered row
            // (pitch >= 0.775 * spacing).
            extra_vs.push(band.v_rim + 0.5 * band.inward_sign * gap);
            continue;
        }
        if gap >= min_gap_no_relax && gap <= max_gap_no_relax {
            // Already cleanly spaced near `r.spacing`.
            continue;
        }
        if gap > max_bridgeable_gap {
            continue;
        }

        // Smoothly distribute `delta = gap - r.spacing` across the nearest `K` rows so every
        // interval beside the rim lands at `r.spacing + delta / (K + 1)` (within ~0.025 mm of
        // nominal, never leaving a bare strip or a squeezed double-extrusion ridge).
        let delta = gap - r.spacing;
        let want_k = ((delta.abs() / 0.025).ceil() as usize).clamp(3, 6);
        let max_k = (inward.len() / 2).min(want_k);
        // Stop before any row already claimed by another rim, any non-contiguous jump, or any
        // row that also contains a disjoint lobe far outside this rim's `u` span.
        let mut k_ok = 0usize;
        for m in 0..max_k {
            let (idx, dist) = inward[m];
            if claimed_rows[idx] {
                break;
            }
            if m > 0 && (dist - inward[m - 1].1 - r.spacing).abs() > 0.15 * r.spacing {
                break;
            }
            let same_lobe = rows_by_v[idx].1.iter().all(|pts| {
                let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                for p in pts {
                    let u = fp.xy_to_uv([p[0], p[1]])[0];
                    lo = lo.min(u);
                    hi = hi.max(u);
                }
                hi >= band.u_lo - 2.0 * r.width && lo <= band.u_hi + 2.0 * r.width
            });
            if !same_lobe {
                break;
            }
            k_ok = m + 1;
        }
        if k_ok < 2 {
            continue;
        }
        // Check that row `k_ok` (the anchor row just beyond the relaxed zone) exists and sits
        // contiguously at ~`r.spacing` past row `k_ok - 1`.
        if inward.len() <= k_ok
            || (inward[k_ok].1 - inward[k_ok - 1].1 - r.spacing).abs() > 0.15 * r.spacing
        {
            continue;
        }
        for &(idx, _) in &inward[..k_ok] {
            claimed_rows[idx] = true;
        }
        for (m, &(idx, _)) in inward[..k_ok].iter().enumerate() {
            let shift = delta * ((k_ok - m) as f64 / (k_ok + 1) as f64);
            let v_new = rows_by_v[idx].0 - band.inward_sign * shift;
            relax_jobs.push((idx, v_new));
        }
    }

    // Keep the original row whenever its relaxed replacement cannot be certified.
    let relaxed: Vec<_> = relax_jobs
        .into_par_iter()
        .map(|(idx, v)| certify_row(v).map(|runs| (idx, v, runs)))
        .collect::<Result<_>>()?;
    for (idx, v, runs) in relaxed {
        if !runs.is_empty() {
            rows_by_v[idx] = (v, runs);
        }
    }

    // Add centered rows for wider gaps.
    let extras: Vec<_> = extra_vs
        .into_par_iter()
        .map(|v| certify_row(v).map(|runs| (v, runs)))
        .collect::<Result<_>>()?;
    rows_by_v.extend(extras.into_iter().filter(|(_, runs)| !runs.is_empty()));
    rows_by_v.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(())
}
