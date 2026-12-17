//! A cell's 24x24 product by columns: scalar, AVX2 and AVX-512, each summing every row in column order
//! from -0.0 (AVX2 and AVX-512 use FMA, so each tier is bit-deterministic within itself).

#[cfg(target_arch = "x86_64")]
use super::Ptr;
use super::{Simd, simd_tier};
#[cfg(target_arch = "x86_64")]
use crate::cells::SimCell;

#[inline]
pub(super) fn dispatch_by_columns_24<const M: usize>(k: &[f64], s: f64, ue: &[[f64; 24]; M], ye: &mut [[f64; 24]; M]) {
    match simd_tier() {
        #[cfg(target_arch = "x86_64")]
        Simd::Avx512 => unsafe { by_columns_24_avx512::<M>(k, s, ue, ye) },
        #[cfg(target_arch = "x86_64")]
        Simd::Avx2 => unsafe { by_columns_24_avx2::<M>(k, s, ue, ye) },
        Simd::Scalar => by_columns::<24, M>(k, s, ue, ye),
    }
}

/// Each row's sum runs in order from -0.0: the same bits as the row's own `sum`.
pub(super) fn by_columns<const NE: usize, const M: usize>(k: &[f64], s: f64, ue: &[[f64; 24]; M], ye: &mut [[f64; 24]; M]) {
    let columns: &[[f64; NE]; NE] = k.as_chunks::<NE>().0[..NE].try_into().expect("a cell's matrix");
    let mut sum = [[-0.0; NE]; M];
    for (j, column) in columns.iter().enumerate() {
        for (sum, ue) in sum.iter_mut().zip(ue) {
            let u = ue[j];
            for (a, k) in sum.iter_mut().zip(column) {
                *a += k * u;
            }
        }
    }
    for (ye, sum) in ye.iter_mut().zip(sum) {
        for (y, a) in ye[..NE].iter_mut().zip(sum) {
            *y = s * a;
        }
    }
}

/// A plain (non-hanging) 3-dof cell's matrix and scale, unchecked.
///
/// # Safety
/// `c.mat` indexes `k_ref`, or `c.cut` a whole 576-entry block of `k_cut`.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn matrix_3<'a>(c: &SimCell, k_ref: &'a [Vec<f64>], k_cut: &'a [f64]) -> (&'a [f64], f64) {
    unsafe {
        if c.cut == u32::MAX { (k_ref.get_unchecked(c.mat as usize), c.coef * c.mult) } else { (std::slice::from_raw_parts(k_cut.as_ptr().add(c.cut as usize * 576), 576), c.mult) }
    }
}

/// Gathers a plain 3-dof cell's dofs from each `x`.
///
/// # Safety
/// Every node of `c` indexes a whole 3-dof block of each `x`.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn gather_3<const M: usize>(c: &SimCell, x: &[&[f64]; M], ue: &mut [[f64; 24]; M]) {
    for v in 0..M {
        let xp = x[v].as_ptr();
        let uev = &mut ue[v];
        for i in 0..8 {
            let base = c.nodes[i] as usize * 3;
            let dst = i * 3;
            unsafe {
                *uev.get_unchecked_mut(dst) = *xp.add(base);
                *uev.get_unchecked_mut(dst + 1) = *xp.add(base + 1);
                *uev.get_unchecked_mut(dst + 2) = *xp.add(base + 2);
            }
        }
    }
}

/// Adds a plain 3-dof cell's products into each `yp`.
///
/// # Safety
/// As `gather_3`, and no other thread writes the cell's dofs.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn scatter_3<const M: usize>(c: &SimCell, ye: &[[f64; 24]; M], yp: &[Ptr; M]) {
    for v in 0..M {
        let yev = ye[v].as_ptr();
        let p = yp[v].0;
        for i in 0..8 {
            let base = c.nodes[i] as usize * 3;
            let src = i * 3;
            unsafe {
                *p.add(base) += *yev.add(src);
                *p.add(base + 1) += *yev.add(src + 1);
                *p.add(base + 2) += *yev.add(src + 2);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
macro_rules! by_columns_24_avx512_body {
    ($M:ident, $k:expr, $s:expr, $ue:expr, $ye:expr) => {{
        use std::arch::x86_64::*;
        assert!($k.len() >= 576);
        let kp = $k.as_ptr();
        let neg0 = _mm512_set1_pd(-0.0);
        let sv = _mm512_set1_pd($s);
        let mut a0 = [neg0; $M];
        let mut a1 = [neg0; $M];
        let mut a2 = [neg0; $M];
        for j in 0..24 {
            let col = unsafe { kp.add(j * 24) };
            let k0 = unsafe { _mm512_loadu_pd(col) };
            let k1 = unsafe { _mm512_loadu_pd(col.add(8)) };
            let k2 = unsafe { _mm512_loadu_pd(col.add(16)) };
            for v in 0..$M {
                let u = _mm512_set1_pd(unsafe { *$ue[v].get_unchecked(j) });
                a0[v] = _mm512_fmadd_pd(k0, u, a0[v]);
                a1[v] = _mm512_fmadd_pd(k1, u, a1[v]);
                a2[v] = _mm512_fmadd_pd(k2, u, a2[v]);
            }
        }
        for v in 0..$M {
            let yp = $ye[v].as_mut_ptr();
            unsafe {
                _mm512_storeu_pd(yp, _mm512_mul_pd(sv, a0[v]));
                _mm512_storeu_pd(yp.add(8), _mm512_mul_pd(sv, a1[v]));
                _mm512_storeu_pd(yp.add(16), _mm512_mul_pd(sv, a2[v]));
            }
        }
    }};
}

#[cfg(target_arch = "x86_64")]
macro_rules! by_columns_24_avx2_body {
    ($M:ident, $k:expr, $s:expr, $ue:expr, $ye:expr) => {{
        use std::arch::x86_64::*;
        assert!($k.len() >= 576);
        let kp = $k.as_ptr();
        let neg0 = _mm256_set1_pd(-0.0);
        let sv = _mm256_set1_pd($s);
        let mut a0 = [neg0; $M];
        let mut a1 = [neg0; $M];
        let mut a2 = [neg0; $M];
        let mut a3 = [neg0; $M];
        let mut a4 = [neg0; $M];
        let mut a5 = [neg0; $M];
        for j in 0..24 {
            let col = unsafe { kp.add(j * 24) };
            let k0 = unsafe { _mm256_loadu_pd(col) };
            let k1 = unsafe { _mm256_loadu_pd(col.add(4)) };
            let k2 = unsafe { _mm256_loadu_pd(col.add(8)) };
            let k3 = unsafe { _mm256_loadu_pd(col.add(12)) };
            let k4 = unsafe { _mm256_loadu_pd(col.add(16)) };
            let k5 = unsafe { _mm256_loadu_pd(col.add(20)) };
            for v in 0..$M {
                let u = _mm256_set1_pd(unsafe { *$ue[v].get_unchecked(j) });
                a0[v] = _mm256_fmadd_pd(k0, u, a0[v]);
                a1[v] = _mm256_fmadd_pd(k1, u, a1[v]);
                a2[v] = _mm256_fmadd_pd(k2, u, a2[v]);
                a3[v] = _mm256_fmadd_pd(k3, u, a3[v]);
                a4[v] = _mm256_fmadd_pd(k4, u, a4[v]);
                a5[v] = _mm256_fmadd_pd(k5, u, a5[v]);
            }
        }
        for v in 0..$M {
            let yp = $ye[v].as_mut_ptr();
            unsafe {
                _mm256_storeu_pd(yp, _mm256_mul_pd(sv, a0[v]));
                _mm256_storeu_pd(yp.add(4), _mm256_mul_pd(sv, a1[v]));
                _mm256_storeu_pd(yp.add(8), _mm256_mul_pd(sv, a2[v]));
                _mm256_storeu_pd(yp.add(12), _mm256_mul_pd(sv, a3[v]));
                _mm256_storeu_pd(yp.add(16), _mm256_mul_pd(sv, a4[v]));
                _mm256_storeu_pd(yp.add(20), _mm256_mul_pd(sv, a5[v]));
            }
        }
    }};
}

/// Adds the products of plain 3-dof cells: gather, AVX-512 24x24 by-columns product, scatter.
///
/// # Safety
/// The CPU has AVX-512F and FMA; as `matrix_3` and `scatter_3` for every cell.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,fma")]
pub(super) unsafe fn plain_cells_3_avx512<'a, const M: usize>(cells: impl Iterator<Item = &'a SimCell>, k_ref: &[Vec<f64>], k_cut: &[f64], x: &[&[f64]; M], yp: &[Ptr; M]) {
    let mut ue = [[0.0f64; 24]; M];
    let mut ye = [[0.0f64; 24]; M];
    for c in cells {
        let (k, s) = unsafe {
            gather_3(c, x, &mut ue);
            matrix_3(c, k_ref, k_cut)
        };
        by_columns_24_avx512_body!(M, k, s, ue, ye);
        unsafe { scatter_3(c, &ye, yp) };
    }
}

/// As `plain_cells_3_avx512`, on AVX2.
///
/// # Safety
/// The CPU has AVX2 and FMA; as `matrix_3` and `scatter_3` for every cell.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
pub(super) unsafe fn plain_cells_3_avx2<'a, const M: usize>(cells: impl Iterator<Item = &'a SimCell>, k_ref: &[Vec<f64>], k_cut: &[f64], x: &[&[f64]; M], yp: &[Ptr; M]) {
    let mut ue = [[0.0f64; 24]; M];
    let mut ye = [[0.0f64; 24]; M];
    for c in cells {
        let (k, s) = unsafe {
            gather_3(c, x, &mut ue);
            matrix_3(c, k_ref, k_cut)
        };
        by_columns_24_avx2_body!(M, k, s, ue, ye);
        unsafe { scatter_3(c, &ye, yp) };
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,fma")]
unsafe fn by_columns_24_avx512<const M: usize>(k: &[f64], s: f64, ue: &[[f64; 24]; M], ye: &mut [[f64; 24]; M]) {
    by_columns_24_avx512_body!(M, k, s, ue, ye);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn by_columns_24_avx2<const M: usize>(k: &[f64], s: f64, ue: &[[f64; 24]; M], ye: &mut [[f64; 24]; M]) {
    by_columns_24_avx2_body!(M, k, s, ue, ye);
}
