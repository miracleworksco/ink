use super::cut::Cut;
use super::round_fit::fit_both;
use super::{
    Bound, FittedBothSet, FittedBound, MOMENTS, NO, PARTS, Part, RegionMeta, Round, Sub, YES, change_mask, diff, eval_values, halve_box, narrow_root, range_bound,
    range_linear_both, volume_of,
};
use ink_core::interval::{add_dir, mul_dir};

pub(super) struct CutBoth<'a> {
    pub(super) parts: &'a [Part],
    pub(super) rounds: &'a [Round],
    pub(super) bounds_in: &'a [Bound],
    pub(super) bounds_out: &'a [Bound],
    pub(super) meta: &'a RegionMeta,
    pub(super) left_in: u32,
    pub(super) left_out: u32,
    pub(super) weighed_in: Option<&'a mut [f64; MOMENTS]>,
    pub(super) weighed_out: Option<&'a mut [f64; MOMENTS]>,
}

impl CutBoth<'_> {
    #[inline(always)]
    fn exact_round(&self, i: u32) -> Option<u8> {
        let r = self.meta.round_of_face[i as usize];
        (r != u8::MAX).then_some(r)
    }

    #[inline(always)]
    fn as_in(&mut self) -> Cut<'_, false> {
        Cut { parts: self.parts, rounds: self.rounds, bounds: self.bounds_in, meta: self.meta, left: self.left_in, weighed: self.weighed_in.as_deref_mut() }
    }

    #[inline(always)]
    fn as_out(&mut self) -> Cut<'_, true> {
        Cut { parts: self.parts, rounds: self.rounds, bounds: self.bounds_out, meta: self.meta, left: self.left_out, weighed: self.weighed_out.as_deref_mut() }
    }

    #[inline]
    fn whole_both(&mut self, x: &[[f64; 2]; 3]) -> (f64, f64) {
        let v_in = {
            let mut c = self.as_in();
            c.weigh(x, None);
            c.whole(x)
        };
        let v_out = {
            let mut c = self.as_out();
            c.weigh(x, None);
            c.whole(x)
        };
        (v_in, v_out)
    }

    #[inline]
    fn handoff_in(&mut self, s: Sub, live: u32, root: usize, halvings: u32, px: &[[f64; 2]; 3], pf: &FittedBothSet, pv: u8) -> f64 {
        let f = pf.extract::<false>(pv);
        let mut cut = self.as_in();
        let v = cut.measure(s, live, root, halvings, px, &f, pv);
        self.left_in = cut.left;
        v
    }

    #[inline]
    fn handoff_out(&mut self, s: Sub, live: u32, root: usize, halvings: u32, px: &[[f64; 2]; 3], pf: &FittedBothSet, pv: u8) -> f64 {
        let f = pf.extract::<true>(pv);
        let mut cut = self.as_out();
        let v = cut.measure(s, live, root, halvings, px, &f, pv);
        self.left_out = cut.left;
        v
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn handoff_both(
        &mut self,
        x: [[f64; 2]; 3],
        yes_in: u32,
        no_in: u32,
        yes_out: u32,
        no_out: u32,
        live_in: u32,
        live_out: u32,
        sub_in: usize,
        sub_out: usize,
        halvings: u32,
        fitted: &FittedBothSet,
        child_valid: u8,
    ) -> (f64, f64) {
        let v_in = self.handoff_in(Sub { x, yes: yes_in, no: no_in }, live_in, sub_in, halvings, &x, fitted, child_valid);
        let v_out = self.handoff_out(Sub { x, yes: yes_out, no: no_out }, live_out, sub_out, halvings, &x, fitted, child_valid);
        (v_in, v_out)
    }

    #[inline]
    fn handoff_single_in(&mut self, s: Sub, i: u32, halvings: u32, px: &[[f64; 2]; 3], pf: &FittedBothSet, pv: u8) -> f64 {
        let f = pf.extract::<false>(pv);
        let mut cut = self.as_in();
        let v = cut.measure_single_face(s, i, halvings, px, &f, pv);
        self.left_in = cut.left;
        v
    }

    #[inline]
    fn handoff_single_out(&mut self, s: Sub, i: u32, halvings: u32, px: &[[f64; 2]; 3], pf: &FittedBothSet, pv: u8) -> f64 {
        let f = pf.extract::<true>(pv);
        let mut cut = self.as_out();
        let v = cut.measure_single_face(s, i, halvings, px, &f, pv);
        self.left_out = cut.left;
        v
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn eval_face_both(
        &self,
        i: u32,
        x: &[[f64; 2]; 3],
        yes_in: &mut u32,
        no_in: &mut u32,
        yes_out: &mut u32,
        no_out: &mut u32,
        parent_x: &[[f64; 2]; 3],
        parent_fitted: &FittedBothSet,
        parent_valid: u8,
        fitted: &mut FittedBothSet,
        child_valid: &mut u8,
    ) {
        let bit = 1u32 << i;
        let need_in = ((*yes_in | *no_in) & bit) == 0;
        let need_out = ((*yes_out | *no_out) & bit) == 0;
        if let Some(r) = self.exact_round(i) {
            let ru = r as usize;
            if ((parent_valid >> r) & 1) != 0 {
                let reads = self.meta.round_reads[ru];
                let same = (reads & 1 == 0 || x[0] == parent_x[0]) && (reads & 2 == 0 || x[1] == parent_x[1]) && (reads & 4 == 0 || x[2] == parent_x[2]);
                if same {
                    fitted.bounds[ru] = parent_fitted.bounds[ru];
                    *child_valid |= 1 << r;
                    return;
                }
                let ((_, pin_hi), (pout_lo, _)) = range_linear_both(&parent_fitted.bounds[ru], x);
                if pout_lo > 0.0 {
                    *no_out |= bit;
                    *no_in |= bit;
                    return;
                }
                if pin_hi < 0.0 {
                    *yes_in |= bit;
                    *yes_out |= bit;
                    return;
                }
            }
            let fb = fit_both(&self.rounds[ru], self.meta, ru, x);
            let ((in_lo, in_hi), (out_lo, out_hi)) = range_linear_both(&fb, x);
            let mut open_any = false;
            if need_out {
                if out_hi <= 0.0 {
                    *yes_out |= bit;
                } else if out_lo > 0.0 {
                    *no_out |= bit;
                    *no_in |= bit;
                } else {
                    open_any = true;
                }
            }
            if need_in && ((*yes_in | *no_in) & bit) == 0 {
                if in_hi < 0.0 {
                    *yes_in |= bit;
                    *yes_out |= bit;
                } else if in_lo >= 0.0 {
                    *no_in |= bit;
                } else {
                    open_any = true;
                }
            }
            if open_any {
                fitted.bounds[ru] = fb;
                *child_valid |= 1 << r;
            }
        } else {
            if need_out {
                let (lo, hi) = range_bound(&self.bounds_out[i as usize], x);
                if hi <= 0.0 {
                    *yes_out |= bit;
                } else if lo > 0.0 {
                    *no_out |= bit;
                    *no_in |= bit;
                }
            }
            if need_in && ((*yes_in | *no_in) & bit) == 0 {
                let (lo, hi) = range_bound(&self.bounds_in[i as usize], x);
                if hi < 0.0 {
                    *yes_in |= bit;
                    *yes_out |= bit;
                } else if lo >= 0.0 {
                    *no_in |= bit;
                }
            }
        }
    }

    #[inline]
    fn halve_mask<const UPPER: bool>(&self, live: u32, x: &[[f64; 2]; 3], fitted: &FittedBothSet) -> u8 {
        let bounds = if UPPER { self.bounds_out } else { self.bounds_in };
        let mut sums = [0.0; 3];
        let mut rem = live;
        while rem != 0 {
            let i = rem.trailing_zeros();
            rem &= rem - 1;
            if let Some(r) = self.exact_round(i) {
                let a = &fitted.bounds[r as usize].a;
                sums[0] += a[0].abs();
                sums[1] += a[1].abs();
                sums[2] += a[2].abs();
            } else {
                let f = &bounds[i as usize];
                sums[0] += f.neg[0].abs().max(f.pos[0].abs());
                sums[1] += f.neg[1].abs().max(f.pos[1].abs());
                sums[2] += f.neg[2].abs().max(f.pos[2].abs());
            }
        }
        change_mask(x, sums)
    }

    #[inline(always)]
    fn is_flat_pair(&self, live: u32) -> bool {
        live.count_ones() == 2 && (live & self.meta.exact_round_mask) == 0
    }

    #[allow(clippy::too_many_arguments)]
    fn measure_single_face_both(
        &mut self,
        x: [[f64; 2]; 3],
        mut yes_in: u32,
        mut no_in: u32,
        mut yes_out: u32,
        mut no_out: u32,
        i: u32,
        halvings: u32,
        parent_x: &[[f64; 2]; 3],
        parent_fitted: &FittedBothSet,
        parent_valid: u8,
    ) -> (f64, f64) {
        let mut fitted = FittedBothSet::default();
        let mut child_valid = 0u8;
        let bit = 1u32 << i;
        if ((yes_in | no_in) & bit) == 0 || ((yes_out | no_out) & bit) == 0 {
            self.eval_face_both(i, &x, &mut yes_in, &mut no_in, &mut yes_out, &mut no_out, parent_x, parent_fitted, parent_valid, &mut fitted, &mut child_valid);
        }
        if (no_out & bit) != 0 {
            return (0.0, 0.0);
        }
        if (yes_in & bit) != 0 {
            return self.whole_both(&x);
        }
        if (no_in & bit) != 0 {
            let v_out = self.handoff_single_out(Sub { x, yes: yes_out, no: no_out }, i, halvings, &x, &fitted, child_valid);
            return (0.0, v_out);
        }
        if (yes_out & bit) != 0 {
            let v_out = {
                let mut c = self.as_out();
                c.weigh(&x, None);
                c.whole(&x)
            };
            let v_in = self.handoff_single_in(Sub { x, yes: yes_in, no: no_in }, i, halvings, &x, &fitted, child_valid);
            return (v_in, v_out);
        }
        let Some(r) = self.exact_round(i) else {
            let v_in = self.as_in().one_weighed(i as usize, &x);
            let v_out = self.as_out().one_weighed(i as usize, &x);
            return (v_in, v_out);
        };
        let fb = fitted.bounds[r as usize];
        if halvings > 0 {
            let vol = volume_of(&x);
            if vol > self.meta.matters {
                let across = (fb.a[0].abs() * (x[0][1] - x[0][0])).max(fb.a[1].abs() * (x[1][1] - x[1][0])).max(fb.a[2].abs() * (x[2][1] - x[2][0]));
                let apart = fb.r_in - fb.r_out;
                if vol * (apart / across).min(1.0) > self.meta.matters {
                    if self.left_in > 0 && self.left_out > 0 {
                        let mask = change_mask(&x, fb.a.map(f64::abs));
                        if mask != 0 {
                            self.left_in -= 1;
                            self.left_out -= 1;
                            let (pieces, count) = halve_box(x, mask);
                            let (mut sum_in, mut sum_out) = (0.0, 0.0);
                            for px in &pieces[..count] {
                                let (vi, vo) = self.measure_single_face_both(*px, yes_in, no_in, yes_out, no_out, i, halvings - 1, &x, &fitted, child_valid);
                                sum_in = add_dir(sum_in, vi, false);
                                sum_out = add_dir(sum_out, vo, true);
                            }
                            return (sum_in, sum_out);
                        }
                    } else if self.left_in > 0 || self.left_out > 0 {
                        let v_in = self.handoff_single_in(Sub { x, yes: yes_in, no: no_in }, i, halvings, &x, &fitted, child_valid);
                        let v_out = self.handoff_single_out(Sub { x, yes: yes_out, no: no_out }, i, halvings, &x, &fitted, child_valid);
                        return (v_in, v_out);
                    }
                }
            }
        }
        let v_in = self.as_in().one_linear_weighed(&FittedBound { r: fb.r_in, a: fb.a, c: fb.c }, &x);
        let v_out = self.as_out().one_linear_weighed(&FittedBound { r: fb.r_out, a: fb.a, c: fb.c }, &x);
        (v_in, v_out)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn measure_both(
        &mut self,
        x: [[f64; 2]; 3],
        mut yes_in: u32,
        mut no_in: u32,
        mut yes_out: u32,
        mut no_out: u32,
        live_in: u32,
        live_out: u32,
        root_in: usize,
        root_out: usize,
        halvings: u32,
        parent_x: &[[f64; 2]; 3],
        parent_fitted: &FittedBothSet,
        parent_valid: u8,
    ) -> (f64, f64) {
        if root_in == root_out
            && let Part::Face(i) = self.parts[root_in]
        {
            return self.measure_single_face_both(x, yes_in, no_in, yes_out, no_out, i, halvings, parent_x, parent_fitted, parent_valid);
        }
        let mut fitted = FittedBothSet::default();
        let mut child_valid = 0u8;
        let mut undecided = ((live_in & !(yes_in | no_in)) | (live_out & !(yes_out | no_out))) & self.meta.face_mask;
        while undecided != 0 {
            let i = undecided.trailing_zeros();
            undecided &= undecided - 1;
            self.eval_face_both(i, &x, &mut yes_in, &mut no_in, &mut yes_out, &mut no_out, parent_x, parent_fitted, parent_valid, &mut fitted, &mut child_valid);
        }
        let (mut val_out, mut open_out) = ([NO; PARTS], [0u32; PARTS]);
        eval_values::<true, true>(self.parts, yes_out, no_out, root_out, &mut val_out[..=root_out], &mut open_out[..=root_out]);
        if val_out[root_out] == NO {
            return (0.0, 0.0);
        }
        let (mut val_in, mut open_in) = ([NO; PARTS], [0u32; PARTS]);
        eval_values::<false, true>(self.parts, yes_in, no_in, root_in, &mut val_in[..=root_in], &mut open_in[..=root_in]);
        if val_in[root_in] == YES {
            return self.whole_both(&x);
        }
        if val_in[root_in] == NO {
            let v_out = self.handoff_out(Sub { x, yes: yes_out, no: no_out }, open_out[root_out], root_out, halvings, &x, &fitted, child_valid);
            return (0.0, v_out);
        }
        if val_out[root_out] == YES {
            let v_out = {
                let mut c = self.as_out();
                c.weigh(&x, None);
                c.whole(&x)
            };
            let v_in = self.handoff_in(Sub { x, yes: yes_in, no: no_in }, open_in[root_in], root_in, halvings, &x, &fitted, child_valid);
            return (v_in, v_out);
        }
        let sub_in = narrow_root::<false>(self.parts, root_in, &val_in);
        let sub_out = narrow_root::<true>(self.parts, root_out, &val_out);
        let live_in = open_in[sub_in];
        let live_out = open_out[sub_out];
        let one_in = live_in.count_ones() == 1;
        let one_out = live_out.count_ones() == 1;
        if one_in && one_out && live_in == live_out {
            return self.measure_single_face_both(x, yes_in, no_in, yes_out, no_out, live_in.trailing_zeros(), halvings, &x, &fitted, child_valid);
        }
        let any_flat_pair = self.is_flat_pair(live_in) || self.is_flat_pair(live_out);
        let weighing = self.weighed_in.is_some();
        if one_in || one_out || (!weighing && any_flat_pair) {
            return self.handoff_both(x, yes_in, no_in, yes_out, no_out, live_in, live_out, sub_in, sub_out, halvings, &fitted, child_valid);
        }
        let vol = volume_of(&x);
        if vol > self.meta.matters && self.left_in > 0 && self.left_out > 0 {
            let p_in = self.as_in().plane(live_in, &x);
            let p_out = self.as_out().plane(live_out, &x);
            match (p_in, p_out) {
                (Some((k1, at1, h1)), Some((k2, at2, h2))) if k1 == k2 && at1 == at2 => {
                    self.left_in -= 1;
                    self.left_out -= 1;
                    let (mut sum_in, mut sum_out) = (0.0, 0.0);
                    for (end, low) in [(0, true), (1, false)] {
                        let mut px = x;
                        px[k1][1 - end] = at1;
                        if px[k1][0] >= px[k1][1] {
                            continue;
                        }
                        let (mut yi, mut ni, mut yo, mut no) = (yes_in, no_in, yes_out, no_out);
                        if let Some((i, low_holds)) = h1 {
                            *(if low == low_holds { &mut yi } else { &mut ni }) |= 1 << i;
                        }
                        if let Some((i, low_holds)) = h2 {
                            *(if low == low_holds { &mut yo } else { &mut no }) |= 1 << i;
                        }
                        let (vi, vo) = self.measure_both(px, yi, ni, yo, no, live_in, live_out, sub_in, sub_out, halvings, &x, &fitted, child_valid);
                        sum_in = add_dir(sum_in, vi, false);
                        sum_out = add_dir(sum_out, vo, true);
                    }
                    return (sum_in, sum_out);
                }
                (Some(_), _) | (_, Some(_)) => {
                    return self.handoff_both(x, yes_in, no_in, yes_out, no_out, live_in, live_out, sub_in, sub_out, halvings, &fitted, child_valid);
                }
                (None, None) => {}
            }
            if weighing && any_flat_pair {
                return self.handoff_both(x, yes_in, no_in, yes_out, no_out, live_in, live_out, sub_in, sub_out, halvings, &fitted, child_valid);
            }
            if halvings > 0 {
                let mask_in = self.halve_mask::<false>(live_in, &x, &fitted);
                let mask_out = self.halve_mask::<true>(live_out, &x, &fitted);
                if mask_in == mask_out && mask_out != 0 {
                    self.left_in -= 1;
                    self.left_out -= 1;
                    let (pieces, count) = halve_box(x, mask_out);
                    let (mut sum_in, mut sum_out) = (0.0, 0.0);
                    for px in &pieces[..count] {
                        let (vi, vo) = self.measure_both(*px, yes_in, no_in, yes_out, no_out, live_in, live_out, sub_in, sub_out, halvings - 1, &x, &fitted, child_valid);
                        sum_in = add_dir(sum_in, vi, false);
                        sum_out = add_dir(sum_out, vo, true);
                    }
                    return (sum_in, sum_out);
                } else if mask_in != 0 || mask_out != 0 {
                    return self.handoff_both(x, yes_in, no_in, yes_out, no_out, live_in, live_out, sub_in, sub_out, halvings, &fitted, child_valid);
                }
            }
        } else if vol > self.meta.matters && (self.left_in > 0 || self.left_out > 0) {
            return self.handoff_both(x, yes_in, no_in, yes_out, no_out, live_in, live_out, sub_in, sub_out, halvings, &fitted, child_valid);
        }
        // Both sides at leaf: run `joined` reusing `fitted` directly without copying `Fitted`.
        if weighing && any_flat_pair {
            return self.handoff_both(x, yes_in, no_in, yes_out, no_out, live_in, live_out, sub_in, sub_out, halvings, &fitted, child_valid);
        }
        let all = mul_dir(mul_dir(diff(x[0][1], x[0][0], true), diff(x[1][1], x[1][0], true), true), diff(x[2][1], x[2][0], true), true);
        let mut memo = [0.0; PARTS];
        let v_in = {
            let mut c = self.as_in();
            let mut done = 0u64;
            let v = c.joined_both(sub_in, &x, all, &fitted, &val_in[..=sub_in], &mut memo, &mut done);
            c.weigh(&x, Some(v));
            v
        };
        let v_out = {
            let mut c = self.as_out();
            let mut done = 0u64;
            let v = c.joined_both(sub_out, &x, all, &fitted, &val_out[..=sub_out], &mut memo, &mut done);
            c.weigh(&x, Some(v));
            v
        };
        (v_in, v_out)
    }
}
