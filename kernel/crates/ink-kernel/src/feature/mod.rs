//! Points sampled on the exact surface (interval octree cells, Newton-projected onto the zero set),
//! the names that can form it, and wall thickness by rays.

mod intervals;
mod names;
mod survey;
#[cfg(test)]
mod tests;
mod thickness;
mod tilted;

pub use intervals::intervals_over;
pub use names::{surface_names, surface_names_over};
pub use survey::{Case, Loose, Sketch, Survey, survey, survey_cached, surveys, undefined, zero_volume, zero_volumes};
pub(crate) use thickness::{Frame, certify_span};
pub use thickness::{thickness, thickness_kept};
pub(crate) use tilted::extrusions;

use crate::octree::{Cell, Grid, descend_padded, root_for};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_points};
use ink_core::sign::inside;
use ink_core::tape::Tape;
use ink_core::v3::{add, cross, direction, dot, norm, scale, sub, unit};
use std::sync::Arc;

pub fn surface_tolerance(ext: f64) -> f64 {
    1e-9 * ext
}

/// Shared by surface() and plane_area_in_cell() so rounding cannot let two cells keep one sample.
const CELL_TOL: f64 = 1e-7;

pub fn surface(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> (Vec<(V3, V3, f64)>, f64) {
    let (blocks, h) = surface_blocks(shape, ctx, lo, hi, cells);
    (blocks.into_iter().flat_map(|b| b.0).collect(), h)
}

/// The sum of `surface`'s sample areas, kept in the answer cache: asked and answered here, so its key holds the code that sums.
pub fn surface_area(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> f64 {
    crate::cache::memo_region(
        crate::code(),
        "surface area",
        &[shape],
        ctx,
        (lo, hi),
        |fp| _ = fp.f64(cells),
        |c| surface(shape, c, lo, hi, cells).0.iter().map(|p| p.2).sum::<f64>(),
    )
}

fn surface_blocks(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> (Vec<(Vec<(V3, V3, f64)>, usize)>, f64) {
    const B: i64 = 4;
    let ext = crate::query::max_extent(lo, hi);
    let h = ext / cells;
    let (pad, padhi) = ([lo[0] - h, lo[1] - h, lo[2] - h], [hi[0] + h, hi[1] + h, hi[2] + h]);
    // Clipped to lo..hi: a field not bounded along an axis it does not read is sampled there alone.
    let (grid, top) = root_for(pad, padhi, h, B);
    let grid = Grid { clip: (pad, padhi), ..grid };
    let blocks: Vec<(Vec<(V3, V3, f64)>, usize)> = descend_padded(
        shape,
        ctx,
        &grid,
        top,
        B,
        1.0,
        &|t: &Arc<Tape>, blk| {
            let (blo, bhi) = grid.cell_bounds(blk);
            let mut boxes = Vec::with_capacity(64);
            for z in 0..B {
                for y in 0..B {
                    for x in 0..B {
                        boxes.push(grid.cell_bounds(Cell { i: [blk.i[0] + x, blk.i[1] + y, blk.i[2] + z], size: 1 }));
                    }
                }
            }
            let tol = surface_tolerance(ext);
            let mut p: Vec<V3> = boxes.iter().map(|(a, b)| scale(add(*a, *b), 0.5)).collect();
            let g = newton(t, ctx, &mut p, tol, |_| {});
            let n1 = (B + 1) as usize;
            let corners: Vec<V3> = (0..n1 * n1 * n1)
                .map(|i| {
                    let q = ink_core::grid::ijk(i, [n1; 3]);
                    std::array::from_fn(|k| blo[k] + h * q[k] as f64)
                })
                .collect();
            let mut fc = Vec::new();
            eval_points(t, ctx, &corners, &mut fc);
            let mut out = Vec::new();
            for (ci, ((q, g), (a, b))) in p.iter().zip(&g).zip(&boxes).enumerate() {
                // Skip cells whose 8 corners are all outside unless the surface point lies strictly
                // inside the cell: boundary-only contact would double neighbours' area, whereas an
                // interior surface (all corners outside) is kept.
                let [cx, cy, cz] = ink_core::grid::ijk(ci, [B as usize; 3]);
                let outside = (0..8).all(|k| !inside(fc[ink_core::grid::index([cx + (k & 1), cy + ((k >> 1) & 1), cz + ((k >> 2) & 1)], [n1; 3])]));
                let strictly_in = (0..3).all(|k| q[k] > a[k] + 1e-9 * h && q[k] < b[k] - 1e-9 * h);
                if outside && !strictly_in {
                    continue;
                }
                // The block's tape is valid only within one cell of the block.
                if (0..3).any(|k| q[k] < blo[k] - h || q[k] > bhi[k] + h) {
                    continue;
                }
                let ctr = scale(add(*a, *b), 0.5);
                if let Some(n) = crossing_cell(ctr, h, *q, *g, tol) {
                    out.push((*q, n, plane_area_in_cell(ctr, h, *q, n)));
                }
            }
            air_beside(t, ctx, &mut out, tol);
            Some((out, t.len()))
        },
        &|_, _| None,
    );
    (blocks, h)
}

/// Up to 8 Newton steps onto the zero set; a point that stops moving keeps its gradient.
fn newton(t: &Tape, ctx: &Ctx, p: &mut [V3], tol: f64, pin: impl Fn(&mut V3)) -> Vec<[f64; 4]> {
    let mut g = eval_grads(t, ctx, p);
    let mut active: Vec<usize> = (0..p.len()).collect();
    let mut moved = Vec::with_capacity(p.len());
    for _ in 0..8 {
        moved.clear();
        active.retain(|&i| {
            let (q, gr) = (&mut p[i], g[i]);
            let gg = gr[1] * gr[1] + gr[2] * gr[2] + gr[3] * gr[3];
            if gg > 0.0 && gr[0].is_finite() && gr[0].abs() > 1e-3 * tol * gg.sqrt() {
                *q = sub(*q, scale([gr[1], gr[2], gr[3]], gr[0] / gg));
                pin(q);
                moved.push(*q);
                true
            } else {
                false
            }
        });
        if moved.is_empty() {
            break;
        }
        for (&i, gr) in active.iter().zip(eval_grads(t, ctx, &moved)) {
            g[i] = gr;
        }
    }
    g
}

/// The normal at `q` if on the zero set and its tangent plane crosses the cell at `ctr`: half-open
/// and tolerant, so a surface on a cell boundary is kept by exactly one cell.
fn crossing_cell(ctr: V3, h: f64, q: V3, g: [f64; 4], tol: f64) -> Option<V3> {
    let grad = [g[1], g[2], g[3]];
    let n = direction(grad)?;
    let d = sub(ctr, q);
    let (s, reach) = (dot(d, n), 0.5 * h * (n[0].abs() + n[1].abs() + n[2].abs()));
    if !((g[0] / norm(grad)).abs() < tol) || s >= reach * (1.0 - CELL_TOL) || s < -reach * (1.0 + CELL_TOL) || norm(d) > h {
        return None;
    }
    Some(n)
}

/// Keeps samples with air beside them: a small value over its slope alone is no evidence (a term
/// 1e-10 under 0 everywhere reads as a surface where nothing is outside).
fn air_beside(t: &Tape, ctx: &Ctx, out: &mut Vec<(V3, V3, f64)>, tol: f64) {
    let step = 4.0 * tol;
    let probes: Vec<V3> = out.iter().flat_map(|(q, n, _)| [add(*q, scale(*n, step)), sub(*q, scale(*n, step))]).collect();
    let mut fp = Vec::new();
    eval_points(t, ctx, &probes, &mut fp);
    let mut k = 0;
    out.retain(|_| {
        let keep = !inside(fp[2 * k]) && fp[2 * k + 1] <= 0.0;
        k += 1;
        keep
    });
}

/// A plane on the cube's boundary, or outside it by rounding within CELL_TOL, counts as just inside.
pub fn plane_area_in_cell(c: V3, h: f64, q: V3, n: V3) -> f64 {
    let corner = |k: usize| -> V3 { std::array::from_fn(|a| c[a] + if (k >> a) & 1 == 1 { 0.5 * h } else { -0.5 * h }) };
    let reach = 0.5 * h * (n[0].abs() + n[1].abs() + n[2].abs());
    let s = dot(sub(c, q), n);
    if s.abs() > reach * (1.0 + CELL_TOL) {
        return 0.0;
    }
    let s = s.clamp(-reach * (1.0 - CELL_TOL), reach * (1.0 - CELL_TOL));
    let sd: Vec<f64> = (0..8).map(|k| dot(sub(corner(k), c), n) + s).collect();
    let mut pts: Vec<V3> = Vec::with_capacity(6);
    for k in 0..8 {
        for a in 0..3 {
            let m = k | (1 << a);
            if m == k {
                continue;
            }
            let (s0, s1) = (sd[k], sd[m]);
            if (s0 < 0.0) != (s1 < 0.0) {
                let t = s0 / (s0 - s1);
                pts.push(add(corner(k), scale(sub(corner(m), corner(k)), t)));
            }
        }
    }
    if pts.len() < 3 {
        return 0.0;
    }
    let ctr = scale(pts.iter().fold([0.0; 3], |acc, p| add(acc, *p)), 1.0 / pts.len() as f64);
    let e1 = unit(sub(pts[0], ctr));
    let e2 = cross(n, e1);
    pts.sort_by(|x, y| {
        let (dx, dy) = (sub(*x, ctr), sub(*y, ctr));
        libm::atan2(dot(dx, e2), dot(dx, e1)).total_cmp(&libm::atan2(dot(dy, e2), dot(dy, e1)))
    });
    let mut area = 0.0;
    for i in 0..pts.len() {
        let (p0, p1) = (sub(pts[i], ctr), sub(pts[(i + 1) % pts.len()], ctr));
        area += 0.5 * norm(cross(p0, p1));
    }
    area
}
