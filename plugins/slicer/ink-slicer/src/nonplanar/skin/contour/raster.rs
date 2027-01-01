//! Clip raster spans against the perimeter and certify their surface paths.

use super::{certify_segment, plunge_clear};
use crate::error::Result;
use crate::nonplanar::config::{NonPlanarConfig, Resolved};
use crate::nonplanar::footprint::{Footprint, MIN_PIECE_MM, PLANNING_SLACK_MM, dist3};
use crate::nonplanar::scan::{surface_slope, top_surface_z};
use crate::sdf::SdfField;
use crate::toolhead::ClearanceChecker;

fn merge_nearby_intervals(mut intervals: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    intervals.sort_by(|x, y| x[0].total_cmp(&y[0]));
    let mut merged: Vec<[f64; 2]> = Vec::with_capacity(intervals.len());
    for iv in intervals {
        if let Some(last) = merged.last_mut()
            && iv[0] <= last[1] + MIN_PIECE_MM
        {
            last[1] = last[1].max(iv[1]);
        } else {
            merged.push(iv);
        }
    }
    merged
}

fn project_to_surface(fp: &Footprint, placed: &SdfField, u: f64, v: f64) -> Option<[f64; 3]> {
    let xy = fp.uv_to_xy(u, v);
    let z = top_surface_z(placed, xy[0], xy[1], fp.z_top)?;
    let p = [xy[0], xy[1], z];
    (z.is_finite() && z >= fp.min_surface_z && surface_slope(placed, p).0 <= fp.theta_max)
        .then_some(p)
}

fn trim_unreachable_ends(
    pts: &mut Vec<[f64; 3]>,
    start_ok: bool,
    end_ok: bool,
    plunge_clear: impl Fn([f64; 3]) -> Result<bool>,
) -> Result<()> {
    if !start_ok {
        while pts.len() >= 2 && !plunge_clear(pts[0])? {
            pts.remove(0);
        }
    }
    if !end_ok {
        while pts.len() >= 2 && !plunge_clear(pts[pts.len() - 1])? {
            pts.pop();
        }
    }
    Ok(())
}

// The two flags on a station mark a certified grid end and a certified incoming grid bead.
fn certify_runs(
    stations: impl Iterator<Item = (Option<[f64; 3]>, bool, bool)>,
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    need: f64,
) -> Result<Vec<(Vec<[f64; 3]>, [bool; 2])>> {
    let mut pieces = Vec::new();
    let mut piece = Vec::new();
    let (mut start_ok, mut end_ok) = (false, false);
    for (point, grid_end, already_certified) in stations {
        if let Some(p) = point
            && let Some(&last) = piece.last()
        {
            let split = if already_certified {
                Some(Vec::new())
            } else {
                certify_segment(last, p, fp, placed, checker, need)?
            };
            if let Some(mid) = split {
                piece.extend(mid);
                piece.push(p);
                end_ok = grid_end;
                continue;
            }
        }

        if piece.len() >= 2 {
            pieces.push((std::mem::take(&mut piece), [start_ok, false]));
        }
        piece.clear();
        piece.extend(point);
        start_ok = grid_end;
    }
    if piece.len() >= 2 {
        pieces.push((piece, [start_ok, end_ok]));
    }
    Ok(pieces)
}

/// Exact 1D interval in `u` where the horizontal line `v = v0` intersects the capsule of segment
/// `p1 -> p2`, scaled to an ellipse of radius `rx` along `u` and `ry` along `v`.
fn capsule_line_interval(
    v0: f64,
    p1: [f64; 2],
    p2: [f64; 2],
    rx: f64,
    ry: f64,
) -> Option<[f64; 2]> {
    let y = v0 / ry;
    let (x1, y1) = (p1[0] / rx, p1[1] / ry);
    let (x2, y2) = (p2[0] / rx, p2[1] / ry);
    if y < y1.min(y2) - 1.0 || y > y1.max(y2) + 1.0 {
        return None;
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let dy1 = (y - y1).abs();
    if dy1 <= 1.0 {
        let dx = (1.0 - dy1 * dy1).max(0.0).sqrt();
        lo = lo.min(x1 - dx);
        hi = hi.max(x1 + dx);
    }
    let dy2 = (y - y2).abs();
    if dy2 <= 1.0 {
        let dx = (1.0 - dy2 * dy2).max(0.0).sqrt();
        lo = lo.min(x2 - dx);
        hi = hi.max(x2 + dx);
    }
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len2 = dx * dx + dy * dy;
    if len2 > 1e-18 {
        let len = len2.sqrt();
        let t = y - y1;
        // Perpendicular constraint: t * dx - len <= s * dy <= t * dx + len.
        let perp = if dy.abs() > 1e-12 {
            let a = (t * dx - len) / dy;
            let b = (t * dx + len) / dy;
            Some((a.min(b), a.max(b)))
        } else if (t * dx).abs() <= len {
            Some((f64::NEG_INFINITY, f64::INFINITY))
        } else {
            None
        };
        // Projection constraint: -t * dy <= s * dx <= len2 - t * dy.
        let proj = if dx.abs() > 1e-12 {
            let a = (-t * dy) / dx;
            let b = (len2 - t * dy) / dx;
            Some((a.min(b), a.max(b)))
        } else if t * dy >= 0.0 && t * dy <= len2 {
            Some((f64::NEG_INFINITY, f64::INFINITY))
        } else {
            None
        };
        if let (Some((a0, a1)), Some((b0, b1))) = (perp, proj) {
            let r0 = a0.max(b0);
            let r1 = a1.min(b1);
            if r0 <= r1 {
                lo = lo.min(x1 + r0);
                hi = hi.max(x1 + r1);
            }
        }
    }
    (lo <= hi).then_some([lo * rx, hi * rx])
}

fn subtract_intervals(base: [f64; 2], mut holes: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if holes.is_empty() {
        return vec![base];
    }
    holes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut out = Vec::new();
    let mut cur = base[0];
    for h in holes {
        if h[1] <= cur {
            continue;
        }
        if h[0] >= base[1] {
            break;
        }
        if h[0] > cur {
            out.push([cur, h[0]]);
        }
        cur = cur.max(h[1]);
        if cur >= base[1] {
            break;
        }
    }
    if cur < base[1] {
        out.push([cur, base[1]]);
    }
    out
}

fn subtract_capsule_intervals(
    base: [f64; 2],
    v: f64,
    segs: &[([f64; 2], [f64; 2])],
    rx: f64,
    ry: f64,
) -> Vec<[f64; 2]> {
    let holes: Vec<[f64; 2]> = segs
        .iter()
        .filter_map(|&(p1, p2)| capsule_line_interval(v, p1, p2, rx, ry))
        .collect();
    subtract_intervals(base, holes)
}

/// Limit how far a clipped row can extend past its last grid sample.
const EXTEND_MAX_MM: f64 = 3.0;

/// Preserve coverage of the row's far corner while capping center-line overlap at a
/// quarter bead width past the perimeter's inner edge.
fn crossing_setback(r: &Resolved, sin: f64) -> f64 {
    let sin = sin.clamp(0.05, 1.0);
    let cot = (1.0 - sin * sin).sqrt() / sin;
    let (half, band) = (0.5 * r.width, 0.5 * r.spacing);
    let to_edge = half / sin;
    let covers_band = to_edge + (half * half - band * band).max(0.0).sqrt() - band * cot;
    let overlaps_quarter = to_edge + 0.25 * r.width;
    covers_band.min(overlaps_quarter).max(0.0)
}

/// Extend a grid run to the certified perimeter, clip it back at crossings and
/// parallel beads, then certify the stretches added beyond the original grid beads.
#[allow(clippy::too_many_arguments)]
pub(in crate::nonplanar::skin) fn clip_raster_run(
    j: usize,
    a: usize,
    b: usize,
    perim_segs_uv: &[([f64; 2], [f64; 2])],
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    cfg: &NonPlanarConfig,
    r: &Resolved,
) -> Result<Vec<Vec<[f64; 3]>>> {
    let full_run = || (a..=b).map(|i| fp.point(j, i)).collect::<Vec<_>>();
    let v = fp.v_of(j);
    let (u_a, u_b) = (fp.u_of(a), fp.u_of(b));
    let reach = crossing_setback(r, 0.05).max(r.width);
    let nearby: Vec<([f64; 2], [f64; 2])> = perim_segs_uv
        .iter()
        .copied()
        .filter(|&(p1, p2)| {
            p1[1].min(p2[1]) - reach <= v
                && p1[1].max(p2[1]) + reach >= v
                && p1[0].min(p2[0]) - reach <= u_b + EXTEND_MAX_MM
                && p1[0].max(p2[0]) + reach >= u_a - EXTEND_MAX_MM
        })
        .collect();
    if nearby.is_empty() {
        return Ok(vec![full_run()]);
    }

    // Where the row crosses the perimeter, and at what angle.
    let crossing_at: Vec<(f64, f64)> = nearby
        .iter()
        .filter(|(p1, p2)| (p1[1] - v) * (p2[1] - v) < 0.0)
        .map(|(p1, p2)| {
            let (du, dv) = (p2[0] - p1[0], p2[1] - p1[1]);
            let u = p1[0] + (v - p1[1]) / dv * du;
            (u, dv.abs() / du.hypot(dv))
        })
        .collect();
    let crossings: Vec<f64> = crossing_at.iter().map(|c| c.0).collect();
    let u_lo = crossings
        .iter()
        .copied()
        .filter(|&u| u < u_a && u >= u_a - EXTEND_MAX_MM)
        .fold(u_a, |best, u| if best == u_a { u } else { best.max(u) });
    let u_hi = crossings
        .iter()
        .copied()
        .filter(|&u| u > u_b && u <= u_b + EXTEND_MAX_MM)
        .fold(u_b, |best, u| if best == u_b { u } else { best.min(u) });

    let alongside = r.width - r.spacing;
    let mut holes: Vec<[f64; 2]> = nearby
        .iter()
        .filter_map(|&(p1, p2)| capsule_line_interval(v, p1, p2, alongside, alongside))
        .collect();
    holes.extend(crossing_at.iter().map(|&(u, sin)| {
        let back = crossing_setback(r, sin);
        [u - back, u + back]
    }));
    let mut intervals: Vec<[f64; 2]> = subtract_intervals([u_lo, u_hi], holes)
        .into_iter()
        .filter(|iv| iv[1] - iv[0] >= MIN_PIECE_MM)
        .collect();

    // Narrow squeezes: where the perimeter beads alone leave the run's own stretch bare and no
    // clipped piece reaches, a short fill bead centred on the gap.
    let cover = (0.5 * r.width - 0.01).max(0.05);
    let uncovered = subtract_capsule_intervals([u_a, u_b], v, &nearby, cover, cover);
    let covered_by_clipped: Vec<[f64; 2]> = intervals
        .iter()
        .map(|iv| [iv[0] - 0.5 * r.width, iv[1] + 0.5 * r.width])
        .collect();
    for uc in uncovered {
        for gap in subtract_intervals(uc, covered_by_clipped.clone()) {
            if gap[1] - gap[0] <= 1e-4 {
                continue;
            }
            let min_w = MIN_PIECE_MM + 0.01;
            let mid = 0.5 * (gap[0] + gap[1]);
            let half = 0.5 * (gap[1] - gap[0]).max(min_w);
            let mut s = (mid - half).max(u_a);
            let mut e = (mid + half).min(u_b);
            if e - s < min_w {
                if s <= u_a + 1e-9 {
                    e = (u_a + min_w).min(u_b);
                } else {
                    s = (u_b - min_w).max(u_a);
                }
            }
            if e - s >= MIN_PIECE_MM {
                intervals.push([s, e]);
            }
        }
    }
    if intervals.is_empty() {
        return Ok(Vec::new());
    }
    let merged = merge_nearby_intervals(intervals);

    let need = cfg.planning_clearance_mm - PLANNING_SLACK_MM;
    let project_u = |u| project_to_surface(fp, placed, u, v);
    let plunge_clear = |p| plunge_clear(p, fp, placed, checker, need);

    let mut runs_out = Vec::with_capacity(merged.len());
    for [u_s, u_e] in merged {
        let starts_at_a = (u_s - u_a).abs() <= 1e-9;
        let ends_at_b = (u_e - u_b).abs() <= 1e-9;
        if starts_at_a && ends_at_b {
            runs_out.push(full_run());
            continue;
        }
        // Stations along the piece: its ends, the grid samples strictly inside it, and samples
        // every grid step on any stretch carried past the run. A grid sample keeps its index.
        let mut stations: Vec<(f64, Option<usize>)> = vec![
            (u_s, starts_at_a.then_some(a)),
            (u_e, ends_at_b.then_some(b)),
        ];
        let inside = |u: f64| u > u_s + MIN_PIECE_MM && u < u_e - MIN_PIECE_MM;
        stations.extend(
            (a..=b)
                .map(|i| (fp.u_of(i), Some(i)))
                .filter(|&(u, _)| inside(u)),
        );
        for k in 1.. {
            let (left, right) = (u_a - k as f64 * fp.du, u_b + k as f64 * fp.du);
            let (l_in, r_in) = (inside(left), inside(right));
            if left <= u_s && right >= u_e {
                break;
            }
            if l_in {
                stations.push((left, None));
            }
            if r_in {
                stations.push((right, None));
            }
        }
        stations.sort_by(|x, y| x.0.total_cmp(&y.0));
        let points: Vec<Option<[f64; 3]>> = stations
            .iter()
            .map(|&(u, grid)| grid.map(|i| fp.point(j, i)).or_else(|| project_u(u)))
            .collect();

        let stations = points.into_iter().enumerate().map(|(k, p)| {
            let grid_end = matches!(stations[k].1, Some(i) if i == a || i == b);
            let already_certified = k > 0
                && matches!(
                    (stations[k - 1].1, stations[k].1),
                    (Some(i0), Some(i1)) if i1 == i0 + 1
                );
            (p, grid_end, already_certified)
        });
        for (mut pts, [start_ok, end_ok]) in certify_runs(stations, fp, placed, checker, need)? {
            trim_unreachable_ends(&mut pts, start_ok, end_ok, plunge_clear)?;
            if pts.len() >= 2 && dist3(pts[0], pts[pts.len() - 1]) >= MIN_PIECE_MM {
                runs_out.push(pts);
            }
        }
    }
    Ok(runs_out)
}

/// Clip UV scanline spans at height `v` against `perim_segs_uv` (keeping at least `min_rim_clear`
/// from parallel rim segments and `crossing_setback` from crossing rim segments), project onto
/// the exact surface, and certify every segment and both plunge endpoints.
#[allow(clippy::too_many_arguments)]
pub(in crate::nonplanar::skin) fn certify_uv_spans(
    v: f64,
    spans: &[[f64; 2]],
    min_rim_clear: f64,
    perim_segs_uv: &[([f64; 2], [f64; 2])],
    fp: &Footprint,
    placed: &SdfField,
    checker: &ClearanceChecker,
    cfg: &NonPlanarConfig,
    r: &Resolved,
) -> Result<Vec<Vec<[f64; 3]>>> {
    if spans.is_empty() {
        return Ok(Vec::new());
    }
    let u_min = spans.iter().map(|s| s[0]).fold(f64::INFINITY, f64::min);
    let u_max = spans.iter().map(|s| s[1]).fold(f64::NEG_INFINITY, f64::max);
    let reach = crossing_setback(r, 0.05).max(r.width).max(min_rim_clear);
    let nearby: Vec<([f64; 2], [f64; 2])> = perim_segs_uv
        .iter()
        .copied()
        .filter(|&(p1, p2)| {
            p1[1].min(p2[1]) - reach <= v
                && p1[1].max(p2[1]) + reach >= v
                && p1[0].min(p2[0]) - reach <= u_max
                && p1[0].max(p2[0]) + reach >= u_min
        })
        .collect();
    let crossing_at: Vec<(f64, f64)> = nearby
        .iter()
        .filter(|(p1, p2)| (p1[1] - v) * (p2[1] - v) < 0.0)
        .map(|(p1, p2)| {
            let (du, dv) = (p2[0] - p1[0], p2[1] - p1[1]);
            let u = p1[0] + (v - p1[1]) / dv * du;
            (u, dv.abs() / du.hypot(dv))
        })
        .collect();
    let alongside = r.width - r.spacing;
    let mut holes: Vec<[f64; 2]> = nearby
        .iter()
        .filter_map(|&(p1, p2)| {
            let du = (p2[0] - p1[0]).abs();
            let dv = (p2[1] - p1[1]).abs();
            let crosses = (p1[1] - v) * (p2[1] - v) < 0.0;
            // Apply `min_rim_clear` only to nearly parallel rim segments so crossing corner arcs
            // use the exact geometric `crossing_setback` without chopping off corner ends.
            let clear = if !crosses && dv <= 0.35 * du {
                min_rim_clear
            } else {
                alongside
            };
            capsule_line_interval(v, p1, p2, clear, clear)
        })
        .collect();
    holes.extend(crossing_at.iter().map(|&(u, sin)| {
        let back = crossing_setback(r, sin);
        [u - back, u + back]
    }));

    let min_fill_len = r.width;
    let mut intervals: Vec<[f64; 2]> = Vec::new();
    for &sp in spans {
        for iv in subtract_intervals(sp, holes.clone()) {
            if iv[1] - iv[0] >= min_fill_len {
                intervals.push(iv);
            }
        }
    }
    if intervals.is_empty() {
        return Ok(Vec::new());
    }
    let merged = merge_nearby_intervals(intervals);

    let need = cfg.planning_clearance_mm - PLANNING_SLACK_MM;
    let project_u =
        |u| project_to_surface(fp, placed, u, v).filter(|p| fp.floored(placed, [p[0], p[1]], p[2]));
    let plunge_clear = |p| plunge_clear(p, fp, placed, checker, need);

    let mut runs_out = Vec::with_capacity(merged.len());
    for [u_s, u_e] in merged {
        let steps = (((u_e - u_s) / fp.du).ceil() as usize).max(1);
        let points: Vec<Option<[f64; 3]>> = (0..=steps)
            .map(|k| {
                let u = if k == steps {
                    u_e
                } else {
                    u_s + (u_e - u_s) * (k as f64 / steps as f64)
                };
                project_u(u)
            })
            .collect();
        let stations = points.into_iter().map(|p| (p, false, false));
        for (mut pts, _) in certify_runs(stations, fp, placed, checker, need)? {
            trim_unreachable_ends(&mut pts, false, false, plunge_clear)?;
            if pts.len() >= 2 && dist3(pts[0], pts[pts.len() - 1]) >= min_fill_len {
                runs_out.push(pts);
            }
        }
    }
    Ok(runs_out)
}
