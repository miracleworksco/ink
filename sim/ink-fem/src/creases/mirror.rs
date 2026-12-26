//! A corner of the whole part that its half, cut at a mirror plane, does not show.

use super::{Corners, Loads};
use crate::cells::place;
use crate::eval::{eval_grads, eval_points};
use crate::occupancy::at_xi;
use crate::{Solution, eval::Ctx, tape::Tape};
use ink_core::{V3, v3};
use rayon::prelude::*;

/// How far off the plane the surface is read, in cells, and the least it leans across it there that is a corner, as a
/// sine. At the plane itself, 0.3 degrees: a smooth whole meets it squarely, and a sampled one's normals stray by less.
/// (Just off it: the part's own cut lies on it.) A quarter of a cell in, as a round of 0.4 of a cell does, which the
/// cells read as a corner.
const LEANS: [(f64, f64); 2] = [(1e-5, 5e-3), (0.25, 0.625)];

impl Solution {
    /// Where loaded surface meets a mirror plane leaning across it, so that it and its image fold inward: a notch cut
    /// down to the plane, whose root is an outside corner of the half. Folding outward, they make a ridge.
    pub(crate) fn mirror_corner(&self, c: &Corners, whole: &Corners, loads: &Loads) -> Option<V3> {
        let g = self.grid();
        whole.mirrors.iter().find_map(|&(axis, plane)| {
            self.surface_own.par_iter().zip(self.surface_normals.par_iter()).find_map_first(|(&(ci, xi), &n)| {
                let (ctr, size) = place(&g, &self.cells[ci as usize]);
                let p = at_xi(ctr, size, xi);
                let off = p[axis] - plane;
                // (the cut's own face lies on the plane)
                if !loads.loaded[ci as usize] || off.abs() > size || off.abs() < 1e-3 * size {
                    return None;
                }
                LEANS.iter().find_map(|&(depth, least)| {
                    let at = on_plane(&c.shape, &c.ctx, p, n, (axis, plane + off.signum() * depth * size), size)?;
                    let g = eval_grads(&c.shape, &c.ctx, &[at])[0];
                    let lean = -off.signum() * v3::direction([g[1], g[2], g[3]])?[axis];
                    (lean > least).then_some(at)
                })
            })
        })
    }
}

/// The surface at `x[axis] = to` beside `p` on it, facing `n`: just off the material.
fn on_plane(shape: &Tape, ctx: &Ctx, p: V3, mut n: V3, (axis, to): (usize, f64), size: f64) -> Option<V3> {
    n[axis] = 0.0;
    let n = v3::direction(n)?;
    let from: V3 = std::array::from_fn(|a| if a == axis { to } else { p[a] });
    let held = |ts: &[f64]| {
        let mut f = Vec::new();
        eval_points(shape, ctx, &ts.iter().map(|t| v3::add(from, v3::scale(n, *t))).collect::<Vec<_>>(), &mut f);
        f.into_iter().map(|f| f < 0.0).collect::<Vec<_>>()
    };
    // Out from the material: a slope of up to about 80 degrees across the plane moves it so far in a cell.
    const N: i32 = 48;
    let ts: Vec<f64> = (-N..=N).map(|k| 6.0 * size * f64::from(k) / f64::from(N)).collect();
    let inside = held(&ts);
    let k = (0..ts.len() - 1).filter(|&k| inside[k] && !inside[k + 1]).min_by(|&a, &b| ts[a].abs().total_cmp(&ts[b].abs()))?;
    let (mut lo, mut hi) = (ts[k], ts[k + 1]);
    for _ in 0..50 {
        let m = 0.5 * (lo + hi);
        if held(&[m])[0] { lo = m } else { hi = m }
    }
    Some(v3::add(from, v3::scale(n, hi)))
}
