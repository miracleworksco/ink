use ink_core::eval::{Ctx, Inputs, eval_interval_rates, eval_interval_rates_across, span_mid};
use ink_core::interval::{I, mag};
use ink_core::tape::Tape;

pub const START_STEPS: usize = 16;

pub const MAX_STEPS: usize = 4096;

pub fn rate(tape: &Tape, ctx: &Ctx, b: [I; 3], s: (f64, f64)) -> Option<f64> {
    let over = Ctx { t: span_mid(s), t_span: Some(s), ..ctx.clone() };
    rate_in(tape, &over, b)
}

pub(crate) fn rate_in(tape: &Tape, over: &Ctx, b: [I; 3]) -> Option<f64> {
    let inputs = Inputs { t: true, params: Vec::new() };
    let (_, r) = if tape.jumps.is_empty() { eval_interval_rates_across(tape, over, b, &inputs) } else { eval_interval_rates(tape, over, b, &inputs) };
    let r = r.first().map_or(0.0, |r| mag(*r));
    r.is_finite().then_some(r)
}

pub fn turn_back(mut lo: f64, mut hi: f64, falling: bool, rate: impl Fn(f64) -> f64) -> f64 {
    for _ in 0..60 {
        let mid = span_mid((lo, hi));
        if (rate(mid) < 0.0) == falling {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    span_mid((lo, hi))
}

/// How near [`turn_back_near`] finds a turn, of the way between where it looks.
pub(crate) const NEAR: f64 = 1.0 / (1u64 << 30) as f64;

/// Where `rate` changes sign in (lo, hi), as [`turn_back`] finds it but to [`NEAR`] of the way between them and in as few
/// looks as it can: where the chord between the two nearest looks crosses, and halfway wherever chords have fallen four looks
/// behind halving, so it never takes many more. For a rate each look at which is dear, and which says nothing nearer than that.
///
/// Looks lie on a grid, so searches of rates that differ only by a factor (motors of one train) look at the same places.
pub(crate) fn turn_back_near(from: f64, to: f64, falling: bool, rate: impl Fn(f64) -> f64) -> f64 {
    let near = NEAR * (to - from);
    let grid = near / 4.0;
    let (mut lo, mut hi) = (from, to);
    // What the rate was at each end, None where it was not looked at; an end kept twice counts for half.
    let (mut at_lo, mut at_hi): (Option<f64>, Option<f64>) = (None, None);
    let (mut last, mut halved) = (None, 16.0 * (to - from));
    while hi - lo > near {
        let whole = hi - lo;
        let mid = span_mid((lo, hi));
        let chord = at_lo.zip(at_hi).filter(|_| whole <= halved).map(|(l, h)| lo + whole * (l.abs() / (l.abs() + h.abs()))).filter(|t| t.is_finite());
        let t = chord.map_or(mid, |t| from + ((t.clamp(lo + near / 2.0, hi - near / 2.0) - from) / grid).round() * grid);
        let t = if lo < t && t < hi { t } else { mid };
        // Two floats apart: nothing lies between.
        if !(lo < t && t < hi) {
            break;
        }
        let r = rate(t);
        let before = (r < 0.0) == falling;
        if before {
            (lo, at_lo) = (t, Some(r));
            at_hi = at_hi.map(|h| if last == Some(true) { h / 2.0 } else { h });
        } else {
            (hi, at_hi) = (t, Some(r));
            at_lo = at_lo.map(|l| if last == Some(false) { l / 2.0 } else { l });
        }
        last = Some(before);
        halved /= 2.0;
    }
    span_mid((lo, hi))
}

#[cfg(test)]
mod tests {
    use super::{NEAR, turn_back, turn_back_near};
    use std::cell::Cell;

    #[test]
    fn a_rate_s_turn_is_found_in_few_looks_where_halving_finds_it() {
        type Rate = fn(f64) -> f64;
        // A smooth peak, one near an end, a flat one, a kink, a jump, and a rate that is known on one side alone.
        let rates: [(Rate, usize); 6] = [
            (|t| (t * 1.3).cos(), 8),
            (|t| 1e-3 - (t - 0.2) - (t - 0.2).powi(3), 16),
            (|t| -(t - 1.1f64).powi(3), 8),
            (|t| if t < 0.7 { 3.0 } else { -0.01 }, 36),
            (|t| if t < 1.9 { 1.0 } else { -1e9 * (t - 1.8) }, 36),
            (|t| if t < 0.9 { 1.0 - t } else { f64::NAN }, 36),
        ];
        for (k, (rate, most)) in rates.into_iter().enumerate() {
            for falling in [false, true] {
                let looks = Cell::new(0);
                let of = |t| if falling { -rate(t) } else { rate(t) };
                let near = turn_back_near(0.2, 2.0, falling, |t| {
                    looks.set(looks.get() + 1);
                    of(t)
                });
                let halved = turn_back(0.2, 2.0, falling, of);
                assert!((near - halved).abs() <= 1.8 * NEAR, "{k}: {near} beside {halved}");
                assert!(looks.get() <= most, "{k}: {} looks", looks.get());
            }
        }
    }
}
