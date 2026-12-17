//! Whether f64 rounding in nodal RHS assembly can corrupt or swamp a smaller load across the band:
//! region weights are applied before nodal forces are added, so overlapping regions may cancel even
//! where the totals do not, and ill-conditioned assembly is refused.

use super::*;
use ink_core::interval::{I, add_dir, add_o, div_o, mul_dir, mul_o};
use ink_lang::claims::sig;

impl Study {
    /// Guard against f64 nodal RHS assembly rounding corrupting or swamping a
    /// smaller applied or banded load across supports, moments, and rate bases.
    pub(super) fn check_assembly_conditioning(&self, moment: &[(f64, &SolvedStudy)], rates: &[(f64, &SolvedStudy)]) -> Result<(), String> {
        const PER_SOLVE_TOL: f64 = 1.0 / (1u64 << 28) as f64;
        const CROSS_BAND_TOL: f64 = 1.0 / (1u64 << 40) as f64;
        let ill_conditioned = |abs: f64, net: f64, n_sources: usize, tol: f64| -> bool {
            if !abs.is_finite() || !net.is_finite() {
                return true;
            }
            if abs == 0.0 {
                return false;
            }
            let err = mul_dir(mul_dir(n_sources as f64, abs, true), tol, true);
            !err.is_finite() || err >= net
        };

        let moment_active: Vec<(f64, &SolvedStudy)> = moment.iter().copied().filter(|&(w, _)| w != 0.0).collect();
        // Several band parameters can drive one solved rate (`(* 100N (+ p q))`): p r + q r is
        // (p + q) r, which spans exactly |p + q| <= |w_p| + |w_q|, so they are one rate of that
        // width, not two that could cancel each other.
        let mut rates_active: Vec<(f64, &SolvedStudy)> = Vec::new();
        for &(w, s) in rates.iter().filter(|&&(w, _)| w != 0.0) {
            match rates_active.iter_mut().find(|(_, t)| std::ptr::eq(*t, s)) {
                Some((sum, _)) => *sum = add_dir(*sum, w.abs(), true),
                None => rates_active.push((w.abs(), s)),
            }
        }
        if moment_active.iter().chain(&rates_active).any(|&(w, _)| !w.is_finite()) {
            return Err("load band weights exceed finite bounds".into());
        }
        let n_sources = (self.fixes.iter().filter(|f| f.moved).count() + usize::from(self.gravity.is_some()) + self.loads.len() + rates_active.len()).max(1);

        // 1. Per-solve conditioning (per-axis unlifted, per-axis lifted, per-(source, axis) support,
        // and per-DOF multi-source unlifted/lifted) on every active moment and rate solve.
        for &(_, s) in moment_active.iter().chain(&rates_active) {
            let r = &s.sol.report;
            let all_finite = [r.rhs_held_abs_max, r.rhs_abs_max, r.rhs_net_max, r.rhs_lifted_abs_max, r.rhs_lifted_net_max].iter().flatten().all(|v| v.is_finite())
                && [r.rhs_source_abs, r.rhs_source_net, r.rhs_dof_abs, r.rhs_dof_net, r.rhs_lifted_dof_abs, r.rhs_lifted_dof_net].iter().all(|v| v.is_finite())
                && s.sol.rhs().iter().all(|v| v.is_finite());
            if !all_finite {
                return Err("nodal RHS assembly exceeds finite bounds across the load band".into());
            }
            let axes = (0..3).flat_map(|d| {
                [
                    (format!("nodal RHS assembly on axis {d} (sum of terms"), r.rhs_abs_max[d], r.rhs_net_max[d]),
                    (format!("lifted nodal RHS assembly on axis {d} (sum of terms"), r.rhs_lifted_abs_max[d], r.rhs_lifted_net_max[d]),
                ]
            });
            let wholes = [
                ("nodal RHS assembly (source support sum".to_string(), r.rhs_source_abs, r.rhs_source_net),
                ("nodal RHS assembly (per-DOF sum".to_string(), r.rhs_dof_abs, r.rhs_dof_net),
                ("lifted nodal RHS assembly (per-DOF sum".to_string(), r.rhs_lifted_dof_abs, r.rhs_lifted_dof_net),
            ];
            if let Some((what, abs, net)) = axes.chain(wholes).find(|&(_, abs, net)| ill_conditioned(abs, net, n_sources, PER_SOLVE_TOL)) {
                return Err(format!("{what} {} N vs net {} N) is too ill-conditioned across {n_sources} sources", sig(abs), sig(net)));
            }
        }

        // 2. Prescribed support motion RHS scale must not swamp any active banded rate on any active axis.
        let held_abs = weighted(0.0, moment_active.iter().chain(&rates_active).map(|&(w, s)| (w, s.sol.report.rhs_held_abs_max.into_iter().fold(0.0_f64, f64::max))));
        if !held_abs.is_finite() {
            return Err("prescribed support motion RHS exceeds finite bounds across the load band".into());
        }
        if held_abs > 0.0 {
            for &(w, r) in &rates_active {
                for d in 0..3 {
                    if r.sol.report.rhs_abs_max[d] == 0.0 {
                        continue;
                    }
                    let rate_net = mul_dir(w.abs(), r.sol.report.rhs_net_max[d], false);
                    if ill_conditioned(held_abs, rate_net, n_sources, PER_SOLVE_TOL) {
                        return Err(format!("prescribed support motion RHS ({} N) is too ill-conditioned for a {} N banded load", sig(held_abs), sig(rate_net),));
                    }
                }
            }
        }

        // 2b. Row by row, too: a moved support's lifted term rounds at its own scale on every row
        // it touches, even where it cancels to rounding and so tags no source there. A rate solve
        // holds its supports still, so no one solve sees that term beside the rate's load on such a
        // row, and a rate whose peak elsewhere passes (2) can put a share far below that rounding
        // there. Every load share another solve puts on the row is checked against its scale, as
        // one beside it in the same solve is.
        let solves: Vec<(f64, &SolvedStudy)> = moment_active.iter().chain(&rates_active).copied().collect();
        let held_rows: Vec<(f64, &[f64])> = solves.iter().map(|&(w, s)| (w, s.sol.rhs_lifted_held_abs())).filter(|(_, h)| !h.is_empty()).collect();
        if let Some(&(_, first_held)) = held_rows.first() {
            let ndofs = first_held.len();
            let carries_load = |s: &SolvedStudy| s.sol.report.rhs_abs_max.iter().any(|&v| v != 0.0);
            if held_rows.iter().any(|(_, h)| h.len() != ndofs)
                || solves.iter().any(|&(_, s)| carries_load(s) && (rhs_view(s, true).0.len() != ndofs || rhs_view(s, true).1.len() != ndofs))
            {
                return Err("cannot verify a moved support's rounding beside banded loads across mismatched or unavailable RHS vectors".into());
            }
            for i in 0..ndofs {
                let held_i = weighted(0.0, held_rows.iter().map(|&(w, h)| (w, h[i])));
                if held_i == 0.0 {
                    continue;
                }
                for &(w, s) in solves.iter().filter(|&&(_, s)| carries_load(s)) {
                    // A lifted row tags its loads (> 1) apart from the supports' term alone (1) and
                    // from rounding (0); an unlifted row is all load.
                    let (v, t, _) = rhs_view(s, true);
                    if v[i] == 0.0 || (!s.sol.rhs_lifted().is_empty() && t[i] <= 1) {
                        continue;
                    }
                    let share = mul_dir(w.abs(), v[i].abs(), false);
                    if ill_conditioned(held_i, share, n_sources, PER_SOLVE_TOL) {
                        return Err(format!("prescribed support motion RHS on a row ({} N) is too ill-conditioned for a {} N load share there", sig(held_i), sig(share),));
                    }
                }
            }
        }

        // 3. Cross-basis cancellation over f(p) = f_0 + sum_j p_j f_j across the band box p_j in [-|w_j|, |w_j|].
        let nonzero_rates: Vec<(f64, &SolvedStudy)> = rates_active.iter().copied().filter(|&(_, r)| r.sol.report.rhs_abs_max.iter().any(|&v| v > 0.0)).collect();
        let Some(&(_, first)) = moment_active.first().or_else(|| nonzero_rates.first()) else {
            return Ok(());
        };
        let any_nonzero = moment_active.iter().chain(&nonzero_rates).any(|&(_, s)| s.sol.report.rhs_abs_max.iter().any(|&v| v > 0.0));
        if !any_nonzero {
            return Ok(());
        }
        // A single region force load with stationary supports, no gravity, and a single moment
        // sums no distinct load sources in `ink-fem`; any zero-crossing across the band is a
        // genuine band spanning zero (expression rounding is already bounded by interval eval).
        // With multiple basis moments (`moment_active.len() >= 2`), an inactive axis can legitimately
        // reconstruct to 0 from basis moments while another axis carries the load, so we verify
        // global (all-DOF) conditioning rather than refusing an exact-zero reconstructed axis.
        let force_loads = !self.moved && self.gravity.is_none_or(|g| g == [0.0; 3]) && self.loads.iter().all(|l| l.pressure.is_none() && l.torque.is_none());
        let single_force_load = force_loads && self.loads.len() == 1;
        // Likewise for several force loads whose full 3D totals are one vector times a single scalar
        // in every solve (patches sharing `(+ 1N (* 100N p))`; with no pressure or torque, `applied`
        // is each load's own total): each solve's full nodal RHS is then that scalar times one
        // real load pattern, and the band only scales that single pattern.
        let one_pattern = || collinear(moment_active.iter().chain(&nonzero_rates).map(|&(_, s)| s.sol.report.applied.iter().flat_map(|(_, t)| *t).collect()));
        if force_loads && moment_active.len() <= 1 && (single_force_load || one_pattern()) {
            return Ok(());
        }

        let ndof = first.sol.physics.ndof();
        let ndofs = first.sol.rhs().len();
        let lifted_of = |s: &SolvedStudy| s.sol.report.rhs_lifted_abs_max.iter().any(|&v| v != 0.0) || !s.sol.rhs_lifted().is_empty();
        if ndofs == 0
            || moment_active.iter().chain(&nonzero_rates).any(|&(_, s)| {
                s.sol.rhs().len() != ndofs || s.sol.rhs_source().len() != ndofs || (lifted_of(s) && (s.sol.rhs_lifted().len() != ndofs || s.sol.rhs_lifted_source().len() != ndofs))
            })
        {
            return Err("cannot verify combined nodal RHS conditioning across mismatched or unavailable RHS vectors".into());
        }

        let f0_iv = |i: usize, lifted: bool| -> I {
            let mut acc = I::point(0.0);
            for &(w, s) in &moment_active {
                acc = add_o(acc, mul_o(I::point(w), I::point(rhs_view(s, lifted).0[i])));
            }
            acc
        };

        // The one rate with a term on DOF `i` (`Err` where several have one).
        let lone = |active_rates: &[(f64, &SolvedStudy)], i: usize, lifted: bool| -> Result<Option<(usize, f64)>, ()> {
            let mut only = None;
            for (j, &(_, r)) in active_rates.iter().enumerate() {
                let fj = rhs_view(r, lifted).0[i];
                if fj != 0.0 {
                    if only.is_some() {
                        return Err(());
                    }
                    only = Some((j, fj));
                }
            }
            Ok(only)
        };

        let check_box = |start: usize,
                         step: usize,
                         lifted: bool,
                         a0: f64,
                         a_band: f64,
                         active_rates: &[(f64, &SolvedStudy)],
                         rate_abs: &dyn Fn(&SolvedStudy) -> f64,
                         scope: &str|
         -> Result<(), String> {
            if !a_band.is_finite() {
                return Err("combined nodal RHS exceeds finite bounds across the load band".into());
            }
            if a_band == 0.0 || (a0 == 0.0 && active_rates.len() <= 1) {
                return Ok(());
            }
            let tau = mul_dir(mul_dir(n_sources as f64, a_band, true), CROSS_BAND_TOL, true);
            if !tau.is_finite() {
                return Err("combined nodal RHS conditioning threshold exceeds finite bounds".into());
            }
            let m = active_rates.len();
            let mut box_lo: Vec<f64> = active_rates.iter().map(|&(w, _)| -w.abs()).collect();
            let mut box_hi: Vec<f64> = active_rates.iter().map(|&(w, _)| w.abs()).collect();

            // Pass 1: prune feasible cancellation box |f_0[i] + sum_j p_j f_j[i]| <= tau using DOFs with <= 1 active rate.
            for i in (start..ndofs).step_by(step) {
                let f0 = f0_iv(i, lifted);
                match lone(active_rates, i, lifted) {
                    Err(()) => continue,
                    Ok(None) => {
                        if f0.lo > tau || f0.hi < -tau {
                            return Ok(());
                        }
                    }
                    Ok(Some((j, fj))) => {
                        let rhs_iv = I::new(add_dir(-tau, -f0.hi, false), add_dir(tau, -f0.lo, true));
                        let p_iv = div_o(rhs_iv, I::point(fj));
                        box_lo[j] = box_lo[j].max(p_iv.lo);
                        box_hi[j] = box_hi[j].min(p_iv.hi);
                        if box_lo[j] > box_hi[j] {
                            return Ok(());
                        }
                    }
                }
            }

            // Pass 2: check if any DOF in scope stays strictly outside [-tau, tau] across the remaining feasible box.
            for i in (start..ndofs).step_by(step) {
                let mut iv = f0_iv(i, lifted);
                for (j, &(_, r)) in active_rates.iter().enumerate() {
                    let fj = rhs_view(r, lifted).0[i];
                    if fj != 0.0 {
                        iv = add_o(iv, mul_o(I::new(box_lo[j], box_hi[j]), I::point(fj)));
                    }
                }
                if iv.lo > tau || iv.hi < -tau {
                    return Ok(());
                }
            }

            // Zero nominal with >= 2 nonzero rates that each have a private well-conditioned DOF in scope.
            if a0 == 0.0 && m >= 2 {
                let mut private_max = vec![0.0_f64; m];
                for i in (start..ndofs).step_by(step) {
                    if let Ok(Some((j, fj))) = lone(active_rates, i, lifted) {
                        private_max[j] = private_max[j].max(fj.abs());
                    }
                }
                let all_disjoint_ok =
                    active_rates.iter().enumerate().all(|(j, &(_, r))| !ill_conditioned(mul_dir(m as f64, rate_abs(r), true), private_max[j], n_sources, CROSS_BAND_TOL));
                if all_disjoint_ok {
                    return Ok(());
                }
            }

            Err(format!("combined nodal RHS{scope} across the load band (sum of terms {} N) can cancel below conditioning bounds ({} N)", sig(a_band), sig(tau),))
        };

        if single_force_load {
            let peak_abs = |s: &SolvedStudy| s.sol.report.rhs_abs_max.into_iter().fold(0.0_f64, f64::max);
            let a0 = weighted(0.0, moment_active.iter().map(|&(w, s)| (w, peak_abs(s))));
            let a_band = weighted(a0, nonzero_rates.iter().map(|&(w, r)| (w, peak_abs(r))));
            return check_box(0, 1, false, a0, a_band, &nonzero_rates, &peak_abs, "");
        }

        // With a moved support each solve is solved from `f - K * lift`: its coupling onto free DOFs
        // can cancel a load in another basis solve that the assembled RHS never sees.
        let lifted_views: &[bool] = if moment_active.iter().chain(&nonzero_rates).any(|&(_, s)| lifted_of(s)) { &[false, true] } else { &[false] };
        for &lifted in lifted_views {
            let view = if lifted { "lifted " } else { "" };
            // 3a. Per-axis cross-basis box check: an unrelated load on another axis cannot hide cancellation on `axis`.
            for axis in 0..ndof {
                let a0 = weighted(0.0, moment_active.iter().map(|&(w, s)| (w, rhs_view(s, lifted).2[axis])));
                let axis_rates: Vec<(f64, &SolvedStudy)> = nonzero_rates.iter().copied().filter(|&(_, r)| rhs_view(r, lifted).2[axis] > 0.0).collect();
                let a_band = weighted(a0, axis_rates.iter().map(|&(w, r)| (w, rhs_view(r, lifted).2[axis])));
                check_box(axis, ndof, lifted, a0, a_band, &axis_rates, &|r| rhs_view(r, lifted).2[axis], &format!("{} on axis {axis}", if lifted { " as lifted" } else { "" }))?;
            }

            // 3b. Per-DOF cross-basis cancellation on multi-source DOFs (both across nominal moments
            // and across nominal + banded rates): uncancelled peaks on extension patches of the same
            // axis cannot hide cancellation at an overlapping DOF.
            // The source a solve puts on DOF `i`: its tag, or any source for an untagged nonzero
            // term. A solved lifted RHS tags every term above its own rounding (the supports' too),
            // so there an untagged term is rounding alone, not a source.
            let source = |s: &SolvedStudy, i: usize| -> Option<u16> {
                let (v, t, _) = rhs_view(s, lifted);
                match t[i] {
                    0 if v[i] != 0.0 && (!lifted || s.sol.rhs_lifted().is_empty()) => Some(ink_fem::RHS_SOURCE_MULTI),
                    0 => None,
                    t => Some(t),
                }
            };
            for i in 0..ndofs {
                let mut tag = 0u16;
                let mut n_nom_touch = 0usize;
                for t in moment_active.iter().filter_map(|&(_, s)| source(s, i)) {
                    n_nom_touch += 1;
                    tag = ink_fem::merge_rhs_source(tag, t);
                }
                let nom_tag = tag;
                let mut n_rate_touch = 0usize;
                for t in nonzero_rates.iter().filter_map(|&(_, r)| source(r, i)) {
                    n_rate_touch += 1;
                    tag = ink_fem::merge_rhs_source(tag, t);
                }
                // Nominal multi-moment sum at DOF `i`: refuse when distinct moment terms cancel
                // below conditioning bounds. An exact zero proves cancellation only when every
                // moment carries the same single source there (one load that vanishes on this
                // axis at this moment): each distinct source was rounded over its own region
                // first, so their rounded terms can cancel exactly while their real sum does not.
                if n_nom_touch >= 2 {
                    let a_nom = weighted(0.0, moment_active.iter().map(|&(w, s)| (w, rhs_view(s, lifted).0[i].abs())));
                    if !a_nom.is_finite() {
                        return Err("combined nodal RHS exceeds finite bounds across the load band".into());
                    }
                    if a_nom > 0.0 {
                        let f0 = f0_iv(i, lifted);
                        if !(f0.lo == 0.0 && f0.hi == 0.0) || nom_tag == ink_fem::RHS_SOURCE_MULTI {
                            let tau_nom = mul_dir(mul_dir(n_sources as f64, a_nom, true), CROSS_BAND_TOL, true);
                            if !tau_nom.is_finite() {
                                return Err("combined nodal RHS conditioning threshold exceeds finite bounds".into());
                            }
                            if !(f0.lo > tau_nom || f0.hi < -tau_nom) {
                                return Err(format!(
                                    "combined {view}nodal RHS across the load band (sum of terms {} N) can cancel below conditioning bounds ({} N)",
                                    sig(a_nom),
                                    sig(tau_nom),
                                ));
                            }
                        }
                    }
                }
                // One basis solve alone has nothing to cancel against: its own sources were checked per solve.
                if n_rate_touch == 0 || n_nom_touch + n_rate_touch < 2 || tag != ink_fem::RHS_SOURCE_MULTI {
                    continue;
                }
                let a_i = weighted(0.0, moment_active.iter().chain(&nonzero_rates).map(|&(w, s)| (w, rhs_view(s, lifted).0[i].abs())));
                if !a_i.is_finite() {
                    return Err("combined nodal RHS exceeds finite bounds across the load band".into());
                }
                if a_i == 0.0 {
                    continue;
                }
                let tau_i = mul_dir(mul_dir(n_sources as f64, a_i, true), CROSS_BAND_TOL, true);
                if !tau_i.is_finite() {
                    return Err("combined nodal RHS conditioning threshold exceeds finite bounds".into());
                }
                let mut iv = f0_iv(i, lifted);
                for &(w, r) in &nonzero_rates {
                    let fj = rhs_view(r, lifted).0[i];
                    if fj != 0.0 {
                        iv = add_o(iv, mul_o(I::new(-w.abs(), w.abs()), I::point(fj)));
                    }
                }
                if !(iv.lo > tau_i || iv.hi < -tau_i) {
                    return Err(format!("combined {view}nodal RHS across the load band (sum of terms {} N) can cancel below conditioning bounds ({} N)", sig(a_i), sig(tau_i),));
                }
            }
        }

        Ok(())
    }
}

/// The RHS, source tags and per-axis term sums a solve's conditioning reads: as assembled, or
/// as solved with its moved supports lifted (`f - K * lift`). Either is the RHS on every row
/// PCG solves, so a solve with no moved support reads its assembled RHS in the lifted view too.
fn rhs_view(s: &SolvedStudy, lifted: bool) -> (&[f64], &[u16], [f64; 3]) {
    if lifted && !s.sol.rhs_lifted().is_empty() {
        (s.sol.rhs_lifted(), s.sol.rhs_lifted_source(), s.sol.report.rhs_lifted_abs_max)
    } else {
        (s.sol.rhs(), s.sol.rhs_source(), s.sol.report.rhs_abs_max)
    }
}

/// Whether every vector is one real vector times a number (exactly, with no rounding).
fn collinear(vectors: impl Iterator<Item = Vec<f64>>) -> bool {
    // `a * b == c * d` exactly: the product and its exact rounding error agree. Below 2^-960
    // the error can underflow, so such a product proves nothing.
    let same_product = |a: f64, b: f64, c: f64, d: f64| {
        let (zero_ab, zero_cd) = (a == 0.0 || b == 0.0, c == 0.0 || d == 0.0);
        if zero_ab || zero_cd {
            return zero_ab && zero_cd;
        }
        let (p, q) = (a * b, c * d);
        let tiny = 2f64.powi(-960);
        p.is_finite() && q.is_finite() && p.abs() >= tiny && q.abs() >= tiny && p == q && a.mul_add(b, -p) == c.mul_add(d, -q)
    };
    let mut reference: Option<(Vec<f64>, usize)> = None;
    for v in vectors {
        if v.iter().any(|x| !x.is_finite()) {
            return false;
        }
        let Some((r, k)) = &reference else {
            if let Some(k) = v.iter().position(|&x| x != 0.0) {
                reference = Some((v, k));
            }
            continue;
        };
        // With r[k] != 0, v is (v[k] / r[k]) r exactly when v[i] r[k] == v[k] r[i] for every i.
        if v.len() != r.len() || !(0..v.len()).all(|i| same_product(v[i], r[*k], v[*k], r[i])) {
            return false;
        }
    }
    true
}

/// `start` plus each `|w| v`, rounded up.
fn weighted(start: f64, terms: impl Iterator<Item = (f64, f64)>) -> f64 {
    terms.fold(start, |sum, (w, v)| add_dir(sum, mul_dir(w.abs(), v, true), true))
}
