//! Iso-contours straight from the 3D SDF on a slice plane: Hermite dual contouring, loop
//! tracing and collinear simplification.

use super::ContourLoop;
use super::field_iso::{CUT_TOL, restore_cut_corners};
use super::geom::{
    hypot2, loop_perimeter, point_to_segment_distance, shoelace_area, turn_angle_rad,
};
use super::hidden::{HIDDEN_DEPTH_MM, MIN_STEP_MM, Probe, inside, search_square};
use super::solve::{
    TILE_CELLS, quad_discover, solve_dual_vertex, solve_edge_crossings_batch, unit_grad_2d,
};
use crate::sdf::SdfField;
use ink_core::V3;
use ink_core::eval::{eval_grads, eval_interval, eval_point, eval_points};
use ink_core::interval::I;
use ink_core::tape::Tape;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Canonical key for a grid edge:
/// - `dir == 0`: horizontal edge `(ix, iy) -> (ix + 1, iy)`
/// - `dir == 1`: vertical edge `(ix, iy) -> (ix, iy + 1)`
pub(super) type EdgeKey = (i64, i64, u8);

#[derive(Clone, Copy)]
pub(super) struct HermiteCrossing {
    pub(super) pos: [f64; 2],
    pub(super) normal: [f64; 2],
}

/// Extract exact 2D iso-contours `f_3d(x, y, z_bed) = level` using interval-pruned quadtree
/// discovery, 2D Hermite Dual Contouring (QEF tangent intersection at sharp corners),
/// and damped Newton projection onto the exact SDF iso-curve.
pub fn extract_iso_contours(
    sdf: &SdfField,
    slice_tape: &Arc<Tape>,
    z_bed: f64,
    level: f64,
    h: f64,
) -> Vec<ContourLoop> {
    let (blo, bhi) = sdf.bed_bounds();
    extract_iso_contours_in_bounds(
        sdf,
        slice_tape,
        z_bed,
        level,
        h,
        [blo[0], blo[1]],
        [bhi[0], bhi[1]],
        None,
    )
}

pub(super) fn extract_iso_contours_in_bounds(
    sdf: &SdfField,
    slice_tape: &Arc<Tape>,
    z_bed: f64,
    level: f64,
    h: f64,
    blo: [f64; 2],
    bhi: [f64; 2],
    mut hidden_air: Option<&mut Vec<[f64; 2]>>,
) -> Vec<ContourLoop> {
    let pad = level.abs() + 2.0 * h;
    let ox = blo[0] - pad;
    let oy = blo[1] - pad;
    let ext = (bhi[0] - blo[0]).max(bhi[1] - blo[1]) + 2.0 * pad;
    let mut size = 1i64;
    while (size as f64) * h < ext {
        size *= 2;
    }

    let z_model = z_bed - sdf.bed_offset()[2];
    let off = sdf.bed_offset();
    let ctx = sdf.ctx();

    let mut active_cells: Vec<(i64, i64)> = Vec::new();
    let mut tile_tapes: HashMap<(i64, i64), Arc<Tape>> = HashMap::new();
    let mut ch_scratch: Vec<u8> = Vec::new();
    quad_discover(
        slice_tape,
        slice_tape.len(),
        ctx,
        [ox, oy],
        off,
        z_model,
        level,
        h,
        0,
        0,
        size,
        &mut ch_scratch,
        &mut tile_tapes,
        &mut active_cells,
    );
    if active_cells.is_empty() {
        return Vec::new();
    }
    let tape_for_cell = |ix: i64, iy: i64| -> &Tape {
        tile_tapes
            .get(&(ix.div_euclid(TILE_CELLS), iy.div_euclid(TILE_CELLS)))
            .map_or(slice_tape.as_ref(), Arc::as_ref)
    };
    let tape_for_pt = |p: [f64; 2]| -> &Tape {
        let ix = ((p[0] - ox) / h).floor() as i64;
        let iy = ((p[1] - oy) / h).floor() as i64;
        tape_for_cell(ix, iy)
    };

    let mut active_set: HashSet<(i64, i64)> = active_cells.iter().copied().collect();
    let mut corner_map: HashMap<(i64, i64), usize> = HashMap::with_capacity(active_cells.len() * 2);
    let mut corner_vals: Vec<f64> = Vec::with_capacity(active_cells.len() * 2);
    let mut eval_start = 0usize;
    while eval_start < active_cells.len() {
        let batch_end = active_cells.len();
        let mut new_pts: Vec<(V3, (i64, i64))> = Vec::new();
        for &(ix, iy) in &active_cells[eval_start..batch_end] {
            for (dx, dy) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                let key = (ix + dx, iy + dy);
                if let std::collections::hash_map::Entry::Vacant(e) = corner_map.entry(key) {
                    let idx = corner_vals.len() + new_pts.len();
                    e.insert(idx);
                    new_pts.push((
                        [
                            ox + key.0 as f64 * h - off[0],
                            oy + key.1 as f64 * h - off[1],
                            z_model,
                        ],
                        (key.0.div_euclid(TILE_CELLS), key.1.div_euclid(TILE_CELLS)),
                    ));
                }
            }
        }
        if !new_pts.is_empty() {
            let base = corner_vals.len();
            corner_vals.resize(base + new_pts.len(), 0.0);
            if tile_tapes.is_empty() {
                let pts: Vec<V3> = new_pts.iter().map(|(p, _)| *p).collect();
                let mut vals = Vec::with_capacity(pts.len());
                eval_points(slice_tape, ctx, &pts, &mut vals);
                corner_vals[base..].copy_from_slice(&vals);
            } else {
                let mut by_tile: HashMap<(i64, i64), (Vec<usize>, Vec<V3>)> = HashMap::new();
                for (local_i, &(pt, tkey)) in new_pts.iter().enumerate() {
                    let entry = by_tile.entry(tkey).or_default();
                    entry.0.push(base + local_i);
                    entry.1.push(pt);
                }
                let mut vals = Vec::new();
                for (tkey, (idxs, pts)) in by_tile {
                    let tape = tile_tapes
                        .get(&tkey)
                        .map_or(slice_tape.as_ref(), Arc::as_ref);
                    vals.clear();
                    eval_points(tape, ctx, &pts, &mut vals);
                    for (dst, val) in idxs.into_iter().zip(vals.iter().copied()) {
                        corner_vals[dst] = val;
                    }
                }
            }
        }
        // Topological edge-neighbor closure for interior grid edges: any cell incident to a
        // sign-changing edge inside `[0, size)` must also be active so no closed loop can open.
        for idx in eval_start..batch_end {
            let (ix, iy) = active_cells[idx];
            let v00 = corner_vals[corner_map[&(ix, iy)]];
            let v10 = corner_vals[corner_map[&(ix + 1, iy)]];
            let v11 = corner_vals[corner_map[&(ix + 1, iy + 1)]];
            let v01 = corner_vals[corner_map[&(ix, iy + 1)]];
            let neighbors = [
                ((v00 <= level) != (v10 <= level), (ix, iy - 1)),
                ((v10 <= level) != (v11 <= level), (ix + 1, iy)),
                ((v01 <= level) != (v11 <= level), (ix, iy + 1)),
                ((v00 <= level) != (v01 <= level), (ix - 1, iy)),
            ];
            for (crosses, nb) in neighbors {
                if crosses
                    && nb.0 >= 0
                    && nb.0 < size
                    && nb.1 >= 0
                    && nb.1 < size
                    && active_set.insert(nb)
                {
                    active_cells.push(nb);
                }
            }
        }
        eval_start = batch_end;
    }

    // Air narrower than a cell can run between solid corners (`super::hidden`): report a point
    // of it for every cell where interval bounds cannot rule it out and a sample finds it.
    // On `C_0` (`level == 0.0`), a grazing near-horizontal surface (like the tangent bottom of a
    // horizontal bore at `z = z_0 + 0.0003 mm`) can open a wide horizontal air slot whose 3D SDF
    // value is far smaller than `HIDDEN_DEPTH_MM`; using `0.0` as the interval/point threshold on
    // `C_0` catches those slots while `MIN_STEP_MM` still bounds sub-3-micron slivers.
    let thresh = if level == 0.0 {
        0.0
    } else {
        level + HIDDEN_DEPTH_MM
    };
    let most = |tape: &Tape, lo: [f64; 2], hi: [f64; 2]| {
        let b = [
            I::new(lo[0] - off[0], hi[0] - off[0]),
            I::new(lo[1] - off[1], hi[1] - off[1]),
            I::point(z_model),
        ];
        eval_interval(tape, ctx, b, None).hi
    };
    let value = |tape: &Tape, p: [f64; 2]| {
        eval_point(tape, ctx, [p[0] - off[0], p[1] - off[1], z_model])
    };
    if let Some(out) = hidden_air.as_deref_mut() {
        let mut searched: HashSet<EdgeKey> = HashSet::new();
        for &(ix, iy) in &active_cells {
            let corners = [(ix, iy), (ix + 1, iy), (ix + 1, iy + 1), (ix, iy + 1)];
            let vals = corners.map(|k| corner_vals[corner_map[&k]]);
            let solid = vals.map(|v| v <= level);
            let tape = tape_for_cell(ix, iy);
            let at = |(cx, cy): (i64, i64)| [ox + cx as f64 * h, oy + cy as f64 * h];
            if solid == [true; 4] {
                let probe = |lo: [f64; 2], w: f64| {
                    let c = [lo[0] + 0.5 * w, lo[1] + 0.5 * w];
                    if most(tape, lo, [lo[0] + w, lo[1] + w]) <= thresh {
                        Probe::Clear
                    } else if value(tape, c) > thresh {
                        Probe::Hit(c)
                    } else {
                        Probe::Unsure
                    }
                };
                out.extend(search_square(at(corners[0]), h, &probe));
                continue;
            }
            // A slit crossing the grid at a slant leaves an air corner in every cell it runs
            // through, and still slips between two solid corners of an edge: with that edge
            // uncrossed the slit is pinched off there, and comes out as a row of closed pockets.
            for (a, b, dir) in [(0, 1, 0u8), (1, 2, 1), (3, 2, 0), (0, 3, 1)] {
                let start = corners[a];
                if solid[a] && solid[b] && searched.insert((start.0, start.1, dir)) {
                    out.extend(search_solid_edge(
                        (at(start), vals[a]),
                        (at(corners[b]), vals[b]),
                        thresh,
                        sdf.lipschitz(),
                        &|p| value(tape, p),
                        &|lo, hi| most(tape, lo, hi),
                    ));
                }
            }
        }
    }

    let corner_val = |cx: i64, cy: i64| -> f64 {
        corner_map
            .get(&(cx, cy))
            .map_or(f64::INFINITY, |&idx| corner_vals[idx])
    };

    let (edge_list, cells) = collect_crossing_edges(&active_cells, ox, oy, h, level, corner_val);
    if edge_list.is_empty() {
        return Vec::new();
    }

    // SIMD-batched edge crossings and gradients, grouped by narrowed tile tape.
    let mut crossing_bed: Vec<[f64; 2]> = vec![[0.0; 2]; edge_list.len()];
    let mut crossing_grads: Vec<[f64; 4]> = vec![[0.0; 4]; edge_list.len()];
    if tile_tapes.is_empty() {
        let specs: Vec<_> = edge_list
            .iter()
            .map(|&(_, pa, va, pb, vb)| (pa, va, pb, vb))
            .collect();
        crossing_bed = solve_edge_crossings_batch(slice_tape, ctx, off, z_model, level, &specs);
        let model_pts: Vec<V3> = crossing_bed
            .iter()
            .map(|&pos| [pos[0] - off[0], pos[1] - off[1], z_model])
            .collect();
        crossing_grads = eval_grads(slice_tape, ctx, &model_pts);
    } else {
        let mut by_tile: HashMap<(i64, i64), (Vec<usize>, Vec<([f64; 2], f64, [f64; 2], f64)>)> =
            HashMap::new();
        for (idx, &(key, pa, va, pb, vb)) in edge_list.iter().enumerate() {
            let tkey = (key.0.div_euclid(TILE_CELLS), key.1.div_euclid(TILE_CELLS));
            let entry = by_tile.entry(tkey).or_default();
            entry.0.push(idx);
            entry.1.push((pa, va, pb, vb));
        }
        for (tkey, (idxs, specs)) in by_tile {
            let tape = tile_tapes
                .get(&tkey)
                .map_or(slice_tape.as_ref(), Arc::as_ref);
            let solved = solve_edge_crossings_batch(tape, ctx, off, z_model, level, &specs);
            let model_pts: Vec<V3> = solved
                .iter()
                .map(|&pos| [pos[0] - off[0], pos[1] - off[1], z_model])
                .collect();
            let grads = eval_grads(tape, ctx, &model_pts);
            for ((dst, pos), g) in idxs.into_iter().zip(solved).zip(grads) {
                crossing_bed[dst] = pos;
                crossing_grads[dst] = g;
            }
        }
    }

    let mut crossings = Vec::with_capacity(edge_list.len());
    for (idx, &(key, _, _, _, _)) in edge_list.iter().enumerate() {
        let pos = crossing_bed[idx];
        let g = crossing_grads[idx];
        let tape = tape_for_cell(key.0, key.1);
        let n = unit_grad_2d(tape, ctx, off, z_model, pos, [g[1], g[2]]);
        crossings.push(HermiteCrossing { pos, normal: n });
    }

    let mut loops = trace_dual_loops(
        cells,
        ox,
        oy,
        h,
        level,
        |center| {
            eval_point(
                tape_for_pt(center),
                ctx,
                [center[0] - off[0], center[1] - off[1], z_model],
            ) <= level
        },
        &crossings,
        |cell_lo, cell_hi, hs| {
            let tape = tape_for_pt([
                0.5 * (cell_lo[0] + cell_hi[0]),
                0.5 * (cell_lo[1] + cell_hi[1]),
            ]);
            solve_dual_vertex(tape, ctx, off, z_model, level, cell_lo, cell_hi, h, hs)
        },
    );

    // Restore the acute tips the grid cut off (`restore_cut_corners`), reading the SDF as
    // distance near the level by dividing by its in-plane slope (never below 0.1): a gyroid's
    // is about 0.64, and its raw value would under-read a chord's error by that much.
    let at = |p: [f64; 2]| -> (f64, [f64; 2]) {
        let tape = tape_for_pt(p);
        let g = eval_grads(tape, ctx, &[[p[0] - off[0], p[1] - off[1], z_model]])[0];
        let slope = g[1].hypot(g[2]).max(0.1);
        let n = unit_grad_2d(tape, ctx, off, z_model, p, [g[1], g[2]]);
        (level + (g[0] - level) / slope, n)
    };
    for lp in &mut loops {
        let n = lp.pts.len();
        let mids: Vec<V3> = (0..n)
            .map(|i| {
                let (a, b) = (lp.pts[i], lp.pts[(i + 1) % n]);
                [
                    0.5 * (a[0] + b[0]) - off[0],
                    0.5 * (a[1] + b[1]) - off[1],
                    z_model,
                ]
            })
            .collect();
        let mut vals = Vec::with_capacity(n);
        eval_points(slice_tape, ctx, &mids, &mut vals);
        // A short step can put both ends and the midpoint of a diagonal chord on
        // the surface. Check between the two turns even when the midpoint is exact.
        let suspect: Vec<bool> = vals
            .iter()
            .enumerate()
            .map(|(i, v)| {
                (v - level).abs() > 0.1 * CUT_TOL
                    || (level == 0.0 && lp.corners[i] && lp.corners[(i + 1) % n])
            })
            .collect();
        if suspect.iter().any(|&s| s) {
            restore_cut_corners(
                lp,
                &|p| at(p).0,
                &at,
                level,
                h,
                level == 0.0,
                |i| suspect[i],
            );
        }
        if level == 0.0 {
            restore_tangent_cusps(lp, &|p| tape_for_pt(p), ctx, off, z_model, h);
        }
    }
    // A slit that ends inside a cell crosses none of its solid edges, and the cell's one vertex,
    // drawn between the slit's sides, stays in the air short of the end: report the air past it,
    // and the loop is redrawn on a grid that sees the end. How far off the contour a vertex lies
    // is its value over the field's slope within the layer (tiny in a shallow slit, as the value
    // is). Where that slope vanishes, mid-slit or on a flat face at the layer's height, any air
    // at all counts, and only air the loops take for solid is reported.
    if let Some(out) = hidden_air {
        for lp in &loops {
            let pts: Vec<V3> = lp
                .pts
                .iter()
                .map(|p| [p[0] - off[0], p[1] - off[1], z_model])
                .collect();
            for (&p, g) in lp.pts.iter().zip(eval_grads(slice_tape, ctx, &pts)) {
                if g[0] - level <= CUT_TOL * g[1].hypot(g[2]) {
                    continue;
                }
                let tape = tape_for_pt(p);
                let probe = |lo: [f64; 2], w: f64| {
                    let c = [lo[0] + 0.5 * w, lo[1] + 0.5 * w];
                    if most(tape, lo, [lo[0] + w, lo[1] + w]) <= thresh {
                        Probe::Clear
                    } else if value(tape, c) > thresh && inside(&loops, c) {
                        Probe::Hit(c)
                    } else {
                        Probe::Unsure
                    }
                };
                let cell = [
                    ox + ((p[0] - ox) / h).floor() * h,
                    oy + ((p[1] - oy) / h).floor() * h,
                ];
                out.extend(search_square(cell, h, &probe));
            }
        }
    }
    loops
}

/// A point above `thresh` on the grid edge `a -> b` (`(point, value)`, `b` right of or above `a`,
/// neither above it), searched by halves down to [`MIN_STEP_MM`]. How fast the field can change
/// (`slope`) clears most edges by their ends' values alone; `most` bounds the field over the rest.
fn search_solid_edge(
    a: ([f64; 2], f64),
    b: ([f64; 2], f64),
    thresh: f64,
    slope: f64,
    value: &dyn Fn([f64; 2]) -> f64,
    most: &dyn Fn([f64; 2], [f64; 2]) -> f64,
) -> Option<[f64; 2]> {
    let len = hypot2(a.0, b.0);
    if 0.5 * (a.1 + b.1 + slope * len) <= thresh || most(a.0, b.0) <= thresh {
        return None;
    }
    let p = [0.5 * (a.0[0] + b.0[0]), 0.5 * (a.0[1] + b.0[1])];
    let mid = (p, value(p));
    if mid.1 > thresh {
        return Some(p);
    }
    if len <= MIN_STEP_MM {
        return None;
    }
    search_solid_edge(a, mid, thresh, slope, value, most)
        .or_else(|| search_solid_edge(mid, b, thresh, slope, value, most))
}

/// Restore acute and tangent cusps on `C_0` (`level == 0.0`) where two curved or straight faces
/// meet nearly tangentially (e.g., a filleted boss touching a wall with zero overlap).
///
/// Near a parabolic tangent cusp of radius `R`, the air slit narrows as `dy^2 / (2R)` so grid
/// contouring and `HIDDEN_DEPTH_MM` truncate the cusp `~0.15..0.25 mm` short of the true pinch
/// point even though `f_3d > 0` continues down to the tangent point. Here we detect sharp hairpin
/// reversals (`dot(dir_in, dir_out) < -0.5`) in pure 2D and march the unimodal ridge/valley
/// centerline via 1D gradient-sign bisection down to 1-micron accuracy.
fn restore_tangent_cusps<'a>(
    lp: &mut ContourLoop,
    tape_for_pt: &impl Fn([f64; 2]) -> &'a Tape,
    ctx: &ink_core::eval::Ctx,
    off: V3,
    z_model: f64,
    h: f64,
) {
    let n = lp.pts.len();
    if n < 3 {
        return;
    }
    let unit = |a: [f64; 2], b: [f64; 2]| -> Option<[f64; 2]> {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let l = dx.hypot(dy);
        (l > 1e-9).then_some([dx / l, dy / l])
    };
    let eval_f = |p: [f64; 2]| -> f64 {
        eval_point(tape_for_pt(p), ctx, [p[0] - off[0], p[1] - off[1], z_model])
    };
    let eval_fg = |p: [f64; 2]| -> (f64, [f64; 2]) {
        let g = eval_grads(
            tape_for_pt(p),
            ctx,
            &[[p[0] - off[0], p[1] - off[1], z_model]],
        )[0];
        (g[0], [g[1], g[2]])
    };

    // Subdivide a newly inserted flank segment `a -> b` onto `f = 0` wherever its midpoint deviates
    // beyond `0.5 * CUT_TOL` so curved cusp flanks (e.g., a fillet meeting a flat wall) stay
    // accurate even on large loops that bypass `refine_curved_loops`.
    fn push_projected_flank(
        a: [f64; 2],
        b: [f64; 2],
        depth: u32,
        eval_fg: &impl Fn([f64; 2]) -> (f64, [f64; 2]),
        out_pts: &mut Vec<[f64; 2]>,
        out_corners: &mut Vec<bool>,
    ) {
        if depth == 0 || hypot2(a, b) < 0.01 {
            return;
        }
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let (f0, g0) = eval_fg(mid);
        let slope = g0[0].hypot(g0[1]).max(0.1);
        if (f0 / slope).abs() <= 0.5 * CUT_TOL {
            return;
        }
        let mut p = mid;
        for _ in 0..5 {
            let (fv, gv) = eval_fg(p);
            let g2 = gv[0] * gv[0] + gv[1] * gv[1];
            if g2 < 1e-12 || fv.abs() < 1e-6 {
                break;
            }
            let step = (fv / g2).clamp(-0.25, 0.25);
            p = [p[0] - step * gv[0], p[1] - step * gv[1]];
        }
        let (fp, gp) = eval_fg(p);
        let sp = gp[0].hypot(gp[1]).max(0.1);
        if (fp / sp).abs() > 0.5 * CUT_TOL
            || hypot2(p, a) < 1e-4
            || hypot2(p, b) < 1e-4
            || hypot2(p, mid) > 0.5 * hypot2(a, b)
        {
            return;
        }
        push_projected_flank(a, p, depth - 1, eval_fg, out_pts, out_corners);
        out_pts.push(p);
        out_corners.push(false);
        push_projected_flank(p, b, depth - 1, eval_fg, out_pts, out_corners);
    }

    // March from `start` along `orig_dir` while the lateral ridge (`is_air_cusp`: max f > 0) or
    // valley (`!is_air_cusp`: min f < 0) remains strictly open, bisecting on pinch-off to 1 um.
    let march_cusp_tip =
        |start: [f64; 2], orig_dir: [f64; 2], is_air_cusp: bool| -> Option<[f64; 2]> {
            let perp = [-orig_dir[1], orig_dir[0]];
            let is_open = |v: f64| if is_air_cusp { v > 1e-7 } else { v < -1e-7 };

            let find_ridge = |center: [f64; 2], lat_half: f64| -> Option<([f64; 2], f64)> {
                let p_lo = [
                    center[0] - lat_half * perp[0],
                    center[1] - lat_half * perp[1],
                ];
                let p_hi = [
                    center[0] + lat_half * perp[0],
                    center[1] + lat_half * perp[1],
                ];
                let (_, g_lo) = eval_fg(p_lo);
                let (_, g_hi) = eval_fg(p_hi);
                let s_lo = g_lo[0] * perp[0] + g_lo[1] * perp[1];
                let s_hi = g_hi[0] * perp[0] + g_hi[1] * perp[1];
                let bracketed = if is_air_cusp {
                    s_lo > 0.1 && s_hi < -0.1
                } else {
                    s_lo < -0.1 && s_hi > 0.1
                };
                if !bracketed {
                    return None;
                }
                let (mut lo, mut hi) = (-lat_half, lat_half);
                for _ in 0..16 {
                    let m = 0.5 * (lo + hi);
                    let pm = [center[0] + m * perp[0], center[1] + m * perp[1]];
                    let (_, gm) = eval_fg(pm);
                    let sm = gm[0] * perp[0] + gm[1] * perp[1];
                    let go_right = if is_air_cusp { sm > 0.0 } else { sm < 0.0 };
                    if go_right {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                let m = 0.5 * (lo + hi);
                let p = [center[0] + m * perp[0], center[1] + m * perp[1]];
                Some((p, eval_f(p)))
            };

            // Confirm an open cusp immediately ahead of `start` (at 0.004 mm) before marching.
            let init_lat = (0.5 * h).clamp(0.03, 0.25);
            let probe0 = [
                start[0] + 0.004 * orig_dir[0],
                start[1] + 0.004 * orig_dir[1],
            ];
            let (mut cur, v0) = find_ridge(probe0, init_lat)
                .or_else(|| find_ridge(probe0, 0.04))
                .or_else(|| find_ridge(probe0, 0.015))?;
            if !is_open(v0) {
                return None;
            }

            let mut step = 0.04_f64;
            let max_dist = 1.5_f64;
            let mut traveled = 0.004_f64;
            for _ in 0..64 {
                if traveled >= max_dist || step < 0.001 {
                    break;
                }
                let next_center = [cur[0] + step * orig_dir[0], cur[1] + step * orig_dir[1]];
                let lat = (step * 0.75).clamp(0.015, 0.20);
                let hit = find_ridge(next_center, lat)
                    .filter(|&(_, v)| is_open(v))
                    .and_then(|(q, _)| {
                        let mid = [0.5 * (cur[0] + q[0]), 0.5 * (cur[1] + q[1])];
                        let mid_ok = find_ridge(mid, lat).is_some_and(|(_, vm)| is_open(vm));
                        let d = [q[0] - cur[0], q[1] - cur[1]];
                        let dl = d[0].hypot(d[1]);
                        let fwd_ok =
                            dl > 1e-6 && (d[0] * orig_dir[0] + d[1] * orig_dir[1]) > 0.5 * dl;
                        (mid_ok && fwd_ok).then_some(q)
                    });
                if let Some(q) = hit {
                    traveled += (q[0] - cur[0]) * orig_dir[0] + (q[1] - cur[1]) * orig_dir[1];
                    cur = q;
                    step = (step * 1.5).min(0.08);
                } else {
                    step *= 0.5;
                }
            }
            (traveled > CUT_TOL).then_some(cur)
        };

    // First pass: check each vertex (single-vertex hairpin) and each short edge (bridged cusp).
    let mut replace_vertex: Vec<Option<[f64; 2]>> = vec![None; n];
    let mut insert_after: Vec<Option<[f64; 2]>> = vec![None; n];
    let mut any = false;

    for i in 0..n {
        let prev = lp.pts[(i + n - 1) % n];
        let cur = lp.pts[i];
        let next = lp.pts[(i + 1) % n];

        // Case 1: single-vertex hairpin `prev -> cur -> next`.
        if let (Some(d_in), Some(d_out)) = (unit(prev, cur), unit(cur, next))
            && d_in[0] * d_out[0] + d_in[1] * d_out[1] < -0.5
        {
            let fx = d_in[0] - d_out[0];
            let fy = d_in[1] - d_out[1];
            let fl = fx.hypot(fy);
            if fl > 1e-6 {
                let dir_fwd = [fx / fl, fy / fl];
                let cross = d_in[0] * d_out[1] - d_in[1] * d_out[0];
                let is_air_cusp = cross < 0.0;
                if let Some(tip) = march_cusp_tip(cur, dir_fwd, is_air_cusp) {
                    replace_vertex[i] = Some(tip);
                    any = true;
                    continue;
                }
            }
        }

        // Case 2: short flat-bridged cusp chord `cur -> next`.
        let next2 = lp.pts[(i + 2) % n];
        if hypot2(cur, next) <= 2.0 * h
            && let (Some(d_in), Some(d_out)) = (unit(prev, cur), unit(next, next2))
            && d_in[0] * d_out[0] + d_in[1] * d_out[1] < -0.5
        {
            let fx = d_in[0] - d_out[0];
            let fy = d_in[1] - d_out[1];
            let fl = fx.hypot(fy);
            if fl > 1e-6 {
                let dir_fwd = [fx / fl, fy / fl];
                let cross = d_in[0] * d_out[1] - d_in[1] * d_out[0];
                let is_air_cusp = cross < 0.0;
                let mid = [0.5 * (cur[0] + next[0]), 0.5 * (cur[1] + next[1])];
                if let Some(tip) = march_cusp_tip(mid, dir_fwd, is_air_cusp) {
                    insert_after[i] = Some(tip);
                    any = true;
                }
            }
        }
    }

    if !any {
        return;
    }

    let mut new_pts = Vec::with_capacity(n + 16);
    let mut new_corners = Vec::with_capacity(n + 16);
    for i in 0..n {
        if let Some(tip) = replace_vertex[i] {
            let prev = new_pts.last().copied().unwrap_or_else(|| {
                replace_vertex[(i + n - 1) % n].unwrap_or(lp.pts[(i + n - 1) % n])
            });
            push_projected_flank(prev, tip, 4, &eval_fg, &mut new_pts, &mut new_corners);
            new_pts.push(tip);
            new_corners.push(true);
            let next_pt = replace_vertex[(i + 1) % n].unwrap_or(lp.pts[(i + 1) % n]);
            push_projected_flank(tip, next_pt, 4, &eval_fg, &mut new_pts, &mut new_corners);
        } else {
            let cur = lp.pts[i];
            new_pts.push(cur);
            new_corners.push(lp.corners[i]);
            if let Some(tip) = insert_after[i] {
                push_projected_flank(cur, tip, 4, &eval_fg, &mut new_pts, &mut new_corners);
                new_pts.push(tip);
                new_corners.push(true);
                let next_pt = replace_vertex[(i + 1) % n].unwrap_or(lp.pts[(i + 1) % n]);
                push_projected_flank(tip, next_pt, 4, &eval_fg, &mut new_pts, &mut new_corners);
            }
        }
    }

    lp.pts = new_pts;
    lp.corners = new_corners;
    let m = lp.pts.len();
    let (mut area2, mut perim) = (0.0, 0.0);
    for i in 0..m {
        let (a, b) = (lp.pts[i], lp.pts[(i + 1) % m]);
        area2 += a[0] * b[1] - b[0] * a[1];
        perim += hypot2(a, b);
    }
    lp.signed_area = 0.5 * area2;
    lp.perimeter = perim;
}

/// A cell has two crossings, or four at a saddle. Store their indices in
/// counterclockwise edge order (bottom, right, top, left).
pub(super) struct CrossingCell {
    ix: i64,
    iy: i64,
    mask: u8,
    edges: [usize; 4],
}

pub(super) fn collect_crossing_edges(
    active_cells: &[(i64, i64)],
    ox: f64,
    oy: f64,
    h: f64,
    level: f64,
    corner_val: impl Fn(i64, i64) -> f64,
) -> (
    Vec<(EdgeKey, [f64; 2], f64, [f64; 2], f64)>,
    Vec<CrossingCell>,
) {
    let mut edges = Vec::new();
    let mut indices = HashMap::with_capacity(active_cells.len());
    let mut cells = Vec::new();
    for &(ix, iy) in active_cells {
        let corners = [(ix, iy), (ix + 1, iy), (ix + 1, iy + 1), (ix, iy + 1)];
        let values = corners.map(|(x, y)| corner_val(x, y));
        let mut mask = 0u8;
        for (i, v) in values.iter().enumerate() {
            mask |= u8::from(*v <= level) << i;
        }
        if mask == 0 || mask == 15 {
            continue;
        }
        let mut cell = CrossingCell {
            ix,
            iy,
            mask,
            edges: [usize::MAX; 4],
        };
        let point = |(x, y)| [ox + x as f64 * h, oy + y as f64 * h];
        for (i, (a, b)) in [(0, 1), (1, 2), (3, 2), (0, 3)].into_iter().enumerate() {
            if (values[a] <= level) != (values[b] <= level) {
                let key = (corners[a].0, corners[a].1, (i % 2) as u8);
                cell.edges[i] = *indices.entry(key).or_insert_with(|| {
                    edges.push((
                        key,
                        point(corners[a]),
                        values[a],
                        point(corners[b]),
                        values[b],
                    ));
                    edges.len() - 1
                });
            }
        }
        cells.push(cell);
    }
    (edges, cells)
}

/// Each dual vertex has exactly one incoming crossing. Index it by that
/// edge, so its outgoing crossing directly names the next vertex. A missing
/// neighbour at a window boundary leaves an open chain, never a loop.
pub(super) fn trace_dual_loops(
    cells: Vec<CrossingCell>,
    ox: f64,
    oy: f64,
    h: f64,
    level: f64,
    center_in: impl Fn([f64; 2]) -> bool,
    crossings: &[HermiteCrossing],
    solve_cell: impl Fn([f64; 2], [f64; 2], &[HermiteCrossing]) -> ([f64; 2], bool),
) -> Vec<ContourLoop> {
    let mut vertices = vec![None; crossings.len()];
    let mut starts = Vec::with_capacity(crossings.len());
    for CrossingCell {
        ix,
        iy,
        mask,
        edges,
    } in cells
    {
        let lo = [ox + ix as f64 * h, oy + iy as f64 * h];
        let hi = [lo[0] + h, lo[1] + h];
        let mut join = |slot: u8, a: usize, b: usize| {
            let (u, v) = (edges[a], edges[b]);
            let vertex = solve_cell(lo, hi, &[crossings[u], crossings[v]]);
            // Keep material to the left: a counterclockwise cell edge
            // starting in solid is the incoming crossing.
            let (from, to) = if mask & (1 << a) != 0 { (u, v) } else { (v, u) };
            vertices[from] = Some((vertex, to));
            starts.push((ix, iy, slot, from));
        };
        if mask == 5 || mask == 10 {
            let inside = center_in([0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])]);
            if (mask == 5) == inside {
                join(0, 0, 1);
                join(1, 2, 3);
            } else {
                join(0, 3, 0);
                join(1, 1, 2);
            }
        } else {
            let mut active = (0..4).filter(|&i| edges[i] != usize::MAX);
            join(0, active.next().unwrap(), active.next().unwrap());
        }
    }

    // Keep the same deterministic seam (least cell and saddle slot).
    starts.sort_unstable();
    let mut loops = Vec::new();
    for (_, _, _, start) in starts {
        let mut cur = start;
        let mut pts = Vec::new();
        let mut corners = Vec::new();
        while let Some(((p, corner), next)) = vertices[cur].take() {
            if pts.last().is_none_or(|&prev| hypot2(p, prev) > 1e-6) {
                pts.push(p);
                corners.push(corner);
            }
            cur = next;
        }
        if cur != start || pts.len() < 3 {
            continue;
        }
        if hypot2(pts[0], pts[pts.len() - 1]) <= 1e-6 {
            pts.pop();
            corners.pop();
        }
        if pts.len() < 3 {
            continue;
        }

        let (pts, corners) = simplify_collinear_loop(&pts, &corners);
        if pts.len() < 3 {
            continue;
        }

        let signed_area = shoelace_area(&pts);
        let perimeter = loop_perimeter(&pts);
        if signed_area.abs() < 1e-4 || perimeter < 1e-3 {
            continue;
        }
        loops.push(ContourLoop {
            pts,
            corners,
            signed_area,
            perimeter,
            iso_level: level,
        });
    }

    loops.sort_by(|a, b| {
        a.is_hole()
            .cmp(&b.is_hole())
            .then_with(|| {
                b.signed_area
                    .abs()
                    .partial_cmp(&a.signed_area.abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                a.pts[0][0]
                    .partial_cmp(&b.pts[0][0])
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    loops
}

fn simplify_collinear_loop(pts: &[[f64; 2]], corners: &[bool]) -> (Vec<[f64; 2]>, Vec<bool>) {
    let n = pts.len();
    if n <= 3 {
        return (pts.to_vec(), corners.to_vec());
    }

    let mut is_corner = vec![false; n];
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let cur = pts[i];
        let next = pts[(i + 1) % n];
        let angle = turn_angle_rad(prev, cur, next);
        if angle > 12.0_f64.to_radians() || (corners[i] && angle > 5.0_f64.to_radians()) {
            is_corner[i] = true;
        }
    }

    // Sequentially collapse strictly collinear points along flat straight walls only.
    // Checking against the actual kept endpoints guarantees curved arcs of ANY radius
    // (even R = 100 mm at h = 0.10 mm) are NEVER collapsed!
    let mut out_pts: Vec<[f64; 2]> = Vec::with_capacity(n);
    let mut out_corners: Vec<bool> = Vec::with_capacity(n);
    let max_dev = 2e-4;
    let max_turn = 0.12_f64.to_radians();

    for i in 0..n {
        let p = pts[i];
        let c = is_corner[i];
        while out_pts.len() >= 2 {
            let m = out_pts.len();
            if out_corners[m - 1] {
                break;
            }
            let a = out_pts[m - 2];
            let b = out_pts[m - 1];
            if point_to_segment_distance(b, a, p) < max_dev && turn_angle_rad(a, b, p) < max_turn {
                out_pts.pop();
                out_corners.pop();
            } else {
                break;
            }
        }
        out_pts.push(p);
        out_corners.push(c);
    }

    // Also check wrap-around collinearity at the seam (last -> first -> second).
    while out_pts.len() > 3 {
        let m = out_pts.len();
        if !out_corners[m - 1]
            && point_to_segment_distance(out_pts[m - 1], out_pts[m - 2], out_pts[0]) < max_dev
            && turn_angle_rad(out_pts[m - 2], out_pts[m - 1], out_pts[0]) < max_turn
        {
            out_pts.pop();
            out_corners.pop();
        } else if !out_corners[0]
            && point_to_segment_distance(out_pts[0], out_pts[m - 1], out_pts[1]) < max_dev
            && turn_angle_rad(out_pts[m - 1], out_pts[0], out_pts[1]) < max_turn
        {
            out_pts.remove(0);
            out_corners.remove(0);
        } else {
            break;
        }
    }

    (out_pts, out_corners)
}
