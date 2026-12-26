//! How far a piece's form strays from its step's values, sampled at the box's 27 points (and 64
//! more inside, where it is not finite at them all).

use super::super::Step;
use super::super::algebra::{fval, pval_deg, smax};
use super::form::numbers_axes;
use super::*;
use std::cell::Cell;

/// The box's middle, of its 27 points.
const MIDDLE: usize = 13;

impl TreeBuilder<'_> {
    #[allow(clippy::too_many_arguments)]
    fn sample_row<const N: usize>(
        steps: &[Step],
        pp: &Pp,
        p: &Piece,
        points: &[[f64; 3]; N],
        samples: &mut Vec<[f64; N]>,
        sample_axes: &mut Vec<u8>,
        pending: &mut Vec<u32>,
        row_of: impl Fn(&Piece) -> &Cell<u32>,
    ) -> Option<usize> {
        let row = row_of(p);
        if row.get() != NO_ROW {
            return Some(row.get() as usize);
        }
        // Only visit dependencies of pieces whose sampled error is needed.
        pending.clear();
        pending.push(NO_PIECE);
        let zero = [0.0; N];
        let sub_step = Step { op: 16, ..Default::default() };
        while let Some(&top) = pending.last() {
            let q = if top == NO_PIECE { p } else { pp.get(top) };
            if q.step_idx == STEP_NONE {
                return None;
            }
            let ops = [q.ea, q.eb, q.ec];
            if let Some(dep) = ops.into_iter().find(|&r| r != NO_PIECE && row_of(pp.get(r)).get() == NO_ROW) {
                pending.push(dep);
                continue;
            }
            let [a, b, c] = ops.map(|r| if r == NO_PIECE { &zero } else { &samples[row_of(pp.get(r)).get() as usize] });
            let [ax_a, ax_b, ax_c] = ops.map(|r| if r == NO_PIECE { 0u8 } else { sample_axes[row_of(pp.get(r)).get() as usize] });
            let ex = if q.step_idx == STEP_SUB { &sub_step } else { &steps[q.step_idx as usize] };
            let (mut values, ax) = numbers_axes(ex, q.ek, (ax_a, ax_b, ax_c), a, b, c, points);
            if q.esign_neg {
                values = values.map(|v| -v);
            }
            row_of(q).set(samples.len() as u32);
            samples.push(values);
            sample_axes.push(ax);
            pending.pop();
        }
        let r = row.get();
        (r != NO_ROW).then_some(r as usize)
    }
    pub(super) fn outer_samples(&self, pp: &Pp, p: &Piece) -> Option<[f64; 27]> {
        self.ensure_pt();
        let pt = self.l.pt.borrow();
        let mut samples = self.l.outer.borrow_mut();
        let mut axes = self.l.outer_axes.borrow_mut();
        let mut stack = self.l.sample_stack.borrow_mut();
        Self::sample_row(self.s, pp, p, &pt, &mut samples, &mut axes, &mut stack, |p| &p.outer_row).map(|i| samples[i])
    }
    pub(super) fn keep_outer(&self, p: &Piece, values: [f64; 27]) {
        let mut samples = self.l.outer.borrow_mut();
        let mut axes = self.l.outer_axes.borrow_mut();
        p.outer_row.set(samples.len() as u32);
        samples.push(values);
        axes.push(0b111);
    }
    pub(super) fn misfit(&self, pp: &Pp, p: &Piece) -> f64 {
        if p.mis.get() >= 0.0 {
            return p.mis.get();
        }
        let m = self.misfit_of(pp, p);
        p.mis.set(m);
        m
    }
    pub(super) fn misfit_of(&self, pp: &Pp, p: &Piece) -> f64 {
        self.ensure_pt();
        let pt = self.l.pt.borrow();
        let (worst_outer, whole) = {
            let mut samples = self.l.outer.borrow_mut();
            let mut axes = self.l.outer_axes.borrow_mut();
            let mut stack = self.l.sample_stack.borrow_mut();
            let Some(row) = Self::sample_row(self.s, pp, p, &pt, &mut samples, &mut axes, &mut stack, |p| &p.outer_row) else {
                return f64::INFINITY;
            };
            let values = &samples[row];
            if !values[MIDDLE].is_finite() {
                return f64::INFINITY;
            }
            let (worst, got) = self.gap(&p.f, values, &pt);
            (worst, got == 27)
        };
        drop(pt);
        if whole {
            return worst_outer;
        }
        let (c, h) = (&self.c, &self.h);
        let points =
            std::array::from_fn(|n| [c[0] + ((n & 3) as f64 - 1.5) * 0.5 * h[0], c[1] + ((n >> 2 & 3) as f64 - 1.5) * 0.5 * h[1], c[2] + ((n >> 4) as f64 - 1.5) * 0.5 * h[2]]);
        let mut samples = self.l.inner.borrow_mut();
        let mut axes = self.l.inner_axes.borrow_mut();
        let mut stack = self.l.sample_stack.borrow_mut();
        let Some(row) = Self::sample_row(self.s, pp, p, &points, &mut samples, &mut axes, &mut stack, |p| &p.inner_row) else { return f64::INFINITY };
        let (worst, got) = self.gap(&p.f, &samples[row], &points);
        if got >= 8 { smax(worst_outer, worst) } else { f64::INFINITY }
    }
    /// The widest gap between the form and the samples (`values` at `points`) finite, and how
    /// many are.
    #[inline]
    fn gap<const N: usize>(&self, f: &One, values: &[f64; N], points: &[[f64; 3]; N]) -> (f64, usize) {
        let (mut worst, mut got) = (0.0, 0);
        if f.k == 0.0 {
            for (&v, &[x, y, z]) in values.iter().zip(points) {
                if v.is_finite() {
                    got += 1;
                    worst = smax(worst, (pval_deg(&f.p, f.deg, x, y, z) - v).abs());
                }
            }
        } else {
            let form = self.l.form_of(f);
            for (&v, &[x, y, z]) in values.iter().zip(points) {
                if v.is_finite() {
                    got += 1;
                    worst = smax(worst, (fval(&form, x, y, z) - v).abs());
                }
            }
        }
        (worst, got)
    }
}
