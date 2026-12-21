//! Reverse Cuthill-McKee (RCM) skyline (profile) Cholesky direct solver for coarsest multigrid levels.
//!
//! Slender, thin-walled, curved, and truss structures have small 1D/2D nodal graph bandwidth under RCM
//! ordering, allowing exact direct solves up to ~4,500 DOFs in a few milliseconds (factor) and
//! sub-millisecond (solve) while eliminating coarse-grid bending/shear locking.

use crate::eigen::dense_sym_eigen;
use crate::system::System;
use std::collections::VecDeque;

/// Maximum skyline entries (2.5M f64s = 20 MB) and factorization work (~250M FMAs, <15 ms).
const MAX_SKYLINE_NNZ: usize = 2_500_000;
const MAX_SKYLINE_WORK: u64 = 250_000_000;

/// Maximum rank of the Woodbury update, and maximum positive rigid-hold `sys.lowrank` terms
/// handled via skyline+Woodbury (at most 6 rigid modes per floating body).
const MAX_WOODBURY_RANK: usize = 32;
const MAX_LOWRANK_SKYLINE: usize = 6;

/// Exact symmetric Sherman-Morrison-Woodbury rank-`k` update/downdate of an SPD skyline factor `A_1`:
/// `A = A_1 + U Sigma U^T` (`Sigma = diag(±1)`), SPD iff `M = Sigma + U^T A_1^{-1} U` has the same
/// inertia `(n_pos, n_neg)` as `Sigma` (Sylvester's law of inertia), giving
/// `A^{-1} = A_1^{-1} - V M^{-1} V^T` with `V = A_1^{-1} U`.
struct WoodburyStage {
    /// Scaled columns `u_m = sqrt(|w_m|) * g_m` in original DOF ordering.
    u: Vec<Vec<f64>>,
    /// Columns `v_m = A_1^{-1} u_m`.
    v: Vec<Vec<f64>>,
    /// Eigenvectors `Q` of `M` (`k x k`, column `c` at `evec[r * k + c]`).
    evec: Vec<f64>,
    /// Reciprocal eigenvalues `1.0 / ev_c` of `M`.
    inv_ev: Vec<f64>,
}

impl WoodburyStage {
    fn build(terms: Vec<(f64, Vec<f64>)>, mut solve_prev: impl FnMut(&[f64], &mut [f64])) -> Option<Self> {
        let mut u: Vec<Vec<f64>> = Vec::with_capacity(terms.len());
        let mut sigma: Vec<f64> = Vec::with_capacity(terms.len());
        for (w, mut g) in terms {
            if w == 0.0 || !w.is_finite() {
                continue;
            }
            let s = w.abs().sqrt();
            if !(s > 0.0 && s.is_finite()) {
                continue;
            }
            let mut norm2 = 0.0;
            for x in &mut g {
                *x *= s;
                norm2 += *x * *x;
            }
            if !(norm2 > 0.0 && norm2.is_finite()) {
                continue;
            }
            u.push(g);
            sigma.push(if w > 0.0 { 1.0 } else { -1.0 });
        }
        let k = u.len();
        if k == 0 {
            return None;
        }
        if k > MAX_WOODBURY_RANK {
            return None;
        }
        let n = u[0].len();
        let v: Vec<Vec<f64>> = u
            .iter()
            .map(|um| {
                let mut vm = vec![0.0; n];
                solve_prev(um, &mut vm);
                vm
            })
            .collect();
        let mut m_mat = vec![0.0; k * k];
        for i in 0..k {
            for j in i..k {
                let d_ij: f64 = u[i].iter().zip(&v[j]).map(|(a, b)| a * b).sum();
                let d_ji: f64 = if i == j { d_ij } else { u[j].iter().zip(&v[i]).map(|(a, b)| a * b).sum() };
                let val = 0.5 * (d_ij + d_ji) + if i == j { sigma[i] } else { 0.0 };
                if !val.is_finite() {
                    return None;
                }
                m_mat[i * k + j] = val;
                m_mat[j * k + i] = val;
            }
        }
        let n_pos_want = sigma.iter().filter(|&&s| s > 0.0).count();
        let n_neg_want = k - n_pos_want;
        // For pure positive updates (`n_neg_want == 0`), an exploded entry in `I + U^T A_0^{-1} U`
        // indicates a near-singular base `A_0` (roundoff pivot on a free rigid mode); reject so
        // `factor_skyline` switches to the well-conditioned pinned factorization.
        if n_neg_want == 0 && m_mat.iter().any(|v| v.abs() > 1e6) {
            return None;
        }
        // Symmetrically equilibrate `M_hat = S M S` (Ruiz scaling) when positive holds are present
        // so `M` with mixed force/pin scales (e.g. global rigid hold + local diagonal pin) retains
        // full accuracy; `M^{-1} = (S Q) Lambda^{-1} (S Q)^T` preserves Sylvester inertia exactly.
        let mut s_eq = vec![1.0_f64; k];
        let mut m_hat = m_mat;
        if n_pos_want > 0 {
            for _ in 0..4 {
                for i in 0..k {
                    let row_max = (0..k).map(|j| (s_eq[i] * s_eq[j] * m_hat[i * k + j]).abs()).fold(0.0_f64, f64::max);
                    if !(row_max > 0.0 && row_max.is_finite()) {
                        return None;
                    }
                    s_eq[i] /= row_max.sqrt();
                }
            }
            for i in 0..k {
                for j in 0..k {
                    m_hat[i * k + j] *= s_eq[i] * s_eq[j];
                }
            }
        }
        let (ev, mut evec) = dense_sym_eigen(&m_hat, k);
        let max_abs = ev.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
        if !(max_abs > 0.0 && max_abs.is_finite()) {
            return None;
        }
        // For pure downdates (`n_pos_want == 0`), preserve the strict `> 1e-3` definiteness margin.
        let min_abs = if n_pos_want == 0 { 1e-3 } else { 1e-6 * max_abs };
        let mut n_pos = 0usize;
        let mut n_neg = 0usize;
        let mut inv_ev = Vec::with_capacity(k);
        for &e in &ev {
            if !e.is_finite() || e.abs() <= min_abs {
                return None;
            }
            if e > 0.0 {
                n_pos += 1;
            } else {
                n_neg += 1;
            }
            inv_ev.push(1.0 / e);
        }
        if n_pos != n_pos_want || n_neg != n_neg_want {
            return None;
        }
        if n_pos_want > 0 {
            for r in 0..k {
                let sr = s_eq[r];
                for c in 0..k {
                    evec[r * k + c] *= sr;
                }
            }
        }
        Some(Self { u, v, evec, inv_ev })
    }

    /// `z <- z - V M^{-1} U^T z` for each `z` already `A_1^{-1} b`.
    fn apply_in_place<const M: usize>(&self, out: &mut [&mut [f64]; M]) {
        let k = self.u.len();
        let mut w = [0.0f64; MAX_WOODBURY_RANK];
        let mut y = [0.0f64; MAX_WOODBURY_RANK];
        let mut coeff = [0.0f64; MAX_WOODBURY_RANK];
        for z in out.iter_mut() {
            for (wi, ui) in w[..k].iter_mut().zip(&self.u) {
                *wi = ui.iter().zip(z.iter()).map(|(a, b)| a * b).sum();
            }
            for c in 0..k {
                let mut s = 0.0;
                for r in 0..k {
                    s += self.evec[r * k + c] * w[r];
                }
                y[c] = s * self.inv_ev[c];
            }
            for r in 0..k {
                let mut s = 0.0;
                let row = &self.evec[r * k..r * k + k];
                for c in 0..k {
                    s += row[c] * y[c];
                }
                coeff[r] = s;
            }
            for (&c, vi) in coeff[..k].iter().zip(&self.v) {
                if c != 0.0 {
                    z.iter_mut().zip(vi).for_each(|(z, v)| *z -= c * v);
                }
            }
        }
    }
}

/// Lower-triangular skyline Cholesky factor `P A_0 P^T = L L^T` under an RCM permutation,
/// optionally with an exact Woodbury downdate `A = A_0 - U U^T`.
pub(crate) struct SkylineFactor {
    profile: SkylineProfile,
    /// Lower-triangular factor `L` stored row-by-row from `first_col[i]..=i`.
    l: Vec<f64>,
    /// Reciprocal of each diagonal entry `1.0 / L[i, i]`.
    inv_diag: Vec<f64>,
    downdate: Option<WoodburyStage>,
}

/// Symbolic RCM ordering and skyline profile built from a `System`'s structural graph.
#[derive(Clone)]
pub(crate) struct SkylineProfile {
    n: usize,
    perm: Vec<u32>,
    inv_perm: Vec<u32>,
    first_col: Vec<u32>,
    row_off: Vec<usize>,
}

impl SkylineProfile {
    /// Builds an RCM skyline profile if `sys` has no low-rank terms and fits within memory/work
    /// caps. Existing profiles can later factor up to `MAX_LOWRANK_SKYLINE` positive rigid-body
    /// holds (e.g. across mirror parity sectors in `Multigrid::update_cut_deltas`) via
    /// `factor_skyline`.
    pub(crate) fn build(sys: &System) -> Option<Self> {
        let n = sys.ndofs;
        let nd = sys.ndof;
        if n == 0 || !n.is_multiple_of(nd) || !sys.lowrank.is_empty() {
            return None;
        }
        let nn = n / nd;
        let mut adj: Vec<Vec<u32>> = vec![Vec::new(); nn];
        let mut s_a = [(0u32, 1.0)];
        let mut cell_nodes: Vec<u32> = Vec::with_capacity(16);
        for c in &sys.cells {
            cell_nodes.clear();
            if !sys.hangs(c) {
                cell_nodes.extend_from_slice(&c.nodes);
            } else {
                for &na in &c.nodes {
                    for &(ga, _) in sys.node_masters(na, &mut s_a) {
                        if !cell_nodes.contains(&ga) {
                            cell_nodes.push(ga);
                        }
                    }
                }
            }
            for i in 0..cell_nodes.len() {
                let u = cell_nodes[i] as usize;
                for j in (i + 1)..cell_nodes.len() {
                    let v = cell_nodes[j];
                    if u != v as usize {
                        adj[u].push(v);
                        adj[v as usize].push(u as u32);
                    }
                }
            }
        }
        if let Some(e) = &sys.across {
            for (r, c, _) in e.entries() {
                let (u, v) = (r / nd, c / nd);
                if u != v {
                    adj[u].push(v as u32);
                    adj[v].push(u as u32);
                }
            }
        }
        for nbrs in &mut adj {
            nbrs.sort_unstable();
            nbrs.dedup();
        }
        // Reverse Cuthill-McKee ordering on the nodal graph.
        let deg: Vec<usize> = adj.iter().map(Vec::len).collect();
        for nbrs in &mut adj {
            nbrs.sort_unstable_by_key(|&v| (deg[v as usize], v));
        }
        let mut visited = vec![false; nn];
        let mut node_perm = Vec::with_capacity(nn);
        let mut comp = Vec::new();
        let mut queue = VecDeque::new();
        let mut level = vec![u32::MAX; nn];
        let mut touched = Vec::new();

        for seed in 0..nn {
            if visited[seed] {
                continue;
            }
            if adj[seed].is_empty() {
                visited[seed] = true;
                node_perm.push(seed as u32);
                continue;
            }
            // George-Liu pseudo-peripheral node finder (2 BFS rounds).
            let mut root = seed;
            let mut best_ecc = 0u32;
            for _ in 0..3 {
                touched.clear();
                queue.clear();
                level[root] = 0;
                touched.push(root);
                queue.push_back(root);
                let mut max_d = 0u32;
                while let Some(u) = queue.pop_front() {
                    let du = level[u];
                    if du > max_d {
                        max_d = du;
                    }
                    for &v in &adj[u] {
                        let vu = v as usize;
                        if level[vu] == u32::MAX {
                            level[vu] = du + 1;
                            touched.push(vu);
                            queue.push_back(vu);
                        }
                    }
                }
                let next_root = touched.iter().copied().filter(|&u| level[u] == max_d).min_by_key(|&u| (deg[u], u)).unwrap_or(root);
                for &u in &touched {
                    level[u] = u32::MAX;
                }
                if max_d > best_ecc {
                    best_ecc = max_d;
                    root = next_root;
                } else {
                    break;
                }
            }
            // Cuthill-McKee BFS from `root`, then reverse.
            comp.clear();
            queue.clear();
            visited[root] = true;
            queue.push_back(root);
            while let Some(u) = queue.pop_front() {
                comp.push(u as u32);
                for &v in &adj[u] {
                    let vu = v as usize;
                    if !visited[vu] {
                        visited[vu] = true;
                        queue.push_back(vu);
                    }
                }
            }
            comp.reverse();
            node_perm.extend_from_slice(&comp);
        }

        let mut inv_node = vec![0u32; nn];
        for (new_u, &old_u) in node_perm.iter().enumerate() {
            inv_node[old_u as usize] = new_u as u32;
        }
        let mut perm = vec![0u32; n];
        let mut inv_perm = vec![0u32; n];
        for (new_u, &old_u) in node_perm.iter().enumerate() {
            for d in 0..nd {
                let old_dof = old_u as usize * nd + d;
                let new_dof = new_u * nd + d;
                perm[new_dof] = old_dof as u32;
                inv_perm[old_dof] = new_dof as u32;
            }
        }
        let mut first_col = vec![0u32; n];
        let mut row_off = Vec::with_capacity(n + 1);
        row_off.push(0);
        let mut nnz = 0usize;
        let mut work = 0u64;
        for new_u in 0..nn {
            let old_u = node_perm[new_u] as usize;
            let mut min_nb = new_u as u32;
            for &old_v in &adj[old_u] {
                min_nb = min_nb.min(inv_node[old_v as usize]);
            }
            let fc = min_nb * nd as u32;
            for d in 0..nd {
                let row = new_u * nd + d;
                first_col[row] = fc;
                let len = row - fc as usize + 1;
                nnz += len;
                let bw = (len - 1) as u64;
                work = work.saturating_add(bw * bw);
                row_off.push(nnz);
            }
        }
        if nnz > MAX_SKYLINE_NNZ || work > MAX_SKYLINE_WORK {
            return None;
        }
        Some(Self { n, perm, inv_perm, first_col, row_off })
    }

    /// Expands this profile's skyline envelope to include extra symmetric entries `(old_r, old_c)`.
    pub(crate) fn expanded_with(&self, mut visit: impl FnMut(&mut dyn FnMut(usize, usize))) -> Option<Self> {
        let mut first_col = self.first_col.clone();
        visit(&mut |old_r, old_c| {
            let nr = self.inv_perm[old_r] as usize;
            let nc = self.inv_perm[old_c] as usize;
            let (hi, lo) = if nr >= nc { (nr, nc) } else { (nc, nr) };
            if (lo as u32) < first_col[hi] {
                first_col[hi] = lo as u32;
            }
        });
        let mut row_off = Vec::with_capacity(self.n + 1);
        row_off.push(0);
        let mut nnz = 0usize;
        let mut work = 0u64;
        for row in 0..self.n {
            let len = row - first_col[row] as usize + 1;
            nnz += len;
            let bw = (len - 1) as u64;
            work = work.saturating_add(bw * bw);
            row_off.push(nnz);
        }
        if nnz > MAX_SKYLINE_NNZ || work > MAX_SKYLINE_WORK {
            return None;
        }
        Some(Self { n: self.n, perm: self.perm.clone(), inv_perm: self.inv_perm.clone(), first_col, row_off })
    }

    #[inline]
    pub(crate) fn add_entry(&self, vals: &mut [f64], old_r: usize, old_c: usize, v: f64) -> bool {
        let nr = self.inv_perm[old_r] as usize;
        let nc = self.inv_perm[old_c] as usize;
        if nr < nc {
            return true;
        }
        let fc = self.first_col[nr] as usize;
        if nc < fc {
            return false;
        }
        vals[self.row_off[nr] + (nc - fc)] += v;
        true
    }

    /// Assembles the lower-triangular skyline entries of `sys` (which has no low-rank terms: `build`).
    pub(crate) fn assemble_system(&self, sys: &System) -> Vec<f64> {
        let nd = sys.ndof;
        let mut vals = vec![0.0; *self.row_off.last().unwrap_or(&0)];
        let mut s_a = [(0u32, 1.0)];
        let mut s_b = [(0u32, 1.0)];
        for c in &sys.cells {
            let (k, s) = sys.matrix(c);
            for (ni, &na) in c.nodes.iter().enumerate() {
                let ma = sys.node_masters(na, &mut s_a);
                for (nj, &nb) in c.nodes.iter().enumerate() {
                    let mb = sys.node_masters(nb, &mut s_b);
                    for &(ga, wa) in ma {
                        for &(gb, wb) in mb {
                            let sw = s * wa * wb;
                            let base_r = ga as usize * nd;
                            let base_c = gb as usize * nd;
                            for di in 0..nd {
                                let i = ni * nd + di;
                                let old_r = base_r + di;
                                let nr = self.inv_perm[old_r] as usize;
                                let fc = self.first_col[nr] as usize;
                                let roff = self.row_off[nr];
                                for dj in 0..nd {
                                    let nc = self.inv_perm[base_c + dj] as usize;
                                    if nr >= nc {
                                        let j = nj * nd + dj;
                                        vals[roff + (nc - fc)] += sw * k[j * sys.ne + i];
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        for (m, &h) in sys.hang_of.iter().enumerate() {
            if h != u32::MAX {
                for d in 0..nd {
                    let nr = self.inv_perm[m * nd + d] as usize;
                    vals[self.row_off[nr + 1] - 1] = 1.0;
                }
            }
        }
        if let Some(e) = &sys.across {
            for (r, c, v) in e.entries() {
                let _ = self.add_entry(&mut vals, r, c, v);
            }
        }
        for (i, &s) in sys.shift.iter().enumerate() {
            if s != 0.0 {
                let nr = self.inv_perm[i] as usize;
                vals[self.row_off[nr + 1] - 1] += s;
            }
        }
        vals
    }
}

/// In-place lower-triangular skyline Cholesky `A = L L^T`, returning `inv_diag` if SPD.
fn cholesky_in_place(profile: &SkylineProfile, vals: &mut [f64]) -> Option<Vec<f64>> {
    let n = profile.n;
    let mut inv_diag = vec![0.0; n];
    let (first_col, row_off) = (&profile.first_col, &profile.row_off);
    for i in 0..n {
        let fi = first_col[i] as usize;
        let off_i = row_off[i];
        let diag_idx = row_off[i + 1] - 1;
        for j in fi..i {
            let fj = first_col[j] as usize;
            let off_j = row_off[j];
            let k0 = fi.max(fj);
            let len = j - k0;
            let mut s = vals[off_i + (j - fi)];
            if len > 0 {
                let ai = &vals[off_i + (k0 - fi)..off_i + (j - fi)];
                let aj = &vals[off_j + (k0 - fj)..off_j + (j - fj)];
                let mut acc0 = 0.0;
                let mut acc1 = 0.0;
                let mut acc2 = 0.0;
                let mut acc3 = 0.0;
                let mut k = 0;
                while k + 4 <= len {
                    acc0 += ai[k] * aj[k];
                    acc1 += ai[k + 1] * aj[k + 1];
                    acc2 += ai[k + 2] * aj[k + 2];
                    acc3 += ai[k + 3] * aj[k + 3];
                    k += 4;
                }
                let mut acc = (acc0 + acc1) + (acc2 + acc3);
                while k < len {
                    acc += ai[k] * aj[k];
                    k += 1;
                }
                s -= acc;
            }
            vals[off_i + (j - fi)] = s * inv_diag[j];
        }
        let row_strict = &vals[off_i..diag_idx];
        let mut sum2 = 0.0;
        for &v in row_strict {
            sum2 += v * v;
        }
        let v = vals[diag_idx] - sum2;
        if !(v > 0.0 && v.is_finite()) {
            return None;
        }
        let d = v.sqrt();
        vals[diag_idx] = d;
        inv_diag[i] = 1.0 / d;
    }
    Some(inv_diag)
}

/// Factors a lower-triangular skyline matrix `A_0` plus `lowrank` (`sum w g g^T`) minus `downdate`
/// (`sum u u^T`). If `A_0` alone is singular (or nearly singular from unpinned rigid modes so the
/// unpinned Woodbury stage is ill-conditioned), adds temporary sparse diagonal pins at linearly
/// independent peak DOFs of the positive `lowrank` modes and removes them in the exact Woodbury
/// stage (verified SPD by Sylvester's law of inertia).
pub(crate) fn factor_skyline(profile: SkylineProfile, vals: Vec<f64>, lowrank: &[(f64, Vec<f64>)], downdate: Vec<Vec<f64>>) -> Option<SkylineFactor> {
    if lowrank.len() > MAX_LOWRANK_SKYLINE || lowrank.iter().any(|(w, _)| *w < 0.0) {
        return None;
    }
    let n = profile.n;
    let has_pos_lr = lowrank.iter().any(|(w, _)| *w > 0.0);
    let try_build = |mut a_vals: Vec<f64>, extra_pins: Vec<(f64, Vec<f64>)>| -> Option<SkylineFactor> {
        let mut wb_terms: Vec<(f64, Vec<f64>)> = Vec::with_capacity(lowrank.len() + downdate.len() + extra_pins.len());
        for (w, g) in lowrank {
            if *w != 0.0 {
                wb_terms.push((*w, g.clone()));
            }
        }
        for u in &downdate {
            wb_terms.push((-1.0, u.clone()));
        }
        wb_terms.extend(extra_pins);
        if wb_terms.len() > MAX_WOODBURY_RANK {
            return None;
        }
        let inv_diag = cholesky_in_place(&profile, &mut a_vals)?;
        let mut factor = SkylineFactor { profile: profile.clone(), l: a_vals, inv_diag, downdate: None };
        if !wb_terms.is_empty() {
            let mut work = [vec![0.0; n]];
            factor.downdate = Some(WoodburyStage::build(wb_terms, |b, out| factor.solve_many([b], &mut [out], &mut work))?);
        }
        Some(factor)
    };

    if !has_pos_lr {
        return try_build(vals, Vec::new());
    }
    if let Some(f) = try_build(vals.clone(), Vec::new()) {
        return Some(f);
    }

    // Pick linearly independent pin DOFs via Gaussian elimination with complete pivoting on
    // the positive low-rank mode matrix G, weighted by `1 / diag` so we pick *free* rigid-mode
    // DOFs (since `sys.hold` stores `h = D g`, raw `|h_i|` peaks at already-clamped nodes!).
    let mut raw = vals;
    let base_diag: Vec<f64> = (0..n)
        .map(|i| {
            let nr = profile.inv_perm[i] as usize;
            raw[profile.row_off[nr + 1] - 1].abs()
        })
        .collect();
    let mut cols: Vec<(f64, Vec<f64>)> = lowrank
        .iter()
        .filter(|(w, g)| *w > 0.0 && w.is_finite() && g.len() == n)
        .filter_map(|(w, g)| {
            let norm2: f64 = g.iter().map(|v| v * v).sum();
            (norm2 > 0.0 && norm2.is_finite()).then(|| (*w * norm2, g.iter().map(|v| v / norm2.sqrt()).collect::<Vec<f64>>()))
        })
        .collect();
    let mut pinned = vec![false; n];
    let mut extra_pins: Vec<(f64, Vec<f64>)> = Vec::new();
    let m = cols.len();
    for step in 0..m {
        let mut best_col = step;
        let mut best_dof = None;
        let mut best_score = 0.0_f64;
        for c in step..m {
            for (i, &v) in cols[c].1.iter().enumerate() {
                let a = v.abs();
                let d = base_diag[i];
                let score = if d > 0.0 && d.is_finite() { a / d.sqrt() } else { a };
                if !pinned[i] && score > best_score {
                    best_score = score;
                    best_col = c;
                    best_dof = Some(i);
                }
            }
        }
        let Some(p) = best_dof else { break };
        let piv = cols[best_col].1[p];
        if !(piv.abs() > 1e-12) {
            break;
        }
        cols.swap(step, best_col);
        pinned[p] = true;
        let scale_w = cols[step].0;
        let nr = profile.inv_perm[p] as usize;
        let diag_idx = profile.row_off[nr + 1] - 1;
        let diag_p = base_diag[p];
        let ideal = scale_w / (piv * piv);
        // Never exceed `diag_p` so `A_1 = A_0 + alpha e_p e_p^T` stays well-conditioned
        // and the negative Woodbury eigenvalue stays O(-1) instead of collapsing to -O(diag_p / alpha).
        let alpha = if diag_p > 0.0 && diag_p.is_finite() { ideal.clamp(1e-2 * diag_p, diag_p) } else { ideal };
        if alpha > 0.0 && alpha.is_finite() {
            raw[diag_idx] += alpha;
            let mut e_p = vec![0.0; n];
            e_p[p] = 1.0;
            extra_pins.push((-alpha, e_p));
        }
        let (head, tail) = cols.split_at_mut(step + 1);
        let piv_vec = &head[step].1;
        for (_, col) in tail {
            let ratio = col[p] / piv;
            if ratio != 0.0 {
                for (x, &pv) in col.iter_mut().zip(piv_vec) {
                    *x -= ratio * pv;
                }
            }
        }
    }
    if extra_pins.is_empty() {
        return None;
    }
    try_build(raw, extra_pins)
}

pub(crate) fn skyline_cholesky(sys: &System) -> Option<SkylineFactor> {
    let profile = SkylineProfile::build(sys)?;
    let vals = profile.assemble_system(sys);
    factor_skyline(profile, vals, &sys.lowrank, Vec::new())
}

impl SkylineFactor {
    pub(crate) fn profile(&self) -> &SkylineProfile {
        &self.profile
    }

    /// Solves `A x = b` for `M` right-hand sides simultaneously using the RCM skyline factor.
    pub(crate) fn solve_many<const M: usize>(&self, b: [&[f64]; M], out: &mut [&mut [f64]; M], work: &mut [Vec<f64>; M]) {
        let SkylineProfile { n, ref perm, ref first_col, ref row_off, .. } = self.profile;
        for v in 0..M {
            let y = &mut work[v][..n];
            let bv = b[v];
            for i in 0..n {
                y[i] = bv[perm[i] as usize];
            }
        }
        // Forward substitution: L z = y (simultaneously across M vectors per row read of L).
        for i in 0..n {
            let fi = first_col[i] as usize;
            let off_i = row_off[i];
            let len = i - fi;
            let inv_d = self.inv_diag[i];
            let row = &self.l[off_i..off_i + len];
            for v in 0..M {
                let y = &mut work[v][..n];
                let s: f64 = row.iter().zip(&y[fi..i]).map(|(l, y)| l * y).sum();
                y[i] = (y[i] - s) * inv_d;
            }
        }
        // Backward substitution: L^T x = z.
        for i in (0..n).rev() {
            let fi = first_col[i] as usize;
            let off_i = row_off[i];
            let len = i - fi;
            let inv_d = self.inv_diag[i];
            let row = &self.l[off_i..off_i + len];
            for v in 0..M {
                let y = &mut work[v][..n];
                let yi = y[i] * inv_d;
                y[i] = yi;
                y[fi..i].iter_mut().zip(row).for_each(|(y, l)| *y -= l * yi);
            }
        }
        for v in 0..M {
            let y = &work[v][..n];
            let ov = &mut out[v][..n];
            for i in 0..n {
                ov[perm[i] as usize] = y[i];
            }
        }
        if let Some(wb) = &self.downdate {
            wb.apply_in_place(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Physics;
    use crate::cells::{ALL, SimCell};
    use crate::element::{element_basis, full_moments};
    use crate::multigrid::Coarsest;
    use crate::multigrid::coarsen::{assemble_dense, factor_dense};
    use ink_core::hash::FxMap;

    fn beam_system(nx: i64, ny: i64, nz: i64) -> (System, Vec<[i64; 3]>) {
        let basis = element_basis(Physics::Elastic { nu: 0.3 });
        let k_ref = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 1.0);
        let mut node_map: FxMap<[i64; 3], u32> = FxMap::default();
        let mut node_idx = Vec::new();
        let mut get_node = |g: [i64; 3]| -> u32 {
            *node_map.entry(g).or_insert_with(|| {
                let id = node_idx.len() as u32;
                node_idx.push(g);
                id
            })
        };
        let mut cells = Vec::new();
        for ix in 0..nx {
            for iy in 0..ny {
                for iz in 0..nz {
                    let nodes: [u32; 8] = std::array::from_fn(|k| get_node([ix + (k & 1) as i64, iy + ((k >> 1) & 1) as i64, iz + ((k >> 2) & 1) as i64]));
                    cells.push(SimCell {
                        idx: [ix, iy, iz],
                        nodes,
                        frac: 1.0,
                        coef: 100.0,
                        cut: u32::MAX,
                        tape: None,
                        mult: 1.0,
                        nu: 0.3,
                        mat: 0,
                        material: None,
                        mask: ALL,
                        level: 0,
                        sub: [0; 3],
                        lam: None,
                    });
                }
            }
        }
        let mut sys = System::new(3, cells, vec![k_ref], Vec::new(), node_idx.len(), &[], &[], 1, true);
        sys.shift = vec![0.0; sys.ndofs];
        for (ni, &g) in node_idx.iter().enumerate() {
            if g[0] == 0 {
                for d in 0..3 {
                    sys.shift[ni * 3 + d] = 1e6;
                }
            }
        }
        (sys, node_idx)
    }

    #[test]
    fn skyline_cholesky_matches_dense_with_expanded_entries_and_downdate() {
        let (sys, _) = beam_system(6, 2, 2);
        let n = sys.ndofs;
        let base_profile = SkylineProfile::build(&sys).expect("beam fits skyline");
        // Extra symmetric far-off-band entry + a Woodbury downdate vector.
        let extra_r = n - 3;
        let extra_c = 3;
        let extra_v = -0.25;
        let turn: Vec<f64> = (0..n).map(|i| ((i as f64 + 2.0) * 0.07).cos() * 0.01).collect();

        let expanded = base_profile
            .expanded_with(|visit| {
                visit(extra_r, extra_c);
                visit(extra_c, extra_r);
            })
            .expect("expanded profile fits");
        let mut vals = expanded.assemble_system(&sys);
        assert!(expanded.add_entry(&mut vals, extra_r, extra_c, extra_v));
        assert!(expanded.add_entry(&mut vals, extra_c, extra_r, extra_v));
        let sky = factor_skyline(expanded, vals, &[], vec![turn.clone()]).expect("shifted skyline is SPD");

        let mut dense_a = assemble_dense(&sys);
        dense_a[extra_r * n + extra_c] += extra_v;
        dense_a[extra_c * n + extra_r] += extra_v;
        for i in 0..n {
            for j in 0..=i {
                dense_a[i * n + j] -= turn[i] * turn[j];
            }
        }
        let Coarsest::Cholesky { l: dense_l, .. } = factor_dense(n, dense_a).expect("dense is SPD") else {
            panic!("expected dense Cholesky");
        };

        let b0: Vec<f64> = (0..n).map(|i| (i as f64 * 0.37).sin()).collect();
        let b1: Vec<f64> = (0..n).map(|i| (i as f64 * 0.53).cos()).collect();
        let (mut s0, mut s1) = (vec![0.0; n], vec![0.0; n]);
        let mut work = [vec![0.0; n], vec![0.0; n]];
        sky.solve_many([&b0, &b1], &mut [&mut s0, &mut s1], &mut work);
        let solve_dense = |l: &[f64], b: &[f64]| -> Vec<f64> {
            let mut y = b.to_vec();
            for i in 0..n {
                let mut s = y[i];
                for j in 0..i {
                    s -= l[i * n + j] * y[j];
                }
                y[i] = s / l[i * n + i];
            }
            for i in (0..n).rev() {
                let mut s = y[i];
                for j in (i + 1)..n {
                    s -= l[j * n + i] * y[j];
                }
                y[i] = s / l[i * n + i];
            }
            y
        };
        let d0 = solve_dense(&dense_l, &b0);
        let d1 = solve_dense(&dense_l, &b1);

        for (s, d) in [(&s0, &d0), (&s1, &d1)] {
            let scale = d.iter().map(|v| v.abs()).fold(1.0_f64, f64::max);
            let err = s.iter().zip(d).map(|(a, b)| (a - b).abs()).fold(0.0_f64, f64::max);
            assert!(err <= 1e-11 * scale, "skyline vs dense mismatch: err={err:e} scale={scale:e}");
        }
    }

    #[test]
    fn skyline_cholesky_with_singular_base_and_lowrank_rigid_holds_matches_dense() {
        let (mut sys, node_idx) = beam_system(5, 2, 2);
        // Remove the Dirichlet shift so `A_0` has a 6D rigid-body nullspace (singular!).
        sys.shift.clear();
        let n = sys.ndofs;
        let nn = n / 3;
        // Restrain all 6 rigid modes solely through positive `sys.lowrank` holds (as `sys.hold(&rigid)` does).
        let mut modes: Vec<Vec<f64>> = Vec::new();
        for d in 0..3 {
            let mut m = vec![0.0; n];
            for i in 0..nn {
                m[i * 3 + d] = 1.0;
            }
            modes.push(m);
        }
        for axis in 0..3 {
            let mut m = vec![0.0; n];
            for (i, g) in node_idx.iter().enumerate() {
                let p = [g[0] as f64 - 2.5, g[1] as f64 - 1.0, g[2] as f64 - 1.0];
                match axis {
                    0 => {
                        m[i * 3 + 1] = -p[2];
                        m[i * 3 + 2] = p[1];
                    }
                    1 => {
                        m[i * 3] = p[2];
                        m[i * 3 + 2] = -p[0];
                    }
                    _ => {
                        m[i * 3] = -p[1];
                        m[i * 3 + 1] = p[0];
                    }
                }
            }
            modes.push(m);
        }
        let profile = SkylineProfile::build(&sys).expect("profile builds on base system");
        let vals = profile.assemble_system(&sys);
        for mut m in modes {
            let norm = m.iter().map(|v| v * v).sum::<f64>().sqrt();
            m.iter_mut().for_each(|v| *v /= norm);
            sys.lowrank.push(1e3, m);
        }
        let sky = factor_skyline(profile, vals, &sys.lowrank, Vec::new()).expect("singular A_0 + 6 rigid lowrank holds factors via pinned Woodbury");
        let dense_a = assemble_dense(&sys);
        let Coarsest::Cholesky { l: dense_l, .. } = factor_dense(n, dense_a).expect("dense is SPD") else {
            panic!("expected dense Cholesky");
        };
        let b: Vec<f64> = (0..n).map(|i| (i as f64 * 0.41).sin()).collect();
        let mut s = vec![0.0; n];
        let mut work = [vec![0.0; n]];
        sky.solve_many([&b], &mut [&mut s], &mut work);
        let mut d = b.clone();
        for i in 0..n {
            let mut acc = d[i];
            for j in 0..i {
                acc -= dense_l[i * n + j] * d[j];
            }
            d[i] = acc / dense_l[i * n + i];
        }
        for i in (0..n).rev() {
            let mut acc = d[i];
            for j in (i + 1)..n {
                acc -= dense_l[j * n + i] * d[j];
            }
            d[i] = acc / dense_l[i * n + i];
        }
        let scale = d.iter().map(|v| v.abs()).fold(1.0_f64, f64::max);
        let err = s.iter().zip(&d).map(|(a, b)| (a - b).abs()).fold(0.0_f64, f64::max);
        assert!(err <= 1e-10 * scale, "pinned lowrank skyline vs dense mismatch: err={err:e} scale={scale:e}");
    }
}
