use super::round_fit::{fit_apart, fit_bound};
use super::{
    Bound, Fitted, FittedBothSet, FittedBound, MOMENTS, NO, PARTS, Part, RegionMeta, Round, SLABS, Sub, YES, change_mask, diff, eval_values, halve_box, narrow_root, range_bound,
    range_linear, volume_of,
};
use crate::integral::clipping::{AxisHalf, stretches_volume, uniform_sum_below};
use ink_core::interval::{I, add_dir, div_o, mul_dir, sub_o};

pub(super) struct Cut<'a, const UPPER: bool> {
    pub(super) parts: &'a [Part],
    pub(super) rounds: &'a [Round],
    pub(super) bounds: &'a [Bound],
    pub(super) meta: &'a RegionMeta,
    pub(super) left: u32,
    /// The moments of the pieces measured so far, where they are asked for.
    pub(super) weighed: Option<&'a mut [f64; MOMENTS]>,
}

impl<const UPPER: bool> Cut<'_, UPPER> {
    #[inline(always)]
    fn exact_round(&self, i: u32) -> Option<u8> {
        let r = self.meta.round_of_face[i as usize];
        (r != u8::MAX).then_some(r)
    }

    #[inline(always)]
    fn is_and(&self, p: Part) -> Option<(usize, usize)> {
        match p {
            Part::And(a, b) => Some((a as usize, b as usize)),
            Part::Known(a, b) if UPPER => Some((a as usize, b as usize)),
            _ => None,
        }
    }

    /// Evaluates one undecided face `i` on `s.x`, updating `s.yes`/`s.no` and `fitted`/`child_valid`.
    #[inline]
    fn eval_face(&self, i: u32, s: &mut Sub, parent_x: &[[f64; 2]; 3], parent_fitted: &Fitted, parent_valid: u8, fitted: &mut Fitted, child_valid: &mut u8) {
        if let Some(r) = self.exact_round(i) {
            let ru = r as usize;
            let has_parent = (parent_valid >> r) & 1 != 0;
            if has_parent {
                let reads = self.meta.round_reads[ru];
                let same = (reads & 1 == 0 || s.x[0] == parent_x[0]) && (reads & 2 == 0 || s.x[1] == parent_x[1]) && (reads & 4 == 0 || s.x[2] == parent_x[2]);
                if same {
                    fitted.bounds[ru] = parent_fitted.bounds[ru];
                    *child_valid |= 1 << r;
                    return;
                }
                if self.weighed.is_none() {
                    let (plo, phi) = range_linear(&parent_fitted.bounds[ru], &s.x);
                    if UPPER {
                        if plo > 0.0 {
                            s.no |= 1 << i;
                            return;
                        }
                    } else if phi < 0.0 {
                        s.yes |= 1 << i;
                        return;
                    }
                }
            }
            let fb = fit_bound::<UPPER>(&self.rounds[ru], self.meta, ru, &s.x);
            let (lo, hi) = range_linear(&fb, &s.x);
            if if UPPER { hi <= 0.0 } else { hi < 0.0 } {
                s.yes |= 1 << i;
            } else if if UPPER { lo > 0.0 } else { lo >= 0.0 } {
                s.no |= 1 << i;
            } else {
                fitted.bounds[ru] = fb;
                *child_valid |= 1 << r;
            }
        } else {
            let (lo, hi) = range_bound(&self.bounds[i as usize], &s.x);
            if if UPPER { hi <= 0.0 } else { hi < 0.0 } {
                s.yes |= 1 << i;
            } else if if UPPER { lo > 0.0 } else { lo >= 0.0 } {
                s.no |= 1 << i;
            }
        }
    }

    /// Each part over the piece: all of it, none of it, or open with the open faces it turns on.
    fn eval(
        &self,
        s: &mut Sub,
        live: u32,
        root: usize,
        parent_x: &[[f64; 2]; 3],
        parent_fitted: &Fitted,
        parent_valid: u8,
        fitted: &mut Fitted,
        child_valid: &mut u8,
        val: &mut [u8],
        open: &mut [u32],
    ) {
        let mut undecided = live & !(s.yes | s.no) & self.meta.face_mask;
        while undecided != 0 {
            let i = undecided.trailing_zeros();
            undecided &= undecided - 1;
            self.eval_face(i, s, parent_x, parent_fitted, parent_valid, fitted, child_valid);
        }
        eval_values::<UPPER, true>(self.parts, s.yes, s.no, root, val, open);
    }

    /// Adds to the moments those of a piece: all of it material (`held` none), or holding `held` of it.
    ///
    /// From the box's low corner no coordinate is below 0, so each product of them rises along every axis: over the
    /// material a piece holds it is at least its value at the piece's low corner and at most that at its high one.
    pub(super) fn weigh(&mut self, x: &[[f64; 2]; 3], held: Option<f64>) {
        let Some(sums) = self.weighed.as_deref_mut() else { return };
        if x.iter().any(|a| !(a[0] < a[1])) || held.is_some_and(|h| !(h > 0.0)) {
            return;
        }
        let dir_diff = |a: f64, b: f64| diff(a, b, UPPER).max(0.0);
        let corner = self.meta.corner;
        let mut add_term = |j: usize, v: f64| {
            let v = if UPPER { v } else { v.max(0.0) };
            sums[j] = add_dir(sums[j], v, UPPER);
        };
        if let Some(h) = held {
            let u: [f64; 3] = std::array::from_fn(|k| dir_diff(if UPPER { x[k][1] } else { x[k][0] }, corner[k]));
            let u00 = mul_dir(u[0], u[0], UPPER);
            let u11 = mul_dir(u[1], u[1], UPPER);
            let u22 = mul_dir(u[2], u[2], UPPER);
            let u01 = mul_dir(u[0], u[1], UPPER);
            let u12 = mul_dir(u[1], u[2], UPPER);
            let u02 = mul_dir(u[0], u[2], UPPER);
            add_term(0, mul_dir(u[0], h, UPPER));
            add_term(1, mul_dir(u[1], h, UPPER));
            add_term(2, mul_dir(u[2], h, UPPER));
            add_term(3, mul_dir(u00, h, UPPER));
            add_term(4, mul_dir(u11, h, UPPER));
            add_term(5, mul_dir(u22, h, UPPER));
            add_term(6, mul_dir(u01, h, UPPER));
            add_term(7, mul_dir(u12, h, UPPER));
            add_term(8, mul_dir(u02, h, UPPER));
        } else {
            let dir = |r: I| if UPPER { r.hi.max(0.0) } else { r.lo.max(0.0) };
            let div_dir = |num: f64, den: f64| dir(div_o(I::point(num), I::point(den)));
            let f: [[f64; 3]; 3] = std::array::from_fn(|k| {
                let u0 = dir_diff(x[k][0], corner[k]);
                let u1 = dir_diff(x[k][1], corner[k]);
                let w = dir_diff(x[k][1], x[k][0]);
                let f1 = mul_dir(w, add_dir(mul_dir(0.5, u0, UPPER), mul_dir(0.5, u1, UPPER), UPPER), UPPER);
                let u00 = mul_dir(u0, u0, UPPER);
                let u01 = mul_dir(u0, u1, UPPER);
                let u11 = mul_dir(u1, u1, UPPER);
                let q = div_dir(add_dir(add_dir(u00, u01, UPPER), u11, UPPER), 3.0);
                let f2 = mul_dir(w, q, UPPER);
                [w, f1, f2]
            });
            let w01 = mul_dir(f[0][0], f[1][0], UPPER);
            let f01_w1 = mul_dir(f[0][1], f[1][0], UPPER);
            let w0_f11 = mul_dir(f[0][0], f[1][1], UPPER);
            add_term(0, mul_dir(f01_w1, f[2][0], UPPER));
            add_term(1, mul_dir(w0_f11, f[2][0], UPPER));
            add_term(2, mul_dir(w01, f[2][1], UPPER));
            add_term(3, mul_dir(mul_dir(f[0][2], f[1][0], UPPER), f[2][0], UPPER));
            add_term(4, mul_dir(mul_dir(f[0][0], f[1][2], UPPER), f[2][0], UPPER));
            add_term(5, mul_dir(w01, f[2][2], UPPER));
            add_term(6, mul_dir(mul_dir(f[0][1], f[1][1], UPPER), f[2][0], UPPER));
            add_term(7, mul_dir(w0_f11, f[2][1], UPPER));
            add_term(8, mul_dir(f01_w1, f[2][1], UPPER));
        }
    }

    /// Weighs a piece in slabs across the axis `k`, each holding `held` of it.
    fn weigh_slabs_axis(&mut self, k: usize, x: &[[f64; 2]; 3], held: impl Fn(&Self, &[[f64; 2]; 3]) -> f64) {
        if self.weighed.is_none() {
            return;
        }
        let [x0, x1] = x[k];
        let mut from = x0;
        for i in 1..=SLABS {
            let to = if i == SLABS { x1 } else { (x0 + (x1 - x0) * (i as f64 / SLABS as f64)).clamp(from, x1) };
            if from < to {
                let mut slab = *x;
                slab[k] = [from, to];
                let h = held(self, &slab);
                self.weigh(&slab, Some(h));
            }
            from = to;
        }
    }

    #[inline(always)]
    fn stretch_segment(&self, a: f64, from: f64, to: f64, c: f64) -> AxisHalf {
        let h = self.side([from, to]);
        if a == 0.0 {
            return AxisHalf { h, off: 0.0, coeff: 0.0 };
        }
        // a (from - c) on the side the bound is taken: from above its least, from below its most.
        let start = mul_dir(a, diff(from, c, (a > 0.0) != UPPER), !UPPER);
        let s = AxisHalf::across(h, mul_dir(a, h, !UPPER));
        AxisHalf { off: add_dir(start, s.off, !UPPER), ..s }
    }

    /// The volume under one flat bound in a piece. Its moments are those of the side it holds, where it reads one axis;
    /// else they are weighed in slabs, each holding what the bound leaves of it.
    pub(super) fn one_weighed(&mut self, i: usize, x: &[[f64; 2]; 3]) -> f64 {
        let f = self.bounds[i];
        if self.weighed.is_some() {
            match self.axis_cut(&f, x) {
                Some((k, at, Some(low))) => {
                    let mut held = *x;
                    held[k][if low { 1 } else { 0 }] = at;
                    if held[k][0] < held[k][1] {
                        self.weigh(&held, None);
                    }
                }
                _ => {
                    let change = |k: usize| f.neg[k].abs().max(f.pos[k].abs()) * (x[k][1] - x[k][0]);
                    let k = (1..3).fold(0, |best, k| if change(k) > change(best) { k } else { best });
                    self.weigh_slabs_axis(k, x, |this, slab| this.one(&f, slab));
                }
            }
        }
        self.one(&f, x)
    }

    /// The volume under one fitted linear bound in a piece, weighing moments if needed.
    pub(super) fn one_linear_weighed(&mut self, f: &FittedBound, x: &[[f64; 2]; 3]) -> f64 {
        let a0 = self.stretch_segment(f.a[0], x[0][0], x[0][1], f.c[0]);
        let a1 = self.stretch_segment(f.a[1], x[1][0], x[1][1], f.c[1]);
        let a2 = self.stretch_segment(f.a[2], x[2][0], x[2][1], f.c[2]);
        if self.weighed.is_some() {
            let fb = Bound { r: f.r, neg: f.a, pos: f.a, c: f.c };
            match self.axis_cut(&fb, x) {
                Some((k, at, Some(low))) => {
                    let mut held = *x;
                    held[k][if low { 1 } else { 0 }] = at;
                    if held[k][0] < held[k][1] {
                        self.weigh(&held, None);
                    }
                }
                _ => {
                    let change = |k: usize| f.a[k].abs() * (x[k][1] - x[k][0]);
                    let k = (1..3).fold(0, |best, k| if change(k) > change(best) { k } else { best });
                    let [x0, x1] = x[k];
                    let mut from = x0;
                    for i in 1..=SLABS {
                        let to = if i == SLABS { x1 } else { (x0 + (x1 - x0) * (i as f64 / SLABS as f64)).clamp(from, x1) };
                        if from < to {
                            let mut slab = *x;
                            slab[k] = [from, to];
                            let ak = self.stretch_segment(f.a[k], from, to, f.c[k]);
                            let h = match k {
                                0 => self.single_stretch_volume(f.r, ak, a1, a2),
                                1 => self.single_stretch_volume(f.r, a0, ak, a2),
                                _ => self.single_stretch_volume(f.r, a0, a1, ak),
                            };
                            let h = if UPPER { h.min(self.whole(&slab)) } else { h };
                            self.weigh(&slab, Some(h));
                        }
                        from = to;
                    }
                }
            }
        }
        let v = self.single_stretch_volume(f.r, a0, a1, a2);
        if UPPER { v.min(self.whole(x)) } else { v }
    }

    /// Two flat faces' volume in a piece (`pair`), its moments weighed in slabs: each holds the two faces' in it,
    /// or where that is not had, all of it from above and none from below.
    fn pair_weighed(&mut self, s: &Sub, live: u32, root: usize) -> Option<f64> {
        // Which way the two faces hold rests on the faces alone, not on the piece: each slab's is the piece's.
        let both = self.paired(s, live, root)?;
        let v = self.pair_in(both, live, &s.x)?;
        if self.weighed.is_some() {
            let (i, j) = (live.trailing_zeros() as usize, (31 - live.leading_zeros()) as usize);
            let (fi, fj) = (self.bounds[i], self.bounds[j]);
            let change = |k: usize| (fi.neg[k].abs().max(fi.pos[k].abs()) + fj.neg[k].abs().max(fj.pos[k].abs())) * (s.x[k][1] - s.x[k][0]);
            let k = (1..3).fold(0, |best, k| if change(k) > change(best) { k } else { best });
            self.weigh_slabs_axis(k, &s.x, |this, slab| this.pair_in(both, live, slab).unwrap_or_else(|| if UPPER { this.whole(slab) } else { 0.0 }));
        }
        Some(v)
    }

    #[inline(always)]
    fn side(&self, x: [f64; 2]) -> f64 {
        if UPPER { diff(x[1], x[0], true) } else { diff(x[1], x[0], false).max(0.0) }
    }

    #[inline(always)]
    pub(super) fn whole(&self, x: &[[f64; 2]; 3]) -> f64 {
        mul_dir(mul_dir(self.side(x[0]), self.side(x[1]), UPPER), self.side(x[2]), UPPER)
    }

    #[inline]
    fn single_stretch_volume(&self, r: f64, a0: AxisHalf, a1: AxisHalf, a2: AxisHalf) -> f64 {
        let full = mul_dir(mul_dir(a0.h, a1.h, UPPER), a2.h, UPPER);
        if !(full > 0.0) {
            return 0.0;
        }
        if !(a0.off.is_finite() && a0.coeff.is_finite() && a1.off.is_finite() && a1.coeff.is_finite() && a2.off.is_finite() && a2.coeff.is_finite()) {
            return if UPPER { full } else { 0.0 };
        }
        let s = add_dir(add_dir(add_dir(-r, -a0.off, UPPER), -a1.off, UPPER), -a2.off, UPPER);
        let p = uniform_sum_below::<UPPER>([a0.coeff, a1.coeff, a2.coeff], s);
        if p == 0.0 {
            0.0
        } else if p == 1.0 {
            full
        } else {
            mul_dir(p, full, UPPER)
        }
    }

    /// Exact volume under a fitted linear bound (`neg == pos == a`), with no straddle branching.
    fn one_linear(&self, f: &FittedBound, x: &[[f64; 2]; 3]) -> f64 {
        let a0 = self.stretch_segment(f.a[0], x[0][0], x[0][1], f.c[0]);
        let a1 = self.stretch_segment(f.a[1], x[1][0], x[1][1], f.c[1]);
        let a2 = self.stretch_segment(f.a[2], x[2][0], x[2][1], f.c[2]);
        let v = self.single_stretch_volume(f.r, a0, a1, a2);
        if UPPER { v.min(self.whole(x)) } else { v }
    }

    /// The volume under one bound in a piece: exact, to rounding.
    fn one(&self, f: &Bound, x: &[[f64; 2]; 3]) -> f64 {
        let mut halves = [[AxisHalf::NONE; 2]; 3];
        let mut counts = [1usize; 3];
        let mut any_split = false;
        for k in 0..3 {
            let (c, [x0, x1]) = (f.c[k], x[k]);
            if x0 < c && c < x1 && f.neg[k] != f.pos[k] {
                counts[k] = 2;
                any_split = true;
                halves[k] = [self.stretch_segment(f.neg[k], x0, c, c), self.stretch_segment(f.pos[k], c, x1, c)];
            } else {
                halves[k][0] = self.stretch_segment(if x1 <= c { f.neg[k] } else { f.pos[k] }, x0, x1, c);
            }
        }
        let v = if !any_split { self.single_stretch_volume(f.r, halves[0][0], halves[1][0], halves[2][0]) } else { stretches_volume::<UPPER>(f.r, &halves, counts) };
        if UPPER { v.min(self.whole(x)) } else { v }
    }

    /// Where to cut a bound that reads one axis in this piece: the axis, the place, and the side it then holds (the
    /// low one or not), or none of them while its slope changes at the centre, where it is cut.
    fn axis_cut(&self, f: &Bound, x: &[[f64; 2]; 3]) -> Option<(usize, f64, Option<bool>)> {
        let reads = |k: usize| (x[k][0] < f.c[k] && f.neg[k] != 0.0) || (x[k][1] > f.c[k] && f.pos[k] != 0.0);
        let mut axes = (0..3).filter(|&k| reads(k));
        let (Some(k), None) = (axes.next(), axes.next()) else { return None };
        let (c, [x0, x1]) = (f.c[k], x[k]);
        if x0 < c && c < x1 && f.neg[k] != f.pos[k] {
            return Some((k, c, None));
        }
        let a = if x1 <= c { f.neg[k] } else { f.pos[k] };
        let zero = sub_o(I::point(c), div_o(I::point(f.r), I::point(a)));
        // The side that must be proven (none of it from above, all of it from below) ends short of the zero.
        let at = if UPPER == (a > 0.0) { zero.hi } else { zero.lo };
        Some((k, at.clamp(x0, x1), Some(a > 0.0)))
    }

    /// A flat face of the open ones that reads one axis in this piece, and its cut.
    pub(super) fn plane(&self, mut open: u32, x: &[[f64; 2]; 3]) -> Option<(usize, f64, Option<(u32, bool)>)> {
        open &= !self.meta.exact_round_mask;
        while open != 0 {
            let i = open.trailing_zeros();
            open &= open - 1;
            if let Some((k, at, holds)) = self.axis_cut(&self.bounds[i as usize], x) {
                return Some((k, at, holds.map(|low| (i, low))));
            }
        }
        None
    }

    /// Measures an open single face `i` (flat or round, halving a round face while its curvature gap matters).
    #[inline]
    fn finish_single_face(&mut self, s: Sub, i: u32, halvings: u32, fitted: &Fitted, child_valid: u8) -> f64 {
        let Some(r) = self.exact_round(i) else {
            return self.one_weighed(i as usize, &s.x);
        };
        let ru = r as usize;
        let f = fitted.bounds[ru];
        if self.left > 0 && halvings > 0 {
            let vol = volume_of(&s.x);
            if vol > self.meta.matters {
                let across = (f.a[0].abs() * (s.x[0][1] - s.x[0][0])).max(f.a[1].abs() * (s.x[1][1] - s.x[1][0])).max(f.a[2].abs() * (s.x[2][1] - s.x[2][0]));
                let apart = fit_apart(&self.rounds[ru], self.meta, ru, &s.x);
                if vol * (apart / across).min(1.0) > self.meta.matters {
                    let mask = change_mask(&s.x, f.a.map(f64::abs));
                    if mask != 0 {
                        self.left -= 1;
                        let (pieces, count) = halve_box(s.x, mask);
                        let mut sum = 0.0;
                        for px in &pieces[..count] {
                            sum = add_dir(sum, self.measure_single_face(Sub { x: *px, ..s }, i, halvings - 1, &s.x, fitted, child_valid), UPPER);
                        }
                        return sum;
                    }
                }
            }
        }
        self.one_linear_weighed(&f, &s.x)
    }

    /// Fast path when `root` has simplified to a single face `i`: skips `val`/`open` arrays and `values()` walk.
    pub(super) fn measure_single_face(&mut self, mut s: Sub, i: u32, halvings: u32, parent_x: &[[f64; 2]; 3], parent_fitted: &Fitted, parent_valid: u8) -> f64 {
        let mut fitted = Fitted::default();
        let mut child_valid = 0u8;
        if ((s.yes | s.no) >> i) & 1 == 0 {
            self.eval_face(i, &mut s, parent_x, parent_fitted, parent_valid, &mut fitted, &mut child_valid);
        }
        if (s.yes >> i) & 1 != 0 {
            self.weigh(&s.x, None);
            return self.whole(&s.x);
        }
        if (s.no >> i) & 1 != 0 {
            return 0.0;
        }
        self.finish_single_face(s, i, halvings, &fitted, child_valid)
    }

    pub(super) fn measure(&mut self, mut s: Sub, live: u32, root: usize, halvings: u32, parent_x: &[[f64; 2]; 3], parent_fitted: &Fitted, parent_valid: u8) -> f64 {
        if let Part::Face(i) = self.parts[root] {
            return self.measure_single_face(s, i, halvings, parent_x, parent_fitted, parent_valid);
        }
        let (mut val, mut open) = ([NO; PARTS], [0u32; PARTS]);
        let mut fitted = Fitted::default();
        let mut child_valid = 0u8;
        self.eval(&mut s, live, root, parent_x, parent_fitted, parent_valid, &mut fitted, &mut child_valid, &mut val[..=root], &mut open[..=root]);
        match val[root] {
            YES => {
                self.weigh(&s.x, None);
                return self.whole(&s.x);
            }
            NO => return 0.0,
            _ => {}
        }
        let sub_root = narrow_root::<UPPER>(self.parts, root, &val);
        let live = open[sub_root];
        if live.count_ones() == 1 {
            return self.finish_single_face(s, live.trailing_zeros(), halvings, &fitted, child_valid);
        }
        // Two faces alone are measured with no cut; where moments are weighed, a cut at a face's plane comes first:
        // its pieces' moments are their own.
        let weighing = self.weighed.is_some();
        if !weighing && let Some(v) = self.pair(&s, live, sub_root) {
            return v;
        }
        // Whether the two faces were measured alone and were not had: no cut changes that.
        let mut unpaired = false;
        let vol = volume_of(&s.x);
        if self.left > 0 && vol > self.meta.matters {
            if let Some((k, at, holds)) = self.plane(live, &s.x) {
                self.left -= 1;
                let mut sum = 0.0;
                for (end, low) in [(0, true), (1, false)] {
                    // The low piece ends at the cut, the high one starts there.
                    let mut piece = s;
                    piece.x[k][1 - end] = at;
                    if piece.x[k][0] >= piece.x[k][1] {
                        continue;
                    }
                    if let Some((i, low_holds)) = holds {
                        *(if low == low_holds { &mut piece.yes } else { &mut piece.no }) |= 1 << i;
                    }
                    sum = add_dir(sum, self.measure(piece, live, sub_root, halvings, &s.x, &fitted, child_valid), UPPER);
                }
                return sum;
            }
            if weighing {
                if let Some(v) = self.pair_weighed(&s, live, sub_root) {
                    return v;
                }
                unpaired = true;
            }
            if halvings > 0 {
                // Halve along each axis the open faces change the most across, and those within half of it.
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
                        let f = &self.bounds[i as usize];
                        sums[0] += f.neg[0].abs().max(f.pos[0].abs());
                        sums[1] += f.neg[1].abs().max(f.pos[1].abs());
                        sums[2] += f.neg[2].abs().max(f.pos[2].abs());
                    }
                }
                let mask = change_mask(&s.x, sums);
                if mask != 0 {
                    self.left -= 1;
                    let (pieces, count) = halve_box(s.x, mask);
                    let mut sum = 0.0;
                    for px in &pieces[..count] {
                        sum = add_dir(sum, self.measure(Sub { x: *px, ..s }, live, sub_root, halvings - 1, &s.x, &fitted, child_valid), UPPER);
                    }
                    return sum;
                }
            }
        }
        if weighing
            && !unpaired
            && let Some(v) = self.pair_weighed(&s, live, sub_root)
        {
            return v;
        }
        let mut memo = [0.0; PARTS];
        let mut done = 0u64;
        let x = &s.x;
        // Every join's bounds take the whole piece, rounded up: once for all of them.
        let all = mul_dir(mul_dir(diff(x[0][1], x[0][0], true), diff(x[1][1], x[1][0], true), true), diff(x[2][1], x[2][0], true), true);
        let v = self.joined_with(sub_root, x, all, &val[..=sub_root], &mut memo, &mut done, |r| fitted.bounds[r]);
        self.weigh(x, Some(v));
        v
    }

    /// Two flat faces alone, as a wall's: where no point is outside both, both hold their sum less the piece; where
    /// none is inside both, either holds their sum. Exact, to rounding, with no cut.
    fn pair(&self, s: &Sub, live: u32, root: usize) -> Option<f64> {
        self.pair_in(self.paired(s, live, root)?, live, &s.x)
    }

    /// Where `live` is two flat faces alone: whether the material is where both hold (or else where either does).
    fn paired(&self, s: &Sub, live: u32, root: usize) -> Option<bool> {
        if live.count_ones() != 2 || (live & self.meta.exact_round_mask) != 0 {
            return None;
        }
        let (i, j) = (live.trailing_zeros(), 31 - live.leading_zeros());
        // With one face holding and the other not: neither way holds for both, each way for either.
        let mut val = [NO; PARTS];
        let mut with = |yes: u32, no: u32| {
            eval_values::<UPPER, false>(self.parts, s.yes | 1 << yes, s.no | 1 << no, root, &mut val[..=root], &mut []);
            val[root]
        };
        match (with(i, j), with(j, i)) {
            (NO, NO) => Some(true),
            (YES, YES) => Some(false),
            _ => None,
        }
    }

    /// The two faces `live` in the piece `x`, held where both are (`both`) or where either is.
    fn pair_in(&self, both: bool, live: u32, x: &[[f64; 2]; 3]) -> Option<f64> {
        let (i, j) = (live.trailing_zeros(), 31 - live.leading_zeros());
        let (p, q) = (&self.bounds[i as usize], &self.bounds[j as usize]);
        let sum = Bound {
            r: p.r + q.r,
            neg: [p.neg[0] + q.neg[0], p.neg[1] + q.neg[1], p.neg[2] + q.neg[2]],
            pos: [p.pos[0] + q.pos[0], p.pos[1] + q.pos[1], p.pos[2] + q.pos[2]],
            c: p.c,
        };
        let (lo, hi) = range_bound(&sum, x);
        if both {
            if !(hi < 0.0) {
                return None;
            }
        } else if !(lo > 0.0) {
            return None;
        }
        let (a, b) = (self.one(p, x), self.one(q, x));
        // The piece's volume rounded against the bound: it is taken off both and caps either.
        let piece = x.iter().fold(1.0, |v, x| mul_dir(v, if UPPER == both { diff(x[1], x[0], false).max(0.0) } else { diff(x[1], x[0], true) }, UPPER != both));
        if both { Some(add_dir(add_dir(a, b, UPPER), -piece, UPPER).max(0.0)) } else { Some(add_dir(a, b, UPPER).min(if UPPER { piece } else { f64::INFINITY })) }
    }

    /// A part's volume from its faces' alone: both hold at least their sum less the piece and at most the lesser;
    /// either holds at least the greater and at most their sum.
    fn joined_with(&self, p: usize, x: &[[f64; 2]; 3], all: f64, val: &[u8], memo: &mut [f64; PARTS], done: &mut u64, round_bound: impl Copy + Fn(usize) -> FittedBound) -> f64 {
        match val[p] {
            YES => return self.whole(x),
            NO => return 0.0,
            _ => {}
        }
        let bit = 1u64 << p;
        if (*done & bit) != 0 {
            return memo[p];
        }
        let part = self.parts[p];
        let v = match part {
            Part::Fixed => unreachable!("fixed parts are never open"),
            Part::Face(i) => match self.exact_round(i) {
                Some(r) => self.one_linear(&round_bound(r as usize), x),
                None => self.one(&self.bounds[i as usize], x),
            },
            Part::And(a, b) | Part::Or(a, b) | Part::Known(a, b) => {
                let is_and = self.is_and(part).is_some();
                let va = self.joined_with(a as usize, x, all, val, memo, done, round_bound);
                match (is_and, UPPER) {
                    (true, true) => {
                        if va == 0.0 {
                            0.0
                        } else {
                            va.min(self.joined_with(b as usize, x, all, val, memo, done, round_bound))
                        }
                    }
                    (true, false) => {
                        if va == 0.0 {
                            0.0
                        } else {
                            let vb = self.joined_with(b as usize, x, all, val, memo, done, round_bound);
                            add_dir(add_dir(va, vb, false), -all, false).max(0.0)
                        }
                    }
                    (false, true) => {
                        if va >= all {
                            all
                        } else {
                            let vb = self.joined_with(b as usize, x, all, val, memo, done, round_bound);
                            add_dir(va, vb, true).min(all)
                        }
                    }
                    (false, false) => {
                        let vb = self.joined_with(b as usize, x, all, val, memo, done, round_bound);
                        va.max(vb)
                    }
                }
            }
        };
        *done |= bit;
        memo[p] = v;
        v
    }

    pub(super) fn joined_both(&self, p: usize, x: &[[f64; 2]; 3], all: f64, fitted: &FittedBothSet, val: &[u8], memo: &mut [f64; PARTS], done: &mut u64) -> f64 {
        self.joined_with(p, x, all, val, memo, done, |r| {
            let b = &fitted.bounds[r];
            FittedBound { r: if UPPER { b.r_out } else { b.r_in }, a: b.a, c: b.c }
        })
    }
}
