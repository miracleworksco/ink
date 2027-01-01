//! Linear buckling: the lowest lambda of K phi = -lambda K_G phi by LOBPCG on the solver's multigrid,
//! its low end verified by a preconditioner-independent CG positive-definiteness check.

mod geometric;
mod search;
#[cfg(test)]
mod tests;

use crate::Physics;
use crate::cells::MIN_FRACTION;
use crate::eigen::{spare_of, unit_peak};
use crate::element::{b_matrix, combine, d_matrix, element_basis, full_moments, laminate_mean, laminate_strains, signs};
use crate::multigrid::Multigrid;
use crate::numerics::{dot, each_pair};
use crate::report::Buckle;
use crate::system::System;
use geometric::{CoarsestKg, GeometricOp, geometric, gradient_basis};
use ink_core::V3;
use rayon::prelude::*;
#[cfg(test)]
use search::{checked_low, lifted, search, stable_at, unresolved};
use search::{deflated_in, distance, finish_search, low_end, probe, search_in, stable_at_in};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Caps a lift so t's own part of a step stays above rounding (at 1e16 the steps see only the mode).
const LIFT_MOST: f64 = 1e6;
const STABLE_TO: f64 = 100.0;
/// 1 / sqrt(12): the deviation of U(-1/2, 1/2), and of `probe`'s part along any unit direction.
const PROBE_DEVIATION: f64 = 0.288_675_134_594_812_9;
/// `probe` holds under this share of its deviation along a fixed direction with probability <= 0.82 x share.
const STABLE_SHARE: f64 = 1e-6;
const STABLE_ITER: usize = 500;

const BUCKLING_BLOCK: usize = 2;
/// The residual's K^-1 norm bounds nu's distance from an eigenvalue, so the factor is resolved to this share.
const BUCKLING_TOL: f64 = 1e-2;
const BUCKLING_NU_FLOOR: f64 = 1e-3;
const BUCKLING_SEARCH: usize = 20;
const BUCKLING_ITER: usize = 300;
/// A free turn's geometric force under this share of an arbitrary motion's is none (solve noise reads <= 1.7e-6).
const NO_PRESTRESS: f64 = 1e-5;

/// Floor on uncompressed cells' share of the start weights so unloaded coupled parts (e.g. an
/// end plate riding a compressed spring) still participate in the initial force field.
const START_UNCOMPRESSED_FLOOR: f64 = 1e-2;
/// Minimum weight on any active (non-hanging) node so a real lightly-compressed cut-cell mode
/// is never zeroed out, while `1e-6..1e-9` stiffness sliver nodes stay crushed (`w^2 / k <= 1e-3..1e-6`).
const START_WEIGHT_FLOOR: f64 = 1e-6;

/// Lumped nodal material volume integral `integral N_i dV` from a cell's 27 monomial moments.
/// Non-finite inputs or overflowing scales clamp to 0; valid outputs lie in `[0, (size / 2)^3]`.
fn nodal_volume(m: &[f64; 27], size: f64) -> [f64; 8] {
    if !(size > 0.0 && size.is_finite()) {
        return [0.0; 8];
    }
    let full = (size * 0.5).powi(3);
    let scale = full / 8.0;
    if !(scale > 0.0 && scale.is_finite()) {
        return [0.0; 8];
    }
    std::array::from_fn(|i| {
        let s = signs(i);
        let v = m[0] + s[0] * m[1] + s[1] * m[3] + s[2] * m[9] + s[0] * s[1] * m[4] + s[0] * s[2] * m[10] + s[1] * s[2] * m[12] + s[0] * s[1] * s[2] * m[13];
        let nv = v * scale;
        if nv.is_finite() { nv.clamp(0.0, full) } else { 0.0 }
    })
}

/// Nodal material occupancy fraction weighted by compressive elastic strain, folded onto active
/// dofs. Returns `None` on full-cell conforming meshes (no cut cells or hanging nodes, so no
/// nearly-empty sliver nodes exist), or if inputs are non-finite / malformed. On cut-cell meshes,
/// air-side sliver nodes carry O(eps^2) weight (floored at `START_WEIGHT_FLOOR` on active nodes so
/// real lightly-compressed modes are never zeroed out) instead of O(1), preventing them from
/// dominating `K^-1 f`.
fn start_weights(sys: &System, comp_strain: &[f64], h: f64) -> Option<Vec<f64>> {
    if sys.cells.iter().all(|c| c.material.is_none()) && sys.hang_of.is_empty() {
        return None;
    }
    if !h.is_finite() || h <= 0.0 || !sys.ndofs.is_multiple_of(3) || comp_strain.len() != sys.cells.len() {
        return None;
    }
    // Any non-finite strain drops the strain multiplier and falls back to occupancy-only weights.
    let peak = if comp_strain.iter().all(|v| v.is_finite()) { comp_strain.iter().copied().fold(0.0_f64, f64::max) } else { f64::NAN };
    let has_peak = peak > 0.0 && peak.is_finite();
    let nn = sys.ndofs / 3;
    let (mut num, mut den) = (vec![0.0; nn], vec![0.0; nn]);
    for (c, &cs) in sys.cells.iter().zip(comp_strain) {
        // Use h-independent relative cell size `2^-level` so extreme `h` cannot overflow or
        // underflow `(size / 2)^3` (the common `h^3` factor cancels in `num / den`).
        let rel_size = 0.5_f64.powi(i32::from(c.level));
        let full_v = (rel_size * 0.5).powi(3);
        if !(full_v > 0.0 && full_v.is_finite()) {
            return None;
        }
        let nv = match c.material.as_deref() {
            Some(m) => {
                const MOMENTS: [usize; 8] = [0, 1, 3, 4, 9, 10, 12, 13];
                if MOMENTS.iter().any(|&k| !m[k].is_finite()) {
                    return None;
                }
                nodal_volume(m, rel_size)
            }
            None => [full_v; 8],
        };
        let mult = if has_peak { (cs / peak).clamp(0.0, 1.0) + START_UNCOMPRESSED_FLOOR } else { 1.0 };
        for i in 0..8 {
            let n = c.nodes[i] as usize;
            if n >= nn {
                return None;
            }
            num[n] += nv[i] * mult;
            den[n] += full_v;
        }
    }
    sys.fold(&mut num, 1);
    sys.fold(&mut den, 1);
    let max_weight = 1.0 + START_UNCOMPRESSED_FLOOR;
    let mut w = vec![0.0; sys.ndofs];
    for n in 0..nn {
        if !num[n].is_finite() || !den[n].is_finite() {
            return None;
        }
        let v = if den[n] > 0.0 {
            let ratio = num[n] / den[n];
            if !ratio.is_finite() {
                return None;
            }
            ratio.clamp(START_WEIGHT_FLOOR, max_weight)
        } else {
            0.0
        };
        w[n * 3] = v;
        w[n * 3 + 1] = v;
        w[n * 3 + 2] = v;
    }
    w.iter().any(|&v| v > 0.0).then_some(w)
}

pub(crate) type HeldGeometry = ([f64; 27], [[f64; 27]; 3], [bool; 3]);

pub(crate) struct BucklePrestress {
    stress: Vec<[f64; 6]>,
    g_op: GeometricOp,
    h: f64,
}

impl BucklePrestress {
    pub(crate) fn build(sys: &System, u: &[f64], cell_field: &[[f64; 6]], held: &[Option<Box<HeldGeometry>>], h: f64) -> Self {
        let basis = element_basis(Physics::Elastic { nu: 0.3 });
        let stress: Vec<[f64; 6]> = sys
            .cells
            .par_iter()
            .zip(cell_field)
            .zip(held)
            .map(|((c, &centre), held)| {
                let m = match held.as_deref() {
                    Some((f, _, _)) if f[0] > 0.0 => f,
                    Some((_, _, axes)) if axes.iter().all(|a| *a) => return [0.0; 6],
                    _ => match c.material.as_deref() {
                        Some(m) => m,
                        None => return centre,
                    },
                };
                let size = h / f64::from(1u32 << c.level);
                let raw = [m[1] / m[0].max(1e-300), m[3] / m[0].max(1e-300), m[9] / m[0].max(1e-300)];
                let xi: V3 = raw.map(|v| v.clamp(-1.0, 1.0));
                let ue: [f64; 24] = std::array::from_fn(|j| u[c.nodes[j / 3] as usize * 3 + j % 3]);
                if let Some(lam) = &c.lam {
                    return laminate_strains(lam, m, &ue, &[xi], size).map_or(centre, |e| laminate_mean(lam, true, &e[0]).map(|v| v * c.mult));
                }
                // At the unclamped material centroid `xi_c`, Wilson's Taylor-corrected incompatible
                // mode strain `B_a(xi_c) - mean(B_a)` vanishes identically, so `B_u(xi_c) * u` is exact
                // without assembling the 33x33 extended matrix or solving the 9x9 mode system.
                let unclamped = raw.iter().zip(xi).all(|(&r, c)| r == c) && m[0] > 0.0;
                if unclamped || m[0] < 8.0 * MIN_FRACTION {
                    let b = b_matrix(xi);
                    let inv = 2.0 / size;
                    let e: [f64; 6] = std::array::from_fn(|r| (0..24).map(|j| b[r][j] * ue[j]).sum::<f64>() * inv);
                    let d = d_matrix(c.nu);
                    return std::array::from_fn(|r| c.coef * c.mult * (0..6).map(|q| d[r][q] * e[q]).sum::<f64>());
                }
                match basis.strains(c.nu, m, &ue, &[xi], size) {
                    Some(e) => {
                        let d = d_matrix(c.nu);
                        std::array::from_fn(|r| c.coef * c.mult * (0..6).map(|q| d[r][q] * e[0][q]).sum::<f64>())
                    }
                    None => centre,
                }
            })
            .collect();
        let grads = gradient_basis();
        let full = combine(grads, &full_moments(), 1.0);
        let matrices: Vec<[f64; 64]> = sys
            .cells
            .par_iter()
            .zip(&stress)
            .map(|(c, sigma)| {
                if *sigma == [0.0; 6] {
                    return [0.0; 64];
                }
                let size = h / f64::from(1u32 << c.level);
                match c.material.as_deref() {
                    Some(m) => geometric(&combine(grads, m, 1.0), sigma, size),
                    None => geometric(&full, sigma, size),
                }
            })
            .collect();
        let free: Vec<_> = sys
            .cells
            .par_iter()
            .zip(&stress)
            .zip(held)
            .map(|((c, sigma), held)| {
                if *sigma == [0.0; 6] {
                    return None;
                }
                held.as_deref().map(|&(_, ref per, axes)| {
                    let size = h / f64::from(1u32 << c.level);
                    let g: [[f64; 64]; 3] = std::array::from_fn(|d| if axes[d] { geometric(&combine(grads, &per[d], 1.0), sigma, size) } else { [0.0; 64] });
                    (Box::new(g), axes)
                })
            })
            .collect();
        let g_op = GeometricOp::build(sys, &matrices, free);
        Self { stress, g_op, h }
    }
}

pub(crate) fn buckle_with_prestress<'a>(
    sys: &System,
    mg: &Multigrid,
    pre: &BucklePrestress,
    sign: f64,
    pos: &[V3],
    rotations: impl Iterator<Item = &'a Vec<f64>>,
    warm_mode: Option<&[f64]>,
) -> (Buckle, Vec<Vec<f64>>) {
    let rotations: Vec<&Vec<f64>> = rotations.collect();
    let h = pre.h;
    // On a pool thread: from outside, every parallel step of a multigrid cycle waits for a thread to wake.
    rayon::scope(|_| {
        let t0 = Instant::now();
        let g_op = &pre.g_op;
        let signed_stress: Vec<[f64; 6]>;
        let stress: &[[f64; 6]] = if sign == 1.0 {
            &pre.stress
        } else {
            signed_stress = pre.stress.par_iter().map(|s| s.map(|v| sign * v)).collect();
            &signed_stress
        };
        let no_mode = |low| (Buckle { factor: f64::INFINITY, low, ms: t0.elapsed().as_secs_f64() * 1e3, ..Default::default() }, Vec::new());
        let has_rotations = !rotations.is_empty();
        let mut comp_strain = Vec::new();
        if !has_rotations {
            match uncompressed(sys, stress, h, pos) {
                Ok(low) => return no_mode(low),
                Err(cs) => comp_strain = cs,
            }
        }
        let geometric_force = |x: &[f64]| -> Vec<f64> {
            let mut y = vec![0.0; x.len()];
            let mut ys = [&mut y[..]];
            g_op.apply_scaled(sys, &[x], sign, &mut ys);
            y
        };
        // Free rotations carry prestress energy; minimise it over them (Schur complement): for G-orthonormal
        // turns r, G_eff = G - sum (Gr)(Gr)^T, so K's arbitrary rest pins don't change the factor.
        let mut turns: Vec<(Vec<f64>, Vec<f64>)> = Vec::new();
        let prestress = std::cell::OnceCell::new();
        let arbitrary = || {
            let z = probe(sys.ndofs);
            let g = geometric_force(&z);
            (dot(&g, &g) / dot(&z, &z).max(1e-300)).sqrt()
        };
        for &rigid in &rotations {
            let mut r = rigid.clone();
            for (basis, force) in &turns {
                let coefficient = dot(&r, force);
                for (x, b) in r.iter_mut().zip(basis) {
                    *x -= coefficient * b;
                }
            }
            let mut force = geometric_force(&r);
            if dot(&force, &force).sqrt() <= NO_PRESTRESS * *prestress.get_or_init(arbitrary) * dot(&r, &r).sqrt() {
                continue;
            }
            let energy = dot(&r, &force);
            let scale = dot(&r, &r).sqrt() * dot(&force, &force).sqrt();
            if !(energy > 1e-10 * scale && energy.is_finite()) {
                return (
                    Buckle {
                        failure: Some(
                            "prestress gives a free rigid rotation no resolved positive restoring energy. Model its physical restraint or check the whole part's stability".into(),
                        ),
                        ..Default::default()
                    },
                    Vec::new(),
                );
            }
            let norm = energy.sqrt();
            r.iter_mut().chain(&mut force).for_each(|v| *v /= norm);
            turns.push((r, force));
        }
        // Without compression K_G is semidefinite (hanging weights are a congruence; the turn projection is
        // G^(1/2) P G^(1/2)), so no lambda > 0 exists.
        if has_rotations {
            match uncompressed(sys, stress, h, pos) {
                Ok(low) => return no_mode(low),
                Err(cs) => comp_strain = cs,
            }
        }
        // Takes the turns' part `(Gr) (Gr)^T x`, times `by`, from `y`.
        let unturn = |x: &[f64], y: &mut [f64], by: Option<f64>| {
            for (_, force) in &turns {
                let coefficient = by.map_or_else(|| dot(force, x), |by| by * dot(force, x));
                each_pair(y, force, |y, f| *y -= coefficient * f);
            }
        };
        let apply_kg_and_k_1 = |x: &[f64], yg_out: &mut [f64], yk_out: &mut [f64]| {
            sys.apply(x, yk_out);
            let mut ygs = [&mut *yg_out];
            g_op.apply_scaled(sys, &[x], sign, &mut ygs);
            unturn(x, yg_out, None);
        };
        // Each product over a vector from `spare`: both K and K_G overwrite their output buffers directly.
        let mut products = |vs: &[Vec<f64>], spare: &mut Vec<Vec<f64>>| -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
            let (mut ga, mut gb) = (Vec::with_capacity(vs.len()), Vec::with_capacity(vs.len()));
            for chunk in vs.chunks(2) {
                match chunk {
                    [v0, v1] => {
                        let (mut g0, mut g1) = (spare_of(spare, sys.ndofs), spare_of(spare, sys.ndofs));
                        let (mut k0, mut k1) = (spare_of(spare, sys.ndofs), spare_of(spare, sys.ndofs));
                        sys.applies([v0.as_slice(), v1.as_slice()], [&mut k0, &mut k1]);
                        let mut ygs = [&mut g0[..], &mut g1[..]];
                        g_op.apply_scaled(sys, &[v0.as_slice(), v1.as_slice()], sign, &mut ygs);
                        unturn(v0, &mut g0, None);
                        unturn(v1, &mut g1, None);
                        ga.push(g0);
                        ga.push(g1);
                        gb.push(k0);
                        gb.push(k1);
                    }
                    _ => {
                        let (mut g0, mut k0) = (spare_of(spare, sys.ndofs), spare_of(spare, sys.ndofs));
                        sys.apply(&chunk[0], &mut k0);
                        let mut ygs = [&mut g0[..]];
                        g_op.apply_scaled(sys, &[chunk[0].as_slice()], sign, &mut ygs);
                        unturn(&chunk[0], &mut g0, None);
                        ga.push(g0);
                        gb.push(k0);
                    }
                }
            }
            (ga, gb)
        };
        let mut scratch2 = mg.scratch::<2>(sys);
        let mut scratch1 = mg.scratch::<1>(sys);
        let weights = start_weights(sys, &comp_strain, h);
        // (K + x * K_G) v using EBE K + GeometricOp.
        let stiffness_at = |x: f64, v: &[f64], out: &mut [f64]| {
            sys.apply(v, out);
            let mut outs = [&mut *out];
            g_op.apply_add_scaled(&[v], sign * x, &mut outs);
            unturn(v, out, Some(x));
        };
        let own = |b: &mut Vec<f64>| sys.fold(b, 3);
        let warm_start: Vec<Vec<f64>> = match warm_mode {
            Some(wm) if wm.len() == sys.ndofs && turns.is_empty() => {
                let mut v = wm.to_vec();
                if !sys.hang_of.is_empty() {
                    for (n, &h) in sys.hang_of.iter().enumerate() {
                        if h != u32::MAX {
                            v[n * 3] = 0.0;
                            v[n * 3 + 1] = 0.0;
                            v[n * 3 + 2] = 0.0;
                        }
                    }
                }
                vec![v]
            }
            _ => Vec::new(),
        };
        // Each check at `x` is preconditioned by a cycle whose bottom is the coarsest grid's
        // `K_L + x K_{G,L}` (`CoarsestKg`: K_G and the turns restricted exactly), factored where it is
        // positive definite, else `K_L`'s: a preconditioner, so no part of the check's proof. On the
        // coarse subspace it is the whole's operator, its supports' penalties lumped (only stiffer),
        // so where it does not factor at `STABLE_TO` the factor is under it and the check there will
        // not be the first: it does not run beside the search. That is scheduling only: wherever
        // `finish_search` asks for it, it runs then. A bottom that is smoothed has no such test.
        let coarsest_kg = mg.has_direct_coarsest().then(|| CoarsestKg::build(mg, g_op, &turns));
        let shifted_at = |x: f64| coarsest_kg.as_ref().and_then(|kg| kg.shifted_coarsest(sys, mg, sign, x));
        let shifted_stable = shifted_at(STABLE_TO);
        let unwanted = AtomicBool::new(coarsest_kg.is_some() && shifted_stable.is_none());
        let ((nu, vecs, extra_pairs, iterations, converged, delta), early) = rayon::join(
            || {
                let (nu, vecs, extra_pairs, iterations, converged) = search_in(
                    sys.ndofs,
                    &mut products,
                    &mut |r, spare| mg.vcycle_each_with(sys, r, spare, &mut scratch2, &mut scratch1),
                    weights.as_deref(),
                    &warm_start,
                    &unwanted,
                );
                let delta = vecs.first().map_or(f64::NAN, |v0| {
                    let (mut gx, mut kx) = (vec![0.0; sys.ndofs], vec![0.0; sys.ndofs]);
                    apply_kg_and_k_1(v0, &mut gx, &mut kx);
                    let nu0 = nu[0];
                    each_pair(&mut gx, &kx, |a, k| *a -= nu0 * k);
                    let mut pr = vec![0.0; sys.ndofs];
                    mg.vcycle_into(sys, &gx, &mut pr, &mut scratch1);
                    distance(&gx, &pr)
                });
                if nu.first().is_none_or(|&n| converged && low_end(n, delta) < STABLE_TO) {
                    unwanted.store(true, Ordering::Relaxed);
                }
                (nu, vecs, extra_pairs, iterations, converged, delta)
            },
            || {
                if unwanted.load(Ordering::Relaxed) {
                    return None;
                }
                let mut scratch = mg.scratch::<1>(sys);
                let mut a = |v: &[f64], out: &mut [f64]| stiffness_at(STABLE_TO, v, out);
                stable_at_in(sys.ndofs, &mut a, &mut |r, z| mg.vcycle_into_with_coarsest(sys, r, z, &mut scratch, shifted_stable.as_ref()), &own, &|| {
                    unwanted.load(Ordering::Relaxed)
                })
            },
        );
        drop(scratch2);
        let failed = |at, iterations, failure: String| {
            (Buckle { factor: f64::NAN, low: f64::NAN, at, iterations, ms: t0.elapsed().as_secs_f64() * 1e3, failure: Some(failure), ..Default::default() }, Vec::new())
        };
        if vecs.is_empty() {
            return failed([0.0; 3], iterations, "the buckling eigensolver broke down: no direction left".into());
        }
        let shape: Vec<f64> = {
            let mut x = vecs[0].clone();
            for (r, force) in &turns {
                let coefficient = dot(force, &vecs[0]);
                for (v, r) in x.iter_mut().zip(r) {
                    *v -= coefficient * r;
                }
            }
            sys.expand(&mut x, 3);
            let nodes = x.len() / 3;
            unit_peak(x, nodes)
        };
        let failure = if !(nu[0].is_finite() && delta.is_finite() && shape.iter().all(|v| v.is_finite())) {
            Some("the buckling eigensolver broke down: a value not finite".to_string())
        } else {
            None
        };
        let unresolved = (!converged).then(|| {
            format!(
                "the buckling eigensolver did not resolve the lowest buckling factor to {}% in {iterations} iterations: the loads' \
                 lowest modes too close for it to part",
                BUCKLING_TOL * 100.0
            )
        });
        let none = nu[0] >= 0.0;
        let norm2 = |n: usize| (0..3).map(|d| shape[n * 3 + d].powi(2)).sum::<f64>();
        let at = (0..shape.len() / 3).max_by(|&a, &b| norm2(a).total_cmp(&norm2(b))).map_or([0.0; 3], |n| pos[n]);
        let nu0 = nu[0];
        let pairs: Vec<(f64, Vec<f64>)> = if !extra_pairs.is_empty() { extra_pairs } else { nu.into_iter().zip(vecs).collect() };
        let mut early = early.filter(|_| !unwanted.load(Ordering::Relaxed));
        let (low, factor, checks, failure) = finish_search(nu0, delta, failure, unresolved, |x: f64| {
            if x == STABLE_TO
                && let Some(answer) = early.take()
            {
                return Some(answer);
            }
            let shifted_x = if x == STABLE_TO { None } else { shifted_at(x) };
            let shifted = if x == STABLE_TO { shifted_stable.as_ref() } else { shifted_x.as_ref() };
            let mut a = |v: &[f64], out: &mut [f64]| stiffness_at(x, v, out);
            let mut precond = |r: &[f64], z: &mut [f64]| mg.vcycle_into_with_coarsest(sys, r, z, &mut scratch1, shifted);
            match deflated_in(&mut a, &mut precond, &pairs, x) {
                Ok(mut t) => stable_at_in(sys.ndofs, &mut a, &mut *t, &own, &|| false),
                Err(()) => Some(Err(())),
            }
        });
        let iterations = iterations + checks;
        match failure {
            Some(f) => failed(at, iterations, f),
            None => (
                Buckle { factor, low, stalled: !converged, at, iterations, ms: t0.elapsed().as_secs_f64() * 1e3, ..Default::default() },
                if none { Vec::new() } else { vec![shape] },
            ),
        }
    })
}

/// Zero-allocation stack cyclic Jacobi eigenvalues (ascending) for a symmetric 3x3 tensor `[xx, yy, zz, xy, yz, xz]`.
#[inline]
fn sym3_eigenvalues(s: &[f64; 6]) -> [f64; 3] {
    let mut a = [s[0], s[3], s[5], s[3], s[1], s[4], s[5], s[4], s[2]];
    for _ in 0..100 {
        let off = 2.0 * (a[1] * a[1] + a[2] * a[2] + a[5] * a[5]);
        let diag = a[0] * a[0] + a[4] * a[4] + a[8] * a[8];
        if off <= 1e-30 * diag.max(1e-300) {
            break;
        }
        for (p, q) in [(0usize, 1usize), (0, 2), (1, 2)] {
            let apq = a[p * 3 + q];
            if apq.abs() < 1e-300 {
                continue;
            }
            let theta = 0.5 * libm::atan2(2.0 * apq, a[q * 3 + q] - a[p * 3 + p]);
            let (c, sn) = (libm::cos(theta), libm::sin(theta));
            for k in 0..3 {
                let (x, y) = (a[k * 3 + p], a[k * 3 + q]);
                a[k * 3 + p] = c * x - sn * y;
                a[k * 3 + q] = sn * x + c * y;
            }
            for k in 0..3 {
                let (x, y) = (a[p * 3 + k], a[q * 3 + k]);
                a[p * 3 + k] = c * x - sn * y;
                a[q * 3 + k] = sn * x + c * y;
            }
        }
    }
    let mut vals = [a[0], a[4], a[8]];
    vals.sort_by(f64::total_cmp);
    vals
}

/// Where no cell is compressed beyond roundoff, Ok(low) gives a low end of the least factor;
/// otherwise Err returns each cell's compressive elastic strain `max(0, -sigma_min) / E`.
/// Ignored compression stays under 1e-12 of the peak and 1e-3 of 0.05 E (t / D)^2 (t >= finest / 100),
/// a floor under Euler strut, plate (k 0.425) and thin-section torsion buckling stress.
fn uncompressed(sys: &System, stress: &[[f64; 6]], h: f64, pos: &[V3]) -> Result<f64, Vec<f64>> {
    let values: Vec<[f64; 3]> = stress.par_iter().map(sym3_eigenvalues).collect();
    let comp_strain = || -> Vec<f64> {
        values
            .iter()
            .zip(&sys.cells)
            .map(|(v, c)| {
                let e = c.coef * c.mult;
                if v[0].is_finite() && e > 0.0 && e.is_finite() { (-v[0]).max(0.0) / e } else { 0.0 }
            })
            .collect()
    };
    let peak = values.iter().flatten().fold(0.0, |m: f64, v| m.max(v.abs()));
    if !peak.is_finite() {
        return Err(comp_strain());
    }
    let soft = sys.cells.iter().map(|c| c.coef * c.mult).fold(f64::INFINITY, f64::min);
    let finest = h / f64::from(1u32 << sys.cells.iter().map(|c| c.level).max().unwrap_or(0));
    let (lo, hi) =
        pos.iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|d| lo[d].min(p[d])), std::array::from_fn(|d| hi[d].max(p[d]))));
    let diagonal = (0..3).map(|d| (hi[d] - lo[d]).powi(2)).sum::<f64>().sqrt();
    let buckles = 0.05 * soft * (0.01 * finest / diagonal).powi(2);
    let allowance = (1e-12 * peak).min(1e-3 * buckles);
    // A NaN sorts last and `max` skips it: every value is asked finite.
    if !(soft > 0.0 && diagonal > 0.0 && allowance.is_finite() && values.iter().flatten().all(|v| v.is_finite())) {
        return Err(comp_strain());
    }
    let ignored = values.iter().map(|v| -v[0]).fold(0.0, f64::max);
    if ignored <= allowance { Ok(if ignored > 0.0 { buckles / ignored } else { f64::INFINITY }) } else { Err(comp_strain()) }
}
