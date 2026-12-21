mod apply;
mod bsr;
mod kernels;
mod stencil;
#[cfg(test)]
mod tests;

use crate::GRAIN;
use crate::cells::SimCell;
use crate::multigrid::{Transfer, color_cells};
use crate::numerics::{PAR_DOFS, dot};
pub(crate) use bsr::{BsrIncidence, chunked_rows, incident_of, rows};
use bsr::{ExteriorBsr3, ExteriorCsr1, build_all_bsr3_with_incidence, build_exterior_bsr3, build_exterior_csr1, update_bsr3_vals};
use kernels::{by_columns, dispatch_by_columns_24};
use rayon::prelude::*;
use std::sync::OnceLock;
use stencil::{InteriorStencil, InteriorStencil1, build_interior_stencil, build_interior_stencil1};

pub(crate) const PAR_CELLS: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Simd {
    Scalar,
    #[cfg(target_arch = "x86_64")]
    Avx2,
    #[cfg(target_arch = "x86_64")]
    Avx512,
}

#[inline]
pub(crate) fn simd_tier() -> Simd {
    static TIER: OnceLock<Simd> = OnceLock::new();
    *TIER.get_or_init(|| {
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx512f") && std::arch::is_x86_feature_detected!("fma") {
                return Simd::Avx512;
            }
            if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
                return Simd::Avx2;
            }
        }
        Simd::Scalar
    })
}

/// The hybrid operator: a 27-point stencil at uniform interior nodes, assembled 3x3 blocks (or scalar CSR) elsewhere.
enum FastOp {
    Dof3 { stencil: Option<InteriorStencil>, bsr: ExteriorBsr3 },
    Dof1 { stencil: Option<InteriorStencil1>, csr: ExteriorCsr1 },
}

fn build_fast_op3(sys: &System, nodes: usize) -> FastOp {
    let stencil = if !sys.k_ref.is_empty() && nodes >= 64 { build_interior_stencil(sys, nodes) } else { None };
    let (stencil, is_interior) = match stencil {
        Some((st, mask)) => (Some(st), mask),
        None => (None, vec![false; nodes]),
    };
    let bsr = build_exterior_bsr3(sys, nodes, &is_interior);
    FastOp::Dof3 { stencil, bsr }
}

fn build_fast_op1(sys: &System, nodes: usize) -> FastOp {
    let stencil = if !sys.k_ref.is_empty() && nodes >= 64 { build_interior_stencil1(sys, nodes) } else { None };
    let (stencil, is_interior) = match stencil {
        Some((st, mask)) => (Some(st), mask),
        None => (None, vec![false; nodes]),
    };
    let csr = build_exterior_csr1(sys, nodes, &is_interior);
    FastOp::Dof1 { stencil, csr }
}

pub(crate) fn cells_at(cells: &[SimCell], cell_at: &[u32], dims: [i64; 3], idx: [i64; 3]) -> std::ops::Range<usize> {
    if (0..3).any(|a| !(0..dims[a]).contains(&idx[a])) {
        return 0..0;
    }
    match cell_at[ink_core::grid::index(idx.map(|v| v as usize), dims.map(|v| v as usize))] {
        u32::MAX => 0..0,
        k => k as usize..k as usize + cells[k as usize..].iter().take_while(|c| c.idx == idx).count(),
    }
}

pub(crate) struct Ptr(pub(crate) *mut f64);
unsafe impl Sync for Ptr {}
unsafe impl Send for Ptr {}

pub(crate) struct System {
    pub(crate) ndof: usize,
    pub(crate) ne: usize,
    pub(crate) cells: Vec<SimCell>,
    pub(crate) colors: Vec<Vec<u32>>,
    pub(crate) k_ref: Vec<Vec<f64>>,
    /// Flat contiguous cut-cell matrices, `n_cut * ne * ne` entries, column-major per cell.
    k_cut: Vec<f64>,
    pub(crate) ndofs: usize,
    pub(crate) shift: Vec<f64>,
    /// The system gains w g g^T per term; restricted to coarse levels exactly, as P^T g.
    pub(crate) lowrank: Terms,
    pub(crate) runs: Vec<Vec<(u32, u32)>>,
    /// Cells hanging on nodes past their grid cell (a taken sliver's on its taker's), in colours
    /// whose cells write no dof in common.
    pub(crate) loose: Vec<Vec<u32>>,
    /// A hanging node is no unknown: its dofs stay 0 in the system's vectors (`fold`, `expand`).
    pub(crate) hang_of: Vec<u32>,
    pub(crate) hang: Vec<Vec<(u32, f64)>>,
    pub(crate) scale: i64,
    pub(crate) across: Option<DofMatrix>,
    fast: Option<FastOp>,
}

/// A system's terms `w g g^T`, read as the list of `(w, g)` they are. A support's release is zero but
/// at the dofs its fix holds, so each term keeps beside it where it is not zero when that is under a
/// sixteenth of it (`SPARSE`), and is applied there alone (`System::apply_tail`).
#[derive(Default)]
pub(crate) struct Terms {
    all: Vec<(f64, Vec<f64>)>,
    at: Vec<Option<Box<[u32]>>>,
}

/// A term is applied at its nonzero dofs alone where they are at most one in this many.
const SPARSE: usize = 16;

fn nonzero_at(g: &[f64]) -> Option<Box<[u32]>> {
    let most = g.len() / SPARSE;
    let mut at = Vec::new();
    for (i, v) in g.iter().enumerate() {
        if *v != 0.0 {
            if at.len() == most {
                return None;
            }
            at.push(i as u32);
        }
    }
    Some(at.into())
}

impl Terms {
    pub(crate) fn push(&mut self, w: f64, g: Vec<f64>) {
        self.at.push(nonzero_at(&g));
        self.all.push((w, g));
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        self.all.truncate(len);
        self.at.truncate(len);
    }

    /// The terms, leaving none.
    pub(crate) fn take(&mut self) -> Vec<(f64, Vec<f64>)> {
        self.at.clear();
        std::mem::take(&mut self.all)
    }

    /// Each term with the dofs it is not zero at, where those are few.
    pub(super) fn each(&self) -> impl Iterator<Item = (f64, &[f64], Option<&[u32]>)> {
        self.all.iter().zip(&self.at).map(|((w, g), at)| (*w, &g[..], at.as_deref()))
    }

    /// Marks every node with a nonzero entry in any low-rank term.
    pub(crate) fn touched_nodes(&self, nodes: usize, ndof: usize) -> Vec<bool> {
        let mut touched = vec![false; nodes];
        for (_, g, at) in self.each() {
            match at {
                Some(idx) => {
                    for &dof in idx {
                        touched[dof as usize / ndof] = true;
                    }
                }
                None => {
                    for (dof, &v) in g.iter().enumerate() {
                        if v != 0.0 {
                            touched[dof / ndof] = true;
                        }
                    }
                }
            }
        }
        touched
    }
}

impl std::ops::Deref for Terms {
    type Target = [(f64, Vec<f64>)];
    fn deref(&self) -> &[(f64, Vec<f64>)] {
        &self.all
    }
}

impl From<Vec<(f64, Vec<f64>)>> for Terms {
    fn from(all: Vec<(f64, Vec<f64>)>) -> Terms {
        Terms { at: all.iter().map(|(_, g)| nonzero_at(g)).collect(), all }
    }
}

impl FromIterator<(f64, Vec<f64>)> for Terms {
    fn from_iter<I: IntoIterator<Item = (f64, Vec<f64>)>>(terms: I) -> Terms {
        terms.into_iter().collect::<Vec<_>>().into()
    }
}

pub(crate) struct DofMatrix {
    rows: Vec<u32>,
    cols: Vec<u32>,
    vals: Vec<f64>,
}

impl DofMatrix {
    pub(crate) fn from_entries(n: usize, e: &std::collections::HashMap<(u32, u32), f64>) -> DofMatrix {
        let mut list: Vec<((u32, u32), f64)> = e.iter().map(|(k, v)| (*k, *v)).collect();
        list.sort_unstable_by_key(|x| x.0);
        let mut rows = vec![0u32; n + 1];
        for ((r, _), _) in &list {
            rows[*r as usize + 1] += 1;
        }
        for i in 0..n {
            rows[i + 1] += rows[i];
        }
        DofMatrix { rows, cols: list.iter().map(|x| x.0.1).collect(), vals: list.iter().map(|x| x.1).collect() }
    }

    pub(crate) fn from_triplets(n: usize, mut triplets: Vec<(u32, u32, u32, f64)>) -> DofMatrix {
        triplets.par_sort_by_key(|&(r, c, g, _)| (r, c, g));
        let mut rows = vec![0u32; n + 1];
        let mut cols = Vec::new();
        let mut vals = Vec::new();
        let mut i = 0;
        while i < triplets.len() {
            let (r, c, _, mut sum) = triplets[i];
            i += 1;
            while i < triplets.len() && triplets[i].0 == r && triplets[i].1 == c {
                sum += triplets[i].3;
                i += 1;
            }
            rows[r as usize + 1] += 1;
            cols.push(c);
            vals.push(sum);
        }
        for r in 0..n {
            rows[r + 1] += rows[r];
        }
        DofMatrix { rows, cols, vals }
    }

    /// Dof `r`'s row: its columns (ascending) and values.
    pub(crate) fn row(&self, r: usize) -> (&[u32], &[f64]) {
        let (s, e) = (self.rows[r] as usize, self.rows[r + 1] as usize);
        (&self.cols[s..e], &self.vals[s..e])
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (usize, usize, f64)> + '_ {
        (0..self.rows.len() - 1).flat_map(move |r| (self.rows[r] as usize..self.rows[r + 1] as usize).map(move |e| (r, self.cols[e] as usize, self.vals[e])))
    }

    fn apply_add(&self, x: &[f64], y: &mut [f64]) {
        if self.vals.is_empty() {
            return;
        }
        let row = |(r, out): (usize, &mut f64)| {
            let s = self.rows[r] as usize;
            let e = self.rows[r + 1] as usize;
            if s < e {
                let mut sum = *out;
                for idx in s..e {
                    sum += self.vals[idx] * x[self.cols[idx] as usize];
                }
                *out = sum;
            }
        };
        if y.len() < PAR_DOFS {
            y.iter_mut().enumerate().for_each(row);
        } else {
            y.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(row);
        }
    }

    pub(crate) fn coarsen(&self, t: &Transfer, ncoarse: usize, nd: usize) -> DofMatrix {
        let mut out = std::collections::HashMap::new();
        for (r, c, v) in self.entries() {
            let (n, m) = (r / nd, c / nd);
            for a in t.rows[n] as usize..t.rows[n + 1] as usize {
                for b in t.rows[m] as usize..t.rows[m + 1] as usize {
                    *out.entry((t.cols[a] * nd as u32 + (r % nd) as u32, t.cols[b] * nd as u32 + (c % nd) as u32)).or_insert(0.0) += t.w[a] * v * t.w[b];
                }
            }
        }
        DofMatrix::from_entries(ncoarse * nd, &out)
    }
}

impl System {
    /// `k_ref` and `k_cut` arrive by rows and are kept by columns. They are not symmetric to the bit,
    /// so an entry's column is its own, not its row's. `loose`: the cells whose hanging nodes hang
    /// past their grid cell.
    pub(crate) fn new(
        ndof: usize,
        cells: Vec<SimCell>,
        mut k_ref: Vec<Vec<f64>>,
        mut k_cut: Vec<f64>,
        nodes: usize,
        hang: &[(u32, Vec<(u32, f64)>)],
        loose: &[u32],
        scale: i64,
        build_stiffness: bool,
    ) -> System {
        let ne = 8 * ndof;
        let stride = ne * ne;
        let mut hang_of = if hang.is_empty() { Vec::new() } else { vec![u32::MAX; nodes] };
        for (i, (n, _)) in hang.iter().enumerate() {
            hang_of[*n as usize] = i as u32;
        }
        let hang: Vec<Vec<(u32, f64)>> = hang.iter().map(|h| h.1.clone()).collect();
        let (colors, runs, loose) = if build_stiffness {
            k_ref.iter_mut().for_each(|k| transpose(k, ne));
            if k_cut.len() >= stride * PAR_CELLS {
                k_cut.par_chunks_mut(stride).for_each(|k| transpose(k, ne));
            } else {
                k_cut.chunks_mut(stride).for_each(|k| transpose(k, ne));
            }
            let (colors, runs) = color_cells(&cells, loose);
            (colors, runs, loose_colors(&cells, loose, &hang_of, &hang))
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let mut sys = System {
            ndof,
            ne,
            cells,
            colors,
            k_ref,
            k_cut,
            ndofs: nodes * ndof,
            shift: Vec::new(),
            lowrank: Terms::default(),
            runs,
            loose,
            hang_of,
            hang,
            scale,
            across: None,
            fast: None,
        };
        if build_stiffness {
            sys.rebuild_fast_op();
        }
        sys
    }

    pub(crate) fn rebuild_fast_op(&mut self) {
        self.fast = None;
        let has_work = !self.cells.is_empty() && (!self.colors.is_empty() || !self.runs.is_empty() || !self.loose.is_empty());
        if !has_work {
            return;
        }
        if self.ndof == 3 && self.ndofs >= 32 * 3 {
            self.fast = Some(build_fast_op3(self, self.ndofs / 3));
        } else if self.ndof == 1 && self.ndofs >= 32 {
            self.fast = Some(build_fast_op1(self, self.ndofs));
        }
    }

    /// Builds an all-BSR `FastOp` and returns its incidence so subsequent redesign iterations can
    /// refresh `vals` in place via `update_bsr_fast_op`.
    pub(crate) fn init_redesign_fast_op(&mut self) -> Option<BsrIncidence> {
        self.fast = None;
        if self.ndof == 3 && !self.cells.is_empty() && self.ndofs >= 32 * 3 {
            let (bsr, inc) = build_all_bsr3_with_incidence(self, self.ndofs / 3);
            self.fast = Some(FastOp::Dof3 { stencil: None, bsr });
            return Some(inc);
        }
        None
    }

    /// Refreshes the values of an all-BSR `FastOp` in place without rebuilding its sparsity pattern.
    pub(crate) fn update_bsr_fast_op(&mut self, inc: &BsrIncidence) {
        if let Some(mut fast) = self.fast.take() {
            if let FastOp::Dof3 { bsr, .. } = &mut fast {
                update_bsr3_vals(bsr, self, inc);
            }
            self.fast = Some(fast);
        }
    }

    #[inline]
    pub(crate) fn k_cut_all_mut(&mut self) -> &mut [f64] {
        &mut self.k_cut
    }

    /// The assembled row of node `n` where it is not an interior stencil node: its row index.
    pub(crate) fn exterior_row_of(&self, n: u32) -> Option<usize> {
        match self.fast.as_ref()? {
            FastOp::Dof3 { bsr, .. } => bsr.row_of(n),
            FastOp::Dof1 { .. } => None,
        }
    }

    /// Exterior row `r`'s column nodes (ascending) and their 3x3 blocks of `K` (cells' terms alone), column-major.
    pub(crate) fn exterior_row(&self, r: usize) -> (&[u32], &[f64]) {
        match self.fast.as_ref().expect("an exterior row is read from the fast operator") {
            FastOp::Dof3 { bsr, .. } => bsr.row(r),
            FastOp::Dof1 { .. } => unreachable!("exterior_row is only used for 3-DOF systems"),
        }
    }

    #[inline]
    pub(crate) fn hangs(&self, c: &SimCell) -> bool {
        !self.hang_of.is_empty() && c.nodes.iter().any(|&n| self.hang_of[n as usize] != u32::MAX)
    }

    #[inline]
    pub(crate) fn node_masters<'a>(&'a self, n: u32, single: &'a mut [(u32, f64); 1]) -> &'a [(u32, f64)] {
        match self.hang_of.get(n as usize) {
            Some(&h) if h != u32::MAX => &self.hang[h as usize],
            _ => {
                single[0] = (n, 1.0);
                single
            }
        }
    }

    /// Adds a column-major element matrix delta (`ne * ne`) to cut cell `cell_idx`'s `k_cut` and
    /// updates `ExteriorBsr3` in place when possible (avoiding a full `rebuild_fast_op`). Returns
    /// `false` if `self.fast` had to be invalidated (caller must call `rebuild_fast_op`).
    pub(crate) fn add_cut_cell_delta(&mut self, cell_idx: usize, delta_col: &[f64]) -> bool {
        let c = &self.cells[cell_idx];
        if c.cut == u32::MAX || self.ndof != 3 || delta_col.len() != 576 {
            self.fast = None;
            return false;
        }
        let stride = 576;
        let off = c.cut as usize * stride;
        for (dst, &d) in self.k_cut[off..off + stride].iter_mut().zip(delta_col) {
            *dst += d;
        }
        let Some(mut fast) = self.fast.take() else {
            return false;
        };
        let ok = match &mut fast {
            FastOp::Dof3 { bsr, .. } => {
                let scale = c.mult;
                let mut ok = true;
                if !self.hangs(c) {
                    'plain: for a in 0..8 {
                        let ga = c.nodes[a];
                        for b in 0..8 {
                            let gb = c.nodes[b];
                            let blk: [f64; 9] = std::array::from_fn(|i| scale * delta_col[(b * 3 + i / 3) * 24 + a * 3 + i % 3]);
                            if blk.iter().any(|&v| v != 0.0) && !bsr.add_block(ga, gb, &blk) {
                                ok = false;
                                break 'plain;
                            }
                        }
                    }
                } else {
                    let mut single_a = [(0u32, 1.0)];
                    let mut single_b = [(0u32, 1.0)];
                    'hang: for a in 0..8 {
                        let ma = self.node_masters(c.nodes[a], &mut single_a);
                        for &(ga, wa) in ma {
                            let swa = scale * wa;
                            for b in 0..8 {
                                let mb = self.node_masters(c.nodes[b], &mut single_b);
                                for &(gb, wb) in mb {
                                    let sw = swa * wb;
                                    let blk: [f64; 9] = std::array::from_fn(|i| sw * delta_col[(b * 3 + i / 3) * 24 + a * 3 + i % 3]);
                                    if blk.iter().any(|&v| v != 0.0) && !bsr.add_block(ga, gb, &blk) {
                                        ok = false;
                                        break 'hang;
                                    }
                                }
                            }
                        }
                    }
                }
                ok
            }
            FastOp::Dof1 { .. } => false,
        };
        if ok {
            self.fast = Some(fast);
        }
        ok
    }

    pub(crate) fn fold(&self, v: &mut [f64], nd: usize) {
        for (n, &h) in self.hang_of.iter().enumerate().filter(|(_, h)| **h != u32::MAX) {
            for d in 0..nd {
                let x = std::mem::take(&mut v[n * nd + d]);
                for &(m, w) in &self.hang[h as usize] {
                    v[m as usize * nd + d] += w * x;
                }
            }
        }
    }

    pub(crate) fn fold_abs(&self, v: &mut [f64], nd: usize) {
        for (n, &h) in self.hang_of.iter().enumerate().filter(|(_, h)| **h != u32::MAX) {
            for d in 0..nd {
                let x = std::mem::take(&mut v[n * nd + d]);
                for &(m, w) in &self.hang[h as usize] {
                    let dst = &mut v[m as usize * nd + d];
                    *dst = ink_core::interval::add_dir(*dst, ink_core::interval::mul_dir(w.abs(), x, true), true);
                }
            }
        }
    }

    pub(crate) fn folded(&self, terms: Vec<(f64, Vec<f64>)>) -> Vec<(f64, Vec<f64>)> {
        terms
            .into_iter()
            .map(|(w, mut g)| {
                self.fold(&mut g, self.ndof);
                (w, g)
            })
            .collect()
    }

    pub(crate) fn expand(&self, v: &mut [f64], nd: usize) {
        for (n, &h) in self.hang_of.iter().enumerate().filter(|(_, h)| **h != u32::MAX) {
            for d in 0..nd {
                v[n * nd + d] = self.hang[h as usize].iter().map(|&(m, w)| w * v[m as usize * nd + d]).sum();
            }
        }
    }

    pub(crate) fn element(&self, c: &SimCell, ue: &[f64], ye: &mut [f64]) {
        let mut u = [[0.0; 24]];
        u[0][..ue.len()].copy_from_slice(ue);
        let mut y = [[0.0; 24]];
        self.elements(c, &u, &mut y);
        ye.copy_from_slice(&y[0][..ye.len()]);
    }

    #[inline]
    pub(crate) fn elements<const M: usize>(&self, c: &SimCell, ue: &[[f64; 24]; M], ye: &mut [[f64; 24]; M]) {
        let (k, s) = self.matrix(c);
        match self.ne {
            24 => dispatch_by_columns_24::<M>(k, s, ue, ye),
            8 => by_columns::<8, M>(k, s, ue, ye),
            ne => {
                for (ue, ye) in ue.iter().zip(ye) {
                    for (i, y) in ye[..ne].iter_mut().enumerate() {
                        *y = s * (0..ne).map(|j| k[j * ne + i] * ue[j]).sum::<f64>();
                    }
                }
            }
        }
    }

    pub(crate) fn dofs(&self, c: &SimCell) -> [u32; 24] {
        let mut d = [0u32; 24];
        for (i, &n) in c.nodes.iter().enumerate() {
            for k in 0..self.ndof {
                d[i * self.ndof + k] = n * self.ndof as u32 + k as u32;
            }
        }
        d
    }

    fn cell_diagonal(&self) -> Vec<f64> {
        let mut diag = vec![0.0; self.ndofs];
        let (nd, ne) = (self.ndof, self.ne);
        let mut s_a = [(0u32, 1.0)];
        let mut s_b = [(0u32, 1.0)];
        for c in &self.cells {
            let (k, s) = self.matrix(c);
            if !self.hangs(c) {
                let d = self.dofs(c);
                for i in 0..ne {
                    diag[d[i] as usize] += s * k[i * ne + i];
                }
                continue;
            }
            for (ni, &na) in c.nodes.iter().enumerate() {
                let ma = self.node_masters(na, &mut s_a);
                for (nj, &nb) in c.nodes.iter().enumerate() {
                    let mb = self.node_masters(nb, &mut s_b);
                    for &(ga, wa) in ma {
                        for &(gb, wb) in mb {
                            if ga == gb {
                                let sw = s * wa * wb;
                                for d in 0..nd {
                                    let i = ni * nd + d;
                                    let j = nj * nd + d;
                                    diag[ga as usize * nd + d] += sw * k[j * ne + i];
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(e) = &self.across {
            for (r, _, v) in e.entries().filter(|e| e.0 == e.1) {
                diag[r] += v;
            }
        }
        diag
    }

    /// Holds unloaded free motions g by w h h^T, h = D g, w = 1 / g^T D g: the smoother's diagonal is left
    /// alone however far D ranges (a uniform weight swamped void cells' diagonal and stalled CG).
    pub(crate) fn hold(&mut self, motions: &[Vec<f64>]) {
        if motions.is_empty() {
            return;
        }
        let d = self.cell_diagonal();
        for g in motions {
            let h: Vec<f64> = d.iter().zip(g).map(|(d, g)| d * g).collect();
            self.lowrank.push(1.0 / dot(g, &h), h);
        }
    }

    pub(crate) fn diagonal(&self) -> Vec<f64> {
        let mut diag = self.cell_diagonal();
        for (d, s) in diag.iter_mut().zip(&self.shift) {
            *d += s;
        }
        for (w, g) in self.lowrank.iter() {
            for (d, g) in diag.iter_mut().zip(g) {
                *d += w * g * g;
            }
        }
        diag
    }

    #[inline]
    pub(crate) fn has_fast_op(&self) -> bool {
        self.fast.is_some()
    }

    #[inline]
    pub(crate) fn matrix(&self, c: &SimCell) -> (&[f64], f64) {
        if c.cut == u32::MAX {
            (&self.k_ref[c.mat as usize], c.coef * c.mult)
        } else {
            let stride = self.ne * self.ne;
            let off = c.cut as usize * stride;
            (&self.k_cut[off..off + stride], c.mult)
        }
    }
}

fn transpose(k: &mut [f64], n: usize) {
    for i in 0..n {
        for j in i + 1..n {
            k.swap(i * n + j, j * n + i);
        }
    }
}

/// Greedy colours of the loose cells, by the nodes each writes: its own and its hanging nodes' masters.
fn loose_colors(cells: &[SimCell], loose: &[u32], hang_of: &[u32], hang: &[Vec<(u32, f64)>]) -> Vec<Vec<u32>> {
    let mut colors: Vec<(Vec<u32>, std::collections::HashSet<u32>)> = Vec::new();
    for &ci in loose {
        let writes: Vec<u32> = cells[ci as usize]
            .nodes
            .iter()
            .flat_map(|&n| match hang_of.get(n as usize) {
                Some(&h) if h != u32::MAX => hang[h as usize].iter().map(|m| m.0).collect(),
                _ => vec![n],
            })
            .collect();
        match colors.iter_mut().find(|c| writes.iter().all(|n| !c.1.contains(n))) {
            Some(c) => {
                c.0.push(ci);
                c.1.extend(writes);
            }
            None => colors.push((vec![ci], writes.into_iter().collect())),
        }
    }
    colors.into_iter().map(|c| c.0).collect()
}
