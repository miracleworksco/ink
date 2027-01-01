//! Proven blocks: witnesses inside both bodies and the bisection back to the earliest travel.

use super::WITNESS_SAMPLES;
use super::body::{Need, Work};
use super::geom::{normalized_grad, sink};
use super::pair::{Hit, Pair, Witness};
use crate::types::Aabb;
use ink_core::V3;
use ink_core::interval::{self, I};
use ink_core::v3::{add, dot, scale, sub};

impl Pair<'_> {
    /// Certify an engulfed cell (`ob_hi < 0 && mv_hi < 0` throughout `x`) as a witness hit.
    pub(super) fn engulfed_hit(&self, x: &Aabb, s0: f64, work: &mut Work) -> Option<Hit> {
        let center = x.center();
        match self.need {
            Need::Clearance(_) => Some(Hit { s: s0, point: center, gap: 0.0 }),
            Need::Contact => {
                // A point the pair may share proves nothing; the cell splits around the zone.
                if !self.outside_exempt_zone(center, s0, work) {
                    return None;
                }
                let min_ext = x.extents().into_iter().fold(f64::INFINITY, f64::min);
                if min_ext > 2.0 * self.tol.witness || (self.in_obstacle(center, work).is_some() && self.in_mover(center, s0, work).is_some()) {
                    Some(Hit { s: s0, point: center, gap: -self.tol.witness })
                } else {
                    None
                }
            }
        }
    }

    /// Look for a proven block at travel `s`, starting from `p`. The search is a guess; the
    /// interval checks that close it are the proof.
    pub(super) fn witness_at(&self, p: V3, s: f64, work: &mut Work) -> Option<Witness> {
        let pose = self.frame(I::point(s)).mid_rigid();
        match self.need {
            Need::Contact => {
                // Step out of whichever body `p` is shallower in (using gradient-normalized
                // distance so field scaling never skews the search), until inside both.
                let depth = 1.8 * self.tol.witness;
                let (mut q, mut last) = (p, f64::INFINITY);
                for _ in 0..8 {
                    work.n_evals += 2;
                    let mv = self.mover.shape.eval_world_grad(q, &pose, self.mover.ctx);
                    let ob = self.obstacle.shape.eval_world_grad(q, &self.obstacle_mid, self.obstacle.ctx);
                    let (d_mv, u_mv) = normalized_grad(mv);
                    let (d_ob, u_ob) = normalized_grad(ob);
                    let (d, u) = if d_mv > d_ob { (d_mv, u_mv) } else { (d_ob, u_ob) };
                    let Some(u) = u else {
                        break;
                    };
                    if d < -depth || d > 0.9 * last || !d.is_finite() {
                        break;
                    }
                    last = d;
                    q = sub(q, scale(u, d + 2.0 * depth));
                }
                if !self.outside_exempt_zone(q, s, work) {
                    return None;
                }
                let in_obstacle = self.in_obstacle(q, work)?;
                let in_mover = self.in_mover(q, s, work)?;
                Some(Witness { on_mover: q, on_obstacle: q, gap: in_obstacle.max(in_mover) })
            }
            Need::Clearance(c) => {
                // Walk `p` into the mover along its gradient, from there into the obstacle,
                // and back, closing in on a nearest pair.
                let apart = |a: V3, b: V3| interval::sqrt_up(dot(sub(a, b), sub(a, b)));
                let mut a = sink(self.mover, &pose, p, self.tol.atom, work);
                let mut b = sink(self.obstacle, &self.obstacle_mid, a, self.tol.atom, work);
                for _ in 0..2 {
                    if apart(a, b) < c - self.tol.witness {
                        break;
                    }
                    a = sink(self.mover, &pose, b, self.tol.atom, work);
                    b = sink(self.obstacle, &self.obstacle_mid, a, self.tol.atom, work);
                }
                let gap = apart(a, b);
                if gap >= c - self.tol.witness {
                    return None;
                }
                self.in_mover(a, s, work)?;
                self.in_obstacle(b, work)?;
                Some(Witness { on_mover: a, on_obstacle: b, gap })
            }
        }
    }

    /// Look for a proven block somewhere in the travel range `[s0, s1]`, starting from the
    /// centre of the cell `x`.
    pub(super) fn witness(&self, x: &Aabb, s0: f64, s1: f64, work: &mut Work) -> Option<(Witness, f64)> {
        let p = x.center();
        let mut samples = (0..=WITNESS_SAMPLES).map(|i| s0 + (s1 - s0) * i as f64 / WITNESS_SAMPLES as f64);
        match self.need {
            Need::Contact => {
                // Push `p` into the obstacle, which does not move, and try the travel at
                // which the mover covers it most deeply (using scale-invariant distance).
                let p = sink(self.obstacle, &self.obstacle_mid, p, 2.0 * self.tol.witness, work);
                let mut best: Option<(f64, f64)> = None;
                for s in samples {
                    work.n_evals += 1;
                    let pose = self.frame(I::point(s)).mid_rigid();
                    let g = self.mover.shape.eval_world_grad(p, &pose, self.mover.ctx);
                    let (d, _) = normalized_grad(g);
                    if best.is_none_or(|(_, bd)| d.total_cmp(&bd).is_lt()) {
                        best = Some((s, d));
                    }
                }
                let (s, d) = best?;
                // A mover further off than the cell is wide is some other cell's to find.
                if !(d < x.diag()) {
                    return None;
                }
                Some((self.witness_at(p, s, work)?, s))
            }
            Need::Clearance(_) => samples.find_map(|s| Some((self.witness_at(p, s, work)?, s))),
        }
    }

    /// Walk a block proven at travel `s` back towards `s0`: bisect the travel, searching
    /// again from the last witness at each step, so the points follow the bodies to where
    /// they first meet. Returns the earliest block found, to bisection resolution; an earlier
    /// one it missed is still found by the cells before it.
    pub(super) fn earliest(&self, mut w: Witness, s0: f64, s: f64, work: &mut Work) -> Hit {
        let (mut lo, mut hi) = (s0, s);
        let middle = |w: &Witness| scale(add(w.on_mover, w.on_obstacle), 0.5);
        if let Some(at_start) = self.witness_at(middle(&w), s0, work) {
            (hi, w) = (s0, at_start);
        }
        while hi - lo > self.tol.bisect {
            let mid = lo + 0.5 * (hi - lo);
            if !(lo < mid && mid < hi) {
                break;
            }
            match self.witness_at(middle(&w), mid, work) {
                Some(earlier) => (hi, w) = (mid, earlier),
                None => lo = mid,
            }
        }
        Hit { s: hi, point: middle(&w), gap: w.gap }
    }
}
