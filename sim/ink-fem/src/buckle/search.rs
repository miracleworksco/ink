//! The eigensolver's search for the lowest factor, and the preconditioner-independent check of its low end.

use super::{BUCKLING_BLOCK, BUCKLING_ITER, BUCKLING_NU_FLOOR, BUCKLING_SEARCH, BUCKLING_TOL, LIFT_MOST, PROBE_DEVIATION, STABLE_ITER, STABLE_SHARE, STABLE_TO};
use crate::eigen::{Precondition, Products, dense_sym_eigen, lobpcg_extra, uniform};
use crate::numerics::{DOTS, PAR_DOFS, dot, dots, each_pair, sub_scaled_norm2};
use crate::{GRAIN, MAX_ITER};
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn probe(n: usize) -> Vec<f64> {
    uniform(0x9E37_79B9_7F4A_7C15, n)
}

/// Positive definiteness of `a` by preconditioned CG on a x = probe: non-positive curvature proves a buckle whatever `t`;
/// converging below tolerance detects unstable directions with non-negligible projection onto `probe` (finite-tolerance caveat).
/// Ends unanswered (None) at a step where `given_up` holds: the run is no longer wanted.
pub(super) fn stable_at_in(
    n: usize,
    a: &mut dyn FnMut(&[f64], &mut [f64]),
    t: &mut dyn FnMut(&[f64], &mut [f64]),
    own: &dyn Fn(&mut Vec<f64>),
    given_up: &dyn Fn() -> bool,
) -> Option<Result<(), ()>> {
    if given_up() || ink_kernel::stop::reached() {
        return None;
    }
    let mut b = probe(n);
    own(&mut b);
    let mut r = b;
    let mut now = dot(&r, &r).sqrt();
    let mut z = vec![0.0; n];
    t(&r, &mut z);
    let mut p = z.clone();
    let mut ap = vec![0.0; n];
    let mut rz = dot(&r, &z);
    if !(rz > 0.0 && rz.is_finite()) {
        return None;
    }
    let (mut since, mut then) = (0usize, f64::INFINITY);
    for _ in 0..MAX_ITER {
        if given_up() || ink_kernel::stop::reached() {
            return None;
        }
        if since >= STABLE_ITER {
            if now > 0.5 * then {
                return None;
            }
            (since, then) = (0, now);
        }
        since += 1;
        a(&p, &mut ap);
        let pap = dot(&p, &ap);
        if !pap.is_finite() {
            return None;
        }
        if pap <= 0.0 {
            return Some(Err(()));
        }
        let alpha = rz / pap;
        now = sub_scaled_norm2(&mut r, alpha, &ap).sqrt();
        if now <= STABLE_SHARE * PROBE_DEVIATION {
            return Some(Ok(()));
        }
        t(&r, &mut z);
        let rz_new = dot(&r, &z);
        if !(rz_new > 0.0 && rz_new.is_finite()) {
            return None;
        }
        let beta = rz_new / rz;
        rz = rz_new;
        each_pair(&mut p, &z, |p, z| *p = z + beta * *p);
    }
    None
}

/// Balanced deflation SPD preconditioner `T_bal = P T P^T + V H^-1 V^T` with `H = V^T A V` and
/// `P = I - V H^-1 V^T A`. Exact for every vector in `span(V)` (eigenvalue 1) with zero spillover
/// from inexact Ritz residuals. Returns `Err(())` if `H` has negative curvature along a verified
/// direction in `span(V)` (a proven buckle).
pub(super) fn deflated_in<'a>(
    a: &mut dyn FnMut(&[f64], &mut [f64]),
    t: &'a mut dyn FnMut(&[f64], &mut [f64]),
    pairs: &'a [(f64, Vec<f64>)],
    x: f64,
) -> Result<Box<dyn FnMut(&[f64], &mut [f64]) + 'a>, ()> {
    let n = pairs.first().map_or(0, |p| p.1.len());
    let mut vs: Vec<&[f64]> = Vec::new();
    let mut ws: Vec<Vec<f64>> = Vec::new();
    for (nu, v) in pairs {
        let mut w = vec![0.0; n];
        a(v, &mut w);
        let curv = dot(v, &w);
        if !curv.is_finite() {
            continue;
        }
        if curv < 0.0 {
            return Err(());
        }
        // Deflate every softened direction (including modes whose true curvature is smaller than 0.85).
        if 1.0 + x * nu < 0.85 || curv < 0.85 {
            vs.push(v.as_slice());
            ws.push(w);
        }
    }
    let m = vs.len();
    if m == 0 {
        return Ok(Box::new(move |r: &[f64], z: &mut [f64]| t(r, z)));
    }
    // Form symmetric H = V^T A V and check SPD via dense Cholesky (dropping near-dependent directions).
    let mut h_raw = vec![0.0; m * m];
    for i in 0..m {
        for j in i..m {
            let v = 0.5 * (dot(vs[i], &ws[j]) + dot(vs[j], &ws[i]));
            h_raw[i * m + j] = v;
            h_raw[j * m + i] = v;
        }
    }
    let (ev, evec) = dense_sym_eigen(&h_raw, m);
    let top = ev.iter().copied().fold(0.0_f64, f64::max);
    // If H has a strictly negative eigenvalue, verify that direction explicitly under A.
    if let Some(&min_ev) = ev.first()
        && min_ev < 0.0
    {
        let mut dir = vec![0.0; n];
        for i in 0..m {
            let ci = evec[i * m];
            for (d, &vi) in dir.iter_mut().zip(vs[i]) {
                *d += ci * vi;
            }
        }
        let mut ad = vec![0.0; n];
        a(&dir, &mut ad);
        let curv = dot(&dir, &ad);
        if curv.is_finite() && curv < 0.0 {
            return Err(());
        }
    }
    // Build well-conditioned eigen-inverse H_inv = sum_{ev_k > floor} (1/ev_k) q_k q_k^T (SPD on kept subspace).
    // Even simpler: transform V_kept = V * Q_kept * diag(1/sqrt(ev_k)) so H_kept = I!
    let floor = (top / LIFT_MOST).max(1e-12 * top).max(1e-300);
    let keep: Vec<usize> = (0..m).filter(|&k| ev[k].is_finite() && ev[k] > floor).collect();
    if keep.is_empty() {
        return Ok(Box::new(move |r: &[f64], z: &mut [f64]| t(r, z)));
    }
    // Orthonormalize in A-inner product: V_a[k] = sum_i (evec[i,k] / sqrt(ev[k])) V[i], W_a[k] = A V_a[k].
    // Then V_a^T W_a = I_r, so H^-1 = I_r! Zero Cholesky solves per CG iteration!
    let mut va: Vec<Vec<f64>> = Vec::with_capacity(keep.len());
    let mut wa: Vec<Vec<f64>> = Vec::with_capacity(keep.len());
    for &k in &keep {
        let inv_s = 1.0 / ev[k].sqrt();
        let mut vk = vec![0.0; n];
        let mut wk = vec![0.0; n];
        for i in 0..m {
            let c = evec[i * m + k] * inv_s;
            if c == 0.0 {
                continue;
            }
            for ((dst_v, &src_v), (dst_w, &src_w)) in vk.iter_mut().zip(vs[i]).zip(wk.iter_mut().zip(&ws[i])) {
                *dst_v += c * src_v;
                *dst_w += c * src_w;
            }
        }
        va.push(vk);
        wa.push(wk);
    }
    let mut r_tilde = vec![0.0; n];
    let mut alpha = vec![0.0; va.len()];
    let mut beta = vec![0.0; va.len()];
    Ok(Box::new(move |r: &[f64], z: &mut [f64]| {
        for (chunk_i, chunk) in va.chunks(DOTS).enumerate() {
            let refs: Vec<&[f64]> = chunk.iter().map(|v| v.as_slice()).collect();
            let ds = dots(&refs, r);
            alpha[chunk_i * DOTS..chunk_i * DOTS + ds.len()].copy_from_slice(&ds);
        }
        if n >= PAR_DOFS {
            r_tilde.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, rc)| {
                let lo = ci * GRAIN;
                let len = rc.len();
                rc.copy_from_slice(&r[lo..lo + len]);
                for (k, wk) in wa.iter().enumerate() {
                    let ak = alpha[k];
                    let wc = &wk[lo..lo + len];
                    for j in 0..len {
                        rc[j] -= ak * wc[j];
                    }
                }
            });
        } else {
            r_tilde.copy_from_slice(r);
            for (k, wk) in wa.iter().enumerate() {
                let ak = alpha[k];
                for (rt, &w) in r_tilde.iter_mut().zip(wk) {
                    *rt -= ak * w;
                }
            }
        }
        t(&r_tilde, z);
        for (chunk_i, chunk) in wa.chunks(DOTS).enumerate() {
            let refs: Vec<&[f64]> = chunk.iter().map(|w| w.as_slice()).collect();
            let ds = dots(&refs, z);
            beta[chunk_i * DOTS..chunk_i * DOTS + ds.len()].copy_from_slice(&ds);
        }
        if n >= PAR_DOFS {
            z.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, zc)| {
                let lo = ci * GRAIN;
                let len = zc.len();
                for (k, vk) in va.iter().enumerate() {
                    let c = alpha[k] - beta[k];
                    let vc = &vk[lo..lo + len];
                    for j in 0..len {
                        zc[j] += c * vc[j];
                    }
                }
            });
        } else {
            for (k, vk) in va.iter().enumerate() {
                let c = alpha[k] - beta[k];
                for (z, &v) in z.iter_mut().zip(vk) {
                    *z += c * v;
                }
            }
        }
    }))
}

/// The low end the search's Rayleigh quotient `nu0` and residual `delta` give, before it is checked.
pub(super) fn low_end(nu0: f64, delta: f64) -> f64 {
    // The Rayleigh quotient bounds the lowest nu from above; the residual bounds it below.
    // Floor a finite residual at BUCKLING_TOL * (-nu0) when a buckle is found so `low` reflects
    // the O(tol^2) Rayleigh quotient across grids instead of linear O(tol) stopping-step jitter.
    let bound = if nu0 < 0.0 && delta.is_finite() { delta.max(BUCKLING_TOL * -nu0) } else { delta };
    if bound > nu0 { 1.0 / (bound - nu0) } else { f64::INFINITY }
}

/// The low end checked, the factor, the checks made and why there is no answer. `unresolved`: why the search ended short of
/// its tolerance (two modes nearly alike, as a square bar's, part slowly). Its quotient is over the lowest factor all
/// the same, and the check needs nothing of it: a part shown stable at `STABLE_TO` times its loads has its answer.
pub(super) fn finish_search(
    nu0: f64,
    delta: f64,
    failure: Option<String>,
    unresolved: Option<String>,
    mut stable: impl FnMut(f64) -> Option<Result<(), ()>>,
) -> (f64, f64, usize, Option<String>) {
    let mut low = low_end(nu0, delta);
    let mut factor = if nu0 >= 0.0 { f64::INFINITY } else { -1.0 / nu0 };
    if failure.is_none() && unresolved.is_some() {
        return if stable(STABLE_TO) == Some(Ok(())) { (STABLE_TO, factor, 1, None) } else { (low, factor, 1, unresolved) };
    }
    let (mut checks, mut unchecked) = (0, false);
    if failure.is_none() {
        let (checked, met, made) = checked_low(low, stable);
        (factor, checks, unchecked) = (factor.min(met), made, checked.is_none());
        low = checked.unwrap_or(low);
    }
    let failure = failure.or_else(|| unchecked.then(|| "the check of the buckling factor's low end did not converge".to_string()));
    (low, factor, checks, failure)
}

pub(super) fn checked_low(low: f64, mut stable: impl FnMut(f64) -> Option<Result<(), ()>>) -> (Option<f64>, f64, usize) {
    let (mut x, mut met) = (low.min(STABLE_TO), f64::INFINITY);
    for checks in 1..=10 {
        match stable(x) {
            Some(Ok(())) => return (Some(x), met, checks),
            Some(Err(())) => met = x,
            None => return (None, met, checks),
        }
        x *= 0.5;
    }
    (Some(0.0), met, 10)
}

/// A non-negative nu never ends the search before `BUCKLING_SEARCH` steps: early on it is the start, not the loads.
pub(super) fn unresolved(nu: f64, d: f64, steps: usize) -> f64 {
    if !d.is_finite() {
        return f64::NAN;
    }
    let resolved = if nu < 0.0 { d / (BUCKLING_TOL * -nu) } else { f64::INFINITY };
    if steps >= BUCKLING_SEARCH { resolved.min((d - nu) / BUCKLING_NU_FLOOR) } else { resolved }
}

/// Non-finite is NaN, never 0 (which would take the mode as exact).
pub(super) fn distance(r: &[f64], w: &[f64]) -> f64 {
    let v = dot(r, w);
    if v.is_finite() { v.max(0.0).sqrt() } else { f64::NAN }
}

/// `under` is set at a step whose Rayleigh quotient is under `-1 / STABLE_TO`: an upper bound on the lowest nu,
/// so the factor, and the low end checked, are under `STABLE_TO` from then on.
pub(super) fn search_in(
    n: usize,
    products: &mut Products<'_>,
    cycle: &mut Precondition<'_>,
    start_weights: Option<&[f64]>,
    warm_start: &[Vec<f64>],
    under: &AtomicBool,
) -> (Vec<f64>, Vec<Vec<f64>>, Vec<(f64, Vec<f64>)>, usize, bool) {
    let steps = std::cell::Cell::new(0usize);
    let error = |nu: f64, r: &[f64], w: &[f64], _: &[f64]| {
        if nu < -1.0 / STABLE_TO {
            under.store(true, Ordering::Relaxed);
        }
        steps.set(steps.get() + 1);
        unresolved(nu, distance(r, w), steps.get())
    };
    lobpcg_extra(n, products, cycle, (BUCKLING_BLOCK, 1), &error, BUCKLING_ITER, &[], start_weights, warm_start, true)
}

#[cfg(test)]
pub(super) fn stable_at(n: usize, a: &dyn Fn(&[f64]) -> Vec<f64>, t: &dyn Fn(&[f64]) -> Vec<f64>, own: &dyn Fn(&mut Vec<f64>)) -> Option<Result<(), ()>> {
    stable_at_in(n, &mut |v, out| out.copy_from_slice(&a(v)), &mut |r, z| z.copy_from_slice(&t(r)), own, &|| false)
}

#[cfg(test)]
pub(super) fn lifted<'a>(a: &dyn Fn(&[f64]) -> Vec<f64>, t: &'a dyn Fn(&[f64]) -> Vec<f64>, pairs: &'a [(f64, Vec<f64>)], x: f64) -> Result<impl Fn(&[f64]) -> Vec<f64> + 'a, ()> {
    let mut lift: Vec<(f64, &[f64])> = Vec::new();
    for (nu, v) in pairs {
        let curvature = dot(v, &a(v));
        if !curvature.is_finite() {
            continue;
        }
        if curvature < 0.0 {
            return Err(());
        }
        let c = 1.0 / (1.0 + x * nu) - 1.0;
        if c > 0.0 {
            lift.push((c.min(LIFT_MOST), v.as_slice()));
        }
    }
    Ok(move |r: &[f64]| {
        let mut z = t(r);
        for &(c, v) in &lift {
            let k = c * dot(v, r);
            for (z, &v) in z.iter_mut().zip(v) {
                *z += k * v;
            }
        }
        z
    })
}

#[cfg(test)]
pub(super) fn search(
    n: usize,
    kg: &dyn Fn(&[f64]) -> Vec<f64>,
    stiffness: &dyn Fn(&[f64]) -> Vec<f64>,
    cycle: &dyn Fn(&[Vec<f64>]) -> Vec<Vec<f64>>,
    start_weights: Option<&[f64]>,
) -> (Vec<f64>, Vec<Vec<f64>>, usize, bool) {
    let under = AtomicBool::new(false);
    let (nu, vecs, _, it, ok) =
        search_in(n, &mut |vs, _| (vs.iter().map(|v| kg(v)).collect(), vs.iter().map(|v| stiffness(v)).collect()), &mut |r, _| cycle(r), start_weights, &[], &under);
    (nu, vecs, it, ok)
}
