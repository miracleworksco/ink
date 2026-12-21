//! Chebyshev-Jacobi smoothing, its spectrum bound by Lanczos.

use super::{muts, refs};
use crate::GRAIN;
use crate::numerics::{PAR_DOFS, dot, each_pair};
use crate::system::{Ptr, Simd, System, simd_tier};
use rayon::prelude::*;

pub(super) fn inverse_diagonal(sys: &System) -> Vec<f64> {
    sys.diagonal().iter().map(|d| if *d > 0.0 { 1.0 / d } else { 0.0 }).collect()
}

/// Largest eigenvalue of D^-1 K, with a 10% margin, by Lanczos: 15 power-iteration steps undershoot it
/// and the Chebyshev smoother then amplifies what it should damp.
pub(super) fn max_eigen(sys: &System, inv: &[f64]) -> f64 {
    let n = sys.ndofs;
    let half: Vec<f64> = inv.iter().map(|i| i.sqrt()).collect();
    let mut v = crate::eigen::uniform(0x9E37_79B9_7F4A_7C15, n);
    let norm = dot(&v, &v).sqrt().max(1e-300);
    if n >= PAR_DOFS {
        v.par_iter_mut().with_min_len(GRAIN).for_each(|x| *x /= norm);
    } else {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    let (mut last, mut scaled, mut w) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    let (mut diagonal, mut beside): (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
    let mut b = 0.0;
    for _ in 0..LANCZOS_STEPS {
        if n >= PAR_DOFS {
            scaled.par_iter_mut().with_min_len(GRAIN).zip(&v).zip(&half).for_each(|((s, x), h)| *s = x * h);
        } else {
            for ((s, &x), &h) in scaled.iter_mut().zip(&v).zip(&half) {
                *s = x * h;
            }
        }
        sys.applies_precond([&scaled], [&mut w]);
        // Fused `w = w * half - b * last` and `a = dot(w, v)` in deterministic chunk order.
        let a = if n >= PAR_DOFS {
            let sums: Vec<f64> = w
                .par_chunks_mut(GRAIN)
                .enumerate()
                .map(|(ci, wc)| {
                    let lo = ci * GRAIN;
                    let hc = &half[lo..lo + wc.len()];
                    let lc = &last[lo..lo + wc.len()];
                    let vc = &v[lo..lo + wc.len()];
                    let mut s = 0.0;
                    for i in 0..wc.len() {
                        let wi = wc[i] * hc[i] - b * lc[i];
                        wc[i] = wi;
                        s += wi * vc[i];
                    }
                    s
                })
                .collect();
            sums.into_iter().sum()
        } else {
            let mut s = 0.0;
            for i in 0..n {
                let wi = w[i] * half[i] - b * last[i];
                w[i] = wi;
                s += wi * v[i];
            }
            s
        };
        diagonal.push(a);
        // Fused `w -= a * v` and `b = norm(w)` in deterministic chunk order.
        let w2: f64 = if n >= PAR_DOFS {
            let sums: Vec<f64> = w
                .par_chunks_mut(GRAIN)
                .enumerate()
                .map(|(ci, wc)| {
                    let lo = ci * GRAIN;
                    let vc = &v[lo..lo + wc.len()];
                    let mut s = 0.0;
                    for i in 0..wc.len() {
                        let wi = wc[i] - a * vc[i];
                        wc[i] = wi;
                        s += wi * wi;
                    }
                    s
                })
                .collect();
            sums.into_iter().sum()
        } else {
            let mut s = 0.0;
            for i in 0..n {
                let wi = w[i] - a * v[i];
                w[i] = wi;
                s += wi * wi;
            }
            s
        };
        b = w2.sqrt();
        if b <= 1e-12 * a.abs() || ink_kernel::stop::reached() {
            break;
        }
        beside.push(b);
        std::mem::swap(&mut last, &mut v);
        let inv_b = 1.0 / b;
        each_pair(&mut v, &w, |x, y| *x = y * inv_b);
    }
    beside.truncate(diagonal.len() - 1);
    1.1 * largest_of_tridiagonal(&diagonal, &beside)
}

const LANCZOS_STEPS: usize = 15;

/// Sturm-count bisection.
fn largest_of_tridiagonal(diagonal: &[f64], beside: &[f64]) -> f64 {
    let around = |i: usize| if i > 0 { beside[i - 1].abs() } else { 0.0 } + beside.get(i).map_or(0.0, |b| b.abs());
    let (mut lo, mut hi) = (0..diagonal.len()).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), i| (l.min(diagonal[i] - around(i)), h.max(diagonal[i] + around(i))));
    let under = |x: f64| -> usize {
        let (mut count, mut pivot) = (0, 1.0);
        for i in 0..diagonal.len() {
            pivot = diagonal[i] - x - if i > 0 { beside[i - 1] * beside[i - 1] / pivot } else { 0.0 };
            if pivot == 0.0 {
                pivot = f64::MIN_POSITIVE;
            }
            count += usize::from(pivot < 0.0);
        }
        count
    };
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if under(mid) == diagonal.len() { hi = mid } else { lo = mid }
    }
    hi
}

/// One Chebyshev step down `len` values: `r -= k`, `d = a d + c r / D`, `x += d`, keeping `r` and `d`
/// only when `write_rd`.
///
/// # Safety
/// Each pointer addresses `len` values, and no other thread touches them.
#[inline]
unsafe fn cheb_step(tier: Simd, x: *mut f64, d: *mut f64, r: *mut f64, k: *const f64, inv: *const f64, len: usize, a: f64, c: f64, write_rd: bool) {
    unsafe {
        match tier {
            #[cfg(target_arch = "x86_64")]
            Simd::Avx512 => cheb_step_avx512(x, d, r, k, inv, len, a, c, write_rd),
            #[cfg(target_arch = "x86_64")]
            Simd::Avx2 => cheb_step_avx2(x, d, r, k, inv, len, a, c, write_rd),
            Simd::Scalar => cheb_step_scalar(x, d, r, k, inv, len, a, c, write_rd),
        }
    }
}

#[inline(always)]
unsafe fn cheb_step_scalar(x: *mut f64, d: *mut f64, r: *mut f64, k: *const f64, inv: *const f64, len: usize, a: f64, c: f64, write_rd: bool) {
    unsafe {
        if write_rd {
            for i in 0..len {
                let ri = *r.add(i) - *k.add(i);
                *r.add(i) = ri;
                let di = a * *d.add(i) + c * ri * *inv.add(i);
                *d.add(i) = di;
                *x.add(i) += di;
            }
        } else {
            for i in 0..len {
                let ri = *r.add(i) - *k.add(i);
                *x.add(i) += a * *d.add(i) + c * ri * *inv.add(i);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,fma")]
unsafe fn cheb_step_avx512(x: *mut f64, d: *mut f64, r: *mut f64, k: *const f64, inv: *const f64, len: usize, a: f64, c: f64, write_rd: bool) {
    use std::arch::x86_64::*;
    let va = _mm512_set1_pd(a);
    let vc = _mm512_set1_pd(c);
    let mut i = 0usize;
    if write_rd {
        while i + 8 <= len {
            unsafe {
                let rv = _mm512_sub_pd(_mm512_loadu_pd(r.add(i)), _mm512_loadu_pd(k.add(i)));
                _mm512_storeu_pd(r.add(i), rv);
                let iv = _mm512_loadu_pd(inv.add(i));
                let dv = _mm512_fmadd_pd(va, _mm512_loadu_pd(d.add(i)), _mm512_mul_pd(vc, _mm512_mul_pd(rv, iv)));
                _mm512_storeu_pd(d.add(i), dv);
                let xv = _mm512_add_pd(_mm512_loadu_pd(x.add(i)), dv);
                _mm512_storeu_pd(x.add(i), xv);
            }
            i += 8;
        }
    } else {
        while i + 8 <= len {
            unsafe {
                let rv = _mm512_sub_pd(_mm512_loadu_pd(r.add(i)), _mm512_loadu_pd(k.add(i)));
                let iv = _mm512_loadu_pd(inv.add(i));
                let dv = _mm512_fmadd_pd(va, _mm512_loadu_pd(d.add(i)), _mm512_mul_pd(vc, _mm512_mul_pd(rv, iv)));
                let xv = _mm512_add_pd(_mm512_loadu_pd(x.add(i)), dv);
                _mm512_storeu_pd(x.add(i), xv);
            }
            i += 8;
        }
    }
    unsafe { cheb_step_scalar(x.add(i), d.add(i), r.add(i), k.add(i), inv.add(i), len - i, a, c, write_rd) };
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn cheb_step_avx2(x: *mut f64, d: *mut f64, r: *mut f64, k: *const f64, inv: *const f64, len: usize, a: f64, c: f64, write_rd: bool) {
    use std::arch::x86_64::*;
    let va = _mm256_set1_pd(a);
    let vc = _mm256_set1_pd(c);
    let mut i = 0usize;
    if write_rd {
        while i + 4 <= len {
            unsafe {
                let rv = _mm256_sub_pd(_mm256_loadu_pd(r.add(i)), _mm256_loadu_pd(k.add(i)));
                _mm256_storeu_pd(r.add(i), rv);
                let iv = _mm256_loadu_pd(inv.add(i));
                let dv = _mm256_fmadd_pd(va, _mm256_loadu_pd(d.add(i)), _mm256_mul_pd(vc, _mm256_mul_pd(rv, iv)));
                _mm256_storeu_pd(d.add(i), dv);
                let xv = _mm256_add_pd(_mm256_loadu_pd(x.add(i)), dv);
                _mm256_storeu_pd(x.add(i), xv);
            }
            i += 4;
        }
    } else {
        while i + 4 <= len {
            unsafe {
                let rv = _mm256_sub_pd(_mm256_loadu_pd(r.add(i)), _mm256_loadu_pd(k.add(i)));
                let iv = _mm256_loadu_pd(inv.add(i));
                let dv = _mm256_fmadd_pd(va, _mm256_loadu_pd(d.add(i)), _mm256_mul_pd(vc, _mm256_mul_pd(rv, iv)));
                let xv = _mm256_add_pd(_mm256_loadu_pd(x.add(i)), dv);
                _mm256_storeu_pd(x.add(i), xv);
            }
            i += 4;
        }
    }
    unsafe { cheb_step_scalar(x.add(i), d.add(i), r.add(i), k.add(i), inv.add(i), len - i, a, c, write_rd) };
}

pub(super) fn chebyshev_in<const M: usize>(
    sys: &System,
    inv: &[f64],
    lam: f64,
    degree: usize,
    x: &mut [&mut [f64]; M],
    b: [&[f64]; M],
    r: &mut [Vec<f64>; M],
    d: &mut [Vec<f64>; M],
    kx: &mut [Vec<f64>; M],
    kd: &mut [Vec<f64>; M],
    zero_start: bool,
) {
    let n = sys.ndofs;
    let (lmax, lmin) = (lam, lam / super::CHEB_SPAN);
    let (theta, delta) = ((lmax + lmin) / 2.0, (lmax - lmin) / 2.0);
    let sigma = theta / delta;
    let inv_theta = 1.0 / theta;
    let need_rd_init = degree > 1;
    let tier = simd_tier();
    if zero_start {
        for v in 0..M {
            let (xv, rv, dv, bv) = (&mut x[v][..], &mut r[v][..], &mut d[v][..], b[v]);
            if !need_rd_init {
                if n >= PAR_DOFS {
                    xv.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, xc)| {
                        let lo = ci * GRAIN;
                        let len = xc.len();
                        for ((x, &b), &i) in xc.iter_mut().zip(&bv[lo..lo + len]).zip(&inv[lo..lo + len]) {
                            *x = b * i * inv_theta;
                        }
                    });
                } else {
                    for ((x, &b), &i) in xv.iter_mut().zip(bv).zip(inv) {
                        *x = b * i * inv_theta;
                    }
                }
            } else if n >= PAR_DOFS {
                let rp = Ptr(rv.as_mut_ptr());
                let dp = Ptr(dv.as_mut_ptr());
                xv.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, xc)| {
                    let (rp, dp) = (&rp, &dp);
                    let lo = ci * GRAIN;
                    let len = xc.len();
                    let bc = &bv[lo..lo + len];
                    let ic = &inv[lo..lo + len];
                    for j in 0..len {
                        let bv = bc[j];
                        let step = bv * ic[j] * inv_theta;
                        xc[j] = step;
                        unsafe {
                            *rp.0.add(lo + j) = bv;
                            *dp.0.add(lo + j) = step;
                        }
                    }
                });
            } else {
                for ((((x, r), d), &b), &i) in xv.iter_mut().zip(rv.iter_mut()).zip(dv.iter_mut()).zip(bv).zip(inv) {
                    *r = b;
                    let step = b * i * inv_theta;
                    *d = step;
                    *x = step;
                }
            }
        }
    } else {
        let xr: [&[f64]; M] = std::array::from_fn(|v| &*x[v]);
        sys.applies_precond(xr, muts(kx));
        for v in 0..M {
            let (xv, rv, dv, bv, kxv) = (&mut x[v][..], &mut r[v][..], &mut d[v][..], b[v], &kx[v][..]);
            if !need_rd_init {
                if n >= PAR_DOFS {
                    xv.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, xc)| {
                        let lo = ci * GRAIN;
                        let len = xc.len();
                        for j in 0..len {
                            xc[j] += (bv[lo + j] - kxv[lo + j]) * inv[lo + j] * inv_theta;
                        }
                    });
                } else {
                    for (((x, &b), &k), &i) in xv.iter_mut().zip(bv).zip(kxv).zip(inv) {
                        *x += (b - k) * i * inv_theta;
                    }
                }
            } else if n >= PAR_DOFS {
                let rp = Ptr(rv.as_mut_ptr());
                let dp = Ptr(dv.as_mut_ptr());
                xv.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, xc)| {
                    let (rp, dp) = (&rp, &dp);
                    let lo = ci * GRAIN;
                    let len = xc.len();
                    for j in 0..len {
                        let ri = bv[lo + j] - kxv[lo + j];
                        let step = ri * inv[lo + j] * inv_theta;
                        xc[j] += step;
                        unsafe {
                            *rp.0.add(lo + j) = ri;
                            *dp.0.add(lo + j) = step;
                        }
                    }
                });
            } else {
                for (((((x, r), d), &b), &k), &i) in xv.iter_mut().zip(rv.iter_mut()).zip(dv.iter_mut()).zip(bv).zip(kxv).zip(inv) {
                    let ri = b - k;
                    *r = ri;
                    let step = ri * i * inv_theta;
                    *d = step;
                    *x += step;
                }
            }
        }
    }
    let mut rho = 1.0 / sigma;
    for step in 1..degree {
        sys.applies_precond(refs(d), muts(kd));
        let rho_new = 1.0 / (2.0 * sigma - rho);
        let (a, c) = (rho_new * rho, 2.0 * rho_new / delta);
        let write_rd = step + 1 < degree;
        for v in 0..M {
            let (rp, dp) = (Ptr(r[v].as_mut_ptr()), Ptr(d[v].as_mut_ptr()));
            let kdv = &kd[v][..];
            // SAFETY: the chunk at `lo` alone reaches its stretch of `r` and `d`.
            let run = |lo: usize, xc: &mut [f64]| {
                let (rp, dp) = (&rp, &dp);
                unsafe { cheb_step(tier, xc.as_mut_ptr(), dp.0.add(lo), rp.0.add(lo), kdv.as_ptr().add(lo), inv.as_ptr().add(lo), xc.len(), a, c, write_rd) }
            };
            if n >= PAR_DOFS {
                x[v].par_chunks_mut(GRAIN).enumerate().for_each(|(ci, xc)| run(ci * GRAIN, xc));
            } else {
                run(0, &mut x[v][..]);
            }
        }
        rho = rho_new;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tridiagonal_matrixs_largest_eigenvalue_is_found() {
        // 2 on the diagonal, -1 beside it, n rows: 2 - 2 cos(n pi / (n + 1)).
        for n in [1usize, 2, 3, 15] {
            let (got, want) = (super::largest_of_tridiagonal(&vec![2.0; n], &vec![-1.0; n - 1]), 2.0 - 2.0 * (n as f64 * std::f64::consts::PI / (n as f64 + 1.0)).cos());
            assert!((got - want).abs() < 1e-12, "{n} rows: {got} for {want}");
        }
        assert!((super::largest_of_tridiagonal(&[1.0, 5.0, 3.0], &[0.0, 0.0]) - 5.0).abs() < 1e-12);
    }
}
