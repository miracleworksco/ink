//! The foot of a step lower than a cell, on a face that turns as much as it rises: no two facets there show the rise.
//! It is looked for on the surface itself, along lines a cell and a half long, and only where the surface may turn so far.

use super::Geometry;
use super::groove::{LAST, Profiles};
use super::survey::Survey;
use crate::{eval, interval, tape::Tape};
use ink_core::{V3, v3};
use std::collections::HashMap;
use std::sync::Arc;

/// The least inward turn told, as a sine: 15 degrees, as for a step's side between two facets.
const FOOT: f64 = 0.2588;
/// The longest and shortest runs a turn is read over, of `LAST` to a cell: a rise of `FOOT` over the least is a
/// thousandth of a cell, under which two faces are flush.
const RUNS: std::ops::RangeInclusive<i32> = LAST / 256..=LAST / 32;
/// How many gaps are followed on a line that may turn in more than `MANY`, as one along an edge does.
const FOLLOWED: usize = 12;
const MANY: usize = 96;

impl Geometry {
    /// Where the surface of candidate `c` may turn sharply inward: a point on it at one side of the turn, and one up the
    /// steeper side. A line over a rim jumps to another face alike, so the surface there is still to be read.
    pub(super) fn feet(&self, shape: &Arc<Tape>, c: usize) -> Vec<(V3, V3)> {
        let (range, ctr, own) = self.surface.cands[c].clone();
        // (slopes that differ by this share of their middle are at most `FOOT` apart)
        let turn = FOOT / (1.0 + 0.5 * FOOT);
        let g = eval::eval_interval_grad(shape, &self.ctx, ctr.map(|x| interval::I::new(x - own, x + own)));
        if v3::norm(g.d.map(|d| d.hi - d.lo)) <= turn * v3::norm(g.d.map(|d| d.mid())) {
            return Vec::new();
        }
        // The groove search's box, whose lines run as far.
        let s = Survey::about(shape, &self.ctx, ctr, 0.3 * own, own / 8.0);
        let (mut normals, mut feet) = (Vec::new(), Vec::new());
        for &(p, n, _) in &self.surface.pts[range] {
            if normals.iter().any(|&m| v3::dot(m, n) > 0.9) {
                continue;
            }
            normals.push(n);
            let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let u = v3::unit(v3::cross(n, a));
            let v = v3::cross(n, u);
            let origin = v3::add(ctr, v3::scale(n, v3::dot(v3::sub(p, ctr), n)));
            let rows = [(u, v), (v, u)].into_iter().flat_map(|(along, across)| [-0.25, 0.25].map(|at| (v3::add(origin, v3::scale(across, at * own)), along, true))).collect();
            Profiles { s: &s, rows, n, own }.feet(turn, &mut feet);
        }
        feet
    }
}

impl Profiles<'_> {
    /// Each line is halved wherever its surface may turn by more than `turn`, and read there. Three quarters of a cell
    /// either side: a face askew to the cells runs on in one to 0.71 from its middle.
    fn feet(&self, turn: f64, feet: &mut Vec<(V3, V3)>) {
        let mut heights: HashMap<(usize, i32), f64> = HashMap::new();
        let mut gap = LAST / 2;
        let mut gaps: Vec<(usize, i32)> = (0..self.rows.len()).flat_map(|row| [-3, -1, 1].map(|k| (row, k * LAST / 4))).collect();
        while gap >= *RUNS.start() && !gaps.is_empty() {
            let beside = i32::from(RUNS.contains(&gap));
            let mut new: Vec<(usize, i32)> =
                gaps.iter().flat_map(|&(row, k)| (-beside..=1 + beside).map(move |j| (row, k + j * gap))).filter(|at| !heights.contains_key(at)).collect();
            new.sort_unstable();
            new.dedup();
            let read = self.heights(&new);
            heights.extend(new.into_iter().zip(read));
            let height = |row: usize, k: i32| heights.get(&(row, k)).copied().filter(|h| h.abs() < self.own);
            gaps.retain(|&(row, k)| match (height(row, k), height(row, k + gap)) {
                (Some(a), Some(b)) => !self.straight(&[self.at((row, k), a), self.at((row, k + gap), b)], turn),
                (None, None) => gap > *RUNS.end(),
                _ => true,
            });
            let every = |gaps: usize| if gaps > MANY { gaps.div_ceil(FOLLOWED) } else { 1 };
            gaps = gaps.chunk_by(|a, b| a.0 == b.0).flat_map(|row| row.iter().step_by(every(row.len()))).copied().collect();
            if beside == 1 {
                let run = self.length(gap);
                let sine = |rise: f64| rise / (run * run + rise * rise).sqrt();
                let mut middles: Vec<(usize, i32)> = gaps.iter().flat_map(|&(row, k)| [(row, k), (row, k + gap)]).collect();
                middles.dedup();
                feet.extend(middles.into_iter().filter_map(|(row, k)| {
                    let [a, b, c] = [height(row, k - gap)?, height(row, k)?, height(row, k + gap)?];
                    let (left, right) = (sine(b - a), sine(c - b));
                    let (p, q) = (self.at((row, k - gap), a), self.at((row, k + gap), c));
                    (right - left > FOOT).then_some(if right > -left { (p, q) } else { (q, p) })
                }));
            }
            gaps = gaps.into_iter().flat_map(|(row, k)| [(row, k), (row, k + gap / 2)]).collect();
            gap /= 2;
        }
    }
}
