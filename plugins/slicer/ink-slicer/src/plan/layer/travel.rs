//! Smart travel insertion, retraction policy, and SDF-interior combing detours.

use super::super::{PathRole, PathSegment, ToolPath};
use crate::contour::{ContourLoop, SliceField2D, hypot2};

/// Shared travel-retraction policy used across planar layers, non-planar layer trimming, and
/// Arachne wall re-laying (completely orthogonal to `z_hop_mm`):
/// - Never retracts for micro-moves `<= retraction_min_travel_mm` (e.g. concentric wall steps).
/// - Always retracts on travels crossing exterior air (or a shaved non-planar cavity).
/// - With legacy default quality (`retract_interior_solids == false`), retracts only across air
///   (preserving bit-identical legacy output).
/// - With Layer 2 / Orca profile quality (`retract_interior_solids == true`), retracts on
///   interior travels entering or leaving solid skins, walls, or bridges, while skipping interior
///   `Infill -> Infill` retractions when `reduce_infill_retraction` is enabled.
pub(crate) fn should_retract_travel(
    prev_role: Option<PathRole>,
    next_role: PathRole,
    dist: f64,
    crosses_air: bool,
    retraction_min_travel_mm: f64,
    retract_interior_solids: bool,
    reduce_infill_retraction: bool,
) -> bool {
    if dist <= retraction_min_travel_mm {
        return false;
    }
    if crosses_air {
        return true;
    }
    if !retract_interior_solids {
        return false;
    }
    if prev_role == Some(PathRole::Infill)
        && next_role == PathRole::Infill
        && reduce_infill_retraction
    {
        return false;
    }
    // Short interior step-overs between adjacent rows of the same solid/skin role (e.g. True
    // Monotonic Line stepping along a shallow diagonal or curved bore edge over `Gamma_0`) stay
    // inside the part without retracting or Z-hopping on every row.
    if prev_role == Some(next_role)
        && matches!(
            next_role,
            PathRole::TopSkin | PathRole::InternalSolid | PathRole::BottomSkin
        )
        && dist <= 2.25
    {
        return false;
    }
    // Short strictly-interior moves between hidden inner walls or from a non-cosmetic feature
    // directly into sparse infill (`reduce_infill_retraction`) never cross air or exposed TopSkin.
    if prev_role != Some(PathRole::TopSkin) {
        if next_role == PathRole::Infill && reduce_infill_retraction && dist <= 5.0 {
            return false;
        }
        if dist <= 2.25
            && matches!(
                prev_role,
                Some(PathRole::InnerWall | PathRole::HoleInnerWall)
            )
            && matches!(next_role, PathRole::InnerWall | PathRole::HoleInnerWall)
        {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
pub(super) fn insert_smart_travels(
    extrude_paths: Vec<ToolPath>,
    field2d: &SliceField2D,
    inner_wall_loops: &[ContourLoop],
    travel_speed_mm_s: f64,
    retraction_min_travel_mm: f64,
    outer_wall_width_mm: f64,
    seam_nearest: bool,
    below: Option<&super::seam::Footprint>,
    nozzle: f64,
    over_air: impl Fn([f64; 2]) -> bool,
    unanchored_walls: &mut usize,
    retract_interior_solids: bool,
    reduce_infill_retraction: bool,
    avoid_crossing_walls: bool,
) -> Vec<ToolPath> {
    let mut out = Vec::with_capacity(extrude_paths.len() * 2);
    let mut cursor: Option<[f64; 2]> = None;
    let mut prev_role: Option<PathRole> = None;
    let inner_bboxes: Vec<([f64; 2], [f64; 2])> = if avoid_crossing_walls {
        inner_wall_loops.iter().map(ContourLoop::bbox).collect()
    } else {
        Vec::new()
    };

    for mut path in extrude_paths {
        if path.closed
            && matches!(
                path.role,
                PathRole::OuterWall
                    | PathRole::HoleOuterWall
                    | PathRole::InnerWall
                    | PathRole::HoleInnerWall
            )
        {
            if seam_nearest && let Some(prev) = cursor {
                let k = (0..path.segments.len())
                    .min_by(|&a, &b| {
                        hypot2(path.segments[a].start(), prev)
                            .total_cmp(&hypot2(path.segments[b].start(), prev))
                    })
                    .unwrap_or(0);
                path.segments.rotate_left(k);
            }
            // Preserve Nearest over sparse infill only within one nozzle of an
            // existing bead. Still count the missing support. Across a geometric
            // overhang always seek backing, even for short moves.
            if let Some(beads) = below
                && !beads.anchor_wall(&mut path, |first| {
                    !seam_nearest
                        || cursor.is_none()
                        || over_air(first.start())
                        || !(beads.near(first, -nozzle)
                            || super::seam::Footprint::new(&out).near(first, -nozzle))
                })
            {
                *unanchored_walls += 1;
            }
        }
        let Some(first) = path.segments.first() else {
            continue;
        };
        let Some(last) = path.segments.last() else {
            continue;
        };
        let next_start = first.start();
        if let Some(prev) = cursor {
            let dist = hypot2(prev, next_start);
            if dist > 0.05 {
                let crosses_air = travel_crosses_air(field2d, prev, next_start);
                // Never comb un-retracted across an exposed cosmetic TopSkin.
                let touches_top_skin =
                    prev_role == Some(PathRole::TopSkin) || path.role == PathRole::TopSkin;
                let combed = if crosses_air && avoid_crossing_walls && !touches_top_skin {
                    comb_interior_detour(
                        prev,
                        next_start,
                        dist,
                        field2d,
                        inner_wall_loops,
                        &inner_bboxes,
                        outer_wall_width_mm,
                    )
                } else {
                    None
                };
                if let Some(waypoints) = combed {
                    let segs: Vec<PathSegment> = waypoints
                        .windows(2)
                        .filter(|w| hypot2(w[0], w[1]) > 1e-4)
                        .map(|w| PathSegment::Travel {
                            start: w[0],
                            end: w[1],
                            feed_mm_s: travel_speed_mm_s,
                            retract: false,
                            crosses_air: false,
                        })
                        .collect();
                    if !segs.is_empty() {
                        out.push(ToolPath {
                            role: PathRole::Travel,
                            closed: false,
                            target_iso_level_mm: None,
                            segments: segs,
                        });
                    }
                } else {
                    // Every travel that crosses air retracts, however shallow the gap: a
                    // print-in-place clearance or lattice pore strung over un-retracted welds shut.
                    let retract = should_retract_travel(
                        prev_role,
                        path.role,
                        dist,
                        crosses_air,
                        retraction_min_travel_mm,
                        retract_interior_solids,
                        reduce_infill_retraction,
                    );
                    out.push(ToolPath {
                        role: PathRole::Travel,
                        closed: false,
                        target_iso_level_mm: None,
                        segments: vec![PathSegment::Travel {
                            start: prev,
                            end: next_start,
                            feed_mm_s: travel_speed_mm_s,
                            retract,
                            crosses_air,
                        }],
                    });
                }
            }
        }
        cursor = Some(last.end());
        prev_role = Some(path.role);
        out.push(path);
    }

    out
}

/// Attempt a fast SDF-interior combing detour from `a` to `b` whose intermediate waypoints stay
/// strictly inside `-outer_wall_width_mm`, whose segments never cross air, and whose total
/// path length is `<= 2.5 * direct_dist`.
#[allow(clippy::too_many_arguments)]
fn comb_interior_detour(
    a: [f64; 2],
    b: [f64; 2],
    direct_dist: f64,
    field2d: &SliceField2D,
    inner_wall_loops: &[ContourLoop],
    inner_bboxes: &[([f64; 2], [f64; 2])],
    outer_wall_width_mm: f64,
) -> Option<Vec<[f64; 2]>> {
    let max_len = 2.5 * direct_dist;
    let safe_iso = -outer_wall_width_mm;
    let mut best: Option<(f64, Vec<[f64; 2]>)> = None;
    let seg_ok = |p: [f64; 2], q: [f64; 2]| -> bool {
        segment_stays_inside_solid(field2d, p, q, outer_wall_width_mm)
            && !travel_crosses_air(field2d, p, q)
    };

    // Strategy 1: single interior waypoint offset perpendicular to a -> b.
    if direct_dist > 1e-4 {
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let nx = -(b[1] - a[1]) / direct_dist;
        let ny = (b[0] - a[0]) / direct_dist;
        for &scale in &[0.15, 0.30, 0.50, 0.75, 1.00] {
            for sign in [-1.0, 1.0] {
                let w = [
                    mid[0] + sign * scale * direct_dist * nx,
                    mid[1] + sign * scale * direct_dist * ny,
                ];
                let total = hypot2(a, w) + hypot2(w, b);
                if total > max_len || best.as_ref().is_some_and(|(bl, _)| total >= *bl) {
                    continue;
                }
                if field2d.eval(w) < safe_iso && seg_ok(a, w) && seg_ok(w, b) {
                    best = Some((total, vec![a, w, b]));
                }
            }
        }
    }

    // Strategy 2: detour along an inner-wall contour loop (all vertices sit <= -outer_wall_width),
    // greedily shortcutted for concise, smooth combing moves.
    let pad = max_len;
    let q_lo = [a[0].min(b[0]) - pad, a[1].min(b[1]) - pad];
    let q_hi = [a[0].max(b[0]) + pad, a[1].max(b[1]) + pad];
    for (lp, &(lo, hi)) in inner_wall_loops.iter().zip(inner_bboxes) {
        if lp.pts.len() < 3
            || hi[0] < q_lo[0]
            || lo[0] > q_hi[0]
            || hi[1] < q_lo[1]
            || lo[1] > q_hi[1]
        {
            continue;
        }
        let n = lp.pts.len();
        let ia = (0..n)
            .min_by(|&i, &j| hypot2(a, lp.pts[i]).total_cmp(&hypot2(a, lp.pts[j])))
            .unwrap_or(0);
        let ib = (0..n)
            .min_by(|&i, &j| hypot2(b, lp.pts[i]).total_cmp(&hypot2(b, lp.pts[j])))
            .unwrap_or(0);
        let da = hypot2(a, lp.pts[ia]);
        let db = hypot2(b, lp.pts[ib]);
        if da + db > max_len {
            continue;
        }
        for dir in [1usize, n - 1] {
            let mut chain = Vec::new();
            let mut cur = ia;
            let mut len = da;
            chain.push(lp.pts[cur]);
            let mut ok = true;
            while cur != ib {
                let next = (cur + dir) % n;
                len += hypot2(lp.pts[cur], lp.pts[next]);
                if len + db > max_len {
                    ok = false;
                    break;
                }
                cur = next;
                chain.push(lp.pts[cur]);
            }
            if !ok {
                continue;
            }
            // Build full path and greedily shortcut interior vertices while staying inside solid.
            let mut full = Vec::with_capacity(chain.len() + 2);
            full.push(a);
            for p in chain {
                if field2d.eval(p) < safe_iso {
                    full.push(p);
                }
            }
            if full.len() < 2 {
                continue;
            }
            full.push(b);

            let mut short = vec![full[0]];
            let mut i = 0;
            while i + 1 < full.len() {
                let mut far = i + 1;
                for j in (i + 2..full.len()).rev() {
                    if seg_ok(full[i], full[j]) {
                        far = j;
                        break;
                    }
                }
                short.push(full[far]);
                i = far;
            }
            // Must have at least one interior waypoint (direct a -> b already crossed air).
            if short.len() < 3 {
                continue;
            }
            let total: f64 = short.windows(2).map(|w| hypot2(w[0], w[1])).sum();
            if total > max_len || best.as_ref().is_some_and(|(bl, _)| total >= *bl) {
                continue;
            }
            let valid = short[1..short.len() - 1]
                .iter()
                .all(|&w| field2d.eval(w) < safe_iso)
                && short.windows(2).all(|w| seg_ok(w[0], w[1]));
            if valid {
                best = Some((total, short));
            }
        }
    }

    best.map(|(_, pts)| pts)
}

fn segment_stays_inside_solid(
    field2d: &SliceField2D,
    a: [f64; 2],
    b: [f64; 2],
    outer_wall_width_mm: f64,
) -> bool {
    let dist = hypot2(a, b);
    // Fixed 0.25 mm spacing so long travels can never step over a narrow slot or outer wall.
    let samples = ((dist / 0.25).ceil() as usize).clamp(3, 4_000);
    let inner_iso = -outer_wall_width_mm;
    let end_iso_a = field2d
        .eval(a)
        .clamp(inner_iso, -0.45 * outer_wall_width_mm);
    let end_iso_b = field2d
        .eval(b)
        .clamp(inner_iso, -0.45 * outer_wall_width_mm);
    // Try the middle sample first. A shortcut across a bore usually fails there.
    let mid = samples / 2;
    for i in std::iter::once(mid).chain(1..mid).chain(mid + 1..samples) {
        let t = i as f64 / samples as f64;
        let d_a = t * dist;
        let d_b = (1.0 - t) * dist;
        // Require the interior of every combed travel to stay at least one full outer-wall width
        // inside the outline; within one wall width of an outer-wall endpoint, stay at least as
        // deep as that endpoint so the nozzle moves strictly inward and never grazes the skin.
        let iso_limit = if d_a >= outer_wall_width_mm && d_b >= outer_wall_width_mm {
            inner_iso
        } else if d_a < d_b {
            end_iso_a
        } else {
            end_iso_b
        };
        let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
        if field2d.eval(p) > iso_limit {
            return false;
        }
    }
    true
}

/// Air a travel may graze before it counts as crossing air (mm).
const TRAVEL_AIR_EPS_MM: f64 = 0.01;
/// Shortest sphere-tracing step (mm): an air run narrower than this right at the boundary may
/// be stepped over, so no gap of `2 * (TRAVEL_AIR_EPS_MM + TRAVEL_MIN_STEP_MM)` or wider can be.
const TRAVEL_MIN_STEP_MM: f64 = 0.02;

/// True when the straight travel `a -> b` leaves the solid slice by more than
/// `TRAVEL_AIR_EPS_MM` anywhere along it, by sphere tracing the exact 1-Lipschitz 2D slice field:
/// from a point at signed distance `d`, the field cannot exceed the threshold within
/// `TRAVEL_AIR_EPS_MM - d`, so every step is as long as it can safely be and no clearance gap or
/// pore is ever stepped over, however long the travel. Only the first and last 0.05 mm are not
/// traced: the beads the travel joins start and end there.
pub(crate) fn travel_crosses_air(field2d: &SliceField2D, a: [f64; 2], b: [f64; 2]) -> bool {
    const END_MM: f64 = 0.05;
    let dist = hypot2(a, b);
    if dist <= 2.0 * END_MM {
        return false;
    }
    let dir = [(b[0] - a[0]) / dist, (b[1] - a[1]) / dist];
    let mut s = END_MM;
    loop {
        let d = field2d.eval([a[0] + s * dir[0], a[1] + s * dir[1]]);
        if d > TRAVEL_AIR_EPS_MM {
            return true;
        }
        if s >= dist - END_MM {
            return false;
        }
        s = (s + (TRAVEL_AIR_EPS_MM - d).max(TRAVEL_MIN_STEP_MM)).min(dist - END_MM);
    }
}
