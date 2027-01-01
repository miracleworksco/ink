//! Single-frame bounds once the solids overlap: how deep.

use super::bounds::{aabb_face_depth, ball_in_side, clear_by_shift_side, surface_dist_upper};
use super::geom::{tape_for_box, v_add, v_norm, v_scale, v_sub, v_unit};
use super::query::BoxEntry;
use super::side::Side;
use crate::rigid::IntervalRigid;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::eval_interval_in;
use ink_core::interval::I;
use std::collections::BinaryHeap;

const BALL_EVALS: usize = 8192;

fn depth_estimate([f, x, y, z]: [f64; 4]) -> f64 {
    let n = v_norm([x, y, z]);
    if n > 0.0 && n.is_finite() && f.is_finite() { -f / n } else { 0.0 }
}

/// Walk off a face or edge. The proxy only guides the search.
fn compass(p: V3, tol: f64, mut proxy: impl FnMut(V3) -> Option<f64>) -> Option<V3> {
    let dirs: Vec<V3> = (0..27).filter(|&k| k != 13).filter_map(|k| v_unit([(k % 3) as f64 - 1.0, ((k / 3) % 3) as f64 - 1.0, (k / 9) as f64 - 1.0])).collect();
    let (mut at, mut depth) = (p, proxy(p)?);
    let mut step = 0.5 * tol;
    for _ in 0..16 {
        if step < 0.02 * tol {
            break;
        }
        let mut best: Option<(f64, V3)> = None;
        for &u in &dirs {
            let q = v_add(at, v_scale(u, step));
            if let Some(d) = proxy(q)
                && d > best.map_or(depth, |(b, _)| b)
            {
                best = Some((d, q));
            }
        }
        match best {
            Some((d, q)) => (depth, at) = (d, q),
            None => step *= 0.5,
        }
    }
    Some(at)
}

/// Largest radius certified by the supplied ball test within the search budget.
fn inscribed(r_est: f64, tol: f64, fast_draft: bool, mut inside: impl FnMut(f64, usize) -> bool) -> f64 {
    if !(r_est > 0.0 && r_est.is_finite()) {
        return 0.0;
    }
    let (try_evals, step_evals, max_iters, tol_in, rel_stop) =
        if fast_draft { (64usize, 32usize, 5usize, (0.1 * tol).min(0.005), 0.05) } else { (BALL_EVALS, 4096, 10, (tol * 0.05).min(1e-5), 5e-4) };
    let r_try = (r_est - tol_in).max(0.5 * r_est).min(r_est);
    if r_try > 0.0 && inside(r_try, try_evals) {
        return r_try;
    }
    let (mut lo, mut hi) = (0.0, r_try);
    let stop = tol_in.max(rel_stop * r_est);
    for _ in 0..max_iters {
        if hi - lo <= stop {
            break;
        }
        let mid = lo + 0.5 * (hi - lo);
        if !(lo < mid && mid < hi) {
            break;
        }
        if inside(mid, step_evals) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Bounds of `min max(f_A, f_B)` on boxes of one solid's frame.
pub(super) struct Overlap<'q, 'a> {
    /// The frame's solid, and the other.
    pub(super) f: &'q mut Side<'a>,
    pub(super) o: &'q mut Side<'a>,
    /// The frame to the other's.
    pub(super) rel: IntervalRigid,
    pub(super) region: Aabb,
    pub(super) tol: f64,
}

impl Overlap<'_, '_> {
    pub(super) fn ranges(&mut self, lo: V3, hi: V3) -> (I, I) {
        let cell = Aabb::new(lo, hi);
        let vf = {
            let t = tape_for_box(self.f.shape, self.f.oct, &cell);
            self.f.n_evals += 1;
            self.f.work += t.len() as u64;
            eval_interval_in(t, self.f.ctx, cell.to_intervals(), None, &mut self.f.slots)
        };
        let ob = self.rel.apply_aabb(&cell);
        let t = tape_for_box(self.o.shape, self.o.oct, &ob);
        self.o.n_evals += 1;
        self.o.work += t.len() as u64;
        (vf, eval_interval_in(t, self.o.ctx, ob.to_intervals(), None, &mut self.o.slots))
    }

    pub(super) fn work(&self) -> u64 {
        self.f.work + self.o.work
    }

    /// Certified geometric penetration bounds `(d_max, d_in, deepest)` in millimeters:
    /// `d_in` is a certified inscribed-ball radius at `deepest` (`B(deepest, d_in) ⊂ A ∩ B`),
    /// and `d_max` is a certified upper bound on the geometric depth of every point in `region`.
    /// 100% scale-invariant under positive rescaling of either field.
    pub(super) fn depth_geom(&mut self, start: V3, budget: u64, fast_draft: bool) -> (f64, f64, V3) {
        let limit = self.work() + budget;
        let mut deepest = self.deepen_geom(start);
        let center_world = self.f.pose.apply_point(self.region.center());
        if self.f.range_at(center_world).hi < 0.0 && self.o.range_at(center_world).hi < 0.0 {
            let dc = self.deepen_geom(center_world);
            if self.surf_dist_est(dc) > self.surf_dist_est(deepest) {
                deepest = dc;
            }
        }
        let r_est = self.surf_dist_est(deepest);
        let mut d_in = self.certify_inscribed(deepest, r_est, fast_draft);

        let cell_cap = |lo: V3, hi: V3, f_aabb: &Aabb, o_aabb: &Aabb, rel: &IntervalRigid| -> f64 {
            let ob = rel.apply_aabb(&Aabb::new(lo, hi));
            aabb_face_depth(lo, hi, f_aabb).min(aabb_face_depth(ob.lo, ob.hi, o_aabb))
        };
        let f_aabb = self.f.shape.local_aabb;
        let o_aabb = self.o.shape.local_aabb;
        let root_cap = cell_cap(self.region.lo, self.region.hi, &f_aabb, &o_aabb, &self.rel);
        // In `Draft` mode, once a certified interior ball deeper than `tol` is proven, the depth
        // needs no tighter bound (the overlap's volume decides the verdict, not its depth), and
        // `root_cap` gives a sound upper bound without branch-and-bound.
        if fast_draft && d_in >= self.tol {
            return (root_cap.max(d_in), d_in, deepest);
        }
        let mut heap: BinaryHeap<BoxEntry> = BinaryHeap::new();
        heap.push(BoxEntry { key: root_cap, lo: self.region.lo, hi: self.region.hi });
        let mut certified_cap = d_in;
        let mut recertifies = 0usize;

        while let Some(e) = heap.pop() {
            let target = d_in + self.tol;
            if e.key <= target || self.work() > limit {
                return (e.key.max(certified_cap).max(d_in), d_in, deepest);
            }
            let (vf, vo) = self.ranges(e.lo, e.hi);
            if vf.lo > 0.0 || vo.lo > 0.0 {
                continue;
            }
            if recertifies < 4 {
                let c_world = self.f.pose.apply_point(Aabb::new(e.lo, e.hi).center());
                if self.f.range_at(c_world).hi < 0.0 && self.o.range_at(c_world).hi < 0.0 {
                    let est = self.surf_dist_est(c_world);
                    if est > d_in + self.tol {
                        recertifies += 1;
                        let cand = self.certify_inscribed(c_world, est, fast_draft);
                        if cand > d_in {
                            d_in = cand;
                            deepest = c_world;
                            certified_cap = certified_cap.max(d_in);
                            if e.key <= d_in + self.tol {
                                continue;
                            }
                        }
                    }
                }
            }
            let target = d_in + self.tol;
            let min_ext = (0..3).map(|k| e.hi[k] - e.lo[k]).fold(f64::INFINITY, f64::min);
            if e.key <= 4.0 * target || min_ext <= 4.0 * target {
                let ob = self.rel.apply_aabb(&Aabb::new(e.lo, e.hi));
                if clear_by_shift_side(self.f, e.lo, e.hi, vf.hi, target) || clear_by_shift_side(self.o, ob.lo, ob.hi, vo.hi, target) {
                    certified_cap = certified_cap.max(target);
                    continue;
                }
            }
            let axis = (0..3)
                .filter(|&k| {
                    let mid = e.lo[k] + 0.5 * (e.hi[k] - e.lo[k]);
                    e.lo[k] < mid && mid < e.hi[k] && (e.hi[k] - e.lo[k]) > 0.25 * self.tol
                })
                .max_by(|&i, &j| (e.hi[i] - e.lo[i]).total_cmp(&(e.hi[j] - e.lo[j])));
            let Some(axis) = axis else {
                return (e.key.max(certified_cap).max(d_in), d_in, deepest);
            };
            let mid = e.lo[axis] + 0.5 * (e.hi[axis] - e.lo[axis]);
            for side in 0..2 {
                let (mut l, mut h) = (e.lo, e.hi);
                if side == 0 {
                    h[axis] = mid;
                } else {
                    l[axis] = mid;
                }
                let cap = cell_cap(l, h, &f_aabb, &o_aabb, &self.rel).min(e.key);
                if cap <= target {
                    certified_cap = certified_cap.max(cap);
                } else {
                    heap.push(BoxEntry { key: cap, lo: l, hi: h });
                }
            }
        }
        (certified_cap.max(d_in), d_in, deepest)
    }

    /// Scale-invariant interior deepening along normalized gradients.
    pub(super) fn deepen_geom(&mut self, mut p: V3) -> V3 {
        let mut best_est = self.surf_dist_est(p);
        let mut escaped = false;
        for _ in 0..10 {
            let gf = self.f.grad(p);
            let go = self.o.grad(p);
            let nf = v_norm([gf[1], gf[2], gf[3]]);
            let no = v_norm([go[1], go[2], go[3]]);
            let df = if nf > 0.0 && nf.is_finite() { gf[0] / nf } else { f64::NEG_INFINITY };
            let do_ = if no > 0.0 && no.is_finite() { go[0] / no } else { f64::NEG_INFINITY };
            let (d, u) = if df > do_ { (df, v_unit([gf[1], gf[2], gf[3]])) } else { (do_, v_unit([go[1], go[2], go[3]])) };
            let mut moved = false;
            if let Some(u) = u
                && d.is_finite()
                && d < 0.0
            {
                let mut step = 0.5 * (-d).max(0.5 * self.tol).min(best_est.max(self.tol));
                for _ in 0..5 {
                    let q = v_sub(p, v_scale(u, step));
                    if self.f.range_at(q).hi < 0.0 && self.o.range_at(q).hi < 0.0 {
                        let est = self.surf_dist_est(q);
                        if est > best_est + 1e-7 * best_est.max(self.tol) {
                            p = q;
                            best_est = est;
                            moved = true;
                            break;
                        }
                    }
                    step *= 0.4;
                }
            }
            if !moved {
                // Stalled shallower than the tolerance: most likely on an edge or corner, where
                // stepping along one face's normal keeps the point on another face. Once a call.
                match (!escaped && best_est < self.tol).then(|| self.escape_edge(p, best_est)).flatten() {
                    Some((q, est)) => (p, best_est, escaped) = (q, est, true),
                    None => break,
                }
            }
        }
        p
    }

    /// `min(-f/|∇f|, -o/|∇o|)` at `q`, a cheap estimate of how deep inside both it is, when `q`
    /// is proven inside both.
    fn depth_proxy(&mut self, q: V3) -> Option<f64> {
        if !(self.f.range_at(q).hi < 0.0 && self.o.range_at(q).hi < 0.0) {
            return None;
        }
        Some(depth_estimate(self.f.grad(q)).min(depth_estimate(self.o.grad(q))))
    }

    /// A deeper point than `p` (and its `surf_dist_est`), found by a compass search over the 26
    /// lattice directions: off a corner where one solid's face meets another's (an insert's end
    /// face against a panel, a seed the kernel left on the overlap's edge), which a gradient
    /// step cannot leave. Only a candidate: callers certify any depth they report.
    fn escape_edge(&mut self, p: V3, best_est: f64) -> Option<(V3, f64)> {
        let at = compass(p, self.tol, |q| self.depth_proxy(q))?;
        let est = self.surf_dist_est(at);
        (est > best_est + 1e-7 * best_est.max(self.tol)).then_some((at, est))
    }

    /// Geometric upper bound estimate of `min(dist(p, ∂F), dist(p, ∂O))` from an interior point `p`.
    pub(super) fn surf_dist_est(&mut self, p: V3) -> f64 {
        let df = surface_dist_upper(self.f, p);
        let do_ = surface_dist_upper(self.o, p);
        df.min(do_)
    }

    /// Certify an inscribed ball radius `d_in <= r_est` with `B(p, d_in) ⊂ F ∩ O`.
    pub(super) fn certify_inscribed(&mut self, p: V3, r_est: f64, fast_draft: bool) -> f64 {
        let pf = self.f.pose.inv_apply_point(p);
        let po = self.o.pose.inv_apply_point(p);
        inscribed(r_est, self.tol, fast_draft, |r, budget| ball_in_side(self.f, pf, r, budget) && ball_in_side(self.o, po, r, budget))
    }
}
