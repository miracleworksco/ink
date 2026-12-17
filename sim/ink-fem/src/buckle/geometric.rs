//! The geometric (stress) stiffness K_G: per-cell matrices from the prestress, assembled into one CSR.

use crate::cells::SimCell;
use crate::element::{poly_basis, shape_dn};
use crate::system::{PAR_CELLS, Ptr, Simd, System, chunked_rows, incident_cells, rows, simd_tier};
use ink_core::V3;
use rayon::prelude::*;

/// Coefficients of dN_i/dxi_a dN_j/dxi_b over the 27 monomials (`poly_basis`), per axis pair and node pair.
pub(super) fn gradient_basis() -> &'static Vec<Vec<f64>> {
    static B: std::sync::OnceLock<Vec<Vec<f64>>> = std::sync::OnceLock::new();
    B.get_or_init(|| {
        poly_basis(|xi| {
            let g: Vec<V3> = (0..8).map(|i| shape_dn(i, xi)).collect();
            (0..9 * 64).map(|k| g[(k % 64) / 8][k / 192] * g[k % 8][(k / 64) % 3]).collect()
        })
    })
}

/// Integral of sigma_ab dN_i/dx_a dN_j/dx_b per displacement component, column-major as `System::new`'s.
pub(super) fn geometric(g: &[f64], sigma: &[f64; 6], h: f64) -> [f64; 64] {
    let s = [[sigma[0], sigma[3], sigma[5]], [sigma[3], sigma[1], sigma[4]], [sigma[5], sigma[4], sigma[2]]];
    std::array::from_fn(|ji| {
        let ij = (ji % 8) * 8 + ji / 8;
        0.5 * h * (0..9).map(|ab| s[ab / 3][ab % 3] * g[ab * 64 + ij]).sum::<f64>()
    })
}

#[inline]
fn gather_cell_3<const M: usize>(sys: &System, c: &SimCell, x: &[&[f64]; M], hanging: bool) -> [[f64; 24]; M] {
    let mut ue = [[0.0; 24]; M];
    if !hanging {
        for v in 0..M {
            let xv = x[v];
            for (i, &n) in c.nodes.iter().enumerate() {
                let base = n as usize * 3;
                let dst = i * 3;
                ue[v][dst] = xv[base];
                ue[v][dst + 1] = xv[base + 1];
                ue[v][dst + 2] = xv[base + 2];
            }
        }
    } else {
        let mut single = [(0u32, 1.0)];
        for (i, &n) in c.nodes.iter().enumerate() {
            let masters = sys.node_masters(n, &mut single);
            let dst = i * 3;
            for v in 0..M {
                let xv = x[v];
                for d in 0..3 {
                    let mut sum = 0.0;
                    for &(m, w) in masters {
                        sum += w * xv[m as usize * 3 + d];
                    }
                    ue[v][dst + d] = sum;
                }
            }
        }
    }
    ue
}

#[inline]
unsafe fn scatter_cell_3<const M: usize>(sys: &System, c: &SimCell, ye: &[[f64; 24]; M], yp: &[Ptr; M], hanging: bool) {
    if !hanging {
        for (p, ye_v) in yp.iter().zip(ye) {
            for (i, &n) in c.nodes.iter().enumerate() {
                let base = n as usize * 3;
                let src = i * 3;
                unsafe {
                    *p.0.add(base) += ye_v[src];
                    *p.0.add(base + 1) += ye_v[src + 1];
                    *p.0.add(base + 2) += ye_v[src + 2];
                }
            }
        }
    } else {
        let mut single = [(0u32, 1.0)];
        for (i, &n) in c.nodes.iter().enumerate() {
            let masters = sys.node_masters(n, &mut single);
            let src = i * 3;
            for (p, ye_v) in yp.iter().zip(ye) {
                for d in 0..3 {
                    let yval = ye_v[src + d];
                    for &(m, w) in masters {
                        unsafe { *p.0.add(m as usize * 3 + d) += w * yval };
                    }
                }
            }
        }
    }
}

/// Assembled scalar CSR for `K_G = (I_3 ⊗ G_base) + delta_free`, folded through hanging nodes.
/// One parallel row pass computes all 3 displacement axes simultaneously per CSR load with zero color barriers.
pub(super) struct GeometricOp {
    row_nodes: Vec<u32>,
    row_ptr: Vec<u32>,
    col_idx: Vec<u32>,
    vals: Vec<f64>,
    /// Axis-specific held-cell overrides `(cell_idx, delta_per_axis, axes)` where `delta[d] = g_free[d] - g_base`.
    delta_free: Vec<(u32, Box<[[f64; 64]; 3]>, [bool; 3])>,
}

impl GeometricOp {
    pub(super) fn build(sys: &System, matrices: &[[f64; 64]], free: Vec<Option<(Box<[[f64; 64]; 3]>, [bool; 3])>>) -> Self {
        let (row_nodes, act_id) = rows(sys, sys.ndofs / 3, |_| true);
        let n_act = row_nodes.len();
        let (cell_off, cell_list) = incident_cells(sys, &act_id, n_act);
        let (row_ptr, col_idx, vals) = chunked_rows(n_act, 24, 1, |rows, lens, cols, vals| {
            let mut nbrs: Vec<(u32, f64)> = Vec::with_capacity(32);
            let mut single_a = [(0u32, 1.0)];
            let mut single_b = [(0u32, 1.0)];

            #[inline(always)]
            fn add_scalar(nbrs: &mut Vec<(u32, f64)>, col: u32, v: f64) {
                match nbrs.iter_mut().find(|nb| nb.0 == col) {
                    Some((_, acc)) => *acc += v,
                    None => nbrs.push((col, v)),
                }
            }

            for aid in rows {
                let ga = row_nodes[aid];
                nbrs.clear();
                for &ci in &cell_list[cell_off[aid] as usize..cell_off[aid + 1] as usize] {
                    let c = &sys.cells[ci as usize];
                    let g = &matrices[ci as usize];
                    if !sys.hangs(c) {
                        for a in 0..8 {
                            if c.nodes[a] == ga {
                                for b in 0..8 {
                                    add_scalar(&mut nbrs, c.nodes[b], g[b * 8 + a]);
                                }
                            }
                        }
                    } else {
                        for a in 0..8 {
                            for &(m, wa) in sys.node_masters(c.nodes[a], &mut single_a) {
                                if m == ga {
                                    for b in 0..8 {
                                        let gab = wa * g[b * 8 + a];
                                        for &(gb, wb) in sys.node_masters(c.nodes[b], &mut single_b) {
                                            add_scalar(&mut nbrs, gb, gab * wb);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                nbrs.sort_unstable_by_key(|x| x.0);
                let mut count = 0u32;
                for &(col, val) in &nbrs {
                    if val != 0.0 {
                        cols.push(col);
                        vals.push(val);
                        count += 1;
                    }
                }
                lens.push(count);
            }
        });

        let mut delta_free = Vec::new();
        for (ci, f) in free.into_iter().enumerate() {
            if let Some((mut g, axes)) = f
                && axes.iter().any(|&a| a)
            {
                let base = &matrices[ci];
                for d in 0..3 {
                    if axes[d] {
                        for k in 0..64 {
                            g[d][k] -= base[k];
                        }
                    }
                }
                delta_free.push((ci as u32, g, axes));
            }
        }
        GeometricOp { row_nodes, row_ptr, col_idx, vals, delta_free }
    }

    pub(super) fn apply_add_scaled<const M: usize>(&self, sys: &System, xs: &[&[f64]; M], scale: f64, ygs: &mut [&mut [f64]; M]) {
        let n_rows = self.row_nodes.len();
        let yp: [Ptr; M] = std::array::from_fn(|v| Ptr(ygs[v].as_mut_ptr()));
        let tier = simd_tier();
        let run_range = |lo: usize, hi: usize| match tier {
            #[cfg(target_arch = "x86_64")]
            Simd::Avx512 | Simd::Avx2 => unsafe { apply_kg_csr_avx2::<M>(self, lo, hi, xs, scale, &yp) },
            Simd::Scalar => apply_kg_csr_scalar::<M>(self, lo, hi, xs, scale, &yp),
        };
        if n_rows >= PAR_CELLS {
            const CHUNK: usize = 256;
            let n_chunks = n_rows.div_ceil(CHUNK);
            (0..n_chunks).into_par_iter().for_each(|c| {
                let lo = c * CHUNK;
                let hi = (lo + CHUNK).min(n_rows);
                run_range(lo, hi);
            });
        } else {
            run_range(0, n_rows);
        }

        if !self.delta_free.is_empty() {
            for &(ci, ref delta, axes) in &self.delta_free {
                let c = &sys.cells[ci as usize];
                let hanging = sys.hangs(c);
                let ue = gather_cell_3(sys, c, xs, hanging);
                let mut yg = [[0.0; 24]; M];
                for d in 0..3 {
                    if !axes[d] {
                        continue;
                    }
                    let cols = delta[d].as_chunks::<8>().0;
                    for v in 0..M {
                        let mut sum = [-0.0; 8];
                        for (column, j) in cols.iter().zip(0..8) {
                            let u = ue[v][j * 3 + d];
                            for (a, gv) in sum.iter_mut().zip(column) {
                                *a += gv * u;
                            }
                        }
                        for i in 0..8 {
                            yg[v][i * 3 + d] = scale * sum[i];
                        }
                    }
                }
                // SAFETY: serial loop over held-override cells.
                unsafe { scatter_cell_3(sys, c, &yg, &yp, hanging) };
            }
        }
    }
}

fn apply_kg_csr_scalar<const M: usize>(op: &GeometricOp, lo: usize, hi: usize, xs: &[&[f64]; M], scale: f64, yp: &[Ptr; M]) {
    let ptr = &op.row_ptr;
    let cols = &op.col_idx;
    let vals = &op.vals;
    let rnodes = &op.row_nodes;
    for r in lo..hi {
        let s = ptr[r] as usize;
        let e = ptr[r + 1] as usize;
        let mut acc = [[0.0f64; 3]; M];
        for idx in s..e {
            let g = vals[idx];
            let base = cols[idx] as usize * 3;
            for v in 0..M {
                let xv = xs[v];
                acc[v][0] += g * xv[base];
                acc[v][1] += g * xv[base + 1];
                acc[v][2] += g * xv[base + 2];
            }
        }
        let dst = rnodes[r] as usize * 3;
        for (p, av) in yp.iter().zip(&acc) {
            unsafe {
                *p.0.add(dst) += scale * av[0];
                *p.0.add(dst + 1) += scale * av[1];
                *p.0.add(dst + 2) += scale * av[2];
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn apply_kg_csr_avx2<const M: usize>(op: &GeometricOp, lo: usize, hi: usize, xs: &[&[f64]; M], scale: f64, yp: &[Ptr; M]) {
    use std::arch::x86_64::*;
    let ptr = op.row_ptr.as_ptr();
    let cols = op.col_idx.as_ptr();
    let vals = op.vals.as_ptr();
    let rnodes = op.row_nodes.as_ptr();
    let sv = _mm256_set1_pd(scale);
    let mut tmp = [0.0f64; 4];
    for r in lo..hi {
        let s = unsafe { *ptr.add(r) } as usize;
        let e = unsafe { *ptr.add(r + 1) } as usize;
        let mut acc = [_mm256_setzero_pd(); M];
        for idx in s..e {
            let gv = _mm256_set1_pd(unsafe { *vals.add(idx) });
            let base = unsafe { *cols.add(idx) } as usize * 3;
            for v in 0..M {
                let xp = unsafe { xs[v].as_ptr().add(base) };
                let uv = unsafe { _mm256_setr_pd(*xp, *xp.add(1), *xp.add(2), 0.0) };
                acc[v] = _mm256_fmadd_pd(gv, uv, acc[v]);
            }
        }
        let dst = unsafe { *rnodes.add(r) } as usize * 3;
        for v in 0..M {
            unsafe {
                _mm256_storeu_pd(tmp.as_mut_ptr(), _mm256_mul_pd(sv, acc[v]));
                let dstp = yp[v].0.add(dst);
                *dstp += tmp[0];
                *dstp.add(1) += tmp[1];
                *dstp.add(2) += tmp[2];
            }
        }
    }
}
