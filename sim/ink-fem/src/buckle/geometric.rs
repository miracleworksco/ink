//! The geometric (stress) stiffness K_G: per-cell matrices from the prestress, assembled into one CSR.

use crate::element::{poly_basis, shape_dn};
use crate::multigrid::{Coarsest, Multigrid, Transfer};
use crate::system::{PAR_CELLS, Ptr, Simd, System, chunked_rows, incident_of, rows, simd_tier};
use ink_core::V3;
use ink_core::hash::FxMap;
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

/// A scalar nodal CSR assembled from per-cell 8x8 matrices, folded through hanging nodes: K_G's part
/// on every axis alike, or a held cell's override on one axis.
#[derive(Clone)]
pub(super) struct AxisCsr {
    row_nodes: Vec<u32>,
    row_ptr: Vec<u32>,
    col_idx: Vec<u32>,
    vals: Vec<f64>,
}

impl AxisCsr {
    fn empty() -> Self {
        Self { row_nodes: Vec::new(), row_ptr: vec![0], col_idx: Vec::new(), vals: Vec::new() }
    }

    /// Rows for every node (`every_row`: each output entry written) or only those the cells reach.
    fn build(sys: &System, cells: &[(u32, &[f64; 64])], every_row: bool) -> Self {
        let nn = sys.ndofs / 3;
        let (row_nodes, row_of) = if every_row {
            rows(sys, nn, |_| true)
        } else {
            let mut touched = vec![false; nn];
            let mut single = [(0u32, 1.0)];
            for &(ci, _) in cells {
                for &n in &sys.cells[ci as usize].nodes {
                    for &(m, _) in sys.node_masters(n, &mut single) {
                        touched[m as usize] = true;
                    }
                }
            }
            rows(sys, nn, |n| touched[n])
        };
        let n_rows = row_nodes.len();
        if n_rows == 0 {
            return Self::empty();
        }
        let (cell_off, cell_list) = incident_of(sys, &row_of, n_rows, cells.iter().map(|c| c.0));
        let (row_ptr, col_idx, vals) = chunked_rows(n_rows, 24, 1, |rows, lens, cols, vals| {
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

            for rid in rows {
                let ga = row_nodes[rid];
                nbrs.clear();
                for &li in &cell_list[cell_off[rid] as usize..cell_off[rid + 1] as usize] {
                    let (ci, g) = cells[li as usize];
                    let c = &sys.cells[ci as usize];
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
        Self { row_nodes, row_ptr, col_idx, vals }
    }

    fn apply_add_axis<const M: usize>(&self, axis: usize, xs: &[&[f64]; M], scale: f64, yp: &[Ptr; M]) {
        let n_rows = self.row_nodes.len();
        if n_rows == 0 {
            return;
        }
        let run_range = |lo: usize, hi: usize| {
            let ptr = &self.row_ptr;
            let cols = &self.col_idx;
            let vals = &self.vals;
            let rnodes = &self.row_nodes;
            for r in lo..hi {
                let s = ptr[r] as usize;
                let e = ptr[r + 1] as usize;
                let mut acc = [0.0f64; M];
                for idx in s..e {
                    let g = vals[idx];
                    let dof = cols[idx] as usize * 3 + axis;
                    for v in 0..M {
                        acc[v] += g * xs[v][dof];
                    }
                }
                let dst = rnodes[r] as usize * 3 + axis;
                for (p, &av) in yp.iter().zip(&acc) {
                    // SAFETY: each row has a distinct node id.
                    unsafe { *p.0.add(dst) += scale * av };
                }
            }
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
    }
    /// Restricts a scalar nodal CSR matrix `G` through one multigrid transfer `P` to `P^T G P`.
    fn restrict(&self, t: &Transfer) -> Self {
        if self.row_nodes.is_empty() || self.vals.is_empty() {
            return Self::empty();
        }
        let n_fine = t.rows.len() - 1;
        let n_coarse = t.t_rows.len() - 1;
        let mut row_of = vec![u32::MAX; n_fine];
        for (r, &node) in self.row_nodes.iter().enumerate() {
            row_of[node as usize] = r as u32;
        }
        // Build `P^T G P` row-by-row in parallel chunks over coarse rows.
        const CHUNK: usize = 256;
        let n_chunks = n_coarse.div_ceil(CHUNK);
        let build_chunk = |ci: usize| {
            let lo = ci * CHUNK;
            let hi = (lo + CHUNK).min(n_coarse);
            let mut rnodes = Vec::with_capacity(hi - lo);
            let mut lens = Vec::with_capacity(hi - lo);
            let mut cols = Vec::with_capacity((hi - lo) * 24);
            let mut vals = Vec::with_capacity((hi - lo) * 24);
            let mut tmp_fine: FxMap<u32, f64> = FxMap::default();
            let mut tmp_coarse: Vec<(u32, f64)> = Vec::with_capacity(32);
            for c in lo..hi {
                tmp_fine.clear();
                let ts = t.t_rows[c] as usize;
                let te = t.t_rows[c + 1] as usize;
                for idx in ts..te {
                    let f = t.t_cols[idx] as usize;
                    let r = row_of[f];
                    if r == u32::MAX {
                        continue;
                    }
                    let wf = t.t_w[idx];
                    let gs = self.row_ptr[r as usize] as usize;
                    let ge = self.row_ptr[r as usize + 1] as usize;
                    for gidx in gs..ge {
                        let j = self.col_idx[gidx];
                        *tmp_fine.entry(j).or_insert(0.0) += wf * self.vals[gidx];
                    }
                }
                if tmp_fine.is_empty() {
                    continue;
                }
                tmp_coarse.clear();
                for (&j, &vj) in &tmp_fine {
                    if vj == 0.0 {
                        continue;
                    }
                    let ps = t.rows[j as usize] as usize;
                    let pe = t.rows[j as usize + 1] as usize;
                    for pidx in ps..pe {
                        let c2 = t.cols[pidx];
                        let add = vj * t.w[pidx];
                        match tmp_coarse.iter_mut().find(|x| x.0 == c2) {
                            Some((_, acc)) => *acc += add,
                            None => tmp_coarse.push((c2, add)),
                        }
                    }
                }
                tmp_coarse.sort_unstable_by_key(|x| x.0);
                let mut count = 0u32;
                for &(c2, v) in &tmp_coarse {
                    if v != 0.0 {
                        cols.push(c2);
                        vals.push(v);
                        count += 1;
                    }
                }
                if count > 0 {
                    rnodes.push(c as u32);
                    lens.push(count);
                }
            }
            (rnodes, lens, cols, vals)
        };
        let parts: Vec<_> = if n_coarse >= PAR_CELLS { (0..n_chunks).into_par_iter().map(build_chunk).collect() } else { (0..n_chunks).map(build_chunk).collect() };
        let total_rows: usize = parts.iter().map(|p| p.0.len()).sum();
        let total_nnz: usize = parts.iter().map(|p| p.2.len()).sum();
        let mut row_nodes = Vec::with_capacity(total_rows);
        let mut row_ptr = Vec::with_capacity(total_rows + 1);
        let mut col_idx = Vec::with_capacity(total_nnz);
        let mut vals = Vec::with_capacity(total_nnz);
        let mut acc = 0u32;
        row_ptr.push(0);
        for (rn, ls, cs, vs) in parts {
            row_nodes.extend_from_slice(&rn);
            for l in ls {
                acc += l;
                row_ptr.push(acc);
            }
            col_idx.extend_from_slice(&cs);
            vals.extend_from_slice(&vs);
        }
        Self { row_nodes, row_ptr, col_idx, vals }
    }
}

/// Exact Galerkin coarsest-level geometric stiffness `K_{G,L} = P^T K_G P` (plus restricted free-turn forces).
pub(super) struct CoarsestKg {
    base: AxisCsr,
    delta: [AxisCsr; 3],
    turns: Vec<Vec<f64>>,
}

impl CoarsestKg {
    pub(super) fn build(mg: &Multigrid, g_op: &GeometricOp, turns: &[(Vec<f64>, Vec<f64>)]) -> Self {
        let transfers = mg.transfers();
        let (mut base, mut delta) = (g_op.base.clone(), g_op.delta.clone());
        let mut turns_c: Vec<Vec<f64>> = turns.iter().map(|(_, f)| f.clone()).collect();
        for t in transfers {
            let n_coarse = t.t_rows.len() - 1;
            base = base.restrict(t);
            for d in 0..3 {
                if !delta[d].row_nodes.is_empty() {
                    delta[d] = delta[d].restrict(t);
                }
            }
            for f in &mut turns_c {
                *f = t.restrict(3, f, n_coarse);
            }
        }
        Self { base, delta, turns: turns_c }
    }

    /// Builds an SPD Cholesky factor for `A_L = K_L + (sign * x) * K_{G,L} - x * sum (t_k t_k^T)`.
    pub(super) fn shifted_coarsest(&self, sys: &System, mg: &Multigrid, sign: f64, x: f64) -> Option<Coarsest> {
        let scale = sign * x;
        let scaled_turns: Vec<Vec<f64>> = if x > 0.0 {
            let sx = x.sqrt();
            self.turns.iter().map(|f| f.iter().map(|&v| sx * v).collect()).collect()
        } else {
            Vec::new()
        };
        mg.build_shifted_coarsest(
            sys,
            |add| {
                for r in 0..self.base.row_nodes.len() {
                    let nr = self.base.row_nodes[r] as usize * 3;
                    let s = self.base.row_ptr[r] as usize;
                    let e = self.base.row_ptr[r + 1] as usize;
                    for idx in s..e {
                        let nc = self.base.col_idx[idx] as usize * 3;
                        let v = scale * self.base.vals[idx];
                        add(nr, nc, v);
                        add(nr + 1, nc + 1, v);
                        add(nr + 2, nc + 2, v);
                    }
                }
                for d in 0..3 {
                    let dc = &self.delta[d];
                    for r in 0..dc.row_nodes.len() {
                        let nr = dc.row_nodes[r] as usize * 3 + d;
                        let s = dc.row_ptr[r] as usize;
                        let e = dc.row_ptr[r + 1] as usize;
                        for idx in s..e {
                            let nc = dc.col_idx[idx] as usize * 3 + d;
                            add(nr, nc, scale * dc.vals[idx]);
                        }
                    }
                }
            },
            scaled_turns,
        )
    }
}

/// Assembled scalar CSR for `K_G = (I_3 ⊗ base) + sum_d (e_d e_d^T ⊗ delta[d])`, folded through hanging nodes.
/// One parallel row pass computes all 3 displacement axes simultaneously per CSR load with zero color barriers.
pub(super) struct GeometricOp {
    base: AxisCsr,
    /// Held cells' per-axis overrides, less `base`'s part.
    delta: [AxisCsr; 3],
}

impl GeometricOp {
    pub(super) fn build(sys: &System, matrices: &[[f64; 64]], free: Vec<Option<(Box<[[f64; 64]; 3]>, [bool; 3])>>) -> Self {
        let cells: Vec<(u32, &[f64; 64])> = matrices.par_iter().enumerate().filter(|(_, g)| g.iter().any(|&v| v != 0.0)).map(|(ci, g)| (ci as u32, g)).collect();
        let base = AxisCsr::build(sys, &cells, true);
        let mut per_axis: [Vec<(u32, [f64; 64])>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for (ci, f) in free.into_iter().enumerate() {
            let Some((g, axes)) = f else { continue };
            for d in (0..3).filter(|&d| axes[d]) {
                let delta: [f64; 64] = std::array::from_fn(|k| g[d][k] - matrices[ci][k]);
                if delta.iter().any(|&v| v != 0.0) {
                    per_axis[d].push((ci as u32, delta));
                }
            }
        }
        let delta = per_axis.map(|cells| AxisCsr::build(sys, &cells.iter().map(|(ci, g)| (*ci, g)).collect::<Vec<_>>(), false));
        GeometricOp { base, delta }
    }

    /// Writes `ygs[v] = scale * K_G * xs[v]` directly (overwriting `ygs`, avoiding a separate zero-fill pass).
    pub(super) fn apply_scaled<const M: usize>(&self, sys: &System, xs: &[&[f64]; M], scale: f64, ygs: &mut [&mut [f64]; M]) {
        if !sys.hang_of.is_empty() {
            for yg in ygs.iter_mut() {
                for (n, &h) in sys.hang_of.iter().enumerate() {
                    if h != u32::MAX {
                        let base = n * 3;
                        yg[base] = 0.0;
                        yg[base + 1] = 0.0;
                        yg[base + 2] = 0.0;
                    }
                }
            }
        }
        self.apply_inner::<M, false>(xs, scale, ygs);
    }

    /// Adds `ygs[v] += scale * K_G * xs[v]`.
    pub(super) fn apply_add_scaled<const M: usize>(&self, xs: &[&[f64]; M], scale: f64, ygs: &mut [&mut [f64]; M]) {
        self.apply_inner::<M, true>(xs, scale, ygs);
    }

    fn apply_inner<const M: usize, const ADD: bool>(&self, xs: &[&[f64]; M], scale: f64, ygs: &mut [&mut [f64]; M]) {
        let n_rows = self.base.row_nodes.len();
        let yp: [Ptr; M] = std::array::from_fn(|v| Ptr(ygs[v].as_mut_ptr()));
        let tier = simd_tier();
        let run_range = |lo: usize, hi: usize| match tier {
            #[cfg(target_arch = "x86_64")]
            Simd::Avx512 | Simd::Avx2 => unsafe { apply_kg_csr_avx2::<M, ADD>(&self.base, lo, hi, xs, scale, &yp) },
            Simd::Scalar => apply_kg_csr_scalar::<M, ADD>(&self.base, lo, hi, xs, scale, &yp),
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

        for (d, delta) in self.delta.iter().enumerate() {
            delta.apply_add_axis::<M>(d, xs, scale, &yp);
        }
    }
}

fn apply_kg_csr_scalar<const M: usize, const ADD: bool>(op: &AxisCsr, lo: usize, hi: usize, xs: &[&[f64]; M], scale: f64, yp: &[Ptr; M]) {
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
                if ADD {
                    *p.0.add(dst) += scale * av[0];
                    *p.0.add(dst + 1) += scale * av[1];
                    *p.0.add(dst + 2) += scale * av[2];
                } else {
                    *p.0.add(dst) = scale * av[0];
                    *p.0.add(dst + 1) = scale * av[1];
                    *p.0.add(dst + 2) = scale * av[2];
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn apply_kg_csr_avx2<const M: usize, const ADD: bool>(op: &AxisCsr, lo: usize, hi: usize, xs: &[&[f64]; M], scale: f64, yp: &[Ptr; M]) {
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
                if ADD {
                    *dstp += tmp[0];
                    *dstp.add(1) += tmp[1];
                    *dstp.add(2) += tmp[2];
                } else {
                    *dstp = tmp[0];
                    *dstp.add(1) = tmp[1];
                    *dstp.add(2) = tmp[2];
                }
            }
        }
    }
}
