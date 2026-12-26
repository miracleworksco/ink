//! What a speed can be between the moments read: its drive's rate bounded by intervals over each step.

use crate::Effort;
use ink_dynamics::{Ctx, SpeedBound};

/// How far past what is read a bound may reach and be taken as what is read: its outward rounding.
pub(crate) const ROUNDING: f64 = 1e-9;
/// Halvings of a piece of a step, and halvings of the step, at most.
const DEPTH: usize = 48;
const PIECES: usize = 1024;

/// What lies within `eps` past `(low, high)` is its rounding.
pub(crate) fn eps((low, high): (f64, f64)) -> f64 {
    ROUNDING * low.abs().max(high.abs()) + 1e-12
}

/// A piece of a step: its span, halvings, whether its drive may jump in it, and its speed's bound there.
struct Piece {
    span: (f64, f64),
    depth: usize,
    jumps: bool,
    bound: Option<(f64, f64)>,
}

/// The least and most a speed can be at any moment of step `s`: `bound` over pieces of it, the piece that
/// reaches furthest past the speeds read (at the pieces' ends and middles) halved first, until none reaches
/// past them by more than their rounding, or the pieces run out; None where a piece as short as the
/// halvings allow may still jump.
fn step_speeds(bound: &SpeedBound, ctx: &Ctx, s: (f64, f64)) -> Option<(f64, f64)> {
    let (first, last) = (bound.at(ctx, s.0), bound.at(ctx, s.1));
    let mut read = (first.min(last), first.max(last));
    let piece = |span: (f64, f64), depth: usize, jumps: bool| Piece { span, depth, jumps, bound: if jumps { None } else { bound.rate(ctx, span) } };
    let mut pieces = vec![piece(s, 0, bound.may_jump(ctx, s)?)];
    let past = |p: &Piece, read: (f64, f64)| p.bound.map_or(f64::INFINITY, |b| (read.0 - b.0).max(b.1 - read.1));
    for _ in 0..PIECES {
        let (i, most) = pieces.iter().enumerate().map(|(i, p)| (i, past(p, read))).fold((0, f64::NEG_INFINITY), |a, b| if b.1 > a.1 { b } else { a });
        if most <= eps(read) {
            break;
        }
        let (span, depth, jumps) = (pieces[i].span, pieces[i].depth, pieces[i].jumps);
        let mid = 0.5 * (span.0 + span.1);
        if depth >= DEPTH || !(span.0 < mid && mid < span.1) {
            break;
        }
        let x = bound.at(ctx, mid);
        read = (read.0.min(x), read.1.max(x));
        pieces.swap_remove(i);
        for half in [(span.0, mid), (mid, span.1)] {
            pieces.push(piece(half, depth + 1, jumps && bound.may_jump(ctx, half)?));
        }
    }
    pieces.iter().try_fold(read, |r, p| p.bound.map(|b| (r.0.min(b.0), r.1.max(b.1))))
}

impl Effort<'_> {
    /// What joint `j`'s speed can be at any moment from the moment before `moment` of `times` (the span's start
    /// for the first) to the one after (its end for the last), its drive's rate bounded over each step between
    /// (`step_speeds`). Ok(None) where its rate is no formula of t, or there is no step; Err(step) where its
    /// drive may jump in that step.
    pub(crate) fn between(&self, j: usize, times: &[f64], moment: usize, span: Option<(f64, f64)>) -> Result<Option<(f64, f64)>, (f64, f64)> {
        let (Some(rate), Some((a, b)), Some(&t)) = (self.moved[j].0, span, times.get(moment)) else { return Ok(None) };
        let before = if moment == 0 { a } else { times[moment - 1] };
        let after = times.get(moment + 1).copied().unwrap_or(b);
        let view = &*self.view.borrow();
        let bound = self.bounds[j].get_or_init(|| SpeedBound::new(&view.doc, self.drives[j], rate));
        let mut range: Option<(f64, f64)> = None;
        for s in [(before, t), (t, after)].into_iter().filter(|s| s.0 < s.1) {
            let key = (j, s.0.to_bits(), s.1.to_bits());
            let found = *self.speeds.borrow_mut().entry(key).or_insert_with(|| step_speeds(bound, &view.ctx, s));
            let found = found.ok_or(s)?;
            range = Some(range.map_or(found, |r: (f64, f64)| (r.0.min(found.0), r.1.max(found.1))));
        }
        Ok(range)
    }
}
