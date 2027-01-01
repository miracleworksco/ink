//! Fast-path swept proof shortcuts: look-ahead witness search and separating-plane proofs.

use super::PAD_MM;
use super::body::{Body, Need, Work};
use super::geom::{aabb_expand_out, padded};
use super::pair::{FRAME_MAX_SKEW, Hit, Pair, Witness};
use crate::fastener::mat_mul_t_vec;
use crate::rigid::IntervalRigid;
use crate::types::Aabb;
use ink_core::interval::{self, I};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Evaluations a pair's proof spends before it looks ahead for a block.
pub(super) const LOOKAHEAD_AFTER_EVALS: usize = 2048;
/// Evaluations the look-ahead may spend at one travel.
const LOOKAHEAD_EVALS: usize = 1024;
/// Most travels the look-ahead tries short of the segment's end.
const LOOKAHEAD_TRAVELS: usize = 8;

/// Evaluations a separating-plane proof may spend bisecting the mover's reach along one axis,
/// and on one absence test.
const PLANE_EVALS: usize = 8192;
const PLANE_TEST_EVALS: usize = 1024;
/// Most the two bodies' boxes may overlap along an axis for a plane across it to be tried (mm).
const PLANE_BOX_OVERLAP_MM: f64 = 5.0;

/// The space a tool passes through on a straight segment, in its own frame at the start: what of it
/// is not yet proven free ([`Pair::clear_column`]).
pub(super) struct Column {
    start: IntervalRigid,
    /// How far the tool may have come, along each of its axes.
    travelled: [I; 3],
    open: Vec<Aabb>,
}

/// Where a separating plane's obstacle side starts: `reach + drift - slack`, rounded up, so the
/// slab it leaves above the mover's reach comes out no wider than `slack` (and, for a clearance's
/// negative `slack`, the gap no narrower than `-slack`) at any magnitude.
fn slab_cutoff(reach: f64, drift: f64, slack: f64) -> f64 {
    interval::sub_o(interval::add_o(I::point(reach), I::point(drift)), I::point(slack)).hi
}

/// `v` as an integer in `f64::total_cmp` order.
fn total_key(v: f64) -> i64 {
    let b = v.to_bits() as i64;
    b ^ (((b >> 63) as u64) >> 1) as i64
}

impl Pair<'_> {
    /// Travels the look-ahead tries before the proof gets there: `0.0` (catches pairs already
    /// clashing at the start immediately), then `tol.travel`, four times further each time, and
    /// the end of the segment; only those below `limit`.
    fn lookahead_travels(&self, limit: f64) -> Vec<f64> {
        let end = self.seg.length.min(limit);
        let mut out = Vec::new();
        if 0.0 < end {
            out.push(0.0);
        }
        let mut s = self.tol.travel;
        while s < end && out.len() < LOOKAHEAD_TRAVELS + 1 {
            out.push(s);
            s *= 4.0;
        }
        if end == self.seg.length && out.last().is_none_or(|&l| l < end) {
            out.push(end);
        }
        out
    }

    /// Look for a proven block at travel `s` anywhere the two bodies may share, spending at most
    /// `budget` evaluations: boxes where both bodies may be, deepest bounds first, each one's
    /// centre tried as a witness. A guess at where to look; the witness's interval checks are
    /// the proof.
    fn witness_anywhere(&self, s: f64, budget: usize, work: &mut Work) -> Option<Witness> {
        let frame = self.frame(I::point(s));
        let swept = frame.apply_aabb(&self.mover.shape.local_aabb);
        let region = self.root.intersect(&aabb_expand_out(&swept, self.need.reach() + PAD_MM))?;
        let stop = work.n_evals.saturating_add(budget);
        // The box whose shallower body bound is deepest first; the order is total, so the search is deterministic.
        let mut boxes = vec![region];
        let mut heap = BinaryHeap::from([(Reverse(total_key(f64::NEG_INFINITY)), Reverse(0usize))]);
        while let Some((_, Reverse(i))) = heap.pop() {
            if work.n_evals >= stop {
                return None;
            }
            let x = boxes[i];
            let (ob_lo, ob_hi) = self.obstacle.sign_range(&self.obstacle_local(&x), work);
            if ob_lo > 0.0 {
                continue;
            }
            let reach = aabb_expand_out(&x, self.need.reach() + PAD_MM);
            let (mv_lo, mv_hi) = self.mover.sign_range(&self.mover_local(&frame, &reach), work);
            if mv_lo > 0.0 {
                continue;
            }
            if ob_hi < 0.0
                && mv_hi < 0.0
                && let Some(hit) = self.engulfed_hit(&x, s, work)
            {
                return Some(Witness { on_mover: hit.point, on_obstacle: hit.point, gap: hit.gap });
            }
            let c = x.center();
            let try_witness = match self.need {
                Need::Contact => {
                    // Only run the ~18-eval gradient descent when the box center is reasonably
                    // close to both solids (or the box is small), so `witness_anywhere` zooms into
                    // thin thread/flange overlaps 5x-10x deeper within the same budget.
                    let pose = frame.mid_rigid();
                    work.n_evals += 2;
                    let d_ob = self.obstacle.shape.eval_world(c, &self.obstacle_mid, self.obstacle.ctx);
                    let d_mv = self.mover.shape.eval_world(c, &pose, self.mover.ctx);
                    d_ob.max(d_mv) <= 0.25 * x.diag() || x.diag() <= 4.0 * self.tol.solver
                }
                Need::Clearance(_) => true,
            };
            if try_witness && let Some(w) = self.witness_at(c, s, work) {
                return Some(w);
            }
            let ext = x.extents();
            let axis = (0..3).max_by(|&a, &b| ext[a].total_cmp(&ext[b])).unwrap_or(0);
            let mid = x.lo[axis] + 0.5 * (x.hi[axis] - x.lo[axis]);
            if !(ext[axis] > self.tol.atom && x.lo[axis] < mid && mid < x.hi[axis]) {
                continue;
            }
            let (mut a, mut c) = (x, x);
            (a.hi[axis], c.lo[axis]) = (mid, mid);
            for child in [a, c] {
                heap.push((Reverse(total_key(ob_lo.max(mv_lo))), Reverse(boxes.len())));
                boxes.push(child);
            }
        }
        None
    }

    /// Look ahead of the proof for a block: at each of [`Self::lookahead_travels`] below
    /// `limit`, a bounded [`Self::witness_anywhere`]; the first one found is walked back to the
    /// earliest travel it still holds. The earliest-first proof would only reach it after
    /// certifying all the travel before it, which near a long sliding fit or a thread that is
    /// clear by a hair at the start can take millions of evaluations.
    pub(super) fn lookahead(&self, limit: f64, budget: usize, work: &mut Work) -> Option<Hit> {
        let stop = work.n_evals.saturating_add(budget);
        self.lookahead_travels(limit).into_iter().find_map(|s| {
            // Give `s == 0.0` a wider search budget (4x) because finding a proven block at `s = 0`
            // terminates the entire 4D proof immediately instead of burning up to 8M evaluations.
            let per_travel = if s == 0.0 { 4 * LOOKAHEAD_EVALS } else { LOOKAHEAD_EVALS };
            let w = self.witness_anywhere(s, per_travel.min(stop.saturating_sub(work.n_evals)), work)?;
            Some(self.earliest(w, 0.0, s, work))
        })
    }

    /// Is `body` proven absent from the search-frame box `x` (taken to its frame by `to_local`)
    /// within `budget` evaluations? Splitting stops where it would cost more; that is "not
    /// proven", never "absent".
    fn absent(&self, body: Body, to_local: &dyn Fn(&Aabb) -> [I; 3], x: Aabb, budget: &mut usize, work: &mut Work) -> bool {
        let mut stack = vec![x];
        while let Some(b) = stack.pop() {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            let (lo, hi) = body.sign_range(&to_local(&b), work);
            if lo > 0.0 {
                continue;
            }
            let ext = b.extents();
            let axis = (0..3).max_by(|&i, &j| ext[i].total_cmp(&ext[j])).unwrap_or(0);
            let mid = b.lo[axis] + 0.5 * (b.hi[axis] - b.lo[axis]);
            if hi < 0.0 || !(ext[axis] > self.tol.atom && b.lo[axis] < mid && mid < b.hi[axis]) {
                return false;
            }
            let (mut l, mut h) = (b, b);
            (l.hi[axis], h.lo[axis]) = (mid, mid);
            stack.extend([h, l]);
        }
        true
    }

    /// Prove the whole segment clear with a plane between the bodies, for a straight segment
    /// that does not carry the mover towards it: an axis `n` of the search frame and a level
    /// `c` (the mover's reach along `n` at the start plus how far the travel drifts it towards
    /// the obstacle, rounded up) with the mover proven absent where `n . x > c` at every travel
    /// and the obstacle proven absent where `n . x <= c - slack` (rounded up, so the slab only
    /// comes out narrower). A point in both then lies in a slab no wider than `slack` and is at
    /// most that deep in the two bodies together, so no deeper than `slack / 2` in both; for a
    /// clearance `slack` is negative and is the gap. `Some(strict)` when proven, `strict` when
    /// the slab is empty.
    ///
    /// This is the proof of two flat faces sliding along each other or parting (neighbouring
    /// fans, a plate leaving the face it sits on), which the cell search can only carve out of
    /// boxes as thin as the tolerance over the whole face and the whole travel.
    pub(super) fn separated(&self, work: &mut Work) -> Option<bool> {
        let dir = self.seg.linear_dir()?;
        if self.exempt_zone.is_some() || self.hull.is_some() {
            return None;
        }
        let length = self.seg.length;
        // Where the mover can be at the start and still come within the need's reach of the root
        // box during the segment.
        let back: Aabb = {
            let shift = |k: usize| interval::mul_o(I::point(length), dir[k]);
            let lo = std::array::from_fn(|k| interval::sub_o(I::point(self.root.lo[k]), shift(k)).lo);
            let hi = std::array::from_fn(|k| interval::sub_o(I::point(self.root.hi[k]), shift(k)).hi);
            aabb_expand_out(&self.root.union(&Aabb::new(lo, hi)), self.need.reach() + PAD_MM)
        };
        let start = self.frame(I::point(0.0));
        let mover_at_start = |x: &Aabb| self.mover_local(&start, x);
        let obstacle = |x: &Aabb| self.obstacle_local(x);
        let mover_box = start.apply_aabb(&self.mover.shape.local_aabb).intersect(&back)?;
        let obstacle_box = self.root;
        // Contact allows a slab up to twice the certify depth; a clearance needs a gap.
        let slack = match self.need {
            Need::Contact => 2.0 * self.tol.certify,
            Need::Clearance(c) => -(c - self.tol.certify),
        };
        for k in 0..3 {
            for sign in [1.0, -1.0] {
                // `n = sign * e_k`; the mover moves `drift` towards the obstacle at most.
                let along = interval::mul_o(I::point(sign), dir[k]);
                let drift = interval::mul_up(length, along.hi.max(0.0));
                if !(drift <= self.tol.certify) {
                    continue;
                }
                let (m_lo, m_hi) = if sign > 0.0 { (mover_box.lo[k], mover_box.hi[k]) } else { (-mover_box.hi[k], -mover_box.lo[k]) };
                let o_lo = if sign > 0.0 { obstacle_box.lo[k] } else { -obstacle_box.hi[k] };
                // Only where the boxes already nearly part along `n`.
                if !(o_lo + PLANE_BOX_OVERLAP_MM >= m_hi) {
                    continue;
                }
                // The part of `b` beyond level `v` along `n` (above when `up`).
                let beyond = |b: &Aabb, v: f64, up: bool| -> Option<Aabb> {
                    let mut r = *b;
                    let world = sign * v;
                    match (sign > 0.0, up) {
                        (true, true) | (false, false) => r.lo[k] = r.lo[k].max(world),
                        _ => r.hi[k] = r.hi[k].min(world),
                    }
                    (r.lo[k] <= r.hi[k]).then_some(r)
                };
                // The mover's reach along `n`, bisected down to half the certify depth.
                let (mut lo, mut hi) = (m_lo, m_hi);
                let mut budget = PLANE_EVALS;
                while hi - lo > 0.5 * self.tol.certify && budget > 0 {
                    let mid = lo + 0.5 * (hi - lo);
                    if !(lo < mid && mid < hi) {
                        break;
                    }
                    let mut test = budget.min(PLANE_TEST_EVALS);
                    let spent = test;
                    let clear = beyond(&mover_box, mid, true).is_none_or(|b| self.absent(self.mover, &mover_at_start, b, &mut test, work));
                    budget -= spent - test;
                    if clear { hi = mid } else { lo = mid }
                }
                let level = slab_cutoff(hi, drift, slack);
                let mut test = PLANE_TEST_EVALS;
                if beyond(&obstacle_box, level, false).is_none_or(|b| self.absent(self.obstacle, &obstacle, b, &mut test, work)) {
                    let strict = slack <= 0.0 || {
                        let mut test = PLANE_TEST_EVALS;
                        let touch = interval::add_o(I::point(hi), I::point(drift)).hi;
                        beyond(&obstacle_box, touch, false).is_none_or(|b| self.absent(self.obstacle, &obstacle, b, &mut test, work))
                    };
                    return Some(strict);
                }
            }
        }
        // Coaxial cylindrical separation for straight axial motion (e.g. a retaining ring, bearing,
        // or shaft sliding along its axis out of a bore/recess): when lateral drift perpendicular
        // to search-frame axis `k` is at most `tol.certify`, a cylinder about `(cx, cy)` separates
        // mover and obstacle for the entire travel in a few hundred evaluations instead of tiling
        // the circular perimeter with millions of 4D Cartesian cells.
        for k in 0..3 {
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            let di = interval::mul_up(length, interval::mag(dir[i]));
            let dj = interval::mul_up(length, interval::mag(dir[j]));
            let drift_r = interval::sqrt_up(interval::add_up(interval::mul_up(di, di), interval::mul_up(dj, dj)));
            if !(drift_r <= self.tol.certify) {
                continue;
            }
            let cx = mover_box.lo[i] + 0.5 * (mover_box.hi[i] - mover_box.lo[i]);
            let cy = mover_box.lo[j] + 0.5 * (mover_box.hi[j] - mover_box.lo[j]);
            if !(cx.is_finite() && cy.is_finite()) {
                continue;
            }
            let r2_box = |b: &Aabb| -> I {
                let dx = interval::sub_o(I::new(b.lo[i], b.hi[i]), I::point(cx));
                let dy = interval::sub_o(I::new(b.lo[j], b.hi[j]), I::point(cy));
                interval::add_o(interval::un(ink_core::graph::UnOp::Square, dx), interval::un(ink_core::graph::UnOp::Square, dy))
            };
            // Prove `body` absent from `{x in region : r(x) >= r_cut}` (`outside == true`) or
            // `{x in region : r(x) <= r_cut}` (`outside == false`), using exact outward-rounded r^2.
            let absent_cyl = |body: Body, to_local: &dyn Fn(&Aabb) -> [I; 3], region: Aabb, r_cut: f64, outside: bool, budget: &mut usize, work: &mut Work| -> bool {
                if !r_cut.is_finite() || r_cut < 0.0 {
                    return outside;
                }
                let cut2 = interval::un(ink_core::graph::UnOp::Square, I::point(r_cut));
                let mut stack = vec![region];
                while let Some(b) = stack.pop() {
                    let r2 = r2_box(&b);
                    if outside {
                        if r2.hi < cut2.lo {
                            continue;
                        }
                    } else if r2.lo > cut2.hi {
                        continue;
                    }
                    if *budget == 0 {
                        return false;
                    }
                    *budget -= 1;
                    let (lo, hi) = body.sign_range(&to_local(&b), work);
                    if lo > 0.0 {
                        continue;
                    }
                    let wholly_in_zone = if outside { r2.lo >= cut2.hi } else { r2.hi <= cut2.lo };
                    let ext = b.extents();
                    // Prefer splitting the radial plane `(i, j)` while the box straddles the cylinder.
                    let axis = if !wholly_in_zone && ext[i].max(ext[j]) > self.tol.atom {
                        if ext[i] >= ext[j] { i } else { j }
                    } else {
                        (0..3).max_by(|&a, &c| ext[a].total_cmp(&ext[c])).unwrap_or(0)
                    };
                    let mid = b.lo[axis] + 0.5 * (b.hi[axis] - b.lo[axis]);
                    if (wholly_in_zone && hi < 0.0) || !(ext[axis] > self.tol.atom && b.lo[axis] < mid && mid < b.hi[axis]) {
                        return false;
                    }
                    let (mut l, mut h) = (b, b);
                    (l.hi[axis], h.lo[axis]) = (mid, mid);
                    stack.extend([h, l]);
                }
                true
            };
            // Case A: mover stays inside `r <= r_m`, obstacle stays outside `r >= level`.
            let r_max = interval::sqrt_up(r2_box(&mover_box).hi);
            if r_max.is_finite() && r_max > 0.0 {
                let (mut lo, mut hi) = (0.0_f64, r_max);
                let mut budget = PLANE_EVALS;
                while hi - lo > 0.5 * self.tol.certify && budget > 0 {
                    let mid = lo + 0.5 * (hi - lo);
                    if !(lo < mid && mid < hi) {
                        break;
                    }
                    let mut test = budget.min(PLANE_TEST_EVALS);
                    let spent = test;
                    let clear = absent_cyl(self.mover, &mover_at_start, mover_box, mid, true, &mut test, work);
                    budget -= spent - test;
                    if clear { hi = mid } else { lo = mid }
                }
                let level = slab_cutoff(hi, drift_r, slack);
                let mut test = PLANE_EVALS;
                if level > 0.0 && absent_cyl(self.obstacle, &obstacle, obstacle_box, level, false, &mut test, work) {
                    let strict = slack <= 0.0 || {
                        let mut test = PLANE_EVALS;
                        let touch = interval::add_o(I::point(hi), I::point(drift_r)).hi;
                        absent_cyl(self.obstacle, &obstacle, obstacle_box, touch, false, &mut test, work)
                    };
                    return Some(strict);
                }
            }
            // Case B: obstacle stays inside `r <= r_o`, mover stays outside `r >= level` (sleeve off shaft).
            let r_obs_max = interval::sqrt_up(r2_box(&obstacle_box).hi);
            if r_obs_max.is_finite() && r_obs_max > 0.0 {
                let (mut lo, mut hi) = (0.0_f64, r_obs_max);
                let mut budget = PLANE_EVALS;
                while hi - lo > 0.5 * self.tol.certify && budget > 0 {
                    let mid = lo + 0.5 * (hi - lo);
                    if !(lo < mid && mid < hi) {
                        break;
                    }
                    let mut test = budget.min(PLANE_TEST_EVALS);
                    let spent = test;
                    let clear = absent_cyl(self.obstacle, &obstacle, obstacle_box, mid, true, &mut test, work);
                    budget -= spent - test;
                    if clear { hi = mid } else { lo = mid }
                }
                let level = slab_cutoff(hi, drift_r, slack);
                let mut test = PLANE_EVALS;
                if level > 0.0 && absent_cyl(self.mover, &mover_at_start, mover_box, level, false, &mut test, work) {
                    let strict = slack <= 0.0 || {
                        let mut test = PLANE_EVALS;
                        let touch = interval::add_o(I::point(hi), I::point(drift_r)).hi;
                        absent_cyl(self.mover, &mover_at_start, mover_box, touch, false, &mut test, work)
                    };
                    return Some(strict);
                }
            }
        }
        None
    }

    /// The column the mover sweeps on a straight segment along one of its own axes (a driver leaving
    /// along its shaft), cut down to where the obstacle can be. `None` for any other motion.
    pub(super) fn column(&self) -> Option<Column> {
        let start = self.frame(I::point(0.0));
        if !(start.mid_rigid().orthogonality_error() <= FRAME_MAX_SKEW) {
            return None;
        }
        let travelled = mat_mul_t_vec(&start.r, &self.seg.linear_dir()?).map(|d| interval::mul_o(I::new(0.0, self.seg.length), d));
        if travelled.iter().filter(|t| interval::mag(**t) > self.tol.certify).count() > 1 {
            return None;
        }
        let boxed = |b: [I; 3]| Aabb::new(b.map(|i| i.lo), b.map(|i| i.hi));
        let solid = self.mover.shape.local_aabb.to_intervals();
        let swept = boxed(std::array::from_fn(|k| interval::add_o(solid[k], travelled[k])));
        let near = boxed(self.mover_local(&start, &self.root));
        let open = near.intersect(&aabb_expand_out(&swept, self.need.reach() + PAD_MM)).into_iter().collect();
        Some(Column { start, travelled, open })
    }

    /// Carry on proving the obstacle absent from `column` for up to `budget` evaluations: `Some(true)`
    /// when it is, so the two never share a point (nor come within a required clearance) on the
    /// whole segment; `Some(false)` when boxes as small as cells get do not show it; `None` when the
    /// budget ran out.
    ///
    /// A box is free when the obstacle is absent from it, or the mover from everywhere it could have
    /// reached it from: the box drawn out backwards along the travel. Along the mover's own axis that
    /// loses nothing, so the travel is settled exactly and only space is left to split. The cell search
    /// has to split the travel as finely as space where neither runs along an axis of the search
    /// frame, as a bore at 45 degrees through a part does not.
    pub(super) fn clear_column(&self, column: &mut Column, budget: usize, work: &mut Work) -> Option<bool> {
        let reach = match self.need {
            Need::Contact => 0.0,
            Need::Clearance(c) => c - self.tol.certify,
        };
        let stop = work.n_evals.saturating_add(budget);
        while let Some(x) = column.open.pop() {
            if work.n_evals >= stop {
                column.open.push(x);
                return None;
            }
            let to = aabb_expand_out(&x, reach + PAD_MM).to_intervals();
            let from = padded(std::array::from_fn(|k| interval::sub_o(to[k], column.travelled[k])));
            if self.mover.sign_range(&from, work).0 > 0.0 || self.obstacle.sign_range(&self.obstacle_local(&column.start.apply_aabb(&x)), work).0 > 0.0 {
                continue;
            }
            let ext = x.extents();
            let axis = (0..3).max_by(|&a, &b| ext[a].total_cmp(&ext[b])).unwrap_or(0);
            let mid = x.lo[axis] + 0.5 * ext[axis];
            if !(ext[axis] > self.tol.atom && x.lo[axis] < mid && mid < x.hi[axis]) {
                return Some(false);
            }
            let (mut l, mut h) = (x, x);
            (l.hi[axis], h.lo[axis]) = (mid, mid);
            column.open.extend([h, l]);
        }
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slab_cutoff_never_widens_the_slab_at_any_magnitude() {
        // At 1e15 mm a step is 0.125 mm: rounding the cutoff down would leave a 0.125 mm slab
        // (or close a 0.0475 mm clearance to nothing).
        for reach in [0.0, 1.0, -37.25, 1e9, -1e9, 1e15, -1e15, 3.3e15] {
            for drift in [0.0, 0.0025, 1e-9] {
                for slack in [0.0075, 0.02, 0.0, -0.0475, -1.0] {
                    let cut = slab_cutoff(reach, drift, slack);
                    // Upper bound of the slab `reach + drift - cut`, rounded outward.
                    let slab = interval::sub_o(interval::add_o(I::point(reach), I::point(drift)), I::point(cut)).hi;
                    assert!(slab <= slack, "reach {reach} drift {drift} slack {slack}: cutoff {cut} leaves a slab of {slab}");
                }
            }
        }
    }
}
