//! Time averages of a flow that does not settle to a steady state, and
//! when they are known well enough to stop. The observations are each
//! quantity's means over parts of the check intervals (`BLOCKS` a check); the start's transient is cut by
//! MSER-5; the averaging window opens when the run is first stationary past
//! it, closes when Geweke's diagnostic finds a later transient in it, and
//! opens again past it; the cell means gather over the same window;
//! the spread comes from the window's own integrated autocorrelation time,
//! by Geyer's initial monotone sequence estimator.

/// Observations per MSER batch (MSER-5, Spratt 1998).
const MSER_BATCH: usize = 5;
/// The fewest integrated autocorrelation times a window must span for its
/// spread to be taken (with fewer the estimate of tau itself is biased low,
/// and the spread with it): the run is not settled, and goes on.
pub const MIN_TAUS: f64 = 50.0;

/// The fewest observations a window holds for Geweke's test to judge it
/// (`drifted`: its first tenth `MSER_BATCH` at least).
const JUDGED: usize = 10 * MSER_BATCH;

/// Two-sided 1e-6 cutoff for drift and trend, tested at every check.
const DRIFT_Z: f64 = 4.89;

/// The averaging: every observation, where its window starts (an index
/// into them; None: closed), and per quantity the precision asked of it
/// (0: not judged).
#[derive(Clone, Debug, Default)]
pub struct Averager {
    pub obs: Vec<Vec<f64>>,
    pub start: Option<usize>,
    pub tol: Vec<f64>,
    /// Per quantity, whether its mean is an answer, asked to be known
    /// (none given: all). The others are judged for stationarity only (MSER
    /// and Geweke), a guard: an open-air car's fluid's momentum and energy,
    /// which no answer reports, decorrelate twice as slowly as its force,
    /// and held its stop for 50 of their autocorrelation times.
    pub asked: Vec<bool>,
}

/// The averages over the window.
#[derive(Clone, Debug)]
pub struct Window {
    /// Whether the run is stationary: its window, opened past MSER-5's cut
    /// (every quantity's within the first half: White, Cobb and Spratt
    /// 2000), has stayed open over `JUDGED` observations, Geweke's test
    /// (`drifted`) finding no transient in it at each, and no judged
    /// quantity trends in it (`trends`). MSER-5's cut alone, at the run's
    /// last check, flickered on a wake whose side forces wander slower than
    /// the run (a cube at Reynolds 1000, its window open from step 25,000,
    /// read stationary at 28,080 and 34,320, not at 31,200 or 43,680), and
    /// took a start still settling for stationary: in 12-48% of runs whose
    /// start decays over a third of the run to twice it, against 0-6%
    /// (`a_transient_still_settling_is_not_stationary`). Geweke's test
    /// alone kept such a start's window open: its drift inflates the
    /// autocorrelation time the test judges it by.
    pub stationary: bool,
    /// The window: from `start` (where it opened), `kept` observations;
    /// none (`kept` 0) while it is closed. The cell means gather over the
    /// same window (`Lbm::open_window`, `Lbm::close_window`).
    pub start: usize,
    pub kept: usize,
    /// Per quantity: the window's mean and its 95% half-width (NaN where
    /// the window spans under `MIN_TAUS` of its autocorrelation times, or
    /// its autocorrelation has not died away within it).
    pub mean: Vec<f64>,
    pub half_width: Vec<f64>,
    /// Every judged quantity asked (`Averager::asked`) has its mean known
    /// to its precision: its half-width within it. (A window of 50 observations moving by less
    /// than the precision was once taken as known too: a correlated series
    /// wandering slower than the window is narrow in it and its mean far
    /// off: an AR(1), phi 0.99999, stopped 957 runs of 1000, 610 more
    /// than 1% off. A constant quantity's half-width is 0.)
    pub known: bool,
}

impl Window {
    /// The run is settled: stationary, its window open and every judged
    /// mean known to its precision. The solve stops on it.
    pub fn settled(&self) -> bool {
        self.stationary && self.kept > 0 && self.known
    }
}

impl Averager {
    /// Add a check interval's observations (each quantity's mean over a
    /// part of it, `BLOCKS` a check). True when the window opens here: the run is first stationary past
    /// MSER-5's cut. From the next observation on, the window and the cell
    /// means gather together, and it stays open: its start is fixed, so its
    /// spread is honest (a start moved to wherever the latest cut lands,
    /// stopping when that looks narrow, covered the mean 75% of the time).
    /// (Closing it whenever one quantity's cut reached the half again kept
    /// an open-air car's window shut: with its side force and lift
    /// wandering, one or another reached it every few checks, and the
    /// answer was the means from the start after 330 passes of the car;
    /// starting it again wherever a later cut passed its start never
    /// settled a shedding cylinder.) It closes when Geweke's diagnostic finds
    /// a transient inside it (`drifted`), and opens again past it.
    pub fn push(&mut self, x: Vec<Vec<f64>>, tol: Vec<f64>) -> bool {
        self.obs.extend(x);
        self.tol = tol;
        if let Some(start) = self.start
            && drifted(&self.obs[start..], &self.tol)
        {
            self.start = None;
        }
        if self.start.is_none() && mser5(&self.obs, &self.tol).1 {
            self.start = Some(self.obs.len());
            return true;
        }
        false
    }

    pub fn window(&self) -> Window {
        let start = self.start.unwrap_or(self.obs.len());
        let mut stationary = self.obs.len() - start >= JUDGED;
        let nq = self.obs.first().map_or(0, |o| o.len());
        let (mut mean, mut half_width, mut known) = (vec![], vec![], start < self.obs.len());
        for q in 0..nq {
            let y: Vec<f64> = self.obs[start..].iter().map(|o| o[q]).collect();
            let s = spread(&y);
            let t = self.tol.get(q).copied().unwrap_or(0.0);
            known &= t == 0.0 || !self.asked.get(q).copied().unwrap_or(true) || s.1 <= t;
            stationary &= !trends(&y, t);
            mean.push(s.0);
            half_width.push(s.1);
        }
        Window { stationary, start, kept: self.obs.len() - start, mean, half_width, known }
    }
}

/// MSER-5's cut of every quantity of `obs` that is judged and moves by more
/// than its precision `tol` over the run's second half, which MSER always
/// keeps (one that does not cannot move a window's mean past it there: a
/// shedding cylinder's lift, its intervals' means alternating within 0.4%
/// of the drag, and its inlet's pressure, creeping by 1e-6, kept MSER from
/// calling the run stationary), the largest (each one's transient is
/// over), in whole MSER batches, and whether each landed within the first
/// half.
pub fn mser5(obs: &[Vec<f64>], tol: &[f64]) -> (usize, bool) {
    let n = obs.len();
    let nq = obs.first().map_or(0, |o| o.len());
    let m5 = n / MSER_BATCH;
    let mut cut5 = 0;
    let mut stationary = m5 >= 2;
    for q in 0..nq {
        if tol.get(q).is_none_or(|t| *t == 0.0 || (n >= 2 * MSER_BATCH && range(obs[n / 2..].iter().map(|o| o[q])) <= *t)) {
            continue;
        }
        let y: Vec<f64> = (0..m5).map(|b| (0..MSER_BATCH).map(|i| obs[b * MSER_BATCH + i][q]).sum::<f64>() / MSER_BATCH as f64).collect();
        let d = mser(&y);
        stationary &= d < m5 / 2;
        cut5 = cut5.max(d);
    }
    (cut5 * MSER_BATCH, stationary)
}

/// Geweke's (1992) diagnostic on a window: whether a judged quantity's mean
/// over its first tenth differs from its mean over its last half by more
/// than z 4.89 (two-sided 1e-6: it is asked at every check, of every
/// judged quantity) of their standard errors, from the window's integrated
/// autocorrelation time (`spread`); or whose autocorrelation does not die
/// away within the window (a transient spans it). A transient inside the window (a flow
/// that starts shedding late) closes it; a stationary one's wander, which
/// reached MSER-5's half-way cut every few checks for one of an open-air
/// car's forces, does not. Quantities moving less than their precision
/// over the window, and windows under 50 observations, are not judged.
fn drifted(win: &[Vec<f64>], tol: &[f64]) -> bool {
    let n = win.len();
    let (na, nb) = (n / 10, n / 2);
    // (a first tenth of 5 observations at least: from fewer the parts'
    // means are too rough to test)
    if n < JUDGED {
        return false;
    }
    let nq = win.first().map_or(0, |o| o.len());
    (0..nq).any(|q| {
        let t = tol.get(q).copied().unwrap_or(0.0);
        if t == 0.0 || range(win.iter().map(|o| o[q])) <= t {
            return false;
        }
        let y: Vec<f64> = win.iter().map(|o| o[q]).collect();
        // the window's own autocorrelation time, for both parts (a part's
        // own, from 10 observations, is too rough)
        let (_, _, tau) = spread(&y);
        // (a window whose autocorrelation does not die away within it is
        // not stationary: a transient spans it)
        if !tau.is_finite() {
            return true;
        }
        let part = |p: &[f64]| {
            let k = p.len() as f64;
            let m = p.iter().sum::<f64>() / k;
            (m, p.iter().map(|v| (v - m).powi(2)).sum::<f64>() / k * tau / k)
        };
        let ((ma, va), (mb, vb)) = (part(&y[..na]), part(&y[n - nb..]));
        va + vb > 0.0 && (ma - mb).abs() / (va + vb).sqrt() > DRIFT_Z
    })
}

/// Whether a judged quantity's window `y` (precision `tol`; 0: not
/// judged) trends: the slope of its least-squares line moves it by more
/// than its precision over the window, at over z 4.89 (two-sided 1e-6, as
/// Geweke's: it is asked at every check) of its standard error, from the
/// residuals' integrated autocorrelation time; residuals that do not
/// decorrelate within the window trend. The residuals' own, not the
/// series': a ramp inflates the autocorrelation time of the series it is
/// in, and with it the error Geweke's test judges it by, so a start still
/// settling kept its window open. (At the residuals' degrees of freedom,
/// the window's length over their autocorrelation time, Student's t lets
/// a decaying start through: its curve about the line correlates its
/// residuals, leaving 8 to 12, as many as a stationary wake's.) Measured:
/// a start decaying over half the run to twice it reads z 7.8 to 48 at the
/// run's end, 95% of them past 7.8; a cube's wake at Reynolds 1000, stationary,
/// 4.80 at most over every check of four placements' windows.
fn trends(y: &[f64], tol: f64) -> bool {
    let n = y.len();
    if tol == 0.0 || n < 3 || range(y.iter().copied()) <= tol {
        return false;
    }
    let tb = (n as f64 - 1.0) / 2.0;
    let yb = y.iter().sum::<f64>() / n as f64;
    let sxx: f64 = (0..n).map(|t| (t as f64 - tb).powi(2)).sum();
    let b = (0..n).map(|t| (t as f64 - tb) * (y[t] - yb)).sum::<f64>() / sxx;
    if (b * n as f64).abs() <= tol {
        return false;
    }
    let r: Vec<f64> = (0..n).map(|t| y[t] - yb - b * (t as f64 - tb)).collect();
    let (_, _, tau) = spread(&r);
    if !tau.is_finite() {
        return true;
    }
    let var = r.iter().map(|v| v * v).sum::<f64>() / (n as f64 - 2.0);
    let se = (var * tau / sxx).sqrt();
    se == 0.0 || (b / se).abs() > DRIFT_Z
}

/// The largest less the smallest of a series; infinite where any value
/// is not finite (`min` and `max` pass a NaN by, and a series of them read
/// as one that does not move).
fn range(y: impl Iterator<Item = f64>) -> f64 {
    let (lo, hi, finite) = y.fold((f64::INFINITY, f64::NEG_INFINITY, true), |(a, b, f), v| (a.min(v), b.max(v), f && v.is_finite()));
    if finite { hi - lo } else { f64::INFINITY }
}

/// MSER's truncation of a series: the d in 0..=n/2 minimising sum_{i>=d}
/// (y_i - mean_d)^2 / (n - d)^2.
pub fn mser(y: &[f64]) -> usize {
    let n = y.len();
    if n < 2 {
        return 0;
    }
    // from the end: running sums of the kept tail
    let (mut s, mut s2) = (0.0, 0.0);
    let mut best = (f64::INFINITY, 0);
    for d in (0..n).rev() {
        s += y[d];
        s2 += y[d] * y[d];
        if d <= n / 2 {
            let k = (n - d) as f64;
            let v = (s2 - s * s / k).max(0.0) / (k * k);
            if v <= best.0 {
                best = (v, d);
            }
        }
    }
    best.1
}

/// A series' mean, its 95% half-width and its integrated autocorrelation
/// time tau: the variance of its mean times n over its variance, by
/// Geyer's initial monotone sequence estimator (Geyer 1992): the sums of
/// neighbouring autocovariances G_k = c(2k) + c(2k + 1), positive for a
/// stationary series, taken while positive and made non-increasing, sigma^2
/// = 2 sum G_k - c(0) (conservative: the tail it drops is small and
/// positive). At least 1 (an anticorrelated series is taken as
/// uncorrelated). The standard error is sqrt(c0 tau / n), at Student's t for
/// n / tau degrees of freedom. NaN half-width where the sums never turn
/// non-positive within the series (its memory is as long as it) or it
/// spans under `MIN_TAUS` of tau. (Sokal's automatic window, summing the
/// autocorrelation to the first lag M >= 5 tau(M), underestimated tau
/// enough that stops covered the mean in 84% of runs, and the spreads it
/// gave in short runs, chosen by its low estimates, 86-90%.)
pub fn spread(y: &[f64]) -> (f64, f64, f64) {
    let n = y.len();
    if n == 0 {
        return (f64::NAN, f64::NAN, f64::NAN);
    }
    // deviations from the first value, then from their mean: a constant
    // series has none, exactly (its plain mean, summed, is off by roundoff,
    // and its deviations from that were a variance that never decorrelates)
    let z: Vec<f64> = y.iter().map(|v| v - y[0]).collect();
    let dm = z.iter().sum::<f64>() / n as f64;
    let m = y[0] + dm;
    let d: Vec<f64> = z.iter().map(|v| v - dm).collect();
    let gamma = |t: usize| d[..n - t].iter().zip(&d[t..]).map(|(a, b)| a * b).sum::<f64>() / n as f64;
    let c0 = gamma(0);
    if c0 == 0.0 {
        // constant over the fewest observations a spread is taken from
        return (m, if n as f64 >= MIN_TAUS { 0.0 } else { f64::NAN }, 1.0);
    }
    let (mut sum, mut prev, mut k, mut fit) = (0.0, f64::INFINITY, 0, None);
    while 2 * k + 1 < n {
        let g = gamma(2 * k) + gamma(2 * k + 1);
        if g <= 0.0 {
            fit = Some(((2.0 * sum - c0) / c0).max(1.0));
            break;
        }
        let g = g.min(prev);
        sum += g;
        prev = g;
        k += 1;
    }
    let Some(tau) = fit else { return (m, f64::NAN, f64::NAN) };
    let samples = n as f64 / tau;
    if samples < MIN_TAUS {
        return (m, f64::NAN, tau);
    }
    (m, student95(samples as usize - 1) * (c0 * tau / n as f64).sqrt(), tau)
}

/// Student's t two-sided 95% quantile for `dof` degrees of freedom.
pub fn student95(dof: usize) -> f64 {
    const T: [f64; 40] = [
        12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160, 2.145, 2.131, 2.120, 2.110, 2.101, 2.093, 2.086, 2.080, 2.074, 2.069, 2.064,
        2.060, 2.056, 2.052, 2.048, 2.045, 2.042, 2.040, 2.037, 2.035, 2.032, 2.030, 2.028, 2.026, 2.024, 2.023, 2.021,
    ];
    if dof == 0 { f64::INFINITY } else { T.get(dof - 1).copied().unwrap_or(1.96 + 2.4 / dof as f64) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reproducible AR(1) series x_{t+1} = phi x_t + e_t, e uniform with
    /// unit variance, from `seed`, started in its stationary state.
    fn ar1(n: usize, phi: f64, seed: u64) -> Vec<f64> {
        let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut next = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 12f64.sqrt()
        };
        let mut x = 0.0;
        for _ in 0..20000 {
            x = phi * x + next();
        }
        (0..n)
            .map(|_| {
                x = phi * x + next();
                x
            })
            .collect()
    }

    /// Observations as the solve makes them: means of `per` steps of the
    /// series (a check interval's), `mean + amp x`.
    fn intervals(x: &[f64], per: usize, mean: f64, amp: f64) -> Vec<Vec<f64>> {
        x.chunks(per).map(|c| vec![mean + amp * c.iter().sum::<f64>() / c.len() as f64]).collect()
    }

    /// The solve's stop, observation by observation: the first window
    /// stationary and known to `tol` (its half-width), if any.
    fn stop(obs: &[Vec<f64>], tol: f64) -> Option<Window> {
        let mut a = Averager::default();
        for x in obs {
            a.push(vec![x.clone()], vec![tol]);
            let w = a.window();
            if w.settled() {
                return Some(w);
            }
        }
        None
    }

    /// AR(1) with phi 0.99999 (a correlation time
    /// of 100,000 steps), innovation 1e-4 of a mean of 1, 150 intervals of
    /// 40 steps: the run sees a sliver of one correlation time, narrow
    /// within it, its mean anywhere. It must not stop. (Taking a window of
    /// 50 observations within the precision as known stopped 957 of 1000,
    /// 610 of them more than 1% off.) And the window closed or just opened
    /// holds nothing: not settled, and no averages.
    /// A constant is known exactly: its spread is 0, and quantities that
    /// do not move do not hold back the ones that do. (Its mean, summed,
    /// was off by roundoff, its deviations a variance that never
    /// decorrelated: a half-width NaN, and a varying
    /// series that settles at observation 431, never settled beside the
    /// constants 0.1 and 1.1.)
    #[test]
    fn constants_are_known_exactly() {
        for c in [0.1, 1.1, -3.7e5] {
            let s = spread(&vec![c; 50]);
            assert!(s.0 == c && s.1 == 0.0, "{c}: {s:?}");
        }
        let x = intervals(&ar1(40000, 0.9, 3), 50, 1.0, 0.01);
        let settles = |extra: &[f64]| {
            let mut a = Averager::default();
            x.iter().position(|o| {
                let mut v = o.clone();
                v.extend(extra);
                a.push(vec![v], vec![0.01; 1 + extra.len()]);
                a.window().settled()
            })
        };
        let alone = settles(&[]);
        assert!(alone.is_some() && settles(&[0.1, 1.1]) == alone, "{alone:?} against {:?}", settles(&[0.1, 1.1]));
    }

    /// A quantity not asked (`Averager::asked`) does not hold the stop
    /// back, however slowly it decorrelates within its precision; asked,
    /// it does.
    #[test]
    fn only_the_asked_means_must_be_known() {
        let x = intervals(&ar1(40000, 0.9, 3), 50, 1.0, 0.01);
        let slow = intervals(&ar1(40000, 0.9999, 4), 50, 1.0, 1e-5);
        let settles = |asked: Vec<bool>| {
            let mut a = Averager { asked, ..Averager::default() };
            x.iter().zip(&slow).position(|(o, z)| {
                a.push(vec![vec![o[0], z[0]]], vec![0.01; 2]);
                a.window().settled()
            })
        };
        let alone = stop(&x, 0.01).map(|w| w.start + w.kept - 1);
        assert!(alone.is_some() && settles(vec![true, false]) == alone, "{alone:?} against {:?}", settles(vec![true, false]));
        assert!(settles(vec![true, true]).is_none_or(|k| k > alone.unwrap()));
    }

    #[test]
    fn a_slow_wander_is_not_known() {
        let mut stops = 0;
        for seed in 0..1000 {
            stops += stop(&intervals(&ar1(6000, 0.99999, seed), 40, 1.0, 1e-4), 0.01).is_some() as usize;
        }
        assert!(stops == 0, "{stops} of 1000 stopped");
        let mut a = Averager::default();
        let x = intervals(&ar1(20000, 0.5, 7), 40, 1.0, 1e-3);
        let opened = x.iter().position(|o| a.push(vec![o.clone()], vec![0.01])).expect("opens");
        let w = a.window();
        assert!(w.kept == 0 && w.start == opened + 1 && !w.settled(), "{w:?}");
    }

    /// A stationary AR(1) series with a correlation
    /// time of 1000 steps (phi 0.999), 60 intervals of 40 steps, mean 1,
    /// its noise 0.001 x (an interval's mean wanders by about 2%), the
    /// stop at 1% of 1. The run spans little over one correlation time:
    /// nothing in it says the mean to 1%, so it must not stop. (A batch
    /// means spread with its lag-1 term stopped 883 runs of 1000, 535 of
    /// them more than 1% off, the interval covering the mean in 197.) And
    /// where a run is long enough to stop (60,000 steps, phi 0.99: 600
    /// intervals of 100 steps, its noise 0.002 x), it stops close to
    /// nominally: at most 5% of stops more than 1% off, the interval
    /// covering the mean in about 95% (measured: 0 off, 374 covered of 400).
    #[test]
    fn the_stop_waits_for_enough_independent_samples() {
        let count = |runs, steps, phi, per, amplitude| {
            let (mut stops, mut off, mut covered) = (0, 0, 0);
            for seed in 0..runs {
                if let Some(w) = stop(&intervals(&ar1(steps, phi, seed), per, 1.0, amplitude), 0.01) {
                    stops += 1;
                    off += ((w.mean[0] - 1.0).abs() > 0.01) as usize;
                    covered += ((w.mean[0] - 1.0).abs() <= w.half_width[0]) as usize;
                }
            }
            (stops, off, covered)
        };
        let (stops, off, covered) = count(1000, 2400, 0.999, 40, 0.001);
        eprintln!("phi 0.999, 60 x 40: {stops} stops of 1000, {off} more than 1% off, {covered} covered");
        assert!(stops <= 10 && off <= 2, "{stops} stops, {off} off");
        let (stops, off, covered) = count(400, 60000, 0.99, 100, 0.002);
        eprintln!("phi 0.99, 600 x 100: {stops} stops of 400, {off} more than 1% off, {covered} covered");
        assert!(stops >= 300, "{stops} stops");
        assert!((off as f64) <= 0.05 * stops as f64, "{off} of {stops} stops more than 1% off");
        assert!((covered as f64) >= 0.90 * stops as f64, "covered {covered} of {stops}");
    }

    /// The 95% interval covers the true mean (0) about 95% of the time
    /// wherever it is given, for a strongly correlated series (phi 0.95: a
    /// correlation time of 39 steps), its intervals a fraction of one to a
    /// few correlation times; where the run spans too few of them it gives
    /// none. (Measured: 0.935 / 0.952 / 0.967 for 400 x 10, 400 x 40, 300 x
    /// 200 steps; none in 60 x 40.)
    #[test]
    fn the_spread_covers_the_mean_95_percent_of_the_time() {
        for (n, per) in [(60, 40), (400, 10), (400, 40), (300, 200)] {
            let runs = 400;
            let (mut given, mut covered) = (0, 0);
            for seed in 0..runs {
                let mut a = Averager::default();
                for x in intervals(&ar1(n * per, 0.95, seed), per, 0.0, 1.0) {
                    a.push(vec![x], vec![1e-9]);
                }
                let w = a.window();
                if w.half_width[0].is_finite() {
                    given += 1;
                    covered += (w.mean[0].abs() <= w.half_width[0]) as usize;
                }
            }
            let rate = covered as f64 / given.max(1) as f64;
            eprintln!("{n} intervals of {per} steps: a spread in {given} of {runs}, covering {rate:.3}");
            if n * per >= 16000 {
                assert!(given >= runs / 2, "{n} x {per}: a spread in {given}");
            }
            assert!(given == 0 || (0.90..=0.99).contains(&rate), "{n} x {per}: covered {rate:.3}");
        }
    }

    /// A start far from the stationary state (an offset of 9 standard
    /// deviations decaying over 400 steps, of 40,000) is cut, and the
    /// window's mean is covered as often as without it; a series drifting
    /// well past its noise is not stationary.
    #[test]
    fn the_transient_is_cut_and_a_drift_is_not_stationary() {
        let (mut cut_ok, mut stationary, mut given, mut covered) = (0, 0, 0, 0);
        for seed in 0..400 {
            let x: Vec<f64> = ar1(40000, 0.9, seed).iter().enumerate().map(|(t, v)| v + 20.0 * (-(t as f64) / 400.0).exp()).collect();
            let mut a = Averager::default();
            for o in intervals(&x, 50, 0.0, 1.0) {
                a.push(vec![o], vec![1e-9]);
            }
            let w = a.window();
            // by 1500 steps the offset is under the noise of an interval
            cut_ok += (w.start * 50 >= 1000) as usize;
            stationary += w.stationary as usize;
            if w.half_width[0].is_finite() {
                given += 1;
                covered += (w.mean[0].abs() <= w.half_width[0]) as usize;
            }
        }
        eprintln!("cut past 1000 steps {cut_ok}, stationary {stationary}, a spread in {given}, covered {covered} of 400");
        assert!(cut_ok >= 390 && stationary >= 390 && given >= 390, "cut {cut_ok}, stationary {stationary}, given {given}");
        assert!(covered as f64 >= 0.92 * given as f64, "covered {covered} of {given}");
        let drifting = (0..100).filter(|&seed| {
            let ramp: Vec<f64> = ar1(8000, 0.9, seed).iter().enumerate().map(|(t, v)| v + t as f64 * 4e-3).collect();
            mser5(&intervals(&ramp, 50, 0.0, 1.0), &[1e-9]).1
        });
        assert!(drifting.count() <= 2);
    }

    /// Steady at 2, a transient from 10 down to 2,
    /// then 2 again. The window, which the cell means share, opens at the
    /// first stationary check, closes as Geweke's diagnostic finds the
    /// transient in it, and opens again past it: what it states is what the cells
    /// hold. (Opened once at the first stationary check and never moved, the
    /// cell means averaged 2.942 where the report, cutting 35 observations,
    /// said 2.000 +- 0.00056.)
    #[test]
    fn the_window_follows_the_cut() {
        let mut a = Averager::default();
        let mut opened = vec![];
        for i in 0..400 {
            let x = if i < 12 {
                2.0
            } else if i < 32 {
                10.0 - (i - 12) as f64 * 0.4
            } else {
                2.0
            };
            if a.push(vec![vec![x + 0.002 * (i as f64).sin()]], vec![1e-9]) {
                opened.push(a.obs.len());
            }
        }
        let w = a.window();
        let cells = a.obs[w.start..].iter().map(|o| o[0]).sum::<f64>() / w.kept as f64;
        let cut = mser5(&a.obs, &a.tol).0;
        eprintln!("window opened at {opened:?}; cut {cut}, start {}, mean {} +- {}, the cells' {cells}", w.start, w.mean[0], w.half_width[0]);
        assert!(w.start >= 32, "{w:?}");
        assert!((w.mean[0] - 2.0).abs() < 1e-3 && (w.mean[0] - cells).abs() < 1e-12);
    }

    /// An open-air car's case: seven quantities at once, each a stationary
    /// AR(1) (phi 0.8) about its own mean, 300 checks. The window is open
    /// at the end of every run and covers over a third of it in 95 runs of
    /// 100 or more (measured: 98; it closed and opened again in 12, where a
    /// young window's autocorrelation could not be estimated). With the
    /// window closed whenever one quantity's MSER-5 cut reached the half, a
    /// car's run at 2 mm never kept it open in 59 checks.
    #[test]
    fn several_wandering_quantities_keep_the_window_open() {
        let (mut open, mut long) = (0, 0);
        for seed in 0..100u64 {
            let series: Vec<Vec<f64>> = (0..7).map(|q| ar1(300, 0.8, seed * 7 + q)).collect();
            let mut a = Averager::default();
            for i in 0..300 {
                a.push(vec![(0..7).map(|q| 1.0 + q as f64 + 0.05 * series[q as usize][i]).collect()], vec![1e-3; 7]);
            }
            if let Some(start) = a.start {
                open += 1;
                if 300 - start > 100 {
                    long += 1;
                }
            }
        }
        assert!(open == 100 && long >= 95, "open at the end in {open} runs of 100, over a third of it in {long}");
    }

    /// A start still settling when the run ends is not stationary: AR(1)
    /// noise (phi 0.9) on a mean that approaches its own from 20 above as
    /// e^(-t/T), 400 checks of 50 steps, precision 0.01. Measured, of 200
    /// runs, stationary at the end (and at any check of the second half):
    /// T a third of the run (its offset at the end 1.0, about a check's
    /// noise) 11 (16), half 4 (5), the run 0 (0), twice it 0 (2); MSER-5's
    /// cut alone, the rule before, 37 (191), 23 (197), 46 (200), 95 (200).
    /// A start that settles in 400 steps is stationary by its 101st check
    /// on average (MSER-5 alone, its 51st); a stationary wander as slow as
    /// a cube's wake, at the end in 200 of 200.
    #[test]
    fn a_transient_still_settling_is_not_stationary() {
        for (third, at_end, late) in [(3.0, 16, 22), (2.0, 8, 8), (1.0, 2, 2), (0.5, 2, 2)] {
            let (mut end, mut second_half) = (0, 0);
            for seed in 0..200 {
                let n = 400 * 50;
                let tt = n as f64 / third;
                let x: Vec<f64> = ar1(n, 0.9, seed).iter().enumerate().map(|(t, v)| v + 20.0 * (-(t as f64) / tt).exp()).collect();
                let mut a = Averager::default();
                let (mut was, mut now) = (false, false);
                for (i, ob) in intervals(&x, 50, 0.0, 1.0).into_iter().enumerate() {
                    a.push(vec![ob], vec![0.01]);
                    now = a.window().stationary;
                    was |= i >= 200 && now;
                }
                end += now as usize;
                second_half += was as usize;
            }
            eprintln!("T = run / {third}: stationary at the end in {end} of 200, in the second half in {second_half}");
            assert!(end <= at_end && second_half <= late, "T = run / {third}: stationary at the end in {end}, in the second half in {second_half}");
        }
        let first: usize = (0..200)
            .map(|seed| {
                let x: Vec<f64> = ar1(20000, 0.9, seed).iter().enumerate().map(|(t, v)| v + 20.0 * (-(t as f64) / 400.0).exp()).collect();
                let mut a = Averager::default();
                intervals(&x, 50, 0.0, 1.0)
                    .into_iter()
                    .position(|ob| {
                        a.push(vec![ob], vec![0.01]);
                        a.window().stationary
                    })
                    .unwrap_or(400)
            })
            .sum::<usize>()
            / 200;
        eprintln!("a start settled in 400 steps: stationary by check {first} on average");
        assert!(first <= 150, "{first}");
        // a stationary wander as slow as a cube's wake (each check's
        // correlated over about 5 more: phi 0.996 a step)
        let wander = (0..200)
            .filter(|&seed| {
                let mut a = Averager::default();
                for ob in intervals(&ar1(20000, 0.996, seed), 50, 0.0, 1.0) {
                    a.push(vec![ob], vec![0.01]);
                }
                a.window().stationary
            })
            .count();
        eprintln!("a slow stationary wander: stationary at the end in {wander} of 200");
        assert!(wander >= 180, "{wander}");
    }
}
