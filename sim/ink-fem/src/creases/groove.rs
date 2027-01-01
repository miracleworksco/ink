//! A shallow cut can lie between every facet of the solve, on all three grids.
//! Read profiles on the implicit surface itself, including on a bore's wall.

use super::survey::Survey;
use super::{Corners, Geometry, ROUNDS};
use crate::{Solution, eval, interval};
use ink_core::{V3, v3};
use rayon::prelude::*;
use std::collections::HashMap;
use std::f64::consts::FRAC_1_SQRT_2;

const STEPS: i32 = 32;
const WIDTH: usize = 2 * STEPS as usize + 1;
/// How often a gap between two samples may be halved: to 1/8192 of a cell, where a height's rounding still turns
/// a slope by well under `SLIGHT`.
const HALVINGS: u32 = 8;
/// Where a line ends either side of its middle, in those gaps.
pub(super) const LAST: i32 = STEPS << HALVINGS;
/// How many gaps, evenly spread, are followed on a line that may turn in more than `WIDTH`.
const FOLLOWED: usize = 8;
/// A turn (radians) that raises stress by under the 4% every peak's stated read error holds: a shallow groove of slopes
/// up to +-s raises tension by about 3 s, and torsion by half that.
const SLIGHT: f64 = 1.0 / 40.0;
/// The cosine to its face of the most (84 degrees) a narrow cut's root may lean across the line that found it: a steep V
/// cut askew does. An upright side leans all the way.
const ACROSS: f64 = 0.1;

impl Solution {
    /// A loaded groove the cells may have smoothed over, and its local cell size.
    pub fn loaded_groove(&self) -> Option<(V3, f64)> {
        let (c, geo, loads) = self.loads()?;
        *ink_kernel::once::get_or_compute(&self.left.2, || {
            loads.order.par_iter().find_map_first(|&k| {
                let k = k as usize;
                let at = (*ink_kernel::once::get_or_compute(&geo.grooves[k], || geo.groove(c, k)))?;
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
        // Its box, 5 of the third length and 9 of the last either way, is 2.6 cells: the lines, their heights and the boxes
        // about them keep within 2.4 of the centre.
        let s = Survey::about(&c.shape, &c.ctx, ctr, 0.3 * own, own / 8.0);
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
    let rows: Vec<(V3, V3, bool)> = [(u, v), (v, u)]
        .into_iter()
        .flat_map(|(along, across)| (-4..=4).map(move |row: i32| (v3::add(origin, v3::scale(across, f64::from(row) * step)), along, row.abs() == 2)))
        .collect();
    let mut profiles = Profiles { s, rows, n, own };
    // A line on a surface that surely turns by less than the least turn sought crosses no groove. (The box holds the line
    // too, so no other face lies between them.)
    let ends = profiles.heights(&(0..profiles.rows.len()).flat_map(|row| [(row, -LAST), (row, LAST)]).collect::<Vec<_>>());
    let turns = |(row, ends): (usize, &[f64])| {
        let [a, b] = [(row, -LAST), (row, LAST)];
        !(ends.iter().all(|h| h.abs() < own)
            && profiles.straight(&[profiles.at(a, 0.0), profiles.at(b, 0.0), profiles.at(a, ends[0]), profiles.at(b, ends[1])], fine / (ROUNDS.end * own)))
    };
    profiles.rows = ends.chunks(2).enumerate().filter(|&at| turns(at)).map(|(row, _)| profiles.rows[row]).collect();
    let every: Vec<(usize, i32)> = (0..profiles.rows.len()).flat_map(|row| (-STEPS..=STEPS).map(move |k| (row, k << HALVINGS))).collect();
    let heights = profiles.heights(&every);
    for (row, heights) in heights.chunks(WIDTH).enumerate() {
        for m in [1, 2, 4, 8, 12] {
            for i in 2 * m..WIDTH - 2 * m {
                let samples = [i - 2 * m, i - m, i, i + m, i + 2 * m];
                let run = fine * m as f64;
                if let Some(at) = profiles.root(row, samples.map(|j| every[row * WIDTH + j].1), samples.map(|j| heights[j]), run, (run / (ROUNDS.end * own), 0.0, FRAC_1_SQRT_2)) {
                    return Some(at);
                }
            }
        }
    }
    profiles.between(every.into_iter().zip(heights).filter(|((row, _), _)| profiles.rows[*row].2).collect())
}

/// Lines across a patch, in the direction `n` it faces.
pub(super) struct Profiles<'a> {
    pub(super) s: &'a Survey<'a>,
    /// Each line's middle and direction, and whether it is read between its samples: a narrow cut is long beside a
    /// cell, so two lines each way find it, clear of the ones the next cells read.
    pub(super) rows: Vec<(V3, V3, bool)>,
    pub(super) n: V3,
    pub(super) own: f64,
}

impl Profiles<'_> {
    /// A place along a line, counted in the least gap `HALVINGS` leaves.
    pub(super) fn length(&self, k: i32) -> f64 {
        f64::from(k) * self.own / f64::from(LAST)
    }

    pub(super) fn at(&self, (row, k): (usize, i32), height: f64) -> V3 {
        let (middle, along, _) = self.rows[row];
        v3::add(v3::add(middle, v3::scale(along, self.length(k))), v3::scale(self.n, height))
    }

    pub(super) fn heights(&self, at: &[(usize, i32)]) -> Vec<f64> {
        self.s.heights(&at.iter().map(|&k| (self.at(k, 0.0), self.n, [0.0; 3], self.s.step)).collect::<Vec<_>>())
    }

    /// The middle of five evenly spaced samples, if it is a groove's root: it turns inward by more than `turn`, and both
    /// shoulders turn `back` out and it leans across the line by no more than the cosine `across`, unlike the continuous arc of a plain bore, or a step's foot, whose one side runs on.
    fn root(&self, row: usize, at: [i32; 5], heights: [f64; 5], run: f64, (turn, back, across): (f64, f64, f64)) -> Option<V3> {
        if heights.iter().any(|h| h.abs() >= self.own) {
            return None;
        }
        let [a, b, c, d, e] = heights;
        // For a height graph, curvature is d(sin(slope angle)) / dx.
        let sine = |rise: f64| rise / (run * run + rise * rise).sqrt();
        let (left, right) = (sine(c - b), sine(d - c));
        let returns = |slope: f64| left + back < slope && slope < right - back;
        if !(right - left > turn && returns(sine(b - a)) && returns(sine(e - d))) {
            return None;
        }
        // A section that crosses a rim can jump to a different face and back. Check both shoulders on the surface itself
        // before treating the five heights as one face. The root may lie on a steep wall of a V, which leans along the
        // line. The side of a hole or slot whose end the line grazes leans across it.
        let points: [V3; 5] = std::array::from_fn(|j| self.at((row, at[j]), heights[j]));
        let along = self.rows[row].1;
        let facing = |(j, g): (usize, &[f64; 4])| {
            let lean = |m: V3| if j == 2 { v3::direction(v3::sub(m, v3::scale(along, v3::dot(m, along)))) } else { Some(m) };
            v3::direction([g[1], g[2], g[3]]).and_then(lean).is_some_and(|m| v3::dot(self.n, m) > if j == 2 { across } else { FRAC_1_SQRT_2 })
        };
        eval::eval_grads(&self.s.shape, self.s.ctx, &points).iter().enumerate().all(facing).then_some(points[2])
    }

    /// Whether the surface surely turns by no more than `turn` (under 60 degrees) between two of a line's samples, all in
    /// the box about `held`. Both lie on it, so all of it between them then lies nearer their chord than the box is deep.
    pub(super) fn straight(&self, held: &[V3], turn: f64) -> bool {
        let deep = self.n.map(|n| n.abs() * 0.125 * v3::norm(v3::sub(held[1], held[0])));
        let g = eval::eval_interval_grad(
            &self.s.shape,
            self.s.ctx,
            std::array::from_fn(|k| {
                let (lo, hi) = held.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[k]), hi.max(p[k])));
                interval::I::new(lo - deep[k], hi + deep[k])
            }),
        );
        v3::norm(g.d.map(|d| d.hi - d.lo)) <= turn * v3::norm(g.d.map(|d| d.mid()))
    }

    /// A groove narrower than the samples stand apart. Each line is halved wherever the surface may turn, down to the
    /// least gap, and read between the samples. Half a cell either side: such a cut's shoulders are near, and the lines
    /// of the next cells go on from there.
    fn between(&self, mut heights: HashMap<(usize, i32), f64>) -> Option<V3> {
        let on = |h: f64| h.abs() < self.own;
        let mut gap = LAST;
        let mut gaps: Vec<(usize, i32)> = (0..self.rows.len()).filter(|&row| self.rows[row].2).map(|row| (row, -LAST / 2)).collect();
        while gap > 1 && !gaps.is_empty() {
            let half = gap / 2;
            let sampled = gap > 1 << HALVINGS;
            gaps.retain(|&(row, k)| {
                let height = |k: i32| heights[&(row, k)];
                let [a, b] = [k, k + gap].map(height);
                // (No box is straight whose first and last samples already lean apart.)
                let sample = 1 << HALVINGS;
                let lean = |k: i32| ((height(k + sample) - height(k)) / self.length(sample)).atan();
                if gap > 2 * sample && (lean(k + gap - sample) - lean(k)).abs() > SLIGHT {
                    return true;
                }
                if on(a) && on(b) { !self.straight(&[self.at((row, k), a), self.at((row, k + gap), b)], SLIGHT) } else { sampled || on(a) || on(b) }
            });
            // A line may turn everywhere on it: along an edge, which the lines across read, or across cuts side by side,
            // where a few of its gaps tell.
            let every = |gaps: usize| if gaps > WIDTH { gaps.div_ceil(FOLLOWED) } else { 1 };
            gaps = gaps.chunk_by(|a, b| a.0 == b.0).flat_map(|row| row.iter().step_by(every(row.len()))).copied().collect();
            if !sampled {
                let mut new: Vec<(usize, i32)> =
                    gaps.iter().flat_map(|&(row, k)| (-4..=6).map(move |j| (row, k + j * half))).filter(|at| at.1.abs() <= LAST && !heights.contains_key(at)).collect();
                new.sort_unstable();
                new.dedup();
                let read = self.heights(&new);
                heights.extend(new.into_iter().zip(read));
                for &(row, k) in &gaps {
                    for (middle, run) in [k, k + half, k + gap].into_iter().flat_map(|middle| [(middle, half), (middle, gap)]) {
                        let at = [middle - 2 * run, middle - run, middle, middle + run, middle + 2 * run];
                        if at[0] >= -LAST
                            && at[4] <= LAST
                            && let Some(root) = self.root(row, at, at.map(|k| heights[&(row, k)]), self.length(run), (SLIGHT, SLIGHT / 8.0, ACROSS))
                        {
                            return Some(root);
                        }
                    }
                }
            }
            gaps = gaps.into_iter().flat_map(|(row, k)| [(row, k), (row, k + half)]).collect();
            gap = half;
        }
        None
    }
}
