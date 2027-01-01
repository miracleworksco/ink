//! Local search for a closest pair or an overlap witness, and the separation loop.

use super::geom::{clamp_to, dist3, slack, tape_for_box, v_add, v_dot, v_norm, v_scale, v_sub, v_unit};
use super::query::{PairEntry, Query, Separation};
use super::{EMPTY, GRAD_COST};
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::eval_interval_grad;
use std::collections::BinaryHeap;

impl<'a> Query<'a> {
    /// World points of the two boxes nearest each other (approximately), and whether the
    /// first lies in both boxes.
    fn pair_seed(&self, ia: u32, ib: u32) -> (V3, V3, bool) {
        let (a, b) = (&self.a.cells[ia as usize], &self.b.cells[ib as usize]);
        let qa = clamp_to(self.ba.point(b.centre()), a.lo, a.hi);
        let image = self.ab.point(qa);
        let qb = clamp_to(image, b.lo, b.hi);
        let both = (0..3).all(|k| (image[k] - qb[k]).abs() <= 1e-12 * (1.0 + image[k].abs()));
        (self.a.pose.apply_point(qa), self.b.pose.apply_point(qb), both)
    }

    fn reach(&self) -> f64 {
        self.max_dist.min(self.ub)
    }

    /// Records a pair of points as the witness if both are proven in their solids and closer.
    fn offer_pair(&mut self, pa: V3, pb: V3) {
        if !(dist3(pa, pb) < self.ub) {
            return;
        }
        let (Some(qa), Some(qb)) = (self.a.settle_inside(pa), self.b.settle_inside(pb)) else { return };
        let d = dist3(qa, qb);
        let d = d * (1.0 + 8.0 * f64::EPSILON) + f64::MIN_POSITIVE;
        if d < self.ub {
            (self.ub, self.wa, self.wb) = (d, qa, qb);
            self.one_sided = self.reach_is_straight();
        }
    }

    /// Whether one box's surroundings can be tested against the other's field out to the
    /// bound sought: that test is only as tight as the field is straight over that reach,
    /// which is measured here about the witness. Two shafts a hair apart pass; two spheres
    /// a fifth of a millimetre apart, proven to a hundredth, do not, and need both boxes'
    /// half-spaces instead.
    fn reach_is_straight(&mut self) -> bool {
        let want = (self.ub - self.tol).min(self.max_dist);
        if !(want > 0.0 && want.is_finite()) {
            return true;
        }
        let mut stray = 0.0f64;
        for (side, w) in [(&mut self.a, self.wa), (&mut self.b, self.wb)] {
            let q = side.pose.inv_apply_point(w);
            let region = Aabb::new(q.map(|c| c - want), q.map(|c| c + want));
            let tape = tape_for_box(side.shape, side.oct, &region);
            let g = eval_interval_grad(tape, side.ctx, region.to_intervals());
            side.n_evals += 1;
            side.work += GRAD_COST * tape.len() as u64;
            stray = stray.max((0..3).map(|k| if g.d[k].is_finite() { 0.5 * (g.d[k].hi - g.d[k].lo) * want } else { f64::INFINITY }).sum());
        }
        stray <= 0.25 * self.tol
    }

    /// Proves `p` strictly inside both solids, then walks it toward the deepest point.
    fn offer_overlap(&mut self, p: V3) -> bool {
        let phi = self.a.range_at(p).hi.max(self.b.range_at(p).hi);
        if !(phi < 0.0) {
            return false;
        }
        if self.pen.is_none_or(|(_, best)| phi < best) {
            self.pen = Some((p, phi));
        }
        let q = self.deepen(p);
        let phi_q = self.a.range_at(q).hi.max(self.b.range_at(q).hi);
        if self.pen.is_none_or(|(_, best)| phi_q < best) {
            self.pen = Some((q, phi_q));
        }
        true
    }

    /// Descends `max(f_A, f_B)` from a point: along the larger field's gradient until the two
    /// are equal, then along their gradients' sum.
    fn deepen(&mut self, mut p: V3) -> V3 {
        let phi_at = |q: &mut Self, x: V3| q.a.value(x).max(q.b.value(x));
        let mut phi = phi_at(self, p);
        let mut step = (-phi).max(self.tol);
        for _ in 0..48 {
            let (ga, gb) = (self.a.grad(p), self.b.grad(p));
            let (na, nb) = (v_norm([ga[1], ga[2], ga[3]]), v_norm([gb[1], gb[2], gb[3]]));
            if !(na > 0.0 && nb > 0.0 && na.is_finite() && nb.is_finite()) {
                break;
            }
            let (ua, ub) = (v_scale([ga[1], ga[2], ga[3]], 1.0 / na), v_scale([gb[1], gb[2], gb[3]], 1.0 / nb));
            let gapf = ga[0] - gb[0];
            let dir = if gapf.abs() > 0.05 * step.max(1e-12) {
                let (u, n) = if gapf > 0.0 { (ua, na) } else { (ub, nb) };
                let len = (0.5 * gapf.abs() / n).min(step);
                Some(v_scale(u, -len))
            } else {
                v_unit(v_add(ua, ub)).filter(|_| v_norm(v_add(ua, ub)) > 1e-6).map(|u| v_scale(u, -step))
            };
            let Some(dir) = dir else { break };
            let q = v_add(p, dir);
            let phi_q = phi_at(self, q);
            if phi_q < phi {
                (p, phi) = (q, phi_q);
                step *= 1.5;
            } else {
                step *= 0.5;
                if step < 1e-3 * self.tol {
                    break;
                }
            }
        }
        p
    }

    /// Moves `p`, on a surface, along it toward `x`.
    fn slide(&mut self, on_a: bool, p: V3, x: V3, tol: f64) -> V3 {
        let side = if on_a { &mut self.a } else { &mut self.b };
        let g = side.grad(p);
        let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
        if !(n2 > 1e-24 && n2.is_finite()) {
            return p;
        }
        let v = v_sub(x, p);
        let along = (v[0] * g[1] + v[1] * g[2] + v[2] * g[3]) / n2;
        let across = [v[0] - along * g[1], v[1] - along * g[2], v[2] - along * g[3]];
        let d0 = v_norm(v);
        if v_norm(across) <= 1e-9 * d0 + 1e-13 {
            return p;
        }
        let mut alpha = 1.0;
        let mut landed = None;
        for _ in 0..5 {
            if let Some(c) = side.project(v_add(p, v_scale(across, alpha)), tol) {
                if dist3(c, x) < d0 {
                    return c;
                }
                landed = Some(c);
            }
            alpha *= 0.5;
        }
        // On an edge, the tangent of the face the gradient was taken on leaves the surface
        // and the step lands back on the face beside it: move along the edge the two share.
        let Some(c) = landed else { return p };
        let h = side.grad(c);
        let (n1, n2) = ([g[1], g[2], g[3]], [h[1], h[2], h[3]]);
        let edge = [n1[1] * n2[2] - n1[2] * n2[1], n1[2] * n2[0] - n1[0] * n2[2], n1[0] * n2[1] - n1[1] * n2[0]];
        let Some(edge) = v_unit(edge).filter(|_| v_norm(edge) > 1e-6 * v_norm(n1) * v_norm(n2)) else { return p };
        let step = v_scale(edge, v_dot(v, edge));
        let mut alpha = 1.0;
        for _ in 0..5 {
            if let Some(c) = side.project(v_add(p, v_scale(step, alpha)), tol)
                && dist3(c, x) < d0
            {
                return c;
            }
            alpha *= 0.5;
        }
        p
    }

    /// Alternating projection with sliding from two seeds: a closer witness pair, or an
    /// overlap witness where one surface point lies inside the other solid.
    pub(super) fn local_search(&mut self, seed_a: V3, seed_b: V3, jitter: f64) {
        // Newton's steps square their error: a tight tolerance costs a step, and a loose one
        // leaves the witnesses off their surfaces by as much.
        let ptol = 1e-9;
        // A seed where a gradient vanishes (a cylinder's axis) projects nowhere: nudge it.
        const NUDGES: [V3; 4] = [[0.0, 0.0, 0.0], [0.61, 0.37, 0.70], [-0.42, 0.83, -0.36], [0.55, -0.71, -0.44]];
        let mut start = None;
        for nudge in NUDGES {
            let (sa, sb) = (v_add(seed_a, v_scale(nudge, 0.35 * jitter)), v_add(seed_b, v_scale(nudge, 0.35 * jitter)));
            let (in_a, in_b) = (self.a.clamp_in(sb), self.a.clamp_in(sa));
            let Some(pa) = self.a.project(in_a, ptol).or_else(|| self.a.project(in_b, ptol)) else { continue };
            let (to_a, to_b) = (self.b.clamp_in(pa), self.b.clamp_in(sb));
            if let Some(pb) = self.b.project(to_a, ptol).or_else(|| self.b.project(to_b, ptol)) {
                start = Some((pa, pb));
                break;
            }
        }
        let Some((mut pa, mut pb)) = start else { return };
        let mut d = dist3(pa, pb);
        let mut last: Option<f64> = None;
        let limit = self.a.work + self.b.work + self.budget.work / 8;
        for _ in 0..60 {
            if self.probe_overlap(pa, pb) {
                return;
            }
            if self.a.work + self.b.work > limit {
                break;
            }
            let na = self.slide(true, pa, pb, ptol);
            let nb = self.slide(false, pb, na, ptol);
            let nd = dist3(na, nb);
            if !(nd < d) {
                break;
            }
            let gain = d - nd;
            // Steps shrinking by a steady ratio are a geometric series (two nearly conforming
            // surfaces close in slowly): the distance gains shrink by the ratio squared.
            // Jump to the series' sum, and stop once what is left of it is negligible.
            let mut left = if gain <= 1e-12 { 0.0 } else { f64::INFINITY };
            if let Some(gain_prev) = last
                && gain < gain_prev
            {
                left = gain * gain / (gain_prev - gain);
                let ratio = (gain / gain_prev).sqrt();
                let k = (ratio / (1.0 - ratio)).min(400.0);
                let ja = (ratio > 0.3).then(|| self.a.project(v_add(na, v_scale(v_sub(na, pa), k)), ptol)).flatten();
                let jb = ja.and_then(|ja| self.b.project(v_add(nb, v_scale(v_sub(nb, pb), k)), ptol).map(|jb| (ja, jb)));
                if let Some((ja, jb)) = jb
                    && dist3(ja, jb) < nd
                {
                    last = None;
                    (pa, pb, d) = (ja, jb, dist3(ja, jb));
                    continue;
                }
            }
            last = Some(gain);
            (pa, pb, d) = (na, nb, nd);
            // A step stalled at an edge looks like the series' end: only a small gain is one.
            if left <= 1e-5 * self.tol && gain <= 1e-4 * self.tol {
                break;
            }
        }
        if !self.probe_overlap(pa, pb) {
            self.offer_pair(pa, pb);
        }
    }

    /// A surface point of one solid inside the other: step into the first and prove it.
    fn probe_overlap(&mut self, pa: V3, pb: V3) -> bool {
        for (on_a, p) in [(true, pa), (false, pb)] {
            let f_other = if on_a { self.b.value(p) } else { self.a.value(p) };
            if !(f_other < -slack(v_norm(p))) {
                continue;
            }
            let g = if on_a { self.a.grad(p) } else { self.b.grad(p) };
            let Some(u) = v_unit([g[1], g[2], g[3]]) else { continue };
            let mut eps = 0.25 * -f_other;
            for _ in 0..4 {
                if self.offer_overlap(v_sub(p, v_scale(u, eps))) {
                    return true;
                }
                eps *= 0.125;
            }
        }
        false
    }

    /// Settles for a proven bound. Below 0 it leaves room for an overlap shallower than the
    /// tolerance, which the boxes will not resolve: one is sought by descent from the contact
    /// witness and from the boxes still unresolved, where a press fit lighter than the
    /// tolerance shows itself.
    fn settle(&mut self, lb: f64, heap: &BinaryHeap<PairEntry>, last: PairEntry) -> Separation {
        // The bound may be tight and the witness not: the closest boxes say where to look.
        if self.ub - lb > self.tol {
            let mut near: Vec<PairEntry> = heap.iter().copied().collect();
            near.sort_by(|x, y| x.key.total_cmp(&y.key));
            for e in std::iter::once(last).chain(near.into_iter().take(3)) {
                let (sa, sb, _) = self.pair_seed(e.a, e.b);
                let jitter = v_norm(self.a.cells[e.a as usize].half()).min(v_norm(self.b.cells[e.b as usize].half()));
                self.local_search(sa, sb, jitter);
                if self.pen.is_some() {
                    return Separation::Penetrating;
                }
                if self.ub - lb <= self.tol {
                    break;
                }
            }
        }
        let mut lb = lb.min(self.ub);
        if lb < 0.0 {
            let open: Vec<PairEntry> = std::iter::once(last).chain(heap.iter().copied().filter(|e| e.key <= 0.0)).take(8).collect();
            let seeds = self
                .ub
                .is_finite()
                .then(|| std::array::from_fn(|k| 0.5 * (self.wa[k] + self.wb[k])))
                .into_iter()
                .chain(open.iter().map(|e| self.pair_seed(e.a, e.b).0))
                .collect::<Vec<V3>>();
            for p in seeds {
                let q = self.deepen(p);
                if self.offer_overlap(q) {
                    return Separation::Penetrating;
                }
            }
            // Final zero-overhead certification pass on the remaining negative open pairs:
            // if every remaining open cell clears at `d = 0` (disjoint) or via spatial shift
            // `<= self.tol` (flush contact), tighten the proven lower bound accordingly.
            let neg: Vec<PairEntry> = std::iter::once(last).chain(heap.iter().copied()).filter(|e| e.key < 0.0).collect();
            if neg.len() <= 512 {
                let mut tightened = self.ub.min(0.0);
                for e in neg {
                    let (ia, ib) = (e.a as usize, e.b as usize);
                    let cell_lb = if self.clear_by(ia, ib, 0.0) {
                        0.0
                    } else if self.clear_one_way_shifted(true, ia, ib, self.tol) || self.clear_one_way_shifted(false, ia, ib, self.tol) {
                        -self.tol
                    } else {
                        e.key
                    };
                    tightened = tightened.min(cell_lb);
                    if tightened <= lb {
                        break;
                    }
                }
                lb = lb.max(tightened).min(self.ub);
            }
        }
        Separation::Bounded(lb)
    }

    /// Best-first search over pairs of boxes, one from each cover. No witness is sought until
    /// a pair survives a few splits: most pairs whose bounds overlap are far apart, and the
    /// boxes alone prove it.
    pub(super) fn separate(&mut self) -> Separation {
        let mut heap: BinaryHeap<PairEntry> = BinaryHeap::new();
        let mut far = f64::INFINITY;
        let (key, hint) = self.pair_key(0, 0, self.reach(), f64::NEG_INFINITY);
        if key == f64::INFINITY {
            return Separation::Far(f64::INFINITY);
        }
        heap.push(PairEntry { key, hint, a: 0, b: 0 });
        let mut pops = 0usize;
        while let Some(e) = heap.pop() {
            if e.key > self.reach() {
                return self.closed(e.key.min(far));
            }
            if e.key >= self.ub - self.tol {
                return self.settle(e.key, &heap, e);
            }
            pops += 1;
            let spent = pops > self.budget.pops || self.a.work + self.b.work > self.budget.work;
            let (sa, sb, both) = self.pair_seed(e.a, e.b);
            let jitter = v_norm(self.a.cells[e.a as usize].half()).min(v_norm(self.b.cells[e.b as usize].half()));
            if e.key <= 0.0 && both && self.offer_overlap(sa) {
                return Separation::Penetrating;
            }
            // At each doubling, from ever finer boxes; at once where nothing bounds the reach.
            let due = (pops >= 4 && pops.is_power_of_two()) || (self.ub.is_infinite() && (spent || (!self.max_dist.is_finite() && pops < 4)));
            if due {
                self.local_search(sa, sb, jitter);
                if self.pen.is_some() {
                    return Separation::Penetrating;
                }
                if e.key >= self.ub - self.tol {
                    return self.settle(e.key, &heap, e);
                }
            }
            if spent {
                return self.settle(e.key, &heap, e);
            }
            // Which box to split. One whose long tape the octree has already narrowed below
            // it, first: that costs nothing. Else the tighter of the two: a pair is settled
            // by testing one box's surroundings against the other's field, which needs that
            // one box small and the other not at all, so the cover nearer to settling is
            // refined and the other left coarse. A box whose half-spaces are exact gains
            // nothing from a split.
            let (ia, ib) = (e.a as usize, e.b as usize);
            let (free_a, free_b) = (self.a.splits_free(ia), self.b.splits_free(ib));
            let (loose_a, loose_b) = (self.a.cells[ia].loose(), self.b.cells[ib].loose());
            let tighter_a = if loose_a > 0.0 && loose_b > 0.0 { loose_a <= loose_b } else { loose_a > 0.0 };
            // Where that test cannot reach (see `reach_is_straight`), only both boxes'
            // half-spaces can tell the two apart, and the looser box is the one to split.
            let one_sided = self.one_sided || loose_a.min(loose_b) <= 0.0;
            let a_first = if free_a != free_b { free_a } else { tighter_a == one_sided };
            let split_a = if a_first {
                if self.a.expand(ia) {
                    Some(true)
                } else if self.b.expand(ib) {
                    Some(false)
                } else {
                    None
                }
            } else if self.b.expand(ib) {
                Some(false)
            } else if self.a.expand(ia) {
                Some(true)
            } else {
                None
            };
            if self.a.cells[ia].state == EMPTY || self.b.cells[ib].state == EMPTY {
                continue;
            }
            let Some(split_a) = split_a else {
                // Neither box can be split: the smallest bound left is this one.
                if self.ub.is_infinite() && !due {
                    self.local_search(sa, sb, jitter);
                    if self.pen.is_some() {
                        return Separation::Penetrating;
                    }
                }
                return self.settle(e.key, &heap, e);
            };
            let side_cell = if split_a { &self.a.cells[ia] } else { &self.b.cells[ib] };
            let (first, n) = (side_cell.first, side_cell.n as u32);
            let reach = self.reach();
            for c in first..first + n {
                let (ca, cb) = if split_a { (c, e.b) } else { (e.a, c) };
                let (raw_key, hint) = self.pair_key(ca, cb, reach, e.key);
                let key = raw_key.max(e.key);
                if key == f64::INFINITY {
                    continue;
                }
                if key > reach {
                    far = far.min(key);
                } else {
                    heap.push(PairEntry { key, hint: hint.max(key), a: ca, b: cb });
                }
            }
        }
        self.closed(far)
    }

    /// Every pair left is farther than the reach: than the witness, or than `max_dist`.
    fn closed(&self, lb: f64) -> Separation {
        if self.ub <= self.max_dist { Separation::Bounded(lb.min(self.ub)) } else { Separation::Far(lb) }
    }
}
