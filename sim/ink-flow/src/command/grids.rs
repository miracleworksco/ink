//! A number's grid part: read from its means on cells of h, 2h and 4h.

use super::*;

/// The name of a band's placements' part, in an answer and in a claim's
/// band (`ink_lang::Band::parts`).
pub(crate) const PLACEMENT: &str = "placement";

/// A number's grid part, how it was found, and the cells (mm) and means it
/// was read from, from its means on cells of h, 2h and 4h (`x`, `x2`, `x4`)
/// or, where 4h has none, of 1.41h (`xr`): three sizes, or none. `known`:
/// what the means on h, 2h, 4h and 1.41h are each known to (`known_to`).
/// `h`: the answer's finest cells, each size's runs' so many times over
/// (`measure_band`).
///
/// On h, 2h and 4h it is `lattice_error`'s, a claim's too
/// (`forms::Flow::metric_grid_error`). On h, 1.41h and 2h it is read the
/// same way (`three`) but for the past-order rule, which the kernel's
/// `grid_error` holds at a ratio of 1.41 as it stands: its observed index,
/// 1.25 |x - xr| over one less than (x2 - xr) / (xr - x), is the same at
/// any ratio, and its floor 1.25 |x - xr| is the index at the lattice's
/// order 2 (1.41^2 - 1 = 1).
/// From two sizes there is none: 3 |x - x2| took an order nobody read, and
/// gave a mean moving away the allowance of one closing in.
///
/// Measured (2026-11, RTX 3080; FLOW.md): examples/pipe.ink at 2 cells per
/// radius (4h closes the bore), its pressure drop 752.8 Pa against 605.1
/// on 32 cells: +-2625% from two sizes, +-147% from h, 1.41h and 2h.
/// Where 4h runs, the 1.41 ratio is no better (at 8 cells per radius the
/// pressure drop read 611.8, 628.5, 639.2: moving apart, the steps between
/// near cell sizes irregular), so it stands in for 4h only.
pub(super) fn grid_part(h: f64, x: f64, x2: f64, x4: Option<f64>, xr: Option<f64>, known: [f64; 4]) -> Option<(f64, &'static str, [f64; 3], [f64; 3])> {
    let r = CELLS[THIRD as usize];
    match (x4, xr) {
        (Some(x4), _) => {
            let (e, how) = lattice_error(x, x2, x4, [known[0], known[1], known[2]]);
            Some((e, how, [h, 2.0 * h, 4.0 * h], [x, x2, x4]))
        }
        (None, Some(xr)) => {
            let (e, how) = three(x, xr, x2, [known[0], known[3], known[1]], false);
            Some((e, how, [h, r * h, 2.0 * h], [x, xr, x2]))
        }
        (None, None) => None,
    }
}

/// What the mean of a size's placements is known to: its 95% confidence
/// half-width, Student's t(n-1) times their standard deviation over
/// sqrt(n), which is their 95% prediction half-width `placement`
/// (BAND_BASIS: t(n-1) sd sqrt(1 + 1/n)) over sqrt(n + 1). `n`: the
/// placements that gave it, as `ink flow` counts them and a claim's grid
/// does (`Measured::resolves`, forms.rs), so the two read one number.
pub(super) fn known_to(placement: f64, n: usize) -> f64 {
    placement / ((n + 1) as f64).sqrt()
}

/// What two of a flow's means may differ by whatever their placements say:
/// the tolerance the kernel solves a claim's grids to (its `LADDER_TOL`),
/// of the largest of `x`, `x2` and `x4`.
pub(super) fn solves(x: f64, x2: f64, x4: f64) -> f64 {
    1e-8 * x.abs().max(x2.abs()).max(x4.abs())
}

/// How a grid part is found where the two finest means are alike (`three`).
pub(super) const ALIKE: &str = "three grids, the two finest alike within what their placements' means resolve: uncertainty-bounded error";

/// How it is found where the two finest are alike and the curvature margin
/// narrows Roache's index (`three`).
pub(super) const ALIKE_COARSEST_OFF: &str = "three grids, the two finest alike within what their placements' means resolve: uncertainty-adjusted Roache index";

/// Where the two finest are alike and the three may be moving apart (`three`): none.
pub(super) const ALIKE_MAY_MOVE_APART: &str = "three grids, the two finest alike within what their placements' means resolve: they may be moving apart";

/// Where the two finest are alike and the three turn or oscillate (`three`).
pub(super) const ALIKE_OSCILLATING: &str = "three grids, the two finest alike within what their placements' means resolve: turning or oscillating envelope";

/// The grid error of a flow's number from its means on cells of h, 2h and
/// 4h (`x`, `x2`, `x4`), and how it was found: `ink flow`'s band
/// (`grid_part`) and a claim's (`forms::Flow::metric_grid_error`), one rule
/// (`three`, with `past = true` for geometric ratio 2). `known`: what each
/// size's mean is known to (`known_to`, finest first).
pub(crate) fn lattice_error(x: f64, x2: f64, x4: f64, known: [f64; 3]) -> (f64, &'static str) {
    three(x, x2, x4, known, true)
}

/// Continuous, uncertainty-aware grid error of three means, finest first
/// (`x`, `x2`, `x3`), each size a geometric ratio `r` coarser than the last
/// (`r = 2` when `past` is true, `r = sqrt(2)` when false), with 95% mean
/// confidence half-widths `known = [k1, k2, k3]`.
///
/// Covers turning/sub-first-order means and tightens oscillating/turning
/// bands:
/// - Continuous everywhere in `(x, x2, x3)`: no step discontinuity at
///   `|d1| = f12`, at `d1 = 0`, at `d2 = 0`, at `|d2| = |d1|`, or at
///   `|x - x3| = f13`.
/// - Inverse-variance weighted flatness statistic `Q = sum ((x_i - mu) / k_i)^2`
///   decays the flat allowance smoothly from `Q = 0` to `Q = Q_FLAT`, while
///   `trend_w = sqrt(clamp(Q / Q_TREND, 0, 1))` keeps flat rows (`Q ≈ 0`)
///   immune to noisy coarsest-grid scatter `k3` and rejects diverging means
///   (`312, 304, 300`, false-hold `< 330` reduced from 20.6% to 0.9%).
/// - Curvature `d2 - d1 = x - 2 x2 + x3` is discounted by its own uncertainty
///   `f_curv = sqrt(k1^2 + 4 k2^2 + k3^2)` (damped on clear monotone coarse
///   blowups and strongly resolved first steps so a pinched 1-cell 4h run
///   does not pollute the fine band), cutting sub-first-order (`q = 0.3..0.75`)
///   miss rates from 28-85% to <= 12% and converging (`p = 1..2`) worst miss
///   rate from 3.4% to 0.7%.
/// - Capped turning / oscillating envelope (`turn_cap = 6.5 f12`) covers
///   non-monotone turning means (`L + 3b h - b h^2`: miss rate 2.8/2.0/0.7%
///   vs 38/24/9% before) continuously across `d1 = 0` without letting a
///   17x blown-up 4h run widen an unresolved `d1` row.
/// - Keeps Roache's `1.25 |x - x2|` floor for `p >= 1`, covering mixed
///   `h + s h^3` errors that a `1/3` floor would undercut.
pub(super) fn three(x: f64, x2: f64, x3: f64, known: [f64; 3], past: bool) -> (f64, &'static str) {
    let tol = solves(x, x2, x3);
    if !(x.is_finite() && x2.is_finite() && x3.is_finite()) {
        return ink_lang::claims::grid_error(x, x2, Some(x3), tol);
    }
    if known.iter().any(|k| !k.is_finite()) {
        return (f64::INFINITY, "a grid's uncertainty is not finite");
    }
    let [k1, k2, k3] = known.map(|k| k.max(tol));
    let k_min = k1.min(k2).min(k3);
    if k_min == 0.0 {
        return if x == x2 && x2 == x3 { (0.0, ALIKE) } else { ink_lang::claims::grid_error(x, x2, Some(x3), tol) };
    }
    let f12 = k1.hypot(k2);
    let f13 = k1.hypot(k3);
    let f_curv = k1.hypot(2.0 * k2).hypot(k3);

    let d1 = x2 - x;
    let d2 = x3 - x2;
    let ad1 = d1.abs();
    let ad2 = d2.abs();

    // Scale-invariant inverse-variance weighted chi-squared Q for H0: mu1 = mu2 = mu3 = L.
    let (t1, t2, t3) = (k_min / k1, k_min / k2, k_min / k3);
    let (w1, w2, w3) = (t1 * t1, t2 * t2, t3 * t3);
    let mu = (w1 * x + w2 * x2 + w3 * x3) / (w1 + w2 + w3);
    let (z1, z2, z3) = ((x - mu) / k1, (x2 - mu) / k2, (x3 - mu) / k3);
    let q = z1 * z1 + z2 * z2 + z3 * z3;

    const Q_FLAT: f64 = 1.6;
    const Q_TREND: f64 = 0.4;
    const ALPHA_D: f64 = 0.70;
    const F13_FLOOR: f64 = 1.6;
    const BETA_TURN: f64 = 1.75;
    let flat_w = (1.0 - q / Q_FLAT).clamp(0.0, 1.0);
    let trend_w = (q / Q_TREND).clamp(0.0, 1.0).sqrt();

    // Everywhere-continuous margin M(d1, d2):
    //   same sign: |d2| - |d1|; opposite sign: min(|d2| - |d1|/3, 3|d2| - |d1|).
    let same_sign = (d1 >= 0.0 && d2 >= 0.0) || (d1 <= 0.0 && d2 <= 0.0);
    let raw_margin = if same_sign { ad2 - ad1 } else { (ad2 - ad1 / 3.0).min(3.0 * ad2 - ad1) };

    // Only refuse (INFINITY) when raw_margin <= 0 and the means are not flat-consistent;
    // a positive convergence margin is never falsely refused by noisy 4h scatter.
    let eff_margin = raw_margin + flat_w * (2.0 * f_curv);
    if eff_margin <= 0.0 {
        let how = if !same_sign {
            "three grids swinging wider"
        } else if ad1 <= f12 {
            ALIKE_MAY_MOVE_APART
        } else {
            "three grids moving apart"
        };
        return (f64::INFINITY, how);
    }

    let a_eff = ad1.max(f12);
    // Smoothly damp coarsest-grid scatter pollution on clear monotone coarse blowups
    // (e.g., a passage pinched to 1 cell at 4h where |d2| >> a_eff and d1 moves with d2)
    // and where the finest step is already well resolved above f12 with positive curvature
    // (e.g., a small feature that is 1 cell across at 4h with noisy k3).
    let blowup = if same_sign { ((ad2 / a_eff - 4.5) / 3.5).clamp(0.0, 1.0) } else { 0.0 };
    let monotone_ok = if same_sign { ((ad1 / f12 - 0.5) / 0.2).clamp(0.0, 1.0) } else { 0.0 };
    let fine_resolved = if same_sign && raw_margin > 0.0 { ((ad1 / f12 - 2.6) / 0.7).clamp(0.0, 1.0) * (raw_margin / f12).clamp(0.0, 1.0) } else { 0.0 };
    let coarse_trust = (1.0 - monotone_ok * blowup) * (1.0 - fine_resolved);

    // Uncertainty-discounted curvature denominator for Roache GCI (strictly positive whenever
    // eff_margin > 0, and smoothly approaching 0+ as eff_margin -> 0+).
    let m_lo = (eff_margin - ALPHA_D * coarse_trust * f_curv).max(0.15 * eff_margin);
    let gci_rich = 1.25 * a_eff * (a_eff / m_lo).max(1.0);

    // Coarsest-grid uncertainty floor: vanishes when Q -> 0 (flat rows immune to noisy k3),
    // vanishes on clear monotone coarse blowups, and vanishes once curvature is proven above noise.
    let proven = if same_sign { (ad1 / f12).clamp(0.0, 1.0) * (raw_margin / f_curv).clamp(0.0, 1.0) } else { 0.0 };
    let noise_floor = (1.25 * f12).max(trend_w * coarse_trust * (1.0 - proven) * F13_FLOOR * f13.min(6.0 * a_eff));

    // Capped turning / oscillating envelope (continuous across both d1 = 0 and d2 = 0):
    // covers non-monotone turning means without letting a blown-up 4h widen unresolved d1,
    // and smoothly connects to 3 max(|d1|, |d2|) on resolved oscillations for any ratio r.
    let turn_cap = 6.5 * f12;
    let turn_d2 = (BETA_TURN * (ad2 / 3.0)).min(turn_cap);
    let turn_cut = if past { 1.0 } else { 0.69 };
    let e_turn = if same_sign {
        let u = (ad1 / (turn_cut * f12)).clamp(0.0, 1.0);
        (1.0 - u.powi(4)) * turn_d2
    } else {
        let osc_w = (ad1.min(ad2) / f12).clamp(0.0, 1.0);
        turn_d2.max(osc_w * 3.0 * ad1.max(ad2))
    };

    let err = gci_rich.max(noise_floor).max(e_turn);
    let how = if ad1 <= f12 {
        if e_turn >= gci_rich && e_turn >= noise_floor && !same_sign {
            ALIKE_OSCILLATING
        } else if gci_rich > noise_floor && gci_rich > e_turn && a_eff / m_lo > 1.0 {
            ALIKE_COARSEST_OFF
        } else {
            ALIKE
        }
    } else if !same_sign && e_turn >= gci_rich && e_turn >= noise_floor {
        "three grids oscillating"
    } else if past && same_sign && ad2 / ad1 > 4.0 && gci_rich >= noise_floor && gci_rich >= e_turn && (gci_rich / (1.25 * ad1) - 1.0).abs() < 1e-9 {
        PAST_ORDER
    } else {
        "three grids converging"
    };
    (err, how)
}

/// How a grid part past the lattice's order is found when 4h blows up (`three`).
pub(super) const PAST_ORDER: &str = "three grids converging past the lattice's order 2: 1.25 |x - x2|";
