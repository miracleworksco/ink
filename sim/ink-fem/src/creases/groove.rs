//! A shallow cut can lie between every facet of the solve, on all three grids.
//! Read profiles on the implicit surface itself, including on a bore's wall.

use super::survey::Survey;
use super::{Corners, Geometry, ROUNDS};
use crate::{Solution, eval, interval};
use ink_core::{V3, v3};
use rayon::prelude::*;
use std::f64::consts::FRAC_1_SQRT_2;

const STEPS: i32 = 32;
const WIDTH: usize = 2 * STEPS as usize + 1;

impl Solution {
    /// A loaded groove the cells may have smoothed over, and its local cell size.
    pub fn loaded_groove(&self) -> Option<(V3, f64)> {
        let (c, geo, loads) = self.loads()?;
        *ink_kernel::once::get_or_compute(&self.left.2, || {
            loads.order.par_iter().find_map_first(|&k| {
                let k = k as usize;
                let at = geo.groove(c, k)?;
                let own = geo.surface.cands[k].2;
                let beside = |i: usize| loads.loaded[i] && (0..3).all(|a| (self.cell_center(i)[a] - at[a]).abs() <= 1.5 * own);
                geo.cells.near(at).any(beside).then_some((at, own))
            })
        })
    }
}

impl Geometry {
    fn groove(&self, c: &Corners, k: usize) -> Option<V3> {
        let (range, ctr, own) = self.surface.cands[k].clone();
        // Skip flats and patches whose relative slope variation is below
        // the smallest turn sought in a profile (one step on a resolved arc).
        let bounds = std::array::from_fn(|a| interval::I::new(ctr[a] - 0.5 * own, ctr[a] + 0.5 * own));
        let g = eval::eval_interval_grad(&c.shape, &c.ctx, bounds);
        let variation = v3::norm(g.d.map(|d| d.hi - d.lo));
        if g.v.lo > 0.0 || g.v.hi < 0.0 || variation * f64::from(STEPS) * ROUNDS.end <= v3::norm(g.d.map(|d| d.mid())) {
            return None;
        }
        let s = Survey::about(&c.shape, &c.ctx, ctr, own, own / 8.0);
        // One profile grid per face direction. Project the cell centre
        // onto the facet's plane so the samples straddle cell boundaries.
        let mut normals = Vec::new();
        for &(p, n, _) in &self.surface.pts[range] {
            if normals.iter().any(|&m| v3::dot(m, n) > 0.9) {
                continue;
            }
            normals.push(n);
            let origin = v3::add(ctr, v3::scale(n, v3::dot(v3::sub(p, ctr), n)));
            if let Some(at) = profile(&s, origin, n, own) {
                return Some(at);
            }
        }
        None
    }
}

/// Cross the patch in two perpendicular directions. The lines run a cell
/// on either side of the centre so the ends can reach past both shoulders.
fn profile(s: &Survey, origin: V3, n: V3, own: f64) -> Option<V3> {
    let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = v3::unit(v3::cross(n, a));
    let v = v3::cross(n, u);
    let (step, fine) = (s.step, own / f64::from(STEPS));
    let lines: Vec<_> = [(u, v), (v, u)]
        .into_iter()
        .flat_map(|(along, across)| {
            (-4..=4).flat_map(move |row| {
                (-STEPS..=STEPS).map(move |k| {
                    let q = v3::add(origin, v3::add(v3::scale(across, row as f64 * step), v3::scale(along, k as f64 * fine)));
                    (q, n, [0.0; 3], step)
                })
            })
        })
        .collect();
    for (row, heights) in s.heights(&lines).chunks(WIDTH).enumerate() {
        for m in [1, 2, 4, 8, 12] {
            let run = fine * m as f64;
            for i in 2 * m..WIDTH - 2 * m {
                let samples = [i - 2 * m, i - m, i, i + m, i + 2 * m];
                let [a, b, c, d, e] = samples.map(|j| heights[j]);
                if [a, b, c, d, e].iter().any(|h| h.abs() >= own) {
                    continue;
                }
                // The middle turns inward more tightly than a resolved radius. Both
                // shoulders turn back out, unlike the continuous arc of a plain bore.
                // For a height graph, curvature is d(sin(slope angle)) / dx.
                let sine = |rise: f64| rise / (run * run + rise * rise).sqrt();
                let (left, right) = (sine(c - b), sine(d - c));
                let returns = |slope: f64| left < slope && slope < right;
                if right - left > run / (ROUNDS.end * own) && returns(sine(b - a)) && returns(sine(e - d)) {
                    // A section that crosses a rim can jump to a different
                    // face and back. Check the root and both shoulders on the
                    // surface itself before treating the five heights as one face.
                    let points = samples.map(|j| v3::add(lines[row * WIDTH + j].0, v3::scale(n, heights[j])));
                    let facing = |g: &[f64; 4]| v3::direction([g[1], g[2], g[3]]).is_some_and(|m| v3::dot(n, m) > FRAC_1_SQRT_2);
                    if eval::eval_grads(&s.shape, s.ctx, &points).iter().all(facing) {
                        return Some(points[2]);
                    }
                }
            }
        }
    }
    None
}
