use super::bsr::{apply_bsr3, apply_csr1};
#[cfg(target_arch = "x86_64")]
use super::kernels::{plain_cells_3_avx2, plain_cells_3_avx512};
use super::stencil::{apply_stencil, apply_stencil1};
use super::{FastOp, PAR_CELLS, Ptr, Simd, System, simd_tier};
use crate::cells::SimCell;
use crate::numerics::{DOTS, PAR_DOFS, dot_at, dots};
use crate::{CELL_GRAIN, GRAIN};
use rayon::prelude::*;

const PAR_RUNS: usize = 128;

impl System {
    /// Gathers non-hanging cell DOFs, computes element products, and scatters.
    ///
    /// # Safety
    /// No other thread writes the cell's DOFs concurrently.
    #[inline]
    unsafe fn plain_element<const M: usize>(&self, c: &SimCell, x: &[&[f64]; M], yp: &[Ptr; M]) {
        let mut ue = [[0.0; 24]; M];
        let mut ye = [[0.0; 24]; M];
        match self.ndof {
            3 => {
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
                self.elements(c, &ue, &mut ye);
                for (p, ye_v) in yp.iter().zip(&ye) {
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
            }
            1 => {
                for v in 0..M {
                    let xv = x[v];
                    for (i, &n) in c.nodes.iter().enumerate() {
                        ue[v][i] = xv[n as usize];
                    }
                }
                self.elements(c, &ue, &mut ye);
                for (p, ye_v) in yp.iter().zip(&ye) {
                    for (i, &n) in c.nodes.iter().enumerate() {
                        unsafe { *p.0.add(n as usize) += ye_v[i] };
                    }
                }
            }
            nd => {
                for v in 0..M {
                    let xv = x[v];
                    for (i, &n) in c.nodes.iter().enumerate() {
                        let base = n as usize * nd;
                        for d in 0..nd {
                            ue[v][i * nd + d] = xv[base + d];
                        }
                    }
                }
                self.elements(c, &ue, &mut ye);
                for (p, ye_v) in yp.iter().zip(&ye) {
                    for (i, &n) in c.nodes.iter().enumerate() {
                        let base = n as usize * nd;
                        for d in 0..nd {
                            unsafe { *p.0.add(base + d) += ye_v[i * nd + d] };
                        }
                    }
                }
            }
        }
    }

    fn apply_color_plain<const M: usize>(&self, color: &[u32], x: &[&[f64]; M], yp: &[Ptr; M], tier: Simd) {
        if self.ndof == 3 {
            // SAFETY: a colour's cells write no dof in common.
            let run_chunk = |chunk: &[u32]| match tier {
                #[cfg(target_arch = "x86_64")]
                Simd::Avx512 => unsafe { plain_cells_3_avx512::<M>(chunk.iter().map(|&ci| self.cells.get_unchecked(ci as usize)), &self.k_ref, &self.k_cut, x, yp) },
                #[cfg(target_arch = "x86_64")]
                Simd::Avx2 => unsafe { plain_cells_3_avx2::<M>(chunk.iter().map(|&ci| self.cells.get_unchecked(ci as usize)), &self.k_ref, &self.k_cut, x, yp) },
                Simd::Scalar => {
                    for &ci in chunk {
                        unsafe { self.plain_element(&self.cells[ci as usize], x, yp) };
                    }
                }
            };
            if color.len() >= PAR_CELLS {
                color.par_chunks(CELL_GRAIN).for_each(run_chunk);
            } else {
                run_chunk(color);
            }
        } else if color.len() >= PAR_CELLS {
            color.par_iter().with_min_len(CELL_GRAIN).for_each(|&ci| unsafe { self.plain_element(&self.cells[ci as usize], x, yp) });
        } else {
            for &ci in color {
                unsafe { self.plain_element(&self.cells[ci as usize], x, yp) };
            }
        }
    }

    /// Adds a cell's product through its hanging nodes' masters without heap allocation.
    ///
    /// # Safety
    /// No other thread writes the dofs the cell's nodes and their masters hold.
    unsafe fn weighted_element<const M: usize>(&self, c: &SimCell, x: &[&[f64]; M], yp: &[Ptr; M]) {
        let nd = self.ndof;
        let mut ue = [[0.0; 24]; M];
        let mut single = [(0u32, 1.0)];
        for (i, &n) in c.nodes.iter().enumerate() {
            let masters = self.node_masters(n, &mut single);
            let dst = i * nd;
            for v in 0..M {
                let xv = x[v];
                for d in 0..nd {
                    let mut sum = 0.0;
                    for &(m, w) in masters {
                        sum += w * xv[m as usize * nd + d];
                    }
                    ue[v][dst + d] = sum;
                }
            }
        }
        let mut ye = [[0.0; 24]; M];
        self.elements(c, &ue, &mut ye);
        for (i, &n) in c.nodes.iter().enumerate() {
            let masters = self.node_masters(n, &mut single);
            let src = i * nd;
            for (p, ye_v) in yp.iter().zip(&ye) {
                for d in 0..nd {
                    let yval = ye_v[src + d];
                    for &(m, w) in masters {
                        unsafe { *p.0.add(m as usize * nd + d) += w * yval };
                    }
                }
            }
        }
    }

    pub(crate) fn apply(&self, x: &[f64], y: &mut [f64]) {
        self.applies([x], [y]);
    }

    /// Exact matrix-vector product `K x` omitting `self.shift` (avoids adding and cancelling
    /// `(C / dt) * x` when forming backward-Euler transient residuals `f - K x`).
    pub(crate) fn apply_unshifted(&self, x: &[f64], y: &mut [f64]) {
        self.applies_impl([x], [y], false, &[]);
    }

    /// Upward-rounded absolute matrix-vector product `|K| * |x|` summed term-by-term without cancellation.
    pub(crate) fn apply_abs(&self, x: &[f64], y: &mut [f64]) {
        use ink_core::interval::{add_dir, mul_dir};
        let (nd, ne) = (self.ndof, self.ne);
        y.fill(0.0);
        let mut single = [(0u32, 1.0)];
        for c in &self.cells {
            let (k, s) = self.matrix(c);
            let s_abs = s.abs();
            if !self.hangs(c) {
                let d = self.dofs(c);
                let ue_abs: [f64; 24] = std::array::from_fn(|i| if i < ne { x[d[i] as usize].abs() } else { 0.0 });
                for i in 0..ne {
                    let row_sum = (0..ne).fold(0.0_f64, |acc, j| add_dir(acc, mul_dir(k[j * ne + i].abs(), ue_abs[j], true), true));
                    let term = mul_dir(s_abs, row_sum, true);
                    let dst = &mut y[d[i] as usize];
                    *dst = add_dir(*dst, term, true);
                }
                continue;
            }
            let mut ue_abs = [0.0_f64; 24];
            for (ni, &n) in c.nodes.iter().enumerate() {
                let masters = self.node_masters(n, &mut single);
                for d in 0..nd {
                    ue_abs[ni * nd + d] = masters.iter().fold(0.0_f64, |acc, &(m, w)| add_dir(acc, mul_dir(w.abs(), x[m as usize * nd + d].abs(), true), true));
                }
            }
            for (ni, &n) in c.nodes.iter().enumerate() {
                let masters = self.node_masters(n, &mut single);
                for d in 0..nd {
                    let i = ni * nd + d;
                    let row_sum = (0..ne).fold(0.0_f64, |acc, j| add_dir(acc, mul_dir(k[j * ne + i].abs(), ue_abs[j], true), true));
                    let ye_abs = mul_dir(s_abs, row_sum, true);
                    for &(m, w) in masters {
                        let dst = &mut y[m as usize * nd + d];
                        *dst = add_dir(*dst, mul_dir(w.abs(), ye_abs, true), true);
                    }
                }
            }
        }
        if let Some(e) = &self.across {
            for (r, c, v) in e.entries() {
                y[r] = add_dir(y[r], mul_dir(v.abs(), x[c].abs(), true), true);
            }
        }
        if !self.shift.is_empty() {
            for ((yi, &xi), &si) in y.iter_mut().zip(x).zip(&self.shift) {
                *yi = add_dir(*yi, mul_dir(si.abs(), xi.abs(), true), true);
            }
        }
        for (w, g) in self.lowrank.iter() {
            let dot_abs = g.iter().zip(x).fold(0.0_f64, |acc, (&gi, &xi)| add_dir(acc, mul_dir(gi.abs(), xi.abs(), true), true));
            let c_abs = mul_dir(w.abs(), dot_abs, true);
            if c_abs != 0.0 {
                for (yi, &gi) in y.iter_mut().zip(g) {
                    *yi = add_dir(*yi, mul_dir(c_abs, gi.abs(), true), true);
                }
            }
        }
    }

    fn apply_tail(&self, x: &[f64], y: &mut [f64], shift: &[f64]) {
        if let Some(e) = &self.across {
            e.apply_add(x, y);
        }
        if !shift.is_empty() {
            if self.ndofs >= PAR_DOFS {
                y.par_iter_mut().with_min_len(GRAIN).zip(x).zip(shift).for_each(|((y, x), s)| *y += s * x);
            } else {
                for ((y, &x), &s) in y.iter_mut().zip(x).zip(shift) {
                    *y += s * x;
                }
            }
        }
        // Each dof gains the terms in their order: a sparse term at its own dofs, and each run of
        // whole ones together, their products in one pass down `x` and their sums in one down `y`.
        let mut whole: Vec<(f64, &[f64])> = Vec::new();
        for (w, g, at) in self.lowrank.each() {
            match at {
                Some(at) => {
                    self.add_whole(&mut whole, x, y);
                    let c = w * dot_at(g, x, at);
                    for &i in at {
                        y[i as usize] += c * g[i as usize];
                    }
                }
                None => whole.push((w, g)),
            }
        }
        self.add_whole(&mut whole, x, y);
    }

    /// `y += w (g . x) g` for each of `terms` in turn, and empties them.
    fn add_whole(&self, terms: &mut Vec<(f64, &[f64])>, x: &[f64], y: &mut [f64]) {
        for some in terms.chunks(DOTS) {
            let gs: Vec<&[f64]> = some.iter().map(|t| t.1).collect();
            let mut c = dots(&gs, x);
            c.iter_mut().zip(some).for_each(|(c, t)| *c *= t.0);
            let add = |lo: usize, yc: &mut [f64]| {
                for (g, &c) in gs.iter().zip(&c) {
                    for (y, &g) in yc.iter_mut().zip(&g[lo..]) {
                        *y += c * g;
                    }
                }
            };
            if self.ndofs >= PAR_DOFS {
                y.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, yc)| add(ci * GRAIN, yc));
            } else {
                add(0, y);
            }
        }
        terms.clear();
    }

    /// Exact element-by-element matrix-vector product (preserves local element rigid-body cancellation on
    /// high-aspect-ratio structures in outer PCG, LOBPCG, and `stable_at`).
    pub(crate) fn applies<const M: usize>(&self, x: [&[f64]; M], y: [&mut [f64]; M]) {
        self.applies_impl::<M>(x, y, false, &self.shift);
    }

    /// Fast hybrid (`InteriorStencil` + `ExteriorBsr3`, pure `f64`) matrix-vector product for multigrid
    /// V-cycle smoothing and coarse-level residuals (~86% of all solver matvecs).
    pub(crate) fn applies_precond<const M: usize>(&self, x: [&[f64]; M], y: [&mut [f64]; M]) {
        self.applies_impl::<M>(x, y, true, &self.shift);
    }

    fn applies_impl<const M: usize>(&self, x: [&[f64]; M], mut y: [&mut [f64]; M], use_fast: bool, shift: &[f64]) {
        let tier = simd_tier();
        if let Some(fast) = &self.fast {
            match fast {
                FastOp::Dof3 { stencil, bsr } if use_fast => {
                    if !self.hang_of.is_empty() {
                        for yv in y.iter_mut() {
                            for (n, &h) in self.hang_of.iter().enumerate() {
                                if h != u32::MAX {
                                    let base = n * 3;
                                    yv[base] = 0.0;
                                    yv[base + 1] = 0.0;
                                    yv[base + 2] = 0.0;
                                }
                            }
                        }
                    }
                    let yp: [Ptr; M] = std::array::from_fn(|v| Ptr(y[v].as_mut_ptr()));
                    if let Some(st) = stencil {
                        apply_stencil::<M>(st, &x, &yp);
                    }
                    apply_bsr3::<M>(bsr, &x, &yp, tier);
                    for (x, y) in x.into_iter().zip(y) {
                        self.apply_tail(x, y, shift);
                    }
                    return;
                }
                FastOp::Dof1 { stencil, csr } => {
                    let has_shift = !shift.is_empty();
                    // The SIMD stencil reads `x` and `shift` unchecked: a short one must panic here, not read past its end.
                    assert!((!has_shift || shift.len() >= self.ndofs) && x.iter().all(|v| v.len() >= self.ndofs) && y.iter().all(|v| v.len() >= self.ndofs));
                    if !self.hang_of.is_empty() {
                        for (xv, yv) in x.iter().zip(y.iter_mut()) {
                            for (n, &h) in self.hang_of.iter().enumerate() {
                                if h != u32::MAX {
                                    yv[n] = if has_shift { shift[n] * xv[n] } else { 0.0 };
                                }
                            }
                        }
                    }
                    let yp: [Ptr; M] = std::array::from_fn(|v| Ptr(y[v].as_mut_ptr()));
                    if let Some(st) = stencil {
                        apply_stencil1::<M>(st, &x, shift, &yp);
                    }
                    apply_csr1::<M>(csr, &x, shift, &yp);
                    for (x, y) in x.into_iter().zip(y) {
                        self.apply_tail(x, y, &[]);
                    }
                    return;
                }
                FastOp::Dof3 { .. } => {}
            }
        }
        for y in y.iter_mut() {
            if self.ndofs >= PAR_DOFS {
                y.par_iter_mut().with_min_len(GRAIN).for_each(|v| *v = 0.0);
            } else {
                y.fill(0.0);
            }
        }
        let yp: [Ptr; M] = std::array::from_fn(|v| Ptr(y[v].as_mut_ptr()));
        for color in &self.colors {
            self.apply_color_plain::<M>(color, &x, &yp, tier);
        }
        for runs in &self.runs {
            let do_run = |&(a, b): &(u32, u32)| {
                let slice = &self.cells[a as usize..b as usize];
                if self.ndof == 3 {
                    let mut i = 0;
                    while i < slice.len() {
                        if !self.hangs(&slice[i]) {
                            let start = i;
                            while i < slice.len() && !self.hangs(&slice[i]) {
                                i += 1;
                            }
                            let sub = &slice[start..i];
                            match tier {
                                #[cfg(target_arch = "x86_64")]
                                Simd::Avx512 => unsafe { plain_cells_3_avx512::<M>(sub.iter(), &self.k_ref, &self.k_cut, &x, &yp) },
                                #[cfg(target_arch = "x86_64")]
                                Simd::Avx2 => unsafe { plain_cells_3_avx2::<M>(sub.iter(), &self.k_ref, &self.k_cut, &x, &yp) },
                                Simd::Scalar => {
                                    for c in sub {
                                        unsafe { self.plain_element(c, &x, &yp) };
                                    }
                                }
                            }
                        } else {
                            unsafe { self.weighted_element(&slice[i], &x, &yp) };
                            i += 1;
                        }
                    }
                } else {
                    for c in slice {
                        if !self.hangs(c) {
                            unsafe { self.plain_element(c, &x, &yp) };
                        } else {
                            unsafe { self.weighted_element(c, &x, &yp) };
                        }
                    }
                }
            };
            if runs.len() >= PAR_RUNS {
                runs.par_iter().with_min_len(16).for_each(do_run);
            } else {
                runs.iter().for_each(do_run);
            }
        }
        for color in &self.loose {
            if color.len() >= PAR_CELLS {
                // SAFETY: cells of one loose colour write no dof in common.
                color.par_iter().with_min_len(CELL_GRAIN).for_each(|&ci| unsafe { self.weighted_element(&self.cells[ci as usize], &x, &yp) });
            } else {
                for &ci in color {
                    // SAFETY: serial loop.
                    unsafe { self.weighted_element(&self.cells[ci as usize], &x, &yp) };
                }
            }
        }
        for (x, y) in x.into_iter().zip(y) {
            self.apply_tail(x, y, shift);
        }
    }
}
