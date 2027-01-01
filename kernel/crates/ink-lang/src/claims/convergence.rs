use super::*;
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{self, I, add_o, div_o, hull, mul_o, mul_up, sub_o};

/// Sign tests that stay exact in the subnormal / near-overflow range where `a * b` would underflow
/// to 0 or overflow to ∞. On `[0, -s, -17s/8]` with `s = 2^-600`, `d1 · d2 = 9/8 · 2^-1200`
/// underflows to 0 and the old `d1 * d2 > 0.0` test skipped Richardson.
fn same_sign(a: f64, b: f64) -> bool {
    (a > 0.0 && b > 0.0) || (a < 0.0 && b < 0.0)
}
fn opposite_sign(a: f64, b: f64) -> bool {
    (a > 0.0 && b < 0.0) || (a < 0.0 && b > 0.0)
}

/// To four digits, the nearest. A bound is said with [`sig_down`] or [`sig_up`].
pub fn sig(x: f64) -> String {
    digits(x, |_, _| false)
}

/// To four digits and never more than `x`: what "at least" says.
pub fn sig_down(x: f64) -> String {
    digits(x, |r, x| r > x)
}

/// To four digits and never less than `x`: what "at most" says.
pub fn sig_up(x: f64) -> String {
    digits(x, |r, x| r < x)
}

/// The nearest of four digits, or where that is on the side of `x` that is `wrong`, the next on the other.
fn digits(x: f64, wrong: fn(f64, f64) -> bool) -> String {
    if !x.is_finite() {
        return "unbounded".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    let digits = 3 - x.abs().log10().floor() as i32;
    let near = |x: f64| if digits > 0 { format!("{:.*}", digits.min(17) as usize, x).parse::<f64>().unwrap_or(x) } else { (x / 10f64.powi(-digits)).round() * 10f64.powi(-digits) };
    let mut r = near(x);
    // Not for the last bits of a sum rounded outward: 4.375 less one of them is 4.375.
    if wrong(r, x) && (r - x).abs() > 1e-12 * x.abs() {
        r = near(r + (x - r).signum() * 10f64.powi(-digits));
    }
    if r.abs() < 1e-3 || r.abs() >= 1e9 { format!("{r:e}") } else { format!("{r}") }
}

/// Outward-rounded enclosure of `exp(t) − 1` for every `t ∈ [x.lo, x.hi]`, `x.lo > 0`. For large `t`
/// (`≥ 0.5`), `exp(t) − 1` via the library's outward `exp` and `sub_o`; for small `t`, truncated
/// Taylor polynomials with proven bounds. For `0 < t < 0.5`,
///   `L(t) = t · (1 + t/2 + t²/6 + t³/24)` ≤ `expm1(t)` ≤ `t · (1 + t/2 + t²/6 + t³/24 + t⁴/100) = U(t)`:
/// `expm1(t) − L(t) = Σ_{k≥5} t^k / k!` is positive, and `U(t) − expm1(t) = t⁵/100 − Σ_{k≥5} t^k/k!`
/// is positive because `Σ_{k≥5} t^k/k! < t⁵/120 · (1 + t/6 + …) < t⁵/110 < t⁵/100` on `(0, 0.5)`.
fn expm1_iv(x: I) -> I {
    let hi_bound = if x.hi >= 0.5 {
        sub_o(interval::un(UnOp::Exp, I::point(x.hi)), I::point(1.0)).hi
    } else {
        let t = I::point(x.hi);
        let t2 = mul_o(t, t);
        let t3 = mul_o(t2, t);
        let t4 = mul_o(t2, t2);
        let poly = add_o(add_o(add_o(add_o(I::point(1.0), div_o(t, I::point(2.0))), div_o(t2, I::point(6.0))), div_o(t3, I::point(24.0))), div_o(t4, I::point(100.0)));
        mul_o(t, poly).hi
    };
    let lo_bound = if x.lo >= 0.5 {
        sub_o(interval::un(UnOp::Exp, I::point(x.lo)), I::point(1.0)).lo
    } else {
        let t = I::point(x.lo);
        let t2 = mul_o(t, t);
        let t3 = mul_o(t2, t);
        let poly = add_o(add_o(add_o(I::point(1.0), div_o(t, I::point(2.0))), div_o(t2, I::point(6.0))), div_o(t3, I::point(24.0)));
        mul_o(t, poly).lo
    };
    I::new(lo_bound, hi_bound)
}

/// Outward-rounded enclosure of `ln(expm1(t))` for every `t ∈ [x.lo, x.hi]`, `x.lo > 0`. For
/// `t > 40`, `ln(expm1(t)) = t + ln(1 − e⁻ᵗ)` with `−1e-16 < ln(1 − e⁻ᵗ) < 0`, so the interval
/// `[x.lo.next_down(), x.hi]` (`next_down` steps at least `ulp(40) ≈ 8.88e-15 > 1e-16`) encloses
/// the true value and is finite where `expm1(t)` would overflow.
fn log_expm1_iv(x: I) -> I {
    if x.lo > 40.0 {
        return I::new(x.lo.next_down(), x.hi);
    }
    if x.hi <= 40.0 {
        return interval::un(UnOp::Ln, expm1_iv(x));
    }
    hull(interval::un(UnOp::Ln, expm1_iv(I::new(x.lo, 40.0))), I::new(40.0_f64.next_down(), x.hi))
}

/// The observed order `p > 0` solving `e32 / e21 = r1^p · (r2^p − 1) / (r1^p − 1)` AND a
/// corresponding outward-rounded upper bound on the GCI `1.25 · |d1| / (r1^p − 1)` (floored at
/// `1.25 · |d1|`). The ratio is formed outward-rounded (`div_o(d2, d1)`) so `d1 · d2`'s underflow
/// cannot distort it. Bisection advances `lo` to `mid` ONLY when `log_f_iv(mid).hi ≤ ln_ratio_lo`,
/// which proves `true log_f(mid) ≤ true ln_ratio`, and since `log_f` is monotone increasing in
/// `p > 0` (from `log_{r1}(r2)` as `p → 0⁺` to `∞` as `p → ∞`), also `mid ≤ p*`. The final `lo` is
/// thus a verified lower bound on the true `p*`, and `1.25·|d1| / expm1_iv(lo · ln_r1).lo` an
/// outward upper bound on the true GCI. `None` when any input is not finite and positive with
/// `r1, r2 ≥ 2`, or `ratio ≤ log_{r1}(r2)` (the coarsest grid is uninformative for these three).
fn abs_diff_iv(a: f64, b: f64) -> I {
    interval::un(UnOp::Abs, sub_o(I::point(a), I::point(b)))
}

pub(super) fn richardson_order_bounds(r1: f64, r2: f64, d1_abs: I, d2_abs: I) -> Option<(f64, f64)> {
    if !(r1.is_finite()
        && r2.is_finite()
        && r1 >= 2.0 * (1.0 - 1e-9)
        && r2 >= 2.0 * (1.0 - 1e-9)
        && d1_abs.lo > 0.0
        && d1_abs.hi.is_finite()
        && d2_abs.lo > 0.0
        && d2_abs.hi.is_finite())
    {
        return None;
    }
    let ratio_iv = div_o(d2_abs, d1_abs);
    let ratio_lo = ratio_iv.lo;
    if !(ratio_lo > 0.0 && ratio_lo.is_finite()) {
        return None;
    }
    let ln_r1 = interval::un(UnOp::Ln, I::point(r1));
    let ln_r2 = interval::un(UnOp::Ln, I::point(r2));
    let ln_ratio_lo = interval::un(UnOp::Ln, I::point(ratio_lo)).lo;
    let floor_hi = div_o(ln_r2, ln_r1).hi;
    if !(ratio_lo > floor_hi * (1.0 + 1e-9)) {
        return None;
    }
    let log_f_iv = |p: f64| -> I {
        let a = mul_o(I::point(p), ln_r1);
        let b = mul_o(I::point(p), ln_r2);
        // log_f(p) = p·ln r1 + log_expm1(p·ln r2) − log_expm1(p·ln r1) = a − log_expm1(a) + log_expm1(b).
        add_o(sub_o(a, log_expm1_iv(a)), log_expm1_iv(b))
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..1024 {
        let f_hi = log_f_iv(hi).hi;
        if !f_hi.is_finite() || f_hi >= ln_ratio_lo {
            break;
        }
        hi *= 2.0;
        if !hi.is_finite() {
            break;
        }
    }
    if !hi.is_finite() {
        return None;
    }
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if mid <= lo || mid >= hi {
            break;
        }
        if log_f_iv(mid).hi <= ln_ratio_lo {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if !(lo.is_finite() && lo > 0.0) {
        return None;
    }
    let denom_lo = expm1_iv(mul_o(I::point(lo), ln_r1)).lo;
    let num_hi = mul_up(1.25, d1_abs.hi);
    let gci_upper = if denom_lo > 0.0 {
        let q_hi = interval::bin(BinOp::Div, I::point(num_hi), I::point(denom_lo)).0.hi;
        q_hi.max(num_hi)
    } else {
        f64::INFINITY
    };
    Some((lo, gci_upper))
}

/// Roache GCI on grids h, 2h, 4h: 1.25*|d1|/(2^p - 1) floored at 1.25*|d1|, or 3*max(|d1|, |d2|)
/// for two grids / bounded oscillation. Equivalent to `grid_error_at(x, x2, x4, 2, Some(2), noise)`.
pub fn grid_error(x: f64, x2: f64, x4: Option<f64>, noise: f64) -> (f64, &'static str) {
    grid_error_at(x, x2, x4, 2.0, Some(2.0), noise)
}

/// Roache GCI on grids h1 ≤ h2 (≤ h3) with ratios `r1 = h2/h1`, `r2 = h3/h2` (each ≥ 2). The error
/// is `Fs * |d1| / (r1^p - 1)` floored at `Fs * |d1|`, where `p` solves the generalized Richardson
/// equation (`log_r1(d2/d1)` when `r1 = r2 = 2`, else bisection — see `richardson_order_bounds`), or
/// `3 * max(|d1|, |d2|)` for two grids / bounded oscillation. `r2` is only read for three grids.
/// Any resolved same-sign three (both differences finite, nonzero, above the noise floor) runs
/// through the generalized solver, even when `|d1| > |d2|`: with non-uniform ratios that can still
/// name a positive-order fit (e.g. `r1 = 4, r2 = 2` admits `ratio > ln(r2)/ln(r1) = 0.5 < 1`).
pub fn grid_error_at(x: f64, x2: f64, x4: Option<f64>, r1: f64, r2: Option<f64>, noise: f64) -> (f64, &'static str) {
    let (e, how) = if !(x.is_finite() && x2.is_finite() && x4.is_none_or(f64::is_finite)) {
        let alike = x == x2 && x4.is_none_or(|x4| x4 == x);
        match (alike, x4) {
            (true, Some(_)) => (0.0, "three grids alike"),
            (true, None) => (0.0, "two grids alike"),
            (false, _) => (f64::INFINITY, "a grid's value infinite where another's is not"),
        }
    } else {
        let d1 = x - x2;
        match x4.map(|x4| x2 - x4) {
            Some(d2) if d1.abs() <= noise && d2.abs() <= noise => (3.0 * d1.abs().max(d2.abs()), "three grids alike within what the solves resolve"),
            Some(d2) if d1.abs() <= noise || d2.abs() <= noise => (3.0 * d1.abs().max(d2.abs()), "three grids, one difference within what the solves resolve"),
            Some(d2) if same_sign(d1, d2) => {
                let r2 = r2.expect("three grids need r2");
                let x4 = x4.expect("three grids need x4");
                match richardson_order_bounds(r1, r2, abs_diff_iv(x, x2), abs_diff_iv(x2, x4)) {
                    Some((_, gci)) => (gci, "three grids converging"),
                    // No Richardson p > 0 fits: the data is outside the asymptotic regime. Same-sign
                    // triples split by which way the differences lean, for diagnostics only — both
                    // are unsettled and stay INFINITY (grids_error only widens the "moving apart"
                    // label on uniform 2:2 finest ladders).
                    None if d2.abs() < d1.abs() => (f64::INFINITY, "three grids moving apart"),
                    None => (f64::INFINITY, "three grids too close for the coarsest grid's refinement"),
                }
            }
            Some(d2) if d1 == 0.0 && d2 == 0.0 => (0.0, "three grids alike"),
            Some(d2) if opposite_sign(d1, d2) && d1.abs() > 3.0 * d2.abs() => (f64::INFINITY, "three grids swinging wider"),
            Some(d2) if opposite_sign(d1, d2) => (3.0 * d1.abs().max(d2.abs()), "three grids oscillating"),
            Some(_) => (f64::INFINITY, "three grids moving apart"),
            None => (3.0 * d1.abs(), "two grids"),
        }
    };
    (if noise.is_finite() { e.max(noise) } else { e }, how)
}

pub fn widened(x: f64, e: f64) -> (f64, f64) {
    let (lo, hi) = (x - e, x + e);
    (if lo.is_nan() { f64::NEG_INFINITY } else { lo }, if hi.is_nan() { f64::INFINITY } else { hi })
}

/// How far the true value may lie under and over the one read, by its grids.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridError {
    pub under: f64,
    pub over: f64,
}

impl GridError {
    pub fn either_way(e: f64) -> GridError {
        GridError { under: e, over: e }
    }

    /// `x` widened by it each way.
    pub fn widened(self, x: f64) -> (f64, f64) {
        (widened(x, self.under).0, widened(x, self.over).1)
    }

    /// "about 0.4", or each way where they differ.
    pub(super) fn said(self) -> String {
        if self.under == self.over { format!("about {}", sig(self.over)) } else { format!("about {} under it and {} over it", sig(self.under), sig(self.over)) }
    }
}

pub(super) fn spread(x: f64, e: GridError, read: Option<ReadError>) -> (f64, f64) {
    let (lo, hi) = e.widened(x);
    match read.filter(|r| !r.proven && x.is_finite()) {
        Some(r) => {
            let (a, b) = r.span(x);
            (lo - (x - a), hi + (b - x))
        }
        None => (lo, hi),
    }
}

pub(super) const LADDER_TOL: f64 = 1e-8;

/// Conservative refinement-ratio envelope between a ladder's three grids, finer to coarser. The
/// metric's effective ratios may follow either the base cell sizes `g.res` (what the ladder asked
/// for: always `2·h0` and `4·h0`) or the metric's finest cells after splitting (`g.finest`, which
/// a feature thinner than two cells may force below the asked `res`). Since GCI
/// `1.25·|d1| / (r1^p − 1)` is strictly decreasing in `r1` and strictly increasing in `r2` (at
/// fixed same-sign `d1, d2`), the conservative choice is the smallest `r1` and the largest `r2`
/// across that interval: `r1_eff = min(base[1]/base[0], finest[1]/finest[0])` and
/// `r2_eff = max(base[2]/base[1], finest[2]/finest[1])`. `comparable` has already shown
/// `finest[i+1] ≥ 2·finest[i]`, so each effective ratio is ≥ 2.
fn ratios(grids: &[&Measured]) -> (f64, Option<f64>) {
    let base: Vec<f64> = grids.iter().map(|g| g.res.expect("a grid's measurement")).collect();
    let finest: Vec<f64> = grids.iter().map(|g| g.finest.or(g.res).expect("a grid's measurement")).collect();
    let r1 = (base[1] / base[0]).min(finest[1] / finest[0]);
    let r2 = match (base.get(2), finest.get(2)) {
        (Some(&b2), Some(&f2)) => Some((b2 / base[1]).max(f2 / finest[1])),
        _ => None,
    };
    (r1, r2)
}

pub fn grids_error(grids: &[&Measured], order: f64) -> Result<(f64, &'static str), String> {
    comparable(grids)?;
    // Trial upper limits can approach one another even as the underlying
    // eigenvalues move apart. They give no rate of convergence.
    if grids.iter().any(|g| g.search_bounds().is_some()) {
        return Ok((f64::INFINITY, "a grid's search stopped before resolving its value"));
    }
    let x: Vec<f64> = grids.iter().map(|g| g.value.clone().expect("a grid's value")).collect();
    let mut worst = series_error(grids, &x, order);
    // The nominal load may vanish on every grid while either endpoint of
    // its response band still moves as the mesh resolves the applied load.
    if grids.iter().filter_map(|g| g.band.as_ref()).any(|b| b.parts.iter().any(|(part, _)| part == crate::ext::Band::MODEL_LOADS)) {
        for upper in [false, true] {
            let ends: Vec<_> = grids.iter().zip(&x).map(|(g, &v)| g.band.as_ref().map_or(v, |b| if upper { b.high } else { b.low })).collect();
            let error = series_error(grids, &ends, order);
            if error.0 > worst.0 {
                worst = error;
            }
        }
    }
    Ok(worst)
}

fn series_error(grids: &[&Measured], x: &[f64], order: f64) -> (f64, &'static str) {
    let floor = noise(grids);
    let (r1, r2) = ratios(grids);
    if let [x, x2, x4] = x[..]
        && let Some(r2) = r2
        && same_sign(x - x2, x2 - x4)
        && (x - x2).abs() > floor
        && (x2 - x4).abs() > floor
        // `p_lo > order` proves `true p > order` because `p_lo` is a verified lower bound.
        && richardson_order_bounds(r1, r2, abs_diff_iv(x, x2), abs_diff_iv(x2, x4)).is_some_and(|(p, _)| p > order)
    {
        return (3.0 * (x - x4).abs(), "three grids converging faster than their elements can");
    }
    let (e, how) = grid_error_at(x[0], x[1], x.get(2).copied(), r1, r2, floor);
    // The "close, not in order" widening to 3·max only applies when the triple is signed as
    // oscillating/moving (a bounded departure from a common value) — NOT when Richardson refused
    // the fit because the coarsest grid's refinement is too fine for the observed differences,
    // where the data genuinely does not constrain the limit and the error must stay INFINITY.
    // On non-uniform finest ladders (any pair of finest cells with a ratio ≠ 2), a "moving apart"
    // labelled triple may be a genuinely converging non-uniform power law whose `ratio < 1` fit
    // Richardson refused — not a bounded oscillation — so the widening is withheld there too.
    let widen_moving_apart = match how {
        "three grids moving apart" => {
            let finest: Vec<f64> = grids.iter().map(|g| g.finest.or(g.res).expect("a grid's measurement")).collect();
            finest.windows(2).all(|w| w[1] == 2.0 * w[0])
        }
        _ => true,
    };
    if let [x, x2, x4] = x[..]
        && matches!(how, "three grids moving apart" | "three grids swinging wider")
        && widen_moving_apart
        && grids.iter().all(|g| g.unbounded.is_none())
        && !shrinks_with_the_cells(grids)
    {
        let larger = (x - x2).abs().max((x2 - x4).abs());
        return ((3.0 * larger).max(floor), "three grids close, not in order");
    }
    (e, how)
}

/// `h / 2` represents an exact half of `h` as an `f64`: finite, positive, and doubling back to `h`
/// (so the subnormal range, where halving can round to zero or lose precision, is refused).
pub(super) fn halvable(h: f64) -> bool {
    let half = h * 0.5;
    half > 0.0 && half.is_finite() && half * 2.0 == h
}

fn comparable(grids: &[&Measured]) -> Result<(), String> {
    let finest: Vec<f64> = grids.iter().map(|g| g.finest.or(g.res).expect("a grid's measurement")).collect();
    // Richardson needs the grids' finest cells to grow by at least 2× each step; unevenly larger
    // steps (r = 4, 8, ...) are kept and read by the generalized formula in `grid_error`, which
    // solves for the observed order from both ratios. A ratio under 2 (a coarser grid's splitting
    // outran a finer one's own cells, or a finer grid split where a coarser one did not) breaks
    // the refinement sequence outright: those three stay refused here.
    if !finest.windows(2).all(|w| w[1] >= 2.0 * w[0] * (1.0 - 1e-9)) {
        let min_finest = finest.iter().copied().fold(f64::INFINITY, f64::min);
        return Err(format!(
            "its grids read the part on cells of {} mm at their finest (split where a feature is thinner than two of their cells), not each at least twice the last: \
             they do not show how the answer moves with the cells. A grid stops splitting at cells half the feature's thickness, so the feature is at least {} mm \
             thick, and at cells an eighth of that none of the three grids splits: refine (res r) to {} mm or finer (halving once may only repeat this), or thicken the feature",
            finest.iter().map(|v| format!("{v}")).collect::<Vec<_>>().join(", "),
            2.0 * min_finest,
            min_finest / 4.0
        ));
    }
    Ok(())
}

fn shrinks_with_the_cells(grids: &[&Measured]) -> bool {
    matches!(grids, [a, b, ..] if a.extent.zip(b.extent).is_some_and(|(a, b)| a < 0.75 * b))
}

fn noise(grids: &[&Measured]) -> f64 {
    let tol = LADDER_TOL * grids.iter().filter_map(|g| g.value.as_ref().ok()).fold(0.0_f64, |m, v| m.max(v.abs()));
    grids.iter().fold(tol, |m, g| m.max(g.resolves))
}

pub struct Ladder {
    pub finest: Measured,
    pub coarser: [Measured; 2],
    pub values: [f64; 3],
    pub cells: [f64; 3],
    pub named: [String; 3],
    error: (f64, &'static str),
    under: Option<f64>,
}

impl Ladder {
    pub(super) fn of(grids: [&Measured; 3], order: f64, own: impl FnOnce() -> Option<(f64, &'static str)>, under: impl FnOnce() -> Option<f64>) -> Result<Ladder, String> {
        comparable(&grids)?;
        let error = match own() {
            Some(own) => own,
            None => grids_error(&grids, order)?,
        };
        let at = |i: usize| -> f64 { grids[i].res.expect("a grid's measurement") };
        let values = grids.map(|g| g.value.clone().expect("a grid's value"));
        let named = grids.map(|g| match (g.res, g.finest) {
            (Some(h), Some(f)) if f < h => format!("{} mm split to {} mm", sig(h), sig(f)),
            (h, _) => format!("{} mm", sig(h.expect("a grid's measurement"))),
        });
        Ok(Ladder { finest: grids[0].clone(), coarser: [grids[1].clone(), grids[2].clone()], values, cells: [at(0), at(1), at(2)], named, error, under: under() })
    }

    /// The larger of [`Self::sides`], and how it was read.
    pub fn error(&self) -> (f64, &'static str) {
        self.error
    }

    /// The error each way: a safety factor's is read on its reciprocal, so it reaches further over the value than under it.
    pub fn sides(&self) -> GridError {
        GridError { under: self.under.unwrap_or(self.error.0), over: self.error.0 }
    }

    pub fn unbounded(&self) -> Option<String> {
        let grids = [&self.finest, &self.coarser[0], &self.coarser[1]];
        grids.iter().find_map(|g| g.unbounded.clone()).or_else(|| {
            shrinks_with_the_cells(&grids).then(|| {
                format!(
                    "its mode shrinks with the cells, reaching {} mm on cells of {} and {} mm on cells of {}: it lives in a few of them, where nothing bounds it",
                    sig(self.finest.extent.unwrap_or(0.0)),
                    self.named[0],
                    sig(self.coarser[0].extent.unwrap_or(0.0)),
                    self.named[1]
                )
            })
        })
    }

    /// What the finest grid's peak leaves out where it is on a round its cells are large to and a coarser grid's is not:
    /// three near values of two places say nothing of either.
    pub fn peak_strayed(&self) -> Option<crate::Excluded> {
        let round = self.finest.round.as_ref()?;
        let strayed = self.coarser.iter().any(|g| !g.at.is_some_and(|at| round.holds(at)));
        strayed.then(|| round.counted.clone())
    }

    /// The one of two values counted beside the finest grid's farther from it.
    pub fn worse(&self, a: f64, b: f64) -> f64 {
        let x = self.values[0];
        if (a - x).abs() >= (b - x).abs() { a } else { b }
    }

    pub fn excluded_error(&self, key: &str) -> (f64, f64) {
        let grids = [&self.finest, &self.coarser[0], &self.coarser[1]];
        let counted: Vec<f64> = grids.iter().zip(self.values).map(|(m, x)| m.excluded.iter().find(|e| e.key == key).map_or(x, |e| e.value)).collect();
        let side = counted.iter().zip(self.values).map(|(c, x)| c - x).find(|d| *d != 0.0).map_or(0.0, f64::signum);
        let share = grids.iter().zip(self.values).fold(LADDER_TOL, |m, (g, x)| if x != 0.0 { m.max(g.resolves / x.abs()) } else { m });
        let noise = share * counted.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
        let (r1, r2) = ratios(&grids);
        let e = if counted.iter().all(|v| v.is_finite()) { grid_error_at(counted[0], counted[1], Some(counted[2]), r1, r2, noise).0 } else { 0.0 };
        (e, side)
    }
}

pub fn ladder(v: &mut ModelView, m: &FormMetric, accuracy: Option<f64>, base: &Measured) -> Result<Ladder, (f64, String)> {
    let h = base.res.expect("a grid's measurement");
    let order = v.metric_order(m);
    let package = v.doc.registry.packages.iter().copied().find(|p| p.name() == m.package);
    let mut read = |k: f64| -> Result<Measured, (String, bool)> {
        let r = v.measure(m, RunOpts { res: Some(k * h), tol: LADDER_TOL, accuracy, split_as: Some(h), both_ways: false }).map_err(|e| (e.message, true))?;
        match (&r.unseen, &r.value) {
            (Some(why), _) => Err((format!("cells of {} mm cannot see the part ({why})", k * h), r.unseen_finer)),
            (None, Err(why)) => Err((format!("cells of {} mm read nothing ({why})", k * h), true)),
            (None, Ok(_)) => Ok(r),
        }
    };
    let of = |grids: [&Measured; 3]| {
        Ladder::of(grids, order, || package.and_then(|p| p.metric_grid_error(m.metric, grids)), || package.and_then(|p| p.metric_grid_error_under(m.metric, grids)))
            .map_err(|why| (h, why))
    };
    let up = match read(2.0).and_then(|x2| read(4.0).map(|x4| (x2, x4))) {
        // Only 4h's cells refuse the three (split to under twice 2h's): h and 2h stand in the three one grid finer.
        // Any other refusal, and every judgement of the values, stays the three's own.
        Ok((x2, x4)) => {
            return match comparable(&[base, &x2, &x4]) {
                Err(split) if comparable(&[base, &x2]).is_ok() => {
                    if !halvable(h) {
                        return Err((h, format!("{split}; cells of {h} mm cannot be halved without underflowing what f64 holds")));
                    }
                    if ink_kernel::stop::reached() {
                        return Err((h, format!("{split}; the call's time limit passed before cells of {} mm could be read", h * 0.5)));
                    }
                    let f = read(0.5).map_err(|(why, _)| (h, format!("{split}; {why}")))?;
                    of([&f, base, &x2])
                }
                _ => of([base, &x2, &x4]),
            };
        }
        Err((why, false)) => return Err((h, why)),
        Err((why, true)) => why,
    };
    let fail = |(why, _): (String, bool)| (h, format!("{up}; {why}"));
    match read(2.0) {
        Ok(x2) => {
            let f = read(0.5).map_err(fail)?;
            of([&f, base, &x2])
        }
        Err(_) => {
            let f2 = read(0.5).map_err(fail)?;
            let f4 = read(0.25).map_err(fail)?;
            of([&f4, &f2, base])
        }
    }
}
