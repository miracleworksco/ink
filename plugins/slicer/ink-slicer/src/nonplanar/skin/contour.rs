//! 3D conformal perimeter: the footprint's boundary found exactly on the part, certified bead by
//! bead, and the interior raster clipped to meet it.
//!
//! Marching squares provides guides from the outermost samples. Bisect each guide onto
//! the boundary of the printable surface, then certify the segments and endpoints.

mod grid;
mod raster;
mod rim;

use grid::staircase_loops;
pub(super) use raster::{certify_uv_spans, clip_raster_run};
pub(super) use rim::complete_and_relax_rim_rows;

use super::super::config::{NonPlanarConfig, Resolved, Substrate};
use super::super::footprint::{
    BOUNDARY_SLACK_MM, Footprint, MIN_PIECE_MM, PLANNING_SLACK_MM, TIP_PLANNING_MARGIN_MM, dist3,
};
use super::super::scan::{surface_normal, surface_slope_and_normal, top_surface_z};
use super::super::verify::CREST_TOLERANCE_MM;
use crate::error::Result;
use crate::sdf::SdfField;
use crate::toolhead::{ClearanceChecker, Motion};
use rayon::prelude::*;

#[inline]
fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// A perimeter vertex is searched for this far inside its guide point at most (mm).
const SEARCH_IN_MM: f64 = 0.6;
/// ... and this far outside it (mm).
const SEARCH_OUT_MM: f64 = 0.9;
/// Step of the coarse walk out to the first point that is not printable (mm).
const SEARCH_STEP_MM: f64 = 0.15;
/// Halvings of the last coarse step: 0.15 mm / 2^9 < 0.0003 mm.
const BISECTIONS: usize = 9;
/// A bead too far off the surface at its middle is split in two until its halves are shorter
/// than this (mm of horizontal run).
const MIN_SPLIT_RUN_MM: f64 = 4.0 * MIN_PIECE_MM;

/// Certified 3D perimeter chains along the exact boundary of every footprint component: closed
/// rings where every bead certifies, open arcs between the beads that do not.
#[allow(clippy::too_many_arguments)]
pub(super) fn perimeter_chains(
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    substrate: &Substrate,
    cfg: &NonPlanarConfig,
    r: &Resolved,
) -> Result<Vec<Vec<[f64; 3]>>> {
    let need = cfg.planning_clearance_mm - PLANNING_SLACK_MM;
    let mut chains = Vec::new();
    for stairs in staircase_loops(fp) {
        let stairs: Vec<[f64; 2]> = stairs.iter().map(|uv| fp.uv_to_xy(uv[0], uv[1])).collect();
        let guide = guide_loop(&stairs, cfg.sample_step_mm);
        if guide.len() < 3 {
            continue;
        }
        let pts: Vec<Option<[f64; 3]>> = (0..guide.len())
            .into_par_iter()
            .map(|k| boundary_vertex(fp, placed, checker, need, &guide, &stairs, k))
            .collect::<Result<_>>()?;
        chains.extend(certify_loop(&pts, fp, placed, checker, substrate, cfg, r)?);
    }
    Ok(chains)
}

/// The staircase (in bed XY), smoothed so its normals point across the boundary rather than
/// along the grid, and resampled every `step` at most. Only the directions are kept: each
/// vertex is moved onto the real boundary afterwards.
fn guide_loop(stairs: &[[f64; 2]], step: f64) -> Vec<[f64; 2]> {
    let mut pts = stairs.to_vec();
    let n = pts.len();
    for _ in 0..6 {
        let prev = pts.clone();
        for k in 0..n {
            let (a, b) = (prev[(k + n - 1) % n], prev[(k + 1) % n]);
            pts[k] = [
                0.5 * prev[k][0] + 0.25 * (a[0] + b[0]),
                0.5 * prev[k][1] + 0.25 * (a[1] + b[1]),
            ];
        }
    }
    let total: f64 = (0..n).map(|k| dist2(pts[k], pts[(k + 1) % n])).sum();
    let count = ((total / step).ceil() as usize).max(3);
    let spacing = total / count as f64;
    let mut out = Vec::with_capacity(count);
    let (mut k, mut walked) = (0usize, 0.0f64);
    for c in 0..count {
        let target = c as f64 * spacing;
        while k < n && walked + dist2(pts[k], pts[(k + 1) % n]) < target {
            walked += dist2(pts[k], pts[(k + 1) % n]);
            k += 1;
        }
        let (a, b) = (pts[k % n], pts[(k + 1) % n]);
        let len = dist2(a, b);
        let t = if len > 1e-12 {
            (target - walked) / len
        } else {
            0.0
        };
        out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
    }
    out
}

/// Guide point `k` moved along the boundary's outward normal onto the last printable point
/// before the skin stops being printable, to within a fraction of a micron; `None` when nothing
/// near it is printable. Never inside the grid staircase `stairs`, whose runs the perimeter must
/// frame: where the exact boundary falls short of it, the vertex stays on the staircase.
fn boundary_vertex(
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    need: f64,
    guide: &[[f64; 2]],
    stairs: &[[f64; 2]],
    k: usize,
) -> Result<Option<[f64; 3]>> {
    let n = guide.len();
    let (o, a, b) = (guide[k], guide[(k + n - 1) % n], guide[(k + 1) % n]);
    let len = dist2(a, b);
    if len < 1e-12 {
        return Ok(None);
    }
    // Footprint on the left of the walk, so the right-hand normal points out of it.
    let normal = [(b[1] - a[1]) / len, -(b[0] - a[0]) / len];
    let probe = |s: f64| {
        fp.printable_at(
            placed,
            checker,
            need,
            BOUNDARY_SLACK_MM,
            [o[0] + s * normal[0], o[1] + s * normal[1]],
        )
    };
    // A printable point, walking in from the guide if need be.
    let mut inside = None;
    let mut s = 0.0;
    while s >= -SEARCH_IN_MM - 1e-9 {
        if let Some(p) = probe(s)? {
            inside = Some((s, p));
            break;
        }
        s -= SEARCH_STEP_MM;
    }
    // Where the normal crosses the staircase, nearest the guide point.
    let stair_s = (0..stairs.len())
        .filter_map(|i| {
            let (a, b) = (stairs[i], stairs[(i + 1) % stairs.len()]);
            let e = [b[0] - a[0], b[1] - a[1]];
            let den = normal[0] * e[1] - normal[1] * e[0];
            if den.abs() < 1e-12 {
                return None;
            }
            let d = [a[0] - o[0], a[1] - o[1]];
            let s = (d[0] * e[1] - d[1] * e[0]) / den;
            let t = (d[0] * normal[1] - d[1] * normal[0]) / den;
            (0.0..=1.0).contains(&t).then_some(s)
        })
        .min_by(|x, y| x.abs().total_cmp(&y.abs()));
    let on_stairs = |s: f64| -> Option<[f64; 3]> {
        let xy = [o[0] + s * normal[0], o[1] + s * normal[1]];
        top_surface_z(placed, xy[0], xy[1], fp.z_top).map(|z| [xy[0], xy[1], z])
    };
    let Some((mut s_in, mut p_in)) = inside else {
        return Ok(stair_s.and_then(on_stairs));
    };
    // Walk out to the first point that is not printable, then halve that step.
    let mut s_out = None;
    while s_in < SEARCH_OUT_MM - 1e-9 {
        let s = (s_in + SEARCH_STEP_MM).min(SEARCH_OUT_MM);
        match probe(s)? {
            Some(p) => (s_in, p_in) = (s, p),
            None => {
                s_out = Some(s);
                break;
            }
        }
    }
    if let Some(mut s_out) = s_out {
        for _ in 0..BISECTIONS {
            let m = 0.5 * (s_in + s_out);
            match probe(m)? {
                Some(p) => (s_in, p_in) = (m, p),
                None => s_out = m,
            }
        }
    }
    Ok(match stair_s {
        Some(s) if s > s_in => on_stairs(s),
        _ => Some(p_in),
    })
}

/// Certify the beads between consecutive boundary vertices of one loop. Returns the loop as one
/// closed ring starting at the seam where every bead certifies; otherwise the runs of certified
/// beads between those that do not, as open arcs whose ends a plunge can reach.
#[allow(clippy::too_many_arguments)]
fn certify_loop(
    pts: &[Option<[f64; 3]>],
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    substrate: &Substrate,
    cfg: &NonPlanarConfig,
    r: &Resolved,
) -> Result<Vec<Vec<[f64; 3]>>> {
    let m = pts.len();
    let need = cfg.planning_clearance_mm - PLANNING_SLACK_MM;
    let min_open_len = cfg.min_path_length_mm.max(2.0 * r.width);
    let plunge_clear = |p| plunge_clear(p, fp, placed, checker, need);
    // Per bead `k` (vertex `k` to `k + 1`): the vertices it is split at, when it certifies.
    let beads: Vec<Option<Vec<[f64; 3]>>> = (0..m)
        .into_par_iter()
        .map(|k| match (pts[k], pts[(k + 1) % m]) {
            (Some(p0), Some(p1)) => certify_segment(p0, p1, fp, placed, checker, need),
            _ => Ok(None),
        })
        .collect::<Result<_>>()?;
    let walk = |from: usize, beads_count: usize| -> Vec<[f64; 3]> {
        let mut chain = Vec::new();
        for step in 0..beads_count {
            let k = (from + step) % m;
            if step == 0 {
                chain.extend(pts[k]);
            }
            chain.extend(beads[k].iter().flatten().copied());
            chain.extend(pts[(k + 1) % m]);
        }
        chain
    };

    let mut certified = Vec::new();
    if beads.iter().all(Option::is_some) {
        // Start where a plunge reaches and the substrate steps are farthest, so the seam's
        // bead is cut at no step.
        let mut best_seam: Option<(usize, f64)> = None;
        for (idx, pt) in pts.iter().enumerate() {
            let Some(p) = *pt else {
                continue;
            };
            if !plunge_clear(p)? {
                continue;
            }
            let clearance = substrate.step_clearance(p[2]);
            if best_seam.is_none_or(|(_, best)| clearance > best) {
                best_seam = Some((idx, clearance));
            }
        }
        if let Some((seam, _)) = best_seam {
            certified.push(walk(seam, m));
        }
        return Ok(certified);
    }

    // Start scanning right after a failing bead so runs wrapping across index 0 stay whole.
    let Some(first_fail) = beads.iter().position(Option::is_none) else {
        return Ok(certified);
    };
    let mut step = 1usize;
    while step <= m {
        let start = (first_fail + step) % m;
        if beads[start].is_none() {
            step += 1;
            continue;
        }
        let mut count = 0usize;
        while step <= m && beads[(first_fail + step) % m].is_some() {
            count += 1;
            step += 1;
        }
        let run_pts = walk(start, count);
        let (mut a, mut b) = (0usize, run_pts.len() - 1);
        let mut tries = 0;
        while a < b && tries < 6 && !plunge_clear(run_pts[a])? {
            a += 1;
            tries += 1;
        }
        tries = 0;
        while a < b && tries < 6 && !plunge_clear(run_pts[b])? {
            b -= 1;
            tries += 1;
        }
        if a < b && plunge_clear(run_pts[a])? && plunge_clear(run_pts[b])? {
            let slice = &run_pts[a..=b];
            let len: f64 = slice.windows(2).map(|w| dist3(w[0], w[1])).sum();
            if len >= min_open_len {
                certified.push(slice.to_vec());
            }
        }
    }
    Ok(certified)
}

/// Certify one bead between two surface points: short enough a climb, on printable surface, no
/// steeper than the toolhead allows, and clear of the part all along. A bead that strays off the
/// surface at its middle, as a chord does over tight curvature, is split at the surface point
/// there and its halves certified in turn. Returns the points it was split at, in order.
pub(super) fn certify_segment(
    p0: [f64; 3],
    p1: [f64; 3],
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    need: f64,
) -> Result<Option<Vec<[f64; 3]>>> {
    let run = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
    if dist3(p0, p1) < MIN_PIECE_MM {
        return Ok(None);
    }
    let dz = (p1[2] - p0[2]).abs();
    if dz > fp.max_step(run) || dz > run * fp.theta_max.to_radians().tan() + 1e-6 {
        return Ok(None);
    }
    let mid: [f64; 3] = std::array::from_fn(|a| 0.5 * (p0[a] + p1[a]));
    if placed.eval(mid).abs() > 0.1 * CREST_TOLERANCE_MM {
        if run < 2.0 * MIN_SPLIT_RUN_MM {
            return Ok(None);
        }
        let Some(z) = top_surface_z(placed, mid[0], mid[1], fp.z_top) else {
            return Ok(None);
        };
        let split = [mid[0], mid[1], z];
        let left = certify_segment(p0, split, fp, placed, checker, need)?;
        let right = certify_segment(split, p1, fp, placed, checker, need)?;
        return Ok(left.zip(right).map(|(mut l, rt)| {
            l.push(split);
            l.extend(rt);
            l
        }));
    }
    // On printable surface: inside the grid footprint, or else printable where it really is.
    let on_grid = (0..=4).all(|step| {
        let t = step as f64 / 4.0;
        let xy = [p0[0] + t * (p1[0] - p0[0]), p0[1] + t * (p1[1] - p0[1])];
        fp.cell_of(xy).is_some_and(|c| fp.printable[c])
    });
    if !on_grid
        && fp
            .printable_at(placed, checker, need, 0.0, [mid[0], mid[1]])?
            .is_none()
    {
        return Ok(None);
    }
    let (mid_slope, _, mid_normal) = surface_slope_and_normal(placed, mid);
    if mid_slope > fp.theta_max {
        return Ok(None);
    }
    let clear = checker.sweep_clears(
        p0,
        p1,
        Motion::Extrude {
            surface_normal: mid_normal,
        },
        need,
        TIP_PLANNING_MARGIN_MM,
    )?;
    Ok(clear.then(Vec::new))
}

/// Extract closed 2D UV loops from certified 3D perimeter chains (omitting the repeated closing
/// vertex).
pub(super) fn closed_perimeter_loops_uv(
    perim_chains: &[Vec<[f64; 3]>],
    fp: &Footprint,
) -> Vec<Vec<[f64; 2]>> {
    perim_chains
        .iter()
        .filter(|c| c.len() >= 4 && dist3(c[0], c[c.len() - 1]) < 1e-3)
        .map(|c| {
            c[..c.len() - 1]
                .iter()
                .map(|p| fp.xy_to_uv([p[0], p[1]]))
                .collect()
        })
        .collect()
}

fn plunge_clear(
    p: [f64; 3],
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    need: f64,
) -> Result<bool> {
    checker.sweep_clears(
        p,
        [p[0], p[1], fp.travel_z],
        Motion::Touch {
            surface_normal: surface_normal(placed, p),
            anchor_bed_mm: p,
        },
        need,
        TIP_PLANNING_MARGIN_MM,
    )
}
