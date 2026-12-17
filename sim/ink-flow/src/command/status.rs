//! A running flow's progress: when it stops, and what it says meanwhile.

use super::*;

/// Why a flow stops with `left` seconds to the call's time limit once its
/// queued steps are done, its steps taking `per_step` seconds (None: not yet
/// known): its next check would end past the limit less what its answer
/// takes (Progress::answer_seconds), or there is no time left. None: it goes
/// on.
pub(super) fn deadline_stop(p: &Progress, left: f64, per_step: Option<f64>, of: &str) -> Option<String> {
    let left = left - p.answer_seconds;
    let trend = steady_by(p).zip(per_step).map(|((at, why), ps)| (at, why, ps * at.saturating_sub(p.steps) as f64));
    match per_step.map(|t| (t, t * p.next_check.saturating_sub(p.steps) as f64)) {
        Some((ps, t)) if t > left => Some(format!(
            "at step {}: its next check, at step {}, would end past {of} (in about {:.0} s at {:.3} s per 1000 steps; {:.0} s left)",
            p.steps,
            p.next_check,
            t,
            1e3 * ps,
            left.max(0.0)
        )),
        _ if left <= 0.0 => Some(format!("at step {}: {of}", p.steps)),
        _ => match trend {
            Some((at, why, t)) if t > left => Some(format!(
                "at step {}: its checks' trend makes it steady near step {at}, past {of} (in about {t:.0} s at {:.3} s per 1000 steps; {:.0} s left). {why}",
                p.steps,
                1e3 * per_step.unwrap_or(0.0),
                left.max(0.0)
            )),
            _ => None,
        },
    }
}

/// Checks a trend is read from: the last this many changes, each below the
/// one before.
const TREND: usize = 5;

/// Where a flow's checks make it steady, and how that was read: an
/// estimate, from its last `TREND` checks' changes (`Progress::history`)
/// where each fell below the one before, their logarithm's least-squares
/// line carried on to `tol`, at the check after. None where they do not
/// all fall (a flow settling to a level, or noise: it may yet settle, or be
/// averaged), or with fewer checks.
pub(super) fn steady_by(p: &Progress) -> Option<(usize, String)> {
    let h = p.history.get(p.history.len().checked_sub(TREND)?..)?;
    if h.windows(2).any(|w| w[1].1 >= w[0].1) || h.iter().any(|c| c.1 <= 0.0) || h[TREND - 1].1 <= p.tol {
        return None;
    }
    let m = TREND as f64;
    let (sx, sy) = h.iter().fold((0.0, 0.0), |(a, b), c| (a + c.0 as f64, b + c.1.ln()));
    let (mx, my) = (sx / m, sy / m);
    let slope = h.iter().map(|c| (c.0 as f64 - mx) * (c.1.ln() - my)).sum::<f64>() / h.iter().map(|c| (c.0 as f64 - mx).powi(2)).sum::<f64>();
    if slope >= 0.0 {
        return None;
    }
    let at = mx + (p.tol.ln() - my) / slope;
    let interval = p.interval.max(1);
    let at = (at.max(0.0) as usize).div_ceil(interval) * interval;
    Some((
        at,
        format!(
            "(An estimate: its last {TREND} checks' changes fell from {:.2e} to {:.2e}, by {:.2} a check, carried on to {:e}.)",
            h[0].1,
            h[TREND - 1].1,
            (slope * interval as f64).exp(),
            p.tol
        ),
    ))
}

/// Each check's step and relative change, as `ink flow` gives them.
pub(super) fn history(h: &[(usize, f64)]) -> J {
    h.iter().map(|&(k, c)| json!([k, n(c)])).collect()
}

/// Where a running flow is, in words (`cmd_flow`'s progress), at
/// `per_step` seconds a step (None: not yet known).
pub(super) fn flow_status(p: &Progress, per_step: Option<f64>) -> String {
    let [x, y, z] = p.dims;
    let Some(l) = p.lattice else {
        return format!("classifying the geometry of its {x} x {y} x {z} lattice ({} cells of {} mm)", x * y * z, p.h);
    };
    let on = format!("stepping its {x} x {y} x {z} lattice ({} fluid cells, dt {:.3e} s) on {}", p.fluid_cells, l.dt, p.adapter);
    if p.steps == 0 {
        return format!("{on}, a check every {} steps", p.interval);
    }
    let last = match p.history.last() {
        Some(&(_, c)) => format!("its last check changed by {c:.2e} (steady under {:e})", p.tol),
        None => "no check yet".into(),
    };
    match per_step {
        Some(t) => format!(
            "{on}: step {}, {:.3} s per 1000 steps; {last}; the next at step {} in about {:.0} s{}",
            p.steps,
            1e3 * t,
            p.next_check,
            t * p.next_check.saturating_sub(p.steps) as f64,
            steady_by(p).map_or(String::new(), |(at, why)| format!("; steady near step {at} by its checks' trend, in about {:.0} s {why}", t * at.saturating_sub(p.steps) as f64))
        ),
        None => format!("{on}: step {}; {last}; the next at step {}", p.steps, p.next_check),
    }
}

/// A running flow's answer so far: its lattice, steps and checks, keyed as
/// `ink flow` answers.
pub(super) fn flow_so_far(name: &str, p: &Progress) -> J {
    let lattice = p.lattice.map(|l| json!({"dx_mm": n(l.dx), "dt_s": n(l.dt), "tau": n(l.tau), "u_lb": n(l.u_lb), "retimes": p.retimes}));
    json!({"flow": name, "res": n(p.res), "grid": {"cells": p.dims.iter().product::<usize>(), "fluid_cells": p.lattice.map(|_| p.fluid_cells), "dims": p.dims},
           "solver": {"adapter": p.adapter, "lattice": lattice, "steps": p.steps, "check_interval_steps": p.interval, "converged": false,
                      "steady_under": n(p.tol), "change_history": history(p.history), "seconds": {"setup": n(p.setup_seconds), "stepping": n(p.seconds)}}})
}

/// A time average's spread: its 95% half-width (null where the window is
/// too short to tell) and the rms of its fluctuation, each key ending in its
/// mean's unit (`unit`: a units::Unit's suffix, `n`, `mpa`, `mm3_s`).
pub(super) fn spread_json(s: Option<Spread>, unit: &str) -> J {
    match s {
        Some(s) => json!({format!("half_width_95_{unit}"): n(s.half_width), format!("rms_{unit}"): n(s.rms)}),
        None => J::Null,
    }
}
