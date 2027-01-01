//! The dual-tree branch-and-bound state and the lower bound of one pair of boxes.

use super::bounds::{aabb_face_depth, clear_by_shift_side, first_order_positive_in};
use super::geom::{Rel, box_gap, clip_box, clip_part, slack, support_of, tape_for_box, v_dot, v_norm, v_scale, v_sub, v_unit};
use super::side::{Half, Side};
use super::{Budget, EMPTY, PAIR_COST};
use crate::types::Aabb;
use ink_core::V3;
use ink_core::interval::{I, add_dir, mul_up, sqrt_up};
use std::cmp::Ordering;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) struct PairEntry {
    /// Certified lower bound on signed clearance.
    pub(super) key: f64,
    /// Scale-invariant tie-breaker (more negative = deeper suspected overlap, popped first).
    pub(super) hint: f64,
    pub(super) a: u32,
    pub(super) b: u32,
}
impl PartialEq for PairEntry {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for PairEntry {}
impl PartialOrd for PairEntry {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for PairEntry {
    /// Smallest certified key first, breaking ties by most negative hint.
    fn cmp(&self, o: &Self) -> Ordering {
        o.key.total_cmp(&self.key).then_with(|| o.hint.total_cmp(&self.hint)).then_with(|| (o.a, o.b).cmp(&(self.a, self.b)))
    }
}

#[derive(Clone, Copy)]
pub(super) struct BoxEntry {
    pub(super) key: f64,
    pub(super) lo: V3,
    pub(super) hi: V3,
}
impl PartialEq for BoxEntry {
    fn eq(&self, o: &Self) -> bool {
        self.key.to_bits() == o.key.to_bits()
    }
}
impl Eq for BoxEntry {}
impl PartialOrd for BoxEntry {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for BoxEntry {
    fn cmp(&self, o: &Self) -> Ordering {
        self.key.total_cmp(&o.key)
    }
}

pub(super) struct Query<'a> {
    pub(super) a: Side<'a>,
    pub(super) b: Side<'a>,
    /// B's frame to A's, and back.
    pub(super) ba: Rel,
    pub(super) ab: Rel,
    pub(super) tol: f64,
    pub(super) max_dist: f64,
    pub(super) budget: Budget,
    /// Proven: `wa` is in A, `wb` in B, `ub` at least their distance.
    pub(super) ub: f64,
    pub(super) wa: V3,
    pub(super) wb: V3,
    /// A point proven strictly inside both, and the proven upper bound of `max(f_A, f_B)` there.
    pub(super) pen: Option<(V3, f64)>,
    /// Whether a pair is to be settled from one box alone (see `separate`).
    pub(super) one_sided: bool,
}

pub(super) enum Separation {
    /// Proven at least this far apart, with no closer witness within reach.
    Far(f64),
    /// Proven lower bound; `ub` holds the witness.
    Bounded(f64),
    Penetrating,
}

impl<'a> Query<'a> {
    /// Lower bound on the signed clearance of the two boxes' contents plus a tie-breaking
    /// priority hint; `+inf` where one box holds none of its solid.
    pub(super) fn pair_key(&mut self, ia: u32, ib: u32, reach: f64, parent_key: f64) -> (f64, f64) {
        let (ia, ib) = (ia as usize, ib as usize);
        self.a.work += PAIR_COST;
        let geometry = |q: &Self| {
            let (a, b) = (&q.a.cells[ia], &q.b.cells[ib]);
            let (ca, ha, cb, hb) = (a.centre(), a.half(), b.centre(), b.half());
            let (cba, hba) = q.ba.enclose(cb, hb);
            let (cab, hab) = q.ab.enclose(ca, ha);
            (ca, ha, cb, hb, cba, hba, cab, hab)
        };
        let gap_of = |(ca, ha, cb, hb, cba, hba, cab, hab): (V3, V3, V3, V3, V3, V3, V3, V3)| {
            let (gap_a, dir_a) = box_gap(ca, ha, cba, hba);
            let (gap_b, _) = box_gap(cb, hb, cab, hab);
            let scale = (0..3).fold(0.0f64, |m, k| m.max(ca[k].abs() + ha[k]).max(cb[k].abs() + hb[k]).max(cba[k].abs() + hba[k]).max(cab[k].abs() + hab[k]));
            ((gap_a.max(gap_b) - slack(scale)).max(0.0), gap_a, dir_a, scale)
        };
        let gap0 = gap_of(geometry(self)).0;
        if gap0.is_finite() && gap0 > reach {
            return (gap0, gap0);
        }
        // The partials can shrink either box.
        self.a.ensure_lin(ia);
        self.b.ensure_lin(ib);
        let (a, b) = (&self.a.cells[ia], &self.b.cells[ib]);
        if a.state == EMPTY || b.state == EMPTY {
            return (f64::INFINITY, f64::INFINITY);
        }
        let geo = geometry(self);
        let (ca, ha, cb, hb, cba, hba, cab, hab) = geo;
        let (gap0, gap_a, dir_a, scale) = gap_of(geo);
        let (halves_a, halves_b) = (self.a.halves_of(ia), self.b.halves_of(ib));
        let centres = v_sub(cba, ca);
        if gap0.is_finite() && gap0 > reach {
            return (gap0, gap0);
        }
        // Along each half-space's normal, and the way the boxes are apart.
        let mut sep = f64::NEG_INFINITY;
        let dirs = halves_a.iter().filter_map(|x| v_unit(x.g)).chain(halves_b.iter().filter_map(|x| v_unit(self.ba.vec(x.g))).map(|n| v_scale(n, -1.0))).chain(if gap_a > 0.0 {
            v_unit(dir_a)
        } else {
            v_unit(centres)
        });
        for n in dirs {
            let nb = self.ba.vec_inv(n);
            let d = v_dot(n, centres);
            let sa = support_of(n, ha, halves_a);
            let sb = support_of(v_scale(nb, -1.0), hb, halves_b);
            let cand = d - sa - sb;
            if d.is_finite() && sa.is_finite() && sb.is_finite() && cand.is_finite() {
                sep = sep.max(cand);
            }
        }
        // Above 0 the two are proven that far apart; at 0 nothing is proven.
        let apart = if sep.is_finite() && scale.is_finite() { gap0.max(sep - slack(scale)) } else { gap0 };
        // The bound sought: enough to settle the pair against the witness, or to put it
        // beyond reach.
        let want = (self.ub - self.tol).min(self.max_dist + slack(self.max_dist));
        if apart > 0.0 && apart >= want {
            return (apart, apart);
        }
        if want > 0.0 && want.is_finite() {
            if self.clear_by(ia, ib, want) {
                return (want, want);
            }
            // Promote negative-key cells to `0.0` once when disjoint, so tight curved bores
            // prove non-overlap around the whole circumference before refining toward `want`.
            if apart == 0.0 && parent_key < 0.0 && want > 0.25 * self.tol && want <= 3.0 * self.tol && self.clear_by(ia, ib, 0.0) {
                return (0.0, 0.0);
            }
        } else if apart == 0.0 && self.ub <= self.tol && (self.clear_one_way_shifted(true, ia, ib, self.tol) || self.clear_one_way_shifted(false, ia, ib, self.tol)) {
            return (-self.tol, -self.tol);
        }
        if apart > 0.0 {
            return (apart, apart);
        }
        let (a, b) = (&self.a.cells[ia], &self.b.cells[ib]);
        let (halves_a, halves_b) = (self.a.halves_of(ia), self.b.halves_of(ib));
        // Scale-invariant first-order disjointness: each half-space bounds f >= base + g.(p-c).
        // Normalizing by ||g|| > 0 preserves the sign of f and lets a convex combination
        // mu * (f_A/||g_A||) + (1-mu) * (f_B/||g_B||) > 0 prove the boxes share no common solid point.
        let mut best_lin = f64::NEG_INFINITY;
        for x in halves_a {
            let nx = v_norm(x.g);
            if !(nx > 0.0 && nx.is_finite()) {
                continue;
            }
            let (xb, xg) = (x.base / nx, v_scale(x.g, 1.0 / nx));
            let gab = self.ba.vec_inv(xg);
            let alpha = xb + v_dot(gab, v_sub(cb, cab));
            for y in halves_b {
                let ny = v_norm(y.g);
                if !(ny > 0.0 && ny.is_finite()) {
                    continue;
                }
                let (yb, yg) = (y.base / ny, v_scale(y.g, 1.0 / ny));
                let gba = self.ba.vec(yg);
                let diff = v_sub(gba, xg);
                let den = v_dot(diff, diff);
                let mu = if den > 0.0 { (v_dot(gba, diff) / den).clamp(0.0, 1.0) } else { 0.5 };
                let beta = yb + v_dot(gba, v_sub(ca, cba));
                let r1 = mu * xb + (1.0 - mu) * beta - (0..3).map(|i| (mu * xg[i] + (1.0 - mu) * gba[i]).abs() * ha[i]).sum::<f64>();
                let r2 = mu * alpha + (1.0 - mu) * yb - (0..3).map(|i| (mu * gab[i] + (1.0 - mu) * yg[i]).abs() * hb[i]).sum::<f64>();
                let sl = slack(scale + xb.abs() + yb.abs());
                let best_r = match (r1.is_finite(), r2.is_finite()) {
                    (true, true) => r1.max(r2),
                    (true, false) => r1,
                    (false, true) => r2,
                    (false, false) => continue,
                };
                if !sl.is_finite() {
                    continue;
                }
                let val = best_r - sl;
                if val.is_finite() && val > 0.0 {
                    return (0.0, 0.0);
                }
                if val.is_finite() {
                    best_lin = best_lin.max(val);
                }
            }
        }
        // No distance is proven: check whether the boxes' common region holds any point of both
        // solids, and bound the maximum possible geometric penetration depth in millimeters
        // (scale-invariant under positive rescaling of either field).
        let s = slack(scale);
        let in_a: Vec<(V3, f64)> = halves_b.iter().map(|y| (self.ba.vec(y.g), y.tau)).collect();
        let in_b: Vec<(V3, f64)> = halves_a.iter().map(|x| (self.ba.vec_inv(x.g), x.tau)).collect();
        let (Some(part_a), Some(part_b)) = (clip_part(a, cba, hba, &in_a, s), clip_part(b, cab, hab, &in_b, s)) else { return (0.0, 0.0) };
        let (box_a_lo, box_a_hi) = part_a.unwrap_or((a.lo, a.hi));
        let (box_b_lo, box_b_hi) = part_b.unwrap_or((b.lo, b.hi));
        let (tape_a, tape_b, f_a, f_b) = (Arc::clone(&a.tape), Arc::clone(&b.tape), a.f_lo, b.f_lo);
        let va = part_a.map_or(I::new(f_a, a.f_hi), |(lo, hi)| {
            let v = self.a.eval_box(&tape_a, lo, hi);
            I::new(v.lo.max(f_a), v.hi)
        });
        let vb = part_b.map_or(I::new(f_b, b.f_hi), |(lo, hi)| {
            let v = self.b.eval_box(&tape_b, lo, hi);
            I::new(v.lo.max(f_b), v.hi)
        });
        if va.lo > 0.0 || vb.lo > 0.0 {
            return (0.0, 0.0);
        }
        let d_aabb = aabb_face_depth(box_a_lo, box_a_hi, &self.a.shape.local_aabb).min(aabb_face_depth(box_b_lo, box_b_hi, &self.b.shape.local_aabb));
        if d_aabb <= self.tol {
            return (-d_aabb, -d_aabb);
        }
        // Spend a shift check when a cell is thin or already near flush contact (`best_lin >= -2*tol`),
        // avoiding wasted gradient evals on coarse far-from-flush boxes.
        let near_flush = best_lin >= -2.0 * self.tol;
        if near_flush && (self.clear_one_way_shifted(true, ia, ib, self.tol) || self.clear_one_way_shifted(false, ia, ib, self.tol)) {
            return (-self.tol, -self.tol);
        }
        let min_ext_a = (0..3).map(|k| box_a_hi[k] - box_a_lo[k]).fold(f64::INFINITY, f64::min);
        let min_ext_b = (0..3).map(|k| box_b_hi[k] - box_b_lo[k]).fold(f64::INFINITY, f64::min);
        if ((near_flush || min_ext_a <= 4.0 * self.tol) && clear_by_shift_side(&mut self.a, box_a_lo, box_a_hi, va.hi, self.tol))
            || ((near_flush || min_ext_b <= 4.0 * self.tol) && clear_by_shift_side(&mut self.b, box_b_lo, box_b_hi, vb.hi, self.tol))
        {
            return (-self.tol, -self.tol);
        }
        let hint = if best_lin.is_finite() { best_lin } else { -d_aabb };
        (-d_aabb, hint)
    }

    /// Whether no point of B in its box lies within `d` of A's part of its box, or the same
    /// with the two exchanged. Every point within `d` of A's part lies in A's box grown by
    /// `d` and inside its half-spaces moved out by `d`: B's field above 0 throughout that
    /// region of B's box means B has no point there. First by B's range over the region's
    /// box; then to first order, B's value at the region's centre less the most its partials
    /// can take off across the region, which the half-spaces cut short: that proves two
    /// facing surfaces apart at any angle to the axes. Needs no slope bound, and only the
    /// first box small: the second's field is bounded where it matters, however coarse its box.
    pub(super) fn clear_by(&mut self, ia: usize, ib: usize, d: f64) -> bool {
        self.clear_one_way(true, ia, ib, d) || self.clear_one_way(false, ia, ib, d)
    }

    /// Grow `grower`'s cell by `d` (0 for shift proofs), clip by its half-spaces, map into
    /// `other`'s frame, and intersect with `other`'s target cell. Returns `Ok(None)` when the
    /// clipped region is proven empty, `Err(())` when non-finite, or `Ok(Some((lo, hi, centre, cuts)))`.
    fn clip_target_region(&self, from_a: bool, ia: usize, ib: usize, d: f64, require_shrink: bool) -> Result<Option<(V3, V3, V3, Vec<Half>)>, ()> {
        let (grower, other, to_other, to_grower, ig, io) = if from_a { (&self.a, &self.b, &self.ab, &self.ba, ia, ib) } else { (&self.b, &self.a, &self.ba, &self.ab, ib, ia) };
        let (cell, target) = (&grower.cells[ig], &other.cells[io]);
        let halves = grower.halves_of(ig);
        let (c, mut lo, mut hi) = if d > 0.0 { (cell.centre(), cell.lo.map(|v| v - d), cell.hi.map(|v| v + d)) } else { (cell.centre(), cell.lo, cell.hi) };
        if d > 0.0 && !(lo.iter().all(|v| v.is_finite()) && hi.iter().all(|v| v.is_finite()) && c.iter().all(|v| v.is_finite())) {
            return Err(());
        }
        for x in halves {
            let tau_d = if d > 0.0 { x.tau + d * v_norm(x.g) * (1.0 + 1e-12) } else { x.tau };
            if d > 0.0 && !tau_d.is_finite() {
                continue;
            }
            match clip_box(lo, hi, x.g, c, tau_d) {
                Some(b) => (lo, hi) = b,
                None => return Ok(None),
            }
        }
        let (rc, rh) = to_other.enclose(std::array::from_fn(|k| 0.5 * lo[k] + 0.5 * hi[k]), std::array::from_fn(|k| (0.5 * hi[k] - 0.5 * lo[k]).max(0.0)));
        let s = slack((0..3).fold(0.0f64, |m, k| m.max(rc[k].abs() + rh[k])));
        if !(s.is_finite() && rc.iter().all(|v| v.is_finite()) && rh.iter().all(|v| v.is_finite())) {
            return Err(());
        }
        let lo: V3 = std::array::from_fn(|k| target.lo[k].max(rc[k] - rh[k] - s));
        let hi: V3 = std::array::from_fn(|k| target.hi[k].min(rc[k] + rh[k] + s));
        if !(lo.iter().all(|v| v.is_finite()) && hi.iter().all(|v| v.is_finite())) {
            return Err(());
        }
        if !(0..3).all(|k| lo[k] <= hi[k]) {
            return Ok(None);
        }
        if require_shrink && !(0..3).any(|k| hi[k] - lo[k] < 0.75 * (target.hi[k] - target.lo[k])) {
            return Err(());
        }
        let centre: V3 = std::array::from_fn(|k| 0.5 * lo[k] + 0.5 * hi[k]);
        let cuts: Vec<Half> = halves
            .iter()
            .filter_map(|x| {
                let offset = v_dot(x.g, v_sub(to_grower.point(centre), c));
                let base_tau = if d > 0.0 { x.tau + d * v_norm(x.g) * (1.0 + 1e-12) } else { x.tau };
                let tau = base_tau - offset + slack(offset.abs() + x.tau.abs());
                let g = to_grower.vec_inv(x.g);
                (offset.is_finite() && tau.is_finite() && g.iter().all(|v| v.is_finite())).then_some(Half { g, tau, base: 0.0 })
            })
            .collect();
        Ok(Some((lo, hi, centre, cuts)))
    }

    /// `clear_by` with A's box grown and B's field tested (`from_a`), or the reverse.
    fn clear_one_way(&mut self, from_a: bool, ia: usize, ib: usize, d: f64) -> bool {
        let (lo, hi, centre, cuts) = match self.clip_target_region(from_a, ia, ib, d, true) {
            Ok(Some(r)) => r,
            Ok(None) => return true,
            Err(()) => return false,
        };
        let h: V3 = std::array::from_fn(|k| (hi[k] - centre[k]).max(centre[k] - lo[k]));
        let region = Aabb::new(lo, hi);
        let (side, io) = if from_a { (&mut self.b, ib) } else { (&mut self.a, ia) };
        let looked_up = tape_for_box(side.shape, side.oct, &region);
        let tape = if looked_up.len() < side.cells[io].tape.len() { Arc::clone(looked_up) } else { Arc::clone(&side.cells[io].tape) };
        if side.eval_box(&tape, lo, hi).lo > 0.0 {
            return true;
        }
        if cuts.is_empty() {
            return false;
        }
        first_order_positive_in(side, &tape, &region, centre, h, &cuts)
    }

    /// Half-space-aware spatial shift proof: translates the grower's clipped region by a vector
    /// `v` in `other`'s frame of outward-rounded Euclidean length `<= depth_tol` (along `other`'s
    /// outward gradient) and proves `f_other(x + v) > 0` for all `x` in the grower's half-spaces.
    /// Certifies geometric penetration depth `<= depth_tol` at arbitrary angles (e.g. 45-degree
    /// tangent shafts/circlips) without requiring axis-aligned cells of width `depth_tol`.
    pub(super) fn clear_one_way_shifted(&mut self, from_a: bool, ia: usize, ib: usize, depth_tol: f64) -> bool {
        let grower_halves_empty = if from_a { self.a.halves_of(ia).is_empty() } else { self.b.halves_of(ib).is_empty() };
        if grower_halves_empty {
            return false;
        }
        let (lo, hi, centre, cuts) = match self.clip_target_region(from_a, ia, ib, 0.0, false) {
            Ok(Some(r)) => r,
            Ok(None) => return true,
            Err(()) => return false,
        };
        let side = if from_a { &mut self.b } else { &mut self.a };
        let gw = side.grad(side.pose.apply_point(centre));
        let gl = side.pose.inv_apply_vec([gw[1], gw[2], gw[3]]);
        let Some(u) = v_unit(gl) else {
            return false;
        };
        let step = depth_tol * (1.0 - 1e-12);
        let v = v_scale(u, step);
        let n2_up = add_dir(add_dir(mul_up(v[0].abs(), v[0].abs()), mul_up(v[1].abs(), v[1].abs()), true), mul_up(v[2].abs(), v[2].abs()), true);
        if !(sqrt_up(n2_up) <= depth_tol) {
            return false;
        }
        let slo: V3 = std::array::from_fn(|k| add_dir(lo[k], v[k], false));
        let shi: V3 = std::array::from_fn(|k| add_dir(hi[k], v[k], true));
        let scentre: V3 = std::array::from_fn(|k| centre[k] + v[k]);
        let sh: V3 = std::array::from_fn(|k| (shi[k] - scentre[k]).max(scentre[k] - slo[k]));
        let sscale = (0..3).fold(0.0f64, |m, k| m.max(scentre[k].abs() + sh[k]));
        if !(sscale.is_finite()
            && slo.iter().all(|x| x.is_finite())
            && shi.iter().all(|x| x.is_finite())
            && scentre.iter().all(|x| x.is_finite())
            && sh.iter().all(|x| x.is_finite()))
        {
            return false;
        }
        let scuts: Vec<Half> = cuts
            .into_iter()
            .filter_map(|c| {
                let tau = c.tau + slack(v_norm(c.g) * sscale);
                tau.is_finite().then_some(Half { tau, ..c })
            })
            .collect();
        let bb = &side.shape.local_aabb;
        if (0..3).any(|k| slo[k] > bb.hi[k] || shi[k] < bb.lo[k]) {
            return true;
        }
        let region = Aabb::new(slo, shi);
        let tape = Arc::clone(tape_for_box(side.shape, side.oct, &region));
        if side.eval_box(&tape, slo, shi).lo > 0.0 {
            return true;
        }
        first_order_positive_in(side, &tape, &region, scentre, sh, &scuts)
    }
}
