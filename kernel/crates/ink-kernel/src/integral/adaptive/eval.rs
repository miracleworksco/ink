use crate::integral::N_MOMENTS;
use crate::integral::bounds::{Memo, box_volume, branch_volume_in, can_branch, centred, has_sign_join, intersect, moments_about, narrow, overflows_region};
use crate::integral::clipping::{BoxGeom, bounded_slope_volume, bounded_slope_volume_geom};
use crate::integral::faces::{MOMENTS, Region};
use crate::integral::sampling::{box_samples_2, box_shares, box_shares_8, eval_integrand, gauss_points, moment_sums};
use ink_core::V3;
use ink_core::eval::{
    Ctx, eval_grads_at_live_in, eval_interval, eval_interval_every_in, eval_interval_every_live_in, eval_interval_grad, eval_interval_grad_every_in, eval_interval_grad_live_in,
    eval_interval_in, throttled_count,
};
use ink_core::graph::UnOp;
use ink_core::interval::{G, I, add_o, div_o, mag, mul_o, sub_o, un};
use ink_core::tape::{BOTH, FIRST, OWN_TAPE_AT_MOST, Op, SECOND, Tape};
use std::sync::Arc;

/// Over any bounded slope's share: an axis with no slope bound is halved first.
const UNBOUNDED: f64 = 1e100;

#[derive(Default)]
struct TestScratch {
    ch: Vec<u8>,
    slots: Vec<I>,
    live: Vec<bool>,
    over: Vec<G>,
    at: Vec<I>,
    joins: Vec<bool>,
    grads: Vec<[f64; 4]>,
    memo: Memo,
    region: Region,
}

thread_local! {
    static TEST_SCRATCH: std::cell::Cell<TestScratch> = std::cell::Cell::new(TestScratch::default());
}

fn with_scratch<R>(f: impl FnOnce(&mut TestScratch) -> R) -> R {
    let mut s = TEST_SCRATCH.with(std::cell::Cell::take);
    let out = f(&mut s);
    if s.over.capacity() * std::mem::size_of::<G>() <= 8 << 20 && s.memo.capacity() <= 8192 {
        TEST_SCRATCH.with(|cell| cell.set(s));
    }
    out
}

fn moment_integrals(b: [I; 3], about: V3) -> [I; 10] {
    let per: [[I; 3]; 3] = std::array::from_fn(|k| {
        // Each end less `about` as an interval: rounding the box's ends outward would bound a full box's integral too low.
        let (l, h) = (sub_o(I::point(b[k].lo), I::point(about[k])), sub_o(I::point(b[k].hi), I::point(about[k])));
        let side = sub_o(I::point(b[k].hi), I::point(b[k].lo));
        let sq = |v| un(UnOp::Square, v);
        [side, mul_o(mul_o(side, add_o(h, l)), I::point(0.5)), div_o(mul_o(side, add_o(add_o(sq(h), mul_o(h, l)), sq(l))), I::point(3.0))]
    });
    const POW: [[usize; 3]; 10] = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [2, 0, 0], [0, 2, 0], [0, 0, 2], [1, 1, 0], [0, 1, 1], [1, 0, 1]];
    POW.map(|p| mul_o(mul_o(per[0][p[0]], per[1][p[1]]), per[2][p[2]]))
}

fn moment_ranges(b: [I; 3]) -> [I; 10] {
    let sq = |x| un(UnOp::Square, x);
    [I::point(1.0), b[0], b[1], b[2], sq(b[0]), sq(b[1]), sq(b[2]), mul_o(b[0], b[1]), mul_o(b[1], b[2]), mul_o(b[2], b[0])]
}

pub(in crate::integral) struct Integrals<'a> {
    pub(in crate::integral) shape: &'a Arc<Tape>,
    pub(in crate::integral) gs: &'a [Option<&'a Tape>],
    pub(in crate::integral) moments: bool,
    pub(in crate::integral) tight_moments: bool,
    pub(in crate::integral) skip_est: bool,
    pub(in crate::integral) about: V3,
    pub(in crate::integral) ctx: &'a Ctx,
    pub(in crate::integral) n: usize,
}

pub(in crate::integral) struct Tested {
    pub(in crate::integral) share: Vec<f64>,
    pub(super) settled: bool,
    pub(super) has_est: bool,
    pub(in crate::integral) smear: [f64; 3],
    pub(in crate::integral) tape: Arc<Tape>,
}

impl Integrals<'_> {
    pub(super) fn first_slot(&self, i: usize) -> usize {
        if self.moments && i > 0 { i + N_MOMENTS - 1 } else { i }
    }

    fn spread_at(&self, i: usize, pts: &[V3], v: &[f64], w: &[f64], var: &[V3], out: &mut [f64]) {
        if i == 0 && self.moments {
            out[..N_MOMENTS].copy_from_slice(&moment_sums(pts, v, w, var, self.about));
        } else {
            out[self.first_slot(i)] = v.iter().zip(w).map(|(&a, &b)| a * b).sum();
        }
    }

    /// Each integrand's estimate from the surface shares `(w, at, var)` of the samples `pts`.
    fn spread_shares(&self, pts: &[V3], (w, at, var): (&[f64], &[V3], &[V3])) -> Vec<f64> {
        let (mut est, mut v) = (vec![0.0; self.n], Vec::new());
        for (i, g) in self.gs.iter().enumerate() {
            let vals: &[f64] = match g {
                None if pts.len() <= 8 => &[1.0; 8][..pts.len()],
                _ => {
                    eval_integrand(*g, self.ctx, pts, &mut v);
                    &v
                }
            };
            self.spread_at(i, at, vals, w, var, &mut est);
        }
        est
    }

    /// The estimate from the box's eight half-size cells.
    fn surface_8(&self, tape: &Arc<Tape>, b: [I; 3], picked: Option<(&[u8], &[bool])>, grads: &mut Vec<[f64; 4]>) -> Vec<f64> {
        let pts = box_samples_2(b);
        let wv = b.iter().map(|x| x.hi - x.lo).product::<f64>() / 8.0;
        let sides = b.map(|x| (x.hi - x.lo) / 2.0);
        let (w, at, var) = box_shares_8(tape, self.ctx, &pts, sides, wv, picked, grads);
        self.spread_shares(&pts, (&w, &at, &var))
    }

    pub(super) fn surface_and_finer(&self, tape: &Arc<Tape>, b: [I; 3], need_base: bool, k: [usize; 3]) -> (Option<Vec<f64>>, Option<Vec<f64>>) {
        let need_fine = k != [2; 3];
        if !need_base && !need_fine {
            return (None, None);
        }
        with_scratch(|sc| {
            let n = tape.len();
            sc.ch.clear();
            sc.ch.resize(n, BOTH);
            let r = eval_interval_in(tape, self.ctx, b, Some(&mut sc.ch), &mut sc.slots);
            let run_fine = need_fine && !r.all_inside();
            if !need_base && !run_fine {
                return (None, None);
            }
            let picked = if !self.moments && sc.ch.iter().any(|&c| c != BOTH) {
                let kept = tape.live_into(&sc.ch, &mut sc.live);
                (kept < n).then_some((sc.ch.as_slice(), sc.live.as_slice()))
            } else {
                None
            };
            let base = (need_base && (self.moments || !run_fine)).then(|| self.surface_8(tape, b, picked, &mut sc.grads));
            let fine = run_fine.then(|| {
                let sides: V3 = std::array::from_fn(|a| (b[a].hi - b[a].lo) / k[a] as f64);
                let mut pts = Vec::with_capacity(k[0] * k[1] * k[2]);
                for i in 0..k[2] {
                    for j in 0..k[1] {
                        for l in 0..k[0] {
                            pts.push([b[0].lo + sides[0] * (l as f64 + 0.5), b[1].lo + sides[1] * (j as f64 + 0.5), b[2].lo + sides[2] * (i as f64 + 0.5)]);
                        }
                    }
                }
                let wv = sides.iter().product::<f64>();
                let (w, at, var) = box_shares(tape, self.ctx, &pts, sides, wv, picked, &mut sc.grads);
                self.spread_shares(&pts, (&w, &at, &var))
            });
            (base, fine)
        })
    }

    /// `held`: the material's moments from the box's low corner, where its faces were measured as a region.
    #[allow(clippy::too_many_arguments)]
    fn share(
        &self,
        tape: &Arc<Tape>,
        b: [I; 3],
        full: bool,
        vol: I,
        held: Option<&[I; MOMENTS]>,
        picked: Option<(&[u8], &[bool])>,
        grads_buf: &mut Vec<[f64; 4]>,
    ) -> (Vec<f64>, bool, bool, [f64; 3]) {
        let n = self.n;
        // Only volume defers quadrature. Duplicate unit integrands have already been folded.
        if !full && self.skip_est {
            debug_assert!(!self.moments && n == 1 && matches!(self.gs, [None]));
            let mid = 0.5 * vol.lo + 0.5 * vol.hi;
            let tight = vol.hi - vol.lo <= 1e-12 * mag(vol);
            return (vec![if mid.is_finite() { mid } else { 0.0 }, vol.lo, vol.hi], tight, tight, [0.0; 3]);
        }
        let mut s = vec![0.0; 3 * n];
        let held = held.filter(|_| self.moments).map(|h| moments_about(b, self.about, vol, h));
        let terms = moment_ranges(std::array::from_fn(|k| sub_o(b[k], I::point(self.about[k]))));
        let complement = (self.tight_moments && !full).then(|| {
            let empty = sub_o(box_volume(b), vol);
            (moment_integrals(b, self.about), I::new(empty.lo.max(0.0), empty.hi))
        });
        let pts = box_samples_2(b);
        let wv = b.iter().map(|x| x.hi - x.lo).product::<f64>() / 8.0;
        let sides = b.map(|x| (x.hi - x.lo) / 2.0);
        let c = b.map(|x| x.mid());
        let gp = full.then(|| gauss_points(b));
        let surface = (!full).then(|| box_shares_8(tape, self.ctx, &pts, sides, wv, if self.moments { None } else { picked }, grads_buf));
        // The steepest slope sampled along each axis, of a box the surface crosses.
        let mut smear = [0.0; 3];
        if !full {
            for g in grads_buf.iter() {
                for a in 0..3 {
                    smear[a] = f64::max(smear[a], g[1 + a].abs());
                }
            }
        }
        let whole = (full && self.moments).then(|| moment_integrals(b, self.about));
        let mut tight = true;
        let mut val_buf = Vec::new();
        let mut val_buf2 = Vec::new();
        for (i, g) in self.gs.iter().enumerate() {
            let range = g.map_or(I::point(1.0), |t| eval_interval(t, self.ctx, b, None));
            let first = match (g, &surface) {
                (None, Some((w, at, var))) => {
                    self.spread_at(i, at, &[1.0; 8], w, var, &mut s);
                    mul_o(range, vol)
                }
                (Some(t), Some((w, at, var))) => {
                    eval_integrand(Some(t), self.ctx, &pts, &mut val_buf);
                    self.spread_at(i, at, &val_buf, w, var, &mut s);
                    mul_o(range, vol)
                }
                (None, None) => {
                    self.spread_at(i, gp.as_ref().unwrap(), &[1.0; 8], &[wv; 8], &[], &mut s);
                    vol
                }
                (Some(t), None) => match jump(t, self.ctx, b) {
                    None => {
                        let gp = gp.as_ref().unwrap();
                        eval_integrand(Some(t), self.ctx, gp, &mut val_buf);
                        self.spread_at(i, gp, &val_buf, &[wv; 8], &[], &mut s);
                        let (centred, d) = centred(t, self.ctx, b, vol);
                        let rel = mag(range).max(f64::MIN_POSITIVE);
                        for a in 0..3 {
                            smear[a] += mag(d[a]) * (b[a].hi - b[a].lo) * 0.5 / rel;
                        }
                        intersect(mul_o(range, vol), centred)
                    }
                    Some(j) => {
                        eval_integrand(Some(&j.a), self.ctx, &pts, &mut val_buf);
                        eval_integrand(Some(&j.b), self.ctx, &pts, &mut val_buf2);
                        let frac = box_shares_8(&j.cond, self.ctx, &pts, sides, wv, None, grads_buf).0;
                        let v: [f64; 8] = std::array::from_fn(|p| val_buf2[p] + (val_buf[p] - val_buf2[p]) * frac[p] / wv);
                        self.spread_at(i, &pts, &v, &[wv; 8], &[], &mut s);
                        let (rb, (centred, _)) = (eval_interval(&j.b, self.ctx, b, None), centred(&j.b, self.ctx, b, vol));
                        let on_b = intersect(mul_o(rb, vol), centred);
                        let diff = sub_o(eval_interval(&j.a, self.ctx, b, None), eval_interval(&j.b, self.ctx, b, None));
                        let dc = eval_interval_grad(&j.cond, self.ctx, b).d;
                        let fc = eval_interval(&j.cond, self.ctx, c.map(I::point), None);
                        let below = bounded_slope_volume(fc, dc, b, vol);
                        let rel = mag(eval_interval(&j.cond, self.ctx, b, None)).max(f64::MIN_POSITIVE);
                        for a in 0..3 {
                            let m = mag(dc[a]) * (b[a].hi - b[a].lo) * 0.5 / rel;
                            smear[a] += if m.is_finite() { m } else { f64::NAN };
                        }
                        intersect(add_o(on_b, mul_o(diff, below)), mul_o(range, vol))
                    }
                },
            };
            let nterms = if i == 0 && self.moments { N_MOMENTS } else { 1 };
            for j in 0..nterms {
                let plain = mul_o(mul_o(range, terms[j]), vol);
                let weighted = |moment| {
                    if range.lo == range.hi || terms[j].lo >= 0.0 || terms[j].hi <= 0.0 {
                        mul_o(range, moment)
                    } else {
                        // A coordinate can straddle zero even after splitting along the
                        // density gradient. Only the varying part loses cancellation.
                        if !range.is_finite() {
                            return plain;
                        }
                        let centre = I::point(range.mid());
                        add_o(mul_o(centre, moment), mul_o(mul_o(sub_o(range, centre), terms[j]), vol))
                    }
                };
                let r = match (j, whole.as_ref(), complement.as_ref()) {
                    (0, _, _) => first,
                    (_, Some(w), _) => intersect(weighted(w[j]), plain),
                    (_, None, Some((whole, empty))) if g.is_none() => {
                        // Over the material = over the whole box less over its empty part.
                        narrow(plain, sub_o(whole[j], mul_o(terms[j], *empty)))
                    }
                    _ => plain,
                };
                let r = match &held {
                    // The same density bound applies to the material clipped by the faces.
                    Some(h) if j > 0 => narrow(r, if g.is_none() { h[j] } else { weighted(h[j]) }),
                    _ => r,
                };
                // A varying density can integrate exactly over a full box while its
                // moments still span the whole density range. Keep those boxes open.
                if j == 0 || range.lo != range.hi {
                    tight &= r.hi - r.lo <= 1e-12 * mag(r);
                }
                let k = self.first_slot(i) + j;
                s[k] = s[k].clamp(r.lo, r.hi);
                (s[n + k], s[2 * n + k]) = (r.lo, r.hi);
            }
        }
        // A box part full is settled by its volume alone only where no moments are measured: theirs are bounded by
        // the box's reach, however exactly its volume is.
        (s, tight && (full || !self.moments), true, smear)
    }

    #[cfg(test)]
    pub(in crate::integral) fn test(&self, tape: &Arc<Tape>, b: [I; 3], keep_ratio: f64) -> Option<Tested> {
        self.test_with(tape, b, keep_ratio, false, false)
    }

    pub(super) fn test_with(&self, tape: &Arc<Tape>, b: [I; 3], keep_ratio: f64, overflow_skip: bool, light_region: bool) -> Option<Tested> {
        with_scratch(|sc| {
            let n = tape.len();
            sc.ch.clear();
            sc.ch.resize(n, BOTH);
            let r = eval_interval_in(tape, self.ctx, b, Some(&mut sc.ch), &mut sc.slots);
            if r.none_inside() {
                return None;
            }
            let vol = box_volume(b);
            if r.all_inside() {
                let (share, settled, has_est, smear) = self.share(tape, b, true, vol, None, None, &mut sc.grads);
                return Some(Tested { share, settled, has_est, smear, tape: tape.clone() });
            }
            let any_pick = sc.ch.iter().any(|&c| c != BOTH);
            let (held, use_live) = if any_pick {
                let (sub, kept, shrunk) = tape
                    .narrowed_if_shrunk(&mut sc.ch, &mut sc.live, |kept| kept as f64 <= OWN_TAPE_AT_MOST * n as f64 || (kept as f64 <= keep_ratio * n as f64 && n - kept >= 256));
                (sub, !shrunk && kept < n)
            } else {
                (tape.clone(), false)
            };
            let signed = (self.tight_moments && has_sign_join(&held)).then(|| crate::query::signed(&held, self.ctx, b));
            let (sub, use_live) = match &signed {
                Some(s) if !Arc::ptr_eq(s, &held) => (s, false),
                _ => (&held, use_live),
            };
            let picked = use_live.then_some((sc.ch.as_slice(), sc.live.as_slice()));
            if self.skip_est && overflow_skip && overflows_region(sub, picked.map(|(ch, _)| ch)) {
                let v = I::new(0.0, vol.hi);
                let (share, settled, has_est, _) = self.share(sub, b, false, v, None, picked, &mut sc.grads);
                let smear: [f64; 3] = std::array::from_fn(|k| b[k].hi - b[k].lo);
                return Some(Tested { share, settled, has_est, smear, tape: sub.clone() });
            }
            let c = b.map(|x| x.mid());
            let c_box = c.map(I::point);
            let geom = BoxGeom::new(b);
            let mut weighed = None;
            let (d, v) = if can_branch(sub, picked.map(|(ch, _)| ch)) {
                let throttled = throttled_count();
                match picked {
                    Some((ch, live)) => eval_interval_grad_live_in(sub, self.ctx, b, ch, live, &mut sc.over),
                    None => eval_interval_grad_every_in(sub, self.ctx, b, &mut sc.over),
                }
                let own = (!self.moments || sub.remainders.is_empty()) && throttled_count() == throttled;
                match picked {
                    Some((ch, live)) => eval_interval_every_live_in(sub, self.ctx, c_box, ch, live, &mut sc.at),
                    None => eval_interval_every_in(sub, self.ctx, c_box, &mut sc.at),
                }
                let root = sub.len() - 1;
                let (d, fc) =
                    if own { (sc.over[root].d, sc.at[root]) } else { (eval_interval_grad(sub, self.ctx, b).d, eval_interval_in(sub, self.ctx, c_box, None, &mut sc.slots)) };
                let (bv, used_root_mine, moments) =
                    branch_volume_in(sub, &geom, vol, &sc.over, &sc.at, picked, &mut sc.joins, &mut sc.memo, &mut sc.region, self.moments, light_region);
                weighed = moments;
                let v = if own && used_root_mine { bv } else { narrow(bounded_slope_volume_geom(fc, d, &geom, vol), bv) };
                (d, v)
            } else {
                let d = if let Some((ch, live)) = picked
                    && (!self.moments || sub.remainders.is_empty())
                {
                    let throttled = throttled_count();
                    eval_interval_grad_live_in(sub, self.ctx, b, ch, live, &mut sc.over);
                    if throttled_count() == throttled { sc.over[sub.len() - 1].d } else { eval_interval_grad(sub, self.ctx, b).d }
                } else {
                    eval_interval_grad(sub, self.ctx, b).d
                };
                let v = if d.iter().any(|x| !x.is_finite()) {
                    I::new(0.0, vol.hi)
                } else {
                    let fc = if let Some((ch, live)) = picked
                        && (!self.moments || sub.remainders.is_empty())
                    {
                        eval_interval_every_live_in(sub, self.ctx, c_box, ch, live, &mut sc.at);
                        sc.at[sub.len() - 1]
                    } else {
                        eval_interval_in(sub, self.ctx, c_box, None, &mut sc.slots)
                    };
                    bounded_slope_volume_geom(fc, d, &geom, vol)
                };
                (d, v)
            };
            let (share, settled, has_est, mut steep) = self.share(sub, b, false, v, weighed.as_ref(), picked, &mut sc.grads);
            // An axis whose slope has no bound is halved before any that has one, as it was. Among those, the
            // steepest sampled says which: an axis nothing sampled changes along (an extrusion's, under a select
            // no slope bounds) counts as a 64th of the steepest, so it is halved last, not as often as the rest.
            let half: [f64; 3] = std::array::from_fn(|k| (b[k].hi - b[k].lo) * 0.5);
            let bounded: [f64; 3] = std::array::from_fn(|k| mag(d[k]) * half[k]);
            if !has_est && !settled && bounded.iter().any(|x| !x.is_finite()) {
                let pts = box_samples_2(b);
                let root = picked.map_or(sub.len() - 1, |(ch, _)| sub.picked(ch, sub.len() - 1));
                eval_grads_at_live_in(sub, self.ctx, &pts, &[root], picked, &mut sc.grads);
                for g in sc.grads.iter() {
                    for a in 0..3 {
                        steep[a] = f64::max(steep[a], g[1 + a].abs());
                    }
                }
            }
            let top = (0..3).filter(|&k| !bounded[k].is_finite()).map(|k| steep[k]).fold(0.0, f64::max);
            let smear = std::array::from_fn(|k| {
                if bounded[k].is_finite() {
                    bounded[k]
                } else if top > 0.0 && top.is_finite() {
                    UNBOUNDED * (steep[k] / top).max(1.0 / 64.0) * half[k]
                } else {
                    f64::NAN
                }
            });
            Some(Tested { share, settled, has_est, smear, tape: held })
        })
    }
}

struct Jump {
    cond: Arc<Tape>,
    a: Tape,
    b: Tape,
}

fn jump(g: &Tape, ctx: &Ctx, b: [I; 3]) -> Option<Jump> {
    if !g.ssa.iter().any(|ins| matches!(ins.op, Op::Select)) {
        return None;
    }
    let mut ch = vec![BOTH; g.len()];
    eval_interval(g, ctx, b, Some(&mut ch));
    let g = g.simplify(&ch);
    ch[..g.len()].fill(BOTH);
    let strip = |j: u32| g.through(&ch, j as usize);
    let mut selects = g.ssa.iter().enumerate().filter(|(_, ins)| matches!(ins.op, Op::Select) && strip(ins.b) != strip(ins.c));
    let (Some((i, ins)), None) = (selects.next(), selects.next()) else { return None };
    ch[i] = FIRST;
    let a = g.simplify(&ch);
    ch[i] = SECOND;
    Some(Jump { cond: Arc::new(g.cone(ins.a as usize)), a, b: g.simplify(&ch) })
}
