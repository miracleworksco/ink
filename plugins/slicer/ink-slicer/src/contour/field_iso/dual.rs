//! 2D Hermite dual contouring of a 1-Lipschitz field: quadtree discovery, exact edge
//! crossings, QEF dual vertices and exact Newton projection onto the iso-level.

use crate::contour::ContourLoop;
use crate::contour::geom::{hypot2, loop_perimeter, shoelace_area};
use crate::contour::hidden::{HIDDEN_DEPTH_MM, MIN_STEP_MM, Probe, search_square};
use crate::contour::iso::{EdgeKey, HermiteCrossing, collect_crossing_edges, trace_dual_loops};
use crate::contour::solve::{solve_edge_crossing_fn, solve_qef_dual_vertex};
use std::collections::{HashMap, HashSet};

pub(super) fn extract_iso_contours_2d_field<F, G, M>(
    blo: [f64; 2],
    bhi: [f64; 2],
    level: f64,
    h: f64,
    roi_boxes: Option<&[([f64; 2], [f64; 2])]>,
    hidden_inside: Option<&mut Vec<[f64; 2]>>,
    may_cross: M,
    eval: F,
    eval_grad: G,
) -> Vec<ContourLoop>
where
    F: Fn([f64; 2]) -> f64,
    G: Fn([f64; 2]) -> (f64, [f64; 2]),
    M: Fn([f64; 2], f64) -> bool,
{
    extract_iso_contours_2d_field_with_inside(
        blo,
        bhi,
        level,
        h,
        roi_boxes,
        hidden_inside,
        may_cross,
        &eval,
        &eval_grad,
        None::<(&F, &G)>,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn extract_iso_contours_2d_field_with_inside<F, G, M, FI, GI>(
    blo: [f64; 2],
    bhi: [f64; 2],
    level: f64,
    h: f64,
    roi_boxes: Option<&[([f64; 2], [f64; 2])]>,
    hidden_inside: Option<&mut Vec<[f64; 2]>>,
    may_cross: M,
    eval: &F,
    eval_grad: &G,
    known_inside: Option<(&FI, &GI)>,
) -> Vec<ContourLoop>
where
    F: Fn([f64; 2]) -> f64,
    G: Fn([f64; 2]) -> (f64, [f64; 2]),
    M: Fn([f64; 2], f64) -> bool,
    FI: Fn([f64; 2]) -> f64,
    GI: Fn([f64; 2]) -> (f64, [f64; 2]),
{
    let ox = blo[0];
    let oy = blo[1];
    let ext = (bhi[0] - blo[0]).max(bhi[1] - blo[1]);
    let mut size = 1i64;
    while (size as f64) * h < ext {
        size *= 2;
    }

    // Step 1: Exact 1-Lipschitz quadtree pruning!
    let mut active_cells: Vec<(i64, i64)> = Vec::new();
    quad_discover_2d(
        &may_cross,
        [ox, oy],
        h,
        roi_boxes,
        0,
        0,
        size,
        &mut active_cells,
    );
    if active_cells.is_empty() {
        return Vec::new();
    }

    // Step 2: Deduplicate and evaluate corners, and enforce topological edge-neighbor cell
    // closure so every sign-changing edge inside the padded grid has BOTH incident dual cells
    // present (a single pruned cell can never rip a closed contour loop open).
    let mut active_set: HashSet<(i64, i64)> = active_cells.iter().copied().collect();
    let mut corner_vals: HashMap<(i64, i64), f64> = HashMap::with_capacity(active_cells.len() * 2);
    let eval_cell_corners = |ix: i64, iy: i64, cv: &mut HashMap<(i64, i64), f64>| -> [f64; 4] {
        let keys = [(ix, iy), (ix + 1, iy), (ix + 1, iy + 1), (ix, iy + 1)];
        let mut vals = [0.0; 4];
        for (k, key) in keys.into_iter().enumerate() {
            vals[k] = *cv
                .entry(key)
                .or_insert_with(|| eval([ox + key.0 as f64 * h, oy + key.1 as f64 * h]));
        }
        vals
    };
    let mut cursor = 0usize;
    while cursor < active_cells.len() {
        let (ix, iy) = active_cells[cursor];
        cursor += 1;
        let [v00, v10, v11, v01] = eval_cell_corners(ix, iy, &mut corner_vals);
        let neighbors = [
            ((v00 <= level) != (v10 <= level), (ix, iy - 1)),
            ((v10 <= level) != (v11 <= level), (ix + 1, iy)),
            ((v01 <= level) != (v11 <= level), (ix, iy + 1)),
            ((v00 <= level) != (v01 <= level), (ix - 1, iy)),
        ];
        for (crosses, nb) in neighbors {
            if crosses
                && nb.0 >= -2
                && nb.0 < size + 2
                && nb.1 >= -2
                && nb.1 < size + 2
                && active_set.insert(nb)
            {
                active_cells.push(nb);
            }
        }
    }
    let cval =
        |cx: i64, cy: i64| -> f64 { corner_vals.get(&(cx, cy)).copied().unwrap_or(f64::INFINITY) };

    // A strip of `eval <= level` narrower than a cell (two offsets nearly meeting across a thin
    // web) runs between corners all above the level (`crate::contour::hidden`): report a point of
    // it for every such cell (wall levels are negative; the bounds below assume it). `eval` is an
    // exact signed distance here, so a square is clear when
    // it lies within `HIDDEN_DEPTH_MM - level` of the boundary point nearest its centre (no point
    // of it can be deeper), or when the 1-Lipschitz bound from its centre clears it.
    if let Some(out) = hidden_inside
        && level < 0.0
    {
        let reach = HIDDEN_DEPTH_MM - level;
        let strip = |lo: [f64; 2], w: f64| {
            let c = [lo[0] + 0.5 * w, lo[1] + 0.5 * w];
            let (d, n) = eval_grad(c);
            if d < level - HIDDEN_DEPTH_MM {
                return Probe::Hit(c);
            }
            if d - level >= std::f64::consts::FRAC_1_SQRT_2 * w - HIDDEN_DEPTH_MM {
                return Probe::Clear;
            }
            let q = [c[0] - d * n[0], c[1] - d * n[1]];
            let far = [lo[0], lo[0] + w]
                .into_iter()
                .flat_map(|x| [lo[1], lo[1] + w].map(|y| hypot2([x, y], q)))
                .fold(0.0, f64::max);
            if far <= reach {
                Probe::Clear
            } else {
                Probe::Unsure
            }
        };
        let mut checked_edges: HashSet<EdgeKey> = HashSet::new();
        for &(ix, iy) in &active_cells {
            let corners = [(ix, iy), (ix + 1, iy), (ix + 1, iy + 1), (ix, iy + 1)];
            let vals = corners.map(|(cx, cy)| cval(cx, cy));
            if vals.iter().all(|&v| v > level) {
                if let Some(p) = search_square([ox + ix as f64 * h, oy + iy as f64 * h], h, &strip)
                {
                    out.push(p);
                }
            } else {
                // A thin solid neck (`eval <= level`) entering a partially-active cell can cross
                // an edge whose two endpoints are both `> level`. By 1-Lipschitz continuity, an
                // edge of length `h` can only dip below `level - HIDDEN_DEPTH_MM` when
                // `0.5 * (va + vb - h) < level - HIDDEN_DEPTH_MM`; prune all other edges for free.
                let cell_edges = [
                    ((ix, iy, 0u8), corners[0], vals[0], corners[1], vals[1]),
                    ((ix + 1, iy, 1u8), corners[1], vals[1], corners[2], vals[2]),
                    ((ix, iy + 1, 0u8), corners[3], vals[3], corners[2], vals[2]),
                    ((ix, iy, 1u8), corners[0], vals[0], corners[3], vals[3]),
                ];
                for (ekey, ca, va, cb, vb) in cell_edges {
                    if va > level
                        && vb > level
                        && 0.5 * (va + vb - h) < level - HIDDEN_DEPTH_MM
                        && checked_edges.insert(ekey)
                    {
                        let pa = [ox + ca.0 as f64 * h, oy + ca.1 as f64 * h];
                        let pb = [ox + cb.0 as f64 * h, oy + cb.1 as f64 * h];
                        if let Some(p) = search_hidden_edge(pa, va, pb, vb, level, eval) {
                            out.push(p);
                        }
                    }
                }
            }
        }
    }

    // Step 3: Solve exact Hermite crossings + normals on all sign-changing edges.
    let (edge_list, cells) = collect_crossing_edges(&active_cells, ox, oy, h, level, cval);
    if edge_list.is_empty() {
        return Vec::new();
    }

    let mut crossings = Vec::with_capacity(edge_list.len());
    for &(_, pa, va, pb, vb) in &edge_list {
        // For a 1-Lipschitz field, if either endpoint is deeper than `h` inside `C_0`, every
        // point along the `h`-long edge is strictly inside `C_0` (skip `ray_inside`).
        let (pos, normal) = if let Some((eval_in, grad_in)) = known_inside
            && va < -h - 1e-6
            && vb < -h - 1e-6
        {
            let pos = solve_edge_crossing_fn(eval_in, level, pa, va, pb, vb);
            let (_, normal) = grad_in(pos);
            (pos, normal)
        } else {
            let pos = solve_edge_crossing_fn(eval, level, pa, va, pb, vb);
            let (_, normal) = eval_grad(pos);
            (pos, normal)
        };
        crossings.push(HermiteCrossing { pos, normal });
    }

    // Steps 4–6: Trace loops with dual vertex placement via 2D QEF + Newton projection on the 2D field.
    let inside_cell_margin = 1.65 * h + 1e-6;
    let mut loops = trace_dual_loops(
        cells,
        ox,
        oy,
        h,
        level,
        |center| {
            if let Some((eval_in, _)) = known_inside
                && level < -h - 1e-6
            {
                eval_in(center) <= level
            } else {
                eval(center) <= level
            }
        },
        &crossings,
        |cell_lo, cell_hi, hs| {
            if let Some((eval_in, grad_in)) = known_inside
                && level < -inside_cell_margin
            {
                solve_qef_dual_vertex(hs, cell_lo, cell_hi, h, level, eval_in, |start| {
                    newton_project_2d_exact(eval_in, grad_in, level, start, cell_lo, cell_hi)
                })
            } else {
                solve_qef_dual_vertex(hs, cell_lo, cell_hi, h, level, eval, |start| {
                    newton_project_2d_exact(eval, eval_grad, level, start, cell_lo, cell_hi)
                })
            }
        },
    );

    // Step 7: restore the sharp corners the grid cut off.
    for lp in &mut loops {
        restore_cut_corners(lp, eval, eval_grad, level, h, false, |_| true);
    }
    loops
}

/// 1D Lipschitz-pruned bisection along a grid edge `[pa, pb]` whose endpoints are both `> level`,
/// searching for a hidden solid strip dipping below `level - HIDDEN_DEPTH_MM`.
fn search_hidden_edge<F: Fn([f64; 2]) -> f64>(
    pa: [f64; 2],
    va: f64,
    pb: [f64; 2],
    vb: f64,
    level: f64,
    eval: &F,
) -> Option<[f64; 2]> {
    let len = hypot2(pa, pb);
    if 0.5 * (va + vb - len) >= level - HIDDEN_DEPTH_MM {
        return None;
    }
    let pm = [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])];
    let vm = eval(pm);
    if vm < level - HIDDEN_DEPTH_MM {
        return Some(pm);
    }
    if len <= 2.0 * MIN_STEP_MM {
        return None;
    }
    search_hidden_edge(pa, va, pm, vm, level, eval)
        .or_else(|| search_hidden_edge(pm, vm, pb, vb, level, eval))
}

/// A chord whose midpoint is farther than this off the iso-level is re-fitted.
pub(in crate::contour) const CUT_TOL: f64 = 0.004;

/// Put back the sharp corners dual contouring cut off.
///
/// A dual vertex is solved only inside a cell with a sign change on its edges. The tip of an
/// acute corner (a gyroid sheet meeting a flat face at a grazing angle, its inset contour one
/// bead deep) can poke into a cell across one grid edge and back out of the same edge, so that
/// cell has no sign change and the loop joins the two vertices either side of the tip with a
/// chord along the grid line: a flat chamfer instead of the corner. On a 45 degree wedge at a
/// 0.1 mm grid that chamfer cut 0.13 mm off the corner and its middle sat 0.26 mm from air where
/// the wall belongs at 0.21 (`slicer-lattice-acute-corners`).
///
/// Every chord whose midpoint is off the iso-level gets its two ends' tangent lines intersected;
/// where they meet on the level (the corner, exactly, when both sides are straight there) that
/// point, projected onto the level, splits the chord, and the two halves are checked again, a few
/// times over. Smooth arcs are left as they are. `eval` must read as distance near the level;
/// `suspect(i)` may rule out chord `i -> i + 1` cheaply.
pub(in crate::contour) fn restore_cut_corners<F, G>(
    lp: &mut ContourLoop,
    eval: &F,
    eval_grad: &G,
    level: f64,
    h: f64,
    refine_smooth: bool,
    suspect: impl Fn(usize) -> bool,
) where
    F: Fn([f64; 2]) -> f64,
    G: Fn([f64; 2]) -> (f64, [f64; 2]),
{
    let n = lp.pts.len();
    if n < 3 {
        return;
    }
    let mut pts = Vec::with_capacity(n);
    let mut corners = Vec::with_capacity(n);
    let mut changed = false;
    for i in 0..n {
        let (a, b) = (lp.pts[i], lp.pts[(i + 1) % n]);
        pts.push(a);
        corners.push(lp.corners[i]);
        if !suspect(i) {
            continue;
        }
        let before = pts.len();
        refit_chord(
            a,
            b,
            eval,
            eval_grad,
            level,
            h,
            6,
            refine_smooth,
            &mut pts,
            &mut corners,
        );
        changed |= pts.len() > before;
    }
    if !changed {
        return;
    }
    lp.pts = pts;
    lp.corners = corners;
    let m = lp.pts.len();
    let (mut area2, mut perim) = (0.0, 0.0);
    for i in 0..m {
        let (a, b) = (lp.pts[i], lp.pts[(i + 1) % m]);
        area2 += a[0] * b[1] - b[0] * a[1];
        perim += (b[0] - a[0]).hypot(b[1] - a[1]);
    }
    lp.signed_area = 0.5 * area2;
    lp.perimeter = perim;
}

/// Push the points (and corner flags) that bring chord `a -> b` within [`CUT_TOL`] of the level.
#[allow(clippy::too_many_arguments)]
fn refit_chord<F, G>(
    a: [f64; 2],
    b: [f64; 2],
    eval: &F,
    eval_grad: &G,
    level: f64,
    h: f64,
    depth: u32,
    refine_smooth: bool,
    pts: &mut Vec<[f64; 2]>,
    corners: &mut Vec<bool>,
) where
    F: Fn([f64; 2]) -> f64,
    G: Fn([f64; 2]) -> (f64, [f64; 2]),
{
    let len = hypot2(a, b);
    let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    let mut probe = mid;
    let mut dev = (eval(mid) - level).abs();
    // A chord across a step can cross the surface exactly at its midpoint
    // while cutting through solid on one side and air on the other.
    if refine_smooth && dev <= CUT_TOL && len > 0.02 {
        for frac in [0.25, 0.75] {
            let p = [a[0] + frac * (b[0] - a[0]), a[1] + frac * (b[1] - a[1])];
            let d = (eval(p) - level).abs();
            if d > dev {
                dev = d;
                probe = p;
            }
        }
    }
    if depth == 0 || len < 1e-3 || dev <= CUT_TOL {
        return;
    }
    // Try exact tangent-line intersection first: at a sharp corner the two sides' tangents
    // meet directly on the iso-level (`c_dev <= 0.75 * dev`), restoring the corner in one step.
    let (_, na) = eval_grad(a);
    let (_, nb) = eval_grad(b);
    let det = na[0] * nb[1] - na[1] * nb[0];
    if det.abs() > 0.2 {
        let (ra, rb) = (na[0] * a[0] + na[1] * a[1], nb[0] * b[0] + nb[1] * b[1]);
        let c = [
            (ra * nb[1] - rb * na[1]) / det,
            (na[0] * rb - nb[0] * ra) / det,
        ];
        // Both outer and hole loops have solid on their left. A corner
        // must lie forward along a's tangent and backward along b's. The
        // infinite lines can also meet on an extension of the previous
        // face, sending the refit back over a wall it has already traced.
        let forward = |p: [f64; 2], q: [f64; 2], n: [f64; 2]| {
            (q[1] - p[1]) * n[0] - (q[0] - p[0]) * n[1] > 0.0
        };
        if c.iter().all(|v| v.is_finite())
            && forward(a, c, na)
            && forward(c, b, nb)
            && hypot2(c, mid) <= 4.0 * h.max(len)
        {
            let c_dev = (eval(c) - level).abs();
            if c_dev <= 0.75 * dev {
                let box_r = hypot2(c, mid) + len;
                let q = newton_project_2d_exact(
                    eval,
                    eval_grad,
                    level,
                    c,
                    [mid[0] - box_r, mid[1] - box_r],
                    [mid[0] + box_r, mid[1] + box_r],
                );
                // Newton stalls a little off the level on an acute corner's ridge, where the slope
                // flips nearly 180 deg between the two sides: half the refit tolerance (0.002 mm)
                // is still an order of magnitude tighter than the 0.02 mm wall tolerance.
                if (eval(q) - level).abs() <= 0.5 * CUT_TOL
                    && hypot2(q, a) > 1e-4
                    && hypot2(q, b) > 1e-4
                {
                    refit_chord(
                        a,
                        q,
                        eval,
                        eval_grad,
                        level,
                        h,
                        depth - 1,
                        refine_smooth,
                        pts,
                        corners,
                    );
                    pts.push(q);
                    corners.push(true);
                    refit_chord(
                        q,
                        b,
                        eval,
                        eval_grad,
                        level,
                        h,
                        depth - 1,
                        refine_smooth,
                        pts,
                        corners,
                    );
                    return;
                }
            }
        }
    }

    // On C_0, smooth tight arcs (such as a small-radius `fillet-union` bulge meeting a vertical
    // rib) sag past `CUT_TOL` even though their tangents meet off the level. Project the chord
    // probe locally onto the exact iso-level as a smooth vertex so curved boundaries stay within
    // `CUT_TOL` regardless of loop span.
    if !refine_smooth || len <= 0.015 {
        return;
    }
    let rad = (0.75 * len).min(2.0 * h).max(0.02);
    let q = newton_project_2d_exact(
        eval,
        eval_grad,
        level,
        probe,
        [probe[0] - rad, probe[1] - rad],
        [probe[0] + rad, probe[1] + rad],
    );
    if (eval(q) - level).abs() > 0.5 * CUT_TOL
        || hypot2(q, a) <= 1e-4
        || hypot2(q, b) <= 1e-4
        || hypot2(q, probe) > 0.75 * len
    {
        return;
    }
    refit_chord(
        a,
        q,
        eval,
        eval_grad,
        level,
        h,
        depth - 1,
        refine_smooth,
        pts,
        corners,
    );
    pts.push(q);
    corners.push(false);
    refit_chord(
        q,
        b,
        eval,
        eval_grad,
        level,
        h,
        depth - 1,
        refine_smooth,
        pts,
        corners,
    );
}

pub(super) fn refine_loop_chords_2d<F: Fn([f64; 2]) -> f64, G: Fn([f64; 2]) -> (f64, [f64; 2])>(
    lp: &mut ContourLoop,
    eval: &F,
    eval_grad: &G,
    level: f64,
    tol: f64,
) {
    let mut changed = false;
    for _pass in 0..4 {
        let n = lp.pts.len();
        if n < 3 {
            return;
        }
        let mut new_pts = Vec::with_capacity(n);
        let mut new_corners = Vec::with_capacity(n);
        let mut split_any = false;
        for i in 0..n {
            let a = lp.pts[i];
            let b = lp.pts[(i + 1) % n];
            new_pts.push(a);
            new_corners.push(lp.corners[i]);
            let len = hypot2(a, b);
            if len < 0.01 {
                continue;
            }
            let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            if (eval(mid) - level).abs() > tol {
                let rad = (0.75 * len).max(0.05);
                let lo = [mid[0] - rad, mid[1] - rad];
                let hi = [mid[0] + rad, mid[1] + rad];
                let q = newton_project_2d_exact(eval, eval_grad, level, mid, lo, hi);
                if hypot2(q, a) > 1e-4 && hypot2(q, b) > 1e-4 {
                    new_pts.push(q);
                    new_corners.push(false);
                    split_any = true;
                }
            }
        }
        if !split_any {
            break;
        }
        lp.pts = new_pts;
        lp.corners = new_corners;
        changed = true;
    }
    if changed {
        lp.signed_area = shoelace_area(&lp.pts);
        lp.perimeter = loop_perimeter(&lp.pts);
    }
}

fn quad_discover_2d<M: Fn([f64; 2], f64) -> bool>(
    may_cross: &M,
    origin: [f64; 2],
    h: f64,
    roi_boxes: Option<&[([f64; 2], [f64; 2])]>,
    ix: i64,
    iy: i64,
    span: i64,
    out: &mut Vec<(i64, i64)>,
) {
    let w = span as f64 * h;
    let x0 = origin[0] + ix as f64 * h;
    let y0 = origin[1] + iy as f64 * h;
    if let Some(boxes) = roi_boxes {
        let x1 = x0 + w;
        let y1 = y0 + w;
        if !boxes
            .iter()
            .any(|&(lo, hi)| x1 >= lo[0] && x0 <= hi[0] && y1 >= lo[1] && y0 <= hi[1])
        {
            return;
        }
    }
    let cx = x0 + 0.5 * w;
    let cy = y0 + 0.5 * w;
    let half_diag = 0.5 * std::f64::consts::SQRT_2 * w;
    if !may_cross([cx, cy], half_diag) {
        return;
    }
    if span == 1 {
        out.push((ix, iy));
        return;
    }
    let half = span / 2;
    for dy in [0, half] {
        for dx in [0, half] {
            quad_discover_2d(may_cross, origin, h, roi_boxes, ix + dx, iy + dy, half, out);
        }
    }
}

fn newton_project_2d_exact<F: Fn([f64; 2]) -> f64, G: Fn([f64; 2]) -> (f64, [f64; 2])>(
    eval: &F,
    eval_grad: &G,
    level: f64,
    start: [f64; 2],
    cell_lo: [f64; 2],
    cell_hi: [f64; 2],
) -> [f64; 2] {
    let mut q = start;
    let max_step = cell_hi[0] - cell_lo[0];
    for _ in 0..8 {
        let (val, n) = eval_grad(q);
        let err = val - level;
        if err.abs() < 1e-8 {
            break;
        }
        let step = err.clamp(-max_step, max_step);
        let mut improved = false;
        for scale in [1.0, 0.5, 0.25, 0.125] {
            let cand = [
                (q[0] - scale * step * n[0]).clamp(cell_lo[0], cell_hi[0]),
                (q[1] - scale * step * n[1]).clamp(cell_lo[1], cell_hi[1]),
            ];
            let cand_err = (eval(cand) - level).abs();
            if cand_err < err.abs() {
                q = cand;
                if cand_err < 1e-8 {
                    return q;
                }
                improved = true;
                break;
            }
        }
        if !improved {
            break;
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half the verifier's wall tolerance: arcs keep the dual contouring's chords.
    const ARC_TOL: f64 = 0.01;

    /// Exact signed distance to a closed polygon (negative inside), and its unit gradient.
    fn polygon_field(poly: &[[f64; 2]]) -> impl Fn([f64; 2]) -> (f64, [f64; 2]) + '_ {
        move |p| {
            let mut best = (f64::INFINITY, p);
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1])
                    / (ab[0] * ab[0] + ab[1] * ab[1]))
                    .clamp(0.0, 1.0);
                let q = [a[0] + t * ab[0], a[1] + t * ab[1]];
                let d = hypot2(p, q);
                if d < best.0 {
                    best = (d, q);
                }
            }
            let inside = crate::contour::point_in_loop(p, poly);
            let (d, q) = best;
            let u = [(p[0] - q[0]) / d.max(1e-15), (p[1] - q[1]) / d.max(1e-15)];
            if inside { (-d, [-u[0], -u[1]]) } else { (d, u) }
        }
    }

    /// The contours of `field` at `level` on a 0.1 mm grid, every vertex and chord midpoint
    /// checked within `tol` of the level (a dual vertex stays in its cell, so on an arc it can sit
    /// a few microns off, and arcs keep their chords; the corners pinned below are exact).
    fn contours<F: Fn([f64; 2]) -> (f64, [f64; 2])>(
        field: &F,
        level: f64,
        lo: [f64; 2],
        hi: [f64; 2],
        tol: f64,
    ) -> Vec<ContourLoop> {
        let loops = extract_iso_contours_2d_field(
            lo,
            hi,
            level,
            0.1,
            None,
            None,
            |c, hd| (field(c).0 - level).abs() <= hd + 1e-6,
            |p| field(p).0,
            field,
        );
        assert!(!loops.is_empty());
        for lp in &loops {
            let n = lp.pts.len();
            for i in 0..n {
                let (a, b) = (lp.pts[i], lp.pts[(i + 1) % n]);
                let off = (field(a).0 - level).abs();
                assert!(off <= tol, "vertex {a:?} {off:.4} off the level");
                let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                let dev = (field(mid).0 - level).abs();
                assert!(
                    dev <= tol,
                    "chord {a:?} -> {b:?} sags {dev:.4} off the level"
                );
            }
        }
        loops
    }

    /// A 30 degree wedge's wall one bead deep is a smaller wedge with a sharp tip at exactly
    /// `d / sin(15 deg)` from the part's tip: the tip pokes into a grid cell across one edge
    /// and back, so plain dual contouring cut it off along that edge.
    #[test]
    fn acute_wedge_inset_keeps_its_mitre_tip() {
        let half = 15.0_f64.to_radians();
        let tip = [0.013, 0.037];
        let wedge = [
            tip,
            [tip[0] + 5.0, tip[1] - 5.0 * half.tan()],
            [tip[0] + 5.0, tip[1] + 5.0 * half.tan()],
        ];
        let field = polygon_field(&wedge);
        let d = 0.21;
        let loops = contours(&field, -d, [-1.0, -2.0], [6.0, 2.0], CUT_TOL);
        let mitre = [tip[0] + d / half.sin(), tip[1]];
        let nearest = loops[0]
            .pts
            .iter()
            .map(|&q| hypot2(q, mitre))
            .fold(f64::INFINITY, f64::min);
        assert!(
            nearest < 1e-6,
            "inset tip {nearest:.4} mm from the mitre point"
        );
    }

    /// A 90 degree convex corner inset stays sharp; a rectangular hole compensated into the solid
    /// is the hole grown by the compensation, an exact arc about each corner (never the mitre),
    /// as a bead can only sweep a circle round a convex air corner.
    #[test]
    fn rectangle_corners_sharp_inside_round_outside() {
        let rect = [[-4.0, -9.0], [4.0, -9.0], [4.0, 9.0], [-4.0, 9.0]];
        let field = polygon_field(&rect);
        let inset = contours(&field, -0.21, [-5.0, -10.0], [5.0, 10.0], CUT_TOL);
        for corner in [[3.79, 8.79], [-3.79, -8.79]] {
            let nearest = inset[0]
                .pts
                .iter()
                .map(|&q| hypot2(q, corner))
                .fold(f64::INFINITY, f64::min);
            assert!(nearest < 1e-6, "inset corner {nearest:.4} mm off");
        }
        let grown = contours(&field, 0.31, [-5.0, -10.0], [5.0, 10.0], ARC_TOL);
        let r = 0.31;
        let area = 8.0 * 18.0 + 2.0 * r * (8.0 + 18.0) + std::f64::consts::PI * r * r;
        let got = grown[0].signed_area.abs();
        assert!(
            (got - area).abs() < 0.01,
            "grown area {got:.4} vs {area:.4}"
        );
    }

    /// Round and stadium holes: the compensated contour is the circle/stadium grown by the
    /// compensation, with no chord sagging past `ARC_TOL` (checked in `contours`).
    #[test]
    fn round_and_stadium_holes_offset_within_tolerance() {
        let circle = |p: [f64; 2]| {
            let r = p[0].hypot(p[1]);
            (r - 2.0, [p[0] / r, p[1] / r])
        };
        contours(&circle, 0.31, [-3.0, -3.0], [3.0, 3.0], ARC_TOL);
        contours(&circle, -0.21, [-3.0, -3.0], [3.0, 3.0], ARC_TOL);
        let stadium = |p: [f64; 2]| {
            let q = [p[0] - p[0].clamp(-3.0, 3.0), p[1]];
            let r = q[0].hypot(q[1]).max(1e-15);
            (r - 1.5, [q[0] / r, q[1] / r])
        };
        contours(&stadium, 0.31, [-5.0, -2.5], [5.0, 2.5], ARC_TOL);
        contours(&stadium, -0.21, [-5.0, -2.5], [5.0, 2.5], ARC_TOL);
    }

    #[test]
    fn solve_edge_crossing_2d_converges_on_zero_plateau() {
        // 2D field with a flat zero plateau on [0.02, 0.09] (such as a clamped hole field where
        // sibling-face distances differ by exactly one bead width): must converge to x = 0.09.
        let f = |p: [f64; 2]| (0.2 * (p[0] - 0.0499995)).min((p[0] - 0.09).max(0.0));
        let p = solve_edge_crossing_fn(
            &f,
            0.0,
            [0.0, 0.0],
            f([0.0, 0.0]),
            [0.1, 0.0],
            f([0.1, 0.0]),
        );
        assert!(
            (p[0] - 0.09).abs() < 1e-8,
            "expected 2D plateau boundary at x=0.09 within 1e-8 mm, got {:.12}",
            p[0]
        );
    }
}
