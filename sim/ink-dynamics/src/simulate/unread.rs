//! What a step passed over. A step's method reads what pushes the state at a few moments, and its error control what
//! the state did at them: a push wholly between two of them changes neither. So each push is read as an expression
//! over every moment between them. So is each written motion: what a push does to a coordinate turns with the machine.

use super::linalg::Lu;
use super::simulation::Progress;
use super::types::Grip;
use super::{DEVIATION, RESOLVE, Simulation, TOLERANCE};
use crate::Model;
use crate::model::{Source, Strays};
use ink_core::interval::{I, mag};

/// The moments of a step its method reads, as shares of it: Dormand and Prince's (but the one an eighth from its end),
/// and Radau's.
const READ: [[f64; 4]; 2] = [[0.0, 0.3, 0.8, 1.0], [0.0, 0.15505102572168217, 0.6449489742783178, 1.0]];

/// What an unread push may leave a speed off by, of what a step's own error may. What a step reads of a smooth push is
/// off by some 6 of its error estimate on Dormand and Prince's moments: a step is taken again for more than that.
const MISSED: f64 = 10.0;
/// How near that is found, of it.
const NEAR: f64 = 30.0;
/// The most every such push may do together, of it, none taken back by another and whichever way the machine is turned.
const BLUR: f64 = 100.0;
const PIECES: usize = 1024;
const LOOKS: usize = 1024;
/// How far a written coordinate's place, rate and acceleration may stray between a step's moments, of the most each has
/// been over the run.
const STRAYS: [f64; 3] = [1e-5, 1e-5, 1e-4];

/// Moments of the step between `s0` and `s1`, shares of it, and what the pushes there past what the method read may
/// change of each row's speed: about this much as the machine stands at the step's middle, this near; and at most, at
/// least so much of it surely, whatever their sign and however it is turned. Then each written motion's: where it is at
/// the middle, how far from the curve through what the method read, and at most.
struct Piece {
    s: (f64, f64),
    about: Vec<f64>,
    near: Vec<f64>,
    most: Vec<f64>,
    least: Vec<f64>,
    written: Vec<[f64; 3]>,
}

/// The most a written motion has been from its first place, or from rest, over the run.
pub(super) struct Reached {
    first: f64,
    most: f64,
    /// Too little to be a motion at all, by the most it can be.
    least: f64,
}

/// The polynomial of coefficients `c` and its derivatives at `s`.
fn taylor<const N: usize>(c: &[f64; N], s: f64) -> [f64; N] {
    let mut d = [0.0; N];
    for (k, x) in d.iter_mut().enumerate() {
        *x = (k..N).rev().fold(0.0, |sum, n| sum * s + c[n] * (0..k).map(|i| (n - i) as f64).product::<f64>());
    }
    d
}

/// How far a polynomial's `k`th derivative goes from its value within `by` of where `d` are its derivatives.
fn strays<const N: usize>(d: &[f64; N], k: usize, by: f64) -> f64 {
    let (mut sum, mut term) = (0.0, 1.0);
    for (i, x) in d[k + 1..].iter().enumerate() {
        term *= by / (i + 1) as f64;
        sum += x.abs() * term;
    }
    sum
}

/// The cubic of these values at these shares.
fn cubic(at: &[f64; 4], v: [f64; 4]) -> [f64; 4] {
    let mut d = v;
    for k in 1..4 {
        for i in (k..4).rev() {
            d[i] = (d[i] - d[i - 1]) / (at[i] - at[i - k]);
        }
    }
    let mut c = [d[3], 0.0, 0.0, 0.0];
    for i in (0..3).rev() {
        for k in (1..4).rev() {
            c[k] = c[k - 1] - at[i] * c[k];
        }
        c[0] = d[i] - at[i] * c[0];
    }
    c
}

/// How far `x` is from the curve of these derivatives `d` at the piece's middle, there and at most over the piece: by its
/// value `at` the middle, its bound and its rate's over the piece, `half` a share of the step and `by` seconds either way.
/// Then how near its mean over the piece is to that at the middle.
fn missed(d: &[f64; 4], at: f64, (all, rate): (I, I), half: f64, (by, h): (f64, f64)) -> (f64, f64, f64) {
    let (off, (turn, bend)) = (at - d[0], (strays(d, 0, half), strays(d, 1, half) / h));
    let from = |x: I, mid: f64, by: f64| I { lo: x.lo - mid - by, hi: x.hi - mid + by };
    // Past its own value at the middle, less the curve's: by its bound, and by its rate's.
    let (value, slope) = (from(all, at, turn), from(rate, d[1] / h, bend));
    let moved = mag(value).min(mag(slope) * by);
    let slack = (2.0 * by * mag(value)).min(0.5 * (slope.hi - slope.lo) * by * by);
    if moved.is_nan() || slack.is_nan() { (off, f64::INFINITY, f64::INFINITY) } else { (off, moved, slack) }
}

/// The most each written motion is, by a look over the run.
pub(super) fn reached(model: &Model, span: (f64, f64), start: &[[f64; 3]]) -> Vec<Reached> {
    let still = vec![[0.0; 3]; start.len()];
    let looks: Vec<_> = (0..=LOOKS).map(|k| model.aside(span.0 + (span.1 - span.0) * k as f64 / LOOKS as f64, start, span, &still)).collect();
    (model.rides().iter())
        .map(|w| {
            let at: Vec<f64> = looks.iter().map(|c| w.at(&c.0)).collect();
            let first = if w.jet == 0 { at[0] } else { 0.0 };
            let all = w.over(&looks[0].1).0;
            let least: f64 = 1e-12 * (all.hi - first).max(first - all.lo);
            Reached { first, most: at.iter().map(|x| (x - first).abs()).fold(0.0, f64::max), least: if least.is_finite() { least } else { 0.0 } }
        })
        .collect()
}
impl Simulation {
    /// Where the pushes over the step of length `h` from the last knot at `t`, its motion this (`quintic`), move
    /// a speed further than a step may miss, past what the method read of them: the share of the step before the first
    /// that does. None where none do.
    pub(super) fn unread(&self, p: &mut Progress, (t, h): (f64, f64), motion: &[[f64; 6]]) -> Option<f64> {
        let (model, lay, n) = (&self.model, &self.lay, self.lay.n());
        let state = |s: f64| -> Vec<[f64; 3]> {
            motion[..lay.ns]
                .iter()
                .map(|c| {
                    let d = taylor(c, s);
                    [d[0], d[1] / h, d[2] / (h * h)]
                })
                .collect()
        };
        let read = &READ[usize::from(p.stiff)];
        let moments: Vec<(f64, Vec<[f64; 3]>)> = std::iter::once(0.5).chain(*read).map(|s| (t + s * h, state(s))).collect();
        let Ok(forcings) = model.forcings(&moments, (t, t + h)) else { return Some(0.0) };
        let written = model.rides();
        if forcings.is_empty() && written.is_empty() {
            return None;
        }
        // What a unit of each gives each row's acceleration.
        let lu: Option<Lu> = p.last.gives();
        let gains: Vec<Vec<f64>> = (forcings.iter())
            .map(|f| {
                let rows: Vec<f64> = match &f.drives {
                    Source::Effort(share) => {
                        let rows = model.simulated.iter().map(|s| s.0).chain(lay.w.iter().map(|&w| model.coords.len() + w));
                        rows.map(|k| 1e6 * share[k]).collect()
                    }
                    Source::Written(k) => p.last.written.iter().map(|row| -row[*k]).collect(),
                };
                let mut free = rows.clone();
                let held = |i: usize| i < lay.ns && p.grip[i] == Grip::Held;
                (0..lay.ns).filter(|&i| held(i)).for_each(|i| free[i] = 0.0);
                let mut gain = lu.as_ref().map_or_else(|| vec![0.0; n], |lu| lu.solve(&free));
                // A held coordinate moves by what drives it once its couplings' friction no longer holds.
                (0..lay.ns).filter(|&i| held(i)).for_each(|i| gain[i] = if p.last.inertia[i] > 0.0 { rows[i] / p.last.inertia[i] } else { 0.0 });
                gain
            })
            .collect();
        let free = |i: usize| !(i < lay.ns && p.grip[i] == Grip::Held);
        // As far as a unit of each may be felt, turned any way.
        let turned: Vec<Vec<f64>> = (0..n)
            .map(|r| {
                let mut unit = vec![0.0; n];
                unit[r] = 1.0;
                match (&lu, free(r)) {
                    (Some(lu), true) => lu.solve(&unit).iter().map(|x| x.abs()).collect(),
                    (_, true) => unit,
                    _ => unit.iter().map(|x| if p.last.inertia[r] > 0.0 { x / p.last.inertia[r] } else { 0.0 }).collect(),
                }
            })
            .collect();
        let felt: Vec<Vec<f64>> = (forcings.iter().zip(&gains))
            .map(|(f, gain)| {
                if f.most.is_empty() {
                    return gain.iter().map(|x| x.abs()).collect();
                }
                let rows: Vec<f64> = model.simulated.iter().map(|s| s.0).chain(lay.w.iter().map(|&w| model.coords.len() + w)).map(|k| 1e6 * f.most[k]).collect();
                (0..n).map(|i| (0..n).map(|r| turned[r][i] * rows[r]).sum::<f64>().max(gain[i].abs())).collect()
            })
            .collect();
        let may: Vec<f64> = (0..n)
            .map(|i| {
                let c = &motion[i];
                let speed = c[1].abs().max((c[1] + 2.0 * c[2] + 3.0 * c[3] + 4.0 * c[4] + 5.0 * c[5]).abs()) / h;
                let absolute = if i < lay.ns { TOLERANCE } else { DEVIATION.max(RESOLVE * p.scale[i]) / lay.gyration[i] };
                MISSED * (TOLERANCE * speed + absolute * lay.own[i])
            })
            .collect();
        let still = vec![[0.0; 3]; lay.ns];
        let (mut nodes, mut places) = (vec![[0.0; 4]; forcings.len()], vec![[0.0; 4]; written.len()]);
        for (j, (at, sim)) in moments[1..].iter().enumerate() {
            let Ok((ctx, _)) = model.around(*at, sim, (*at, *at), &still) else { return Some(0.0) };
            forcings.iter().zip(&mut nodes).for_each(|(f, v)| v[j] = f.at(&ctx));
            let (ctx, _) = model.aside(*at, sim, (*at, *at), &still);
            written.iter().zip(&mut places).for_each(|(w, v)| v[j] = w.at(&ctx));
        }
        let curves: Vec<[f64; 4]> = nodes.iter().map(|v| cubic(read, *v)).collect();
        let paths: Vec<[f64; 4]> = places.iter().map(|v| cubic(read, *v)).collect();
        let piece = |s0: f64, s1: f64| -> Option<Piece> {
            let (s, half) = (0.5 * (s0 + s1), 0.5 * (s1 - s0));
            let by = half * h;
            let far: Vec<Strays> = (motion[..lay.ns].iter())
                .map(|c| {
                    let far = strays(&taylor(c, s), 2, half) / (h * h);
                    [0.5 * far * by * by, far * by, far]
                })
                .collect();
            let (at, span) = (t + s * h, (t + s0 * h, t + s1 * h));
            let (here, over) = model.around(at, &state(s), span, &far).ok()?;
            let zeros = || vec![0.0; n];
            let mut out = Piece { s: (s0, s1), about: zeros(), near: zeros(), most: zeros(), least: zeros(), written: Vec::with_capacity(written.len()) };
            for (((f, c), gain), felt) in forcings.iter().zip(&curves).zip(&gains).zip(&felt) {
                let (off, moved, slack) = missed(&taylor(c, s), f.at(&here), f.over(&over), half, (by, h));
                for i in (0..n).filter(|&i| felt[i] != 0.0) {
                    if gain[i] != 0.0 {
                        out.about[i] += gain[i] * off * 2.0 * by;
                        out.near[i] += gain[i].abs() * slack;
                    }
                    out.most[i] += felt[i] * (off.abs() + moved) * 2.0 * by;
                    out.least[i] += felt[i] * (off.abs() - moved).max(0.0) * 2.0 * by;
                }
            }
            if !written.is_empty() {
                let (here, over) = model.aside(at, &state(s), span, &far);
                out.written.extend(written.iter().zip(&paths).map(|(w, c)| {
                    let x = w.at(&here);
                    let (off, moved, _) = missed(&taylor(c, s), x, w.over(&over), half, (by, h));
                    [x, off.abs(), off.abs() + moved]
                }));
            }
            Some(out)
        };
        let mut pieces: Vec<Piece> = Vec::new();
        for w in read.windows(2) {
            let Some(q) = piece(w[0], w[1]) else { return Some(0.0) };
            pieces.push(q);
        }
        for (r, at) in p.reached.iter_mut().zip(&places) {
            r.most = at.iter().map(|x| (x - r.first).abs()).fold(r.most, f64::max);
        }
        loop {
            for q in &pieces {
                p.reached.iter_mut().zip(&q.written).for_each(|(r, x)| r.most = r.most.max((x[0] - r.first).abs()));
            }
            let astray: Vec<f64> = written.iter().zip(&p.reached).map(|(w, r)| (STRAYS[w.jet] * r.most).max(r.least)).collect();
            let of = |x: &dyn Fn(&Piece) -> f64| pieces.iter().map(x).sum::<f64>();
            let sums: Vec<[f64; 4]> = (0..n).map(|i| [of(&|q| q.about[i]).abs(), of(&|q| q.near[i]), of(&|q| q.most[i]), of(&|q| q.least[i])]).collect();
            let small = |i: usize| sums[i][2] <= BLUR * may[i];
            let within = |i: usize| small(i) && (sums[i][2] <= may[i] || sums[i][0] <= may[i] && sums[i][1] <= NEAR * may[i]);
            // How far past what it may stray, by its value `k` of a piece's.
            let past = |q: &Piece, k: usize| q.written.iter().zip(&astray).map(|(x, may)| if x[k] <= *may { 0.0 } else { x[k] / may }).fold(0.0, f64::max);
            let followed = pieces.iter().all(|q| past(q, 2) == 0.0);
            if followed && (0..n).all(within) {
                return None;
            }
            let surely =
                pieces.iter().any(|q| past(q, 1) > 0.0) || (0..n).any(|i| sums[i][0] > may[i] && sums[i][1] <= sums[i][0].max(NEAR * may[i]) || sums[i][3] > BLUR * may[i]);
            if surely || pieces.len() >= PIECES {
                if !surely && followed && (0..n).all(|i| sums[i][0] <= may[i] && small(i)) {
                    return None;
                }
                let share = |q: &Piece| (0..n).map(|i| q.most[i] / may[i]).fold(past(q, 1), f64::max);
                let most = pieces.iter().map(share).fold(0.0, f64::max);
                let first = pieces.iter().filter(|q| !(share(q) < 0.1 * most)).map(|q| q.s.0).fold(1.0, f64::min);
                return Some(first);
            }
            // Every piece found less closely than its part of what is left to find.
            let wide = |q: &Piece| {
                let pushed = (0..n).filter(|&i| !within(i)).map(|i| q.near[i].min(q.most[i]).max(if small(i) { 0.0 } else { q.most[i] / BLUR }) / may[i]);
                pushed.fold(past(q, 2), f64::max)
            };
            let wides: Vec<f64> = pieces.iter().map(wide).collect();
            let (count, widest) = (pieces.len(), wides.iter().copied().fold(0.0, f64::max));
            let mut finer = Vec::with_capacity(2 * count);
            for (q, wide) in pieces.into_iter().zip(wides) {
                if wide >= widest || wide * 4.0 * count as f64 > 1.0 {
                    let mid = 0.5 * (q.s.0 + q.s.1);
                    let (Some(left), Some(right)) = (piece(q.s.0, mid), piece(mid, q.s.1)) else { return Some(0.0) };
                    finer.extend([left, right]);
                } else {
                    finer.push(q);
                }
            }
            pieces = finer;
        }
    }
}
