//! The span read, and whether the written motion goes on past its end.

use crate::Effort;
use crate::num::round3;
use ink_lang::view::ModelView;

impl<'a> Effort<'a> {
    /// The span read, and why the written motion is not over at its end, if it is not: still moving, or
    /// moving again within one span's length after, and not repeating the span (a steady cycle repeats).
    pub fn span(&self) -> (Option<(f64, f64)>, Option<String>) {
        let Some(Ok(run)) = self.run.get() else {
            let Some((kin, span)) = self.kin.get().and_then(|k| k.as_ref()).and_then(|k| Some((k, k.span?))) else { return (None, None) };
            let view = &*self.view.borrow();
            let rates = |t: f64| -> Option<Vec<f64>> {
                let ctx = ink_dynamics::Ctx { t, ..view.ctx.clone() };
                Some(self.rates.iter().flatten().map(|&rate| view.doc.scalar(rate, &ctx)).collect())
            };
            let most = |k: usize, end: f64| kin.rate[k].iter().fold(end, |m, r| m.max(r.abs()));
            return (Some(span), self.span_goes_on(span, rates, most, |k| &self.actuators[k].0));
        };
        let Some(span) = run.span else { return (None, None) };
        let rates = |t: f64| {
            let m = run.model.at(t);
            m.unsolved.is_none().then(|| m.q.iter().map(|q| q[1]).collect::<Vec<f64>>())
        };
        let most = |k: usize, end: f64| run.at.iter().map(|(_, m)| m.q[k][1].abs()).fold(end, f64::max);
        (Some(span), self.span_goes_on(span, rates, most, |k| &run.model.coords[k].name))
    }

    fn span_goes_on<'s>(&self, (a, b): (f64, f64), rates: impl Fn(f64) -> Option<Vec<f64>>, most: impl Fn(usize, f64) -> f64, name: impl Fn(usize) -> &'s str) -> Option<String> {
        let end = rates(b)?;
        let near = |k: usize, x: f64, y: f64| (x - y).abs() <= 1e-6 * most(k, end[k].abs()) + 1e-9;
        let moving = (0..end.len()).find(|&k| !near(k, end[k], 0.0));
        let (mut holds, mut repeats, mut first) = (moving.is_none(), true, None);
        for i in 1..=8 {
            let s = (b - a) * i as f64 / 8.0;
            let after = rates(b + s)?;
            let again = rates(a + s);
            for k in 0..end.len() {
                if !near(k, after[k], end[k]) {
                    holds = false;
                    first = first.or(Some((k, b + s, after[k])));
                }
                if moving == Some(k) && i == 8 {
                    first = first.or(Some((k, b + s, after[k])));
                }
                repeats &= again.as_ref().is_some_and(|again| near(k, after[k], again[k]));
            }
        }
        let why = first.filter(|_| !holds && !repeats).map(|(k, t, rate)| {
            format!(
                "the written motion goes on after the span's end: {} moves at {} a second at t = {b} and at {} at t = {}, neither at rest nor repeating the span. \
                 The answer is of t {a} to {b} alone: give a span that covers the motion ((t-span A B), or --t-span A:B)",
                name(k),
                round3(end[k]),
                round3(rate),
                round3(t)
            )
        });
        why.or_else(|| if holds { self.beyond(&self.view.borrow(), a, b) } else { None })
    }

    /// For a motion at rest through one span past its end: None where interval bounds prove every drive at
    /// rest for good after b; else where it moves again (by bisection), or that it is not known.
    fn beyond(&self, view: &ModelView, a: f64, b: f64) -> Option<String> {
        // (Over the whole of every ranged param: the bounds are of all its values.)
        let ctx = &view.ctx;
        let rest = |k: usize, from: f64, to: f64| match self.moved[k].0 {
            Some(rate) => {
                let (low, high) = ink_dynamics::rate_bounds(&view.doc, rate, ctx, (from, to));
                low.abs() <= 1e-9 && high.abs() <= 1e-9
            }
            None => false,
        };
        // From just past b: a profile ending exactly at b reads there as either piece.
        let (b0, far) = (b + 1e-6 * (b - a), b + 1e9);
        let open: Vec<usize> = (0..self.moved.len()).filter(|&k| !rest(k, b0, far)).collect();
        let k = *open.first()?;
        let alone = format!("The answer is of t {a} to {b} alone: give a span that covers the motion ((t-span A B), or --t-span A:B)");
        let Some(rate) = self.moved[k].0 else {
            return Some(format!(
                "it is not known whether the written motion goes on after the span's end: {} is moved by a value solved or simulated, which is not read past t = {b}. {alone}",
                self.joints[k].0
            ));
        };
        let (mut from, mut to) = (b0, far);
        while to - from > 1e-3 * (b - a) {
            let mid = 0.5 * (from + to);
            if rest(k, from, mid) {
                from = mid;
            } else {
                to = mid;
            }
        }
        let read = |t: f64| view.doc.scalar(rate, &ink_dynamics::Ctx { t, ..ctx.clone() });
        let found = (0..=64).map(|i| from + (to - from + 0.25 * (b - a)) * i as f64 / 64.0).map(|t| (t, read(t))).find(|(_, r)| r.abs() > 1e-9);
        Some(match found {
            Some((t, r)) => format!(
                "the written motion goes on after the span's end: {} is at rest at t = {b} and moves again, at {} a second at t = {}. {alone}",
                self.joints[k].0,
                round3(r),
                round3(t)
            ),
            None => format!(
                "it is not known whether the written motion goes on after the span's end: nothing proves {} at rest for good after t = {b} (its drive's formula is not \
                 one whose end the kernel can read: a profile with a duration, a clamp or a select on t is), and it was not found moving. {alone}",
                self.joints[k].0
            ),
        })
    }
}
