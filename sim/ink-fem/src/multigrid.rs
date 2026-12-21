//! Geometric multigrid preconditioner for CG: coarse matrices are exact Galerkin products P^T K P, since
//! trilinear coarse functions are exact on the fine grid. Chebyshev-Jacobi smoothing, dense Cholesky at the bottom.

mod coarsen;
mod patch;
mod skyline;
mod smooth;
mod transfer;

use crate::GRAIN;
use crate::eigen::spare_of;
use crate::numerics::{PAR_DOFS, dot, each_pair, pcg_step_norm2};
use crate::system::System;
pub(crate) use coarsen::color_cells;
use coarsen::{CoarseMap, CoarsePlan, assemble_dense, coarsen_for_redesign, coarsen_with_map, dense_cholesky, factor_dense, propagate_cell_deltas, update_coarse_numeric};
pub(crate) use patch::Patches;
use rayon::prelude::*;
use skyline::{SkylineFactor, factor_skyline, skyline_cholesky};
use smooth::{chebyshev_in, inverse_diagonal, max_eigen};
pub(crate) use transfer::Transfer;

const CHEB_DEGREE: usize = 3;
/// Chebyshev damps D^-1 K's spectrum from its largest eigenvalue down to this fraction of it.
const CHEB_SPAN: f64 = 30.0;
const COARSEST_DOFS: usize = 1000;
/// Up to this many DOFs, try an exact RCM-skyline direct Cholesky solve before coarsening further
/// (eliminates coarse-grid bending/shear locking on slender, thin-walled, and truss structures).
const COARSEST_SKYLINE_DOFS: usize = 4500;

pub(crate) struct Level {
    sys: System,
    inv: Vec<f64>,
    lam: f64,
    map: Option<CoarseMap>,
}

pub(crate) enum Coarsest {
    Cholesky { n: usize, l: Vec<f64> },
    Skyline(Box<SkylineFactor>),
    Smooth,
}

pub(crate) struct Multigrid {
    fine_inv: Vec<f64>,
    fine_lam: f64,
    /// The fine level's sliver cells, solved block by block (`patch`): where it has none, the cycle is as it was.
    fine_patches: Option<Patches>,
    pub(crate) levels: Vec<Level>,
    transfers: Vec<Transfer>,
    coarsest: Coarsest,
}

struct LevelScratch<const M: usize> {
    x: [Vec<f64>; M],
    work: Work<M>,
}

/// A level's smoothing vectors and its restricted residual `rc`.
struct Work<const M: usize> {
    r: [Vec<f64>; M],
    d: [Vec<f64>; M],
    kx: [Vec<f64>; M],
    kd: [Vec<f64>; M],
    rc: [Vec<f64>; M],
}

pub(crate) struct MgScratch<const M: usize> {
    levels: Vec<LevelScratch<M>>,
}

fn refs<const M: usize>(v: &[Vec<f64>; M]) -> [&[f64]; M] {
    v.each_ref().map(|v| &v[..])
}
fn muts<const M: usize>(v: &mut [Vec<f64>; M]) -> [&mut [f64]; M] {
    v.each_mut().map(|v| &mut v[..])
}

/// Cached symbolic multigrid hierarchy for topology redesign: coarse connectivity, transfer
/// matrices, BSR sparsity, and scratch buffers are built once and refreshed numerically in place.
pub(crate) struct RedesignMg {
    mg: Multigrid,
    fine_inc: Option<crate::system::BsrIncidence>,
    plans: Vec<CoarsePlan>,
    scratch: MgScratch<1>,
}

impl RedesignMg {
    pub(crate) fn build(fine: &mut System, node_idx: &[[i64; 3]]) -> Self {
        let fine_inc = fine.init_redesign_fast_op();
        let fine_inv = inverse_diagonal(fine);
        let fine_lam = max_eigen(fine, &fine_inv);
        let (mut levels, mut transfers, mut plans) = (Vec::new(), Vec::new(), Vec::new());
        let mut idx = node_idx.to_vec();
        let mut prev_dofs = fine.ndofs;
        loop {
            let last = levels.last().map(|l: &Level| &l.sys).unwrap_or(fine);
            if last.ndofs <= COARSEST_DOFS {
                break;
            }
            let (sys, cidx, t, plan) = coarsen_for_redesign(last, &idx);
            let shrunk = sys.ndofs as f64 / prev_dofs as f64;
            prev_dofs = sys.ndofs;
            let inv = inverse_diagonal(&sys);
            let lam = max_eigen(&sys, &inv);
            levels.push(Level { sys, inv, lam, map: None });
            transfers.push(t);
            plans.push(plan);
            idx = cidx;
            if shrunk > 0.75 {
                break;
            }
        }
        let fine_patches = if levels.is_empty() { None } else { Patches::build(fine, &fine_inv, fine_lam / CHEB_SPAN) };
        let bottom = levels.last().map(|l| &l.sys).unwrap_or(fine);
        let coarsest = if bottom.ndofs <= COARSEST_DOFS { dense_cholesky(bottom).unwrap_or(Coarsest::Smooth) } else { Coarsest::Smooth };
        let mg = Multigrid { fine_inv, fine_lam, fine_patches, levels, transfers, coarsest };
        let scratch = mg.scratch::<1>(fine);
        RedesignMg { mg, fine_inc, plans, scratch }
    }

    pub(crate) fn update(&mut self, fine: &mut System) {
        if let Some(inc) = &self.fine_inc {
            fine.update_bsr_fast_op(inc);
        }
        self.mg.fine_inv = inverse_diagonal(fine);
        self.mg.fine_lam = max_eigen(fine, &self.mg.fine_inv);
        for l in 0..self.mg.levels.len() {
            if l == 0 {
                update_coarse_numeric(fine, &mut self.mg.levels[0].sys, &self.mg.transfers[0], &self.plans[0]);
            } else {
                let (prev, rest) = self.mg.levels.split_at_mut(l);
                update_coarse_numeric(&prev[l - 1].sys, &mut rest[0].sys, &self.mg.transfers[l], &self.plans[l]);
            }
            let lv = &mut self.mg.levels[l];
            lv.inv = inverse_diagonal(&lv.sys);
            lv.lam = max_eigen(&lv.sys, &lv.inv);
        }
        self.mg.fine_patches = if self.mg.levels.is_empty() { None } else { Patches::build(fine, &self.mg.fine_inv, self.mg.fine_lam / CHEB_SPAN) };
        let bottom = self.mg.levels.last().map(|l| &l.sys).unwrap_or(fine);
        self.mg.coarsest = if bottom.ndofs <= COARSEST_DOFS { dense_cholesky(bottom).unwrap_or(Coarsest::Smooth) } else { Coarsest::Smooth };
    }

    pub(crate) fn vcycle_into(&mut self, fine: &System, b: &[f64], out: &mut [f64]) {
        self.mg.vcycle_into(fine, b, out, &mut self.scratch);
    }
}

impl Multigrid {
    pub(crate) fn build(fine: &System, node_idx: &[[i64; 3]]) -> Result<Multigrid, crate::SolveError> {
        let fine_inv = inverse_diagonal(fine);
        let fine_lam = max_eigen(fine, &fine_inv);
        let (mut levels, mut transfers) = (Vec::new(), Vec::new());
        let mut idx = node_idx.to_vec();
        let mut prev_dofs = fine.ndofs;
        let mut skyline_coarsest: Option<SkylineFactor> = None;
        loop {
            crate::solve::halt()?;
            let last = levels.last().map(|l: &Level| &l.sys).unwrap_or(fine);
            if last.ndofs <= COARSEST_DOFS {
                break;
            }
            if last.ndof == 3
                && last.ndofs <= COARSEST_SKYLINE_DOFS
                && let Some(sky) = skyline_cholesky(last)
            {
                skyline_coarsest = Some(sky);
                break;
            }
            let (sys, cidx, t, map) = coarsen_with_map(last, &idx);
            crate::solve::halt()?;
            let shrunk = sys.ndofs as f64 / prev_dofs as f64;
            prev_dofs = sys.ndofs;
            let inv = inverse_diagonal(&sys);
            let lam = max_eigen(&sys, &inv);
            levels.push(Level { sys, inv, lam, map: Some(map) });
            transfers.push(t);
            idx = cidx;
            if shrunk > 0.75 {
                break;
            }
        }
        // With no coarser level the fine one is the bottom's, solved without smoothing.
        let fine_patches = if levels.is_empty() { None } else { Patches::build(fine, &fine_inv, fine_lam / CHEB_SPAN) };
        crate::solve::halt()?;
        let bottom = levels.last().map(|l| &l.sys).unwrap_or(fine);
        let coarsest = if let Some(sky) = skyline_coarsest {
            Coarsest::Skyline(Box::new(sky))
        } else if bottom.ndofs <= COARSEST_DOFS {
            dense_cholesky(bottom).unwrap_or(Coarsest::Smooth)
        } else {
            Coarsest::Smooth
        };
        Ok(Multigrid { fine_inv, fine_lam, fine_patches, levels, transfers, coarsest })
    }

    /// Incrementally updates coarse Galerkin cut-cell matrices, `ExteriorBsr3`, restricted
    /// `lowrank`, inverse diagonals, spectral bounds, fine patches, and coarsest factor in place
    /// when a small subset of 3-DOF fine cut cells changes (e.g. mirror parity sectors).
    /// Returns `false` if any level cannot be updated in place (caller falls back to `build`).
    pub(crate) fn update_cut_deltas(&mut self, fine: &System, fine_deltas: &[(usize, [f64; 576])]) -> bool {
        if fine.ndof != 3 {
            return false;
        }
        let mut cur_deltas: Vec<(usize, [f64; 576])> = fine_deltas.to_vec();
        for l in 0..self.levels.len() {
            let t = &self.transfers[l];
            let next_deltas = if l == 0 {
                let lv = &mut self.levels[0];
                let Some(map) = &lv.map else { return false };
                let Some(next) = propagate_cell_deltas(fine, &mut lv.sys, map, &cur_deltas) else {
                    return false;
                };
                let ncoarse = lv.sys.ndofs / 3;
                lv.sys.lowrank = fine.lowrank.iter().map(|(w, g)| (*w, t.restrict(3, g, ncoarse))).collect();
                lv.inv = inverse_diagonal(&lv.sys);
                lv.lam = max_eigen(&lv.sys, &lv.inv);
                next
            } else {
                let (prev, rest) = self.levels.split_at_mut(l);
                let prev_sys = &prev[l - 1].sys;
                let lv = &mut rest[0];
                let Some(map) = &lv.map else { return false };
                let Some(next) = propagate_cell_deltas(prev_sys, &mut lv.sys, map, &cur_deltas) else {
                    return false;
                };
                let ncoarse = lv.sys.ndofs / 3;
                lv.sys.lowrank = prev_sys.lowrank.iter().map(|(w, g)| (*w, t.restrict(3, g, ncoarse))).collect();
                lv.inv = inverse_diagonal(&lv.sys);
                lv.lam = max_eigen(&lv.sys, &lv.inv);
                next
            };
            cur_deltas = next_deltas;
        }
        self.fine_inv = inverse_diagonal(fine);
        self.fine_lam = max_eigen(fine, &self.fine_inv);
        self.fine_patches = if self.levels.is_empty() { None } else { Patches::build(fine, &self.fine_inv, self.fine_lam / CHEB_SPAN) };
        let bottom = self.levels.last().map(|l| &l.sys).unwrap_or(fine);
        let next_coarsest = match &self.coarsest {
            Coarsest::Skyline(sky) => {
                let profile = sky.profile().clone();
                let vals = profile.assemble_system(bottom);
                match factor_skyline(profile, vals, &bottom.lowrank, Vec::new()) {
                    Some(s) => Some(Coarsest::Skyline(Box::new(s))),
                    None if bottom.ndofs > COARSEST_DOFS => return false,
                    None => None,
                }
            }
            _ => None,
        };
        self.coarsest = if let Some(c) = next_coarsest {
            c
        } else if bottom.ndofs <= COARSEST_DOFS {
            dense_cholesky(bottom).unwrap_or(Coarsest::Smooth)
        } else if bottom.ndof == 3 && bottom.ndofs <= COARSEST_SKYLINE_DOFS {
            skyline_cholesky(bottom).map(|s| Coarsest::Skyline(Box::new(s))).unwrap_or(Coarsest::Smooth)
        } else {
            Coarsest::Smooth
        };
        true
    }

    /// Updates only the diagonal shift (`fine.shift`), inverse diagonals, spectral bounds,
    /// fine patches, and coarsest Cholesky factor in place, reusing all coarse meshes,
    /// transfers, and assembled `FastOp` structures (e.g. across transient time-step levels).
    pub(crate) fn update_shift(&mut self, fine: &System) {
        self.fine_inv = inverse_diagonal(fine);
        self.fine_lam = max_eigen(fine, &self.fine_inv);
        for l in 0..self.levels.len() {
            let ncoarse = self.levels[l].sys.ndofs / fine.ndof;
            let next_shift = if l == 0 {
                if fine.shift.is_empty() { Vec::new() } else { self.transfers[0].restrict(fine.ndof, &fine.shift, ncoarse) }
            } else {
                let prev = &self.levels[l - 1].sys.shift;
                if prev.is_empty() { Vec::new() } else { self.transfers[l].restrict(fine.ndof, prev, ncoarse) }
            };
            let lv = &mut self.levels[l];
            lv.sys.shift = next_shift;
            lv.inv = inverse_diagonal(&lv.sys);
            lv.lam = max_eigen(&lv.sys, &lv.inv);
        }
        self.fine_patches = if self.levels.is_empty() { None } else { Patches::build(fine, &self.fine_inv, self.fine_lam / CHEB_SPAN) };
        let bottom = self.levels.last().map(|l| &l.sys).unwrap_or(fine);
        self.coarsest = if bottom.ndofs <= COARSEST_DOFS {
            dense_cholesky(bottom).unwrap_or(Coarsest::Smooth)
        } else if bottom.ndof == 3 && bottom.ndofs <= COARSEST_SKYLINE_DOFS {
            skyline_cholesky(bottom).map(|s| Coarsest::Skyline(Box::new(s))).unwrap_or(Coarsest::Smooth)
        } else {
            Coarsest::Smooth
        };
    }

    /// Whether the bottom of the cycle is solved exactly (factored), not smoothed.
    pub(crate) fn has_direct_coarsest(&self) -> bool {
        !matches!(self.coarsest, Coarsest::Smooth)
    }

    pub(crate) fn transfers(&self) -> &[Transfer] {
        &self.transfers
    }

    fn bottom<'a>(&'a self, fine: &'a System) -> &'a System {
        self.levels.last().map(|l| &l.sys).unwrap_or(fine)
    }

    /// Builds an SPD Cholesky factor for the shifted coarsest matrix `A_L = K_L + scale * K_{G,L}`
    /// (with `G_eff = (I_3 ⊗ G_base) + sum_d (e_d e_d^T ⊗ delta[d]) - sum_k t_k t_k^T`) so buckling
    /// `stable_at_in` preconditions all global buckling modes simultaneously. Returns `None` if
    /// `A_L` is not SPD (or cannot fit in the coarsest solver layout), safely falling back to `K_L`.
    pub(crate) fn build_shifted_coarsest(&self, fine: &System, mut for_entries: impl FnMut(&mut dyn FnMut(usize, usize, f64)), turns_c: Vec<Vec<f64>>) -> Option<Coarsest> {
        let bottom = self.bottom(fine);
        match &self.coarsest {
            Coarsest::Skyline(sky) => {
                let profile = sky.profile().expanded_with(|visit| {
                    for_entries(&mut |r, c, _| visit(r, c));
                })?;
                let mut vals = profile.assemble_system(bottom);
                let mut ok = true;
                for_entries(&mut |r, c, v| ok &= profile.add_entry(&mut vals, r, c, v));
                if !ok {
                    return None;
                }
                factor_skyline(profile, vals, &bottom.lowrank, turns_c).map(|f| Coarsest::Skyline(Box::new(f)))
            }
            Coarsest::Cholesky { n, .. } => {
                let n = *n;
                let mut a = assemble_dense(bottom);
                for_entries(&mut |r, c, v| {
                    a[r * n + c] += v;
                });
                for f in &turns_c {
                    for i in 0..n {
                        let fi = f[i];
                        if fi == 0.0 {
                            continue;
                        }
                        for j in 0..=i {
                            a[i * n + j] -= fi * f[j];
                        }
                    }
                }
                factor_dense(n, a)
            }
            Coarsest::Smooth => None,
        }
    }

    pub(crate) fn scratch<const M: usize>(&self, fine: &System) -> MgScratch<M> {
        let nlevels = self.levels.len() + 1;
        let mut levels = Vec::with_capacity(nlevels);
        for l in 0..nlevels {
            let ndofs = self.level(l, fine).0.ndofs;
            let rc_len = if l + 1 < nlevels { self.level(l + 1, fine).0.ndofs } else { 0 };
            let zeros = |n: usize| std::array::from_fn(|_| vec![0.0; n]);
            levels.push(LevelScratch { x: zeros(ndofs), work: Work { r: zeros(ndofs), d: zeros(ndofs), kx: zeros(ndofs), kd: zeros(ndofs), rc: zeros(rc_len) } });
        }
        MgScratch { levels }
    }

    #[cfg(test)]
    pub(crate) fn fine_patches(&self) -> Option<&Patches> {
        self.fine_patches.as_ref()
    }

    fn level<'a>(&'a self, l: usize, fine: &'a System) -> (&'a System, &'a [f64], f64) {
        if l == 0 {
            (fine, &self.fine_inv, self.fine_lam)
        } else {
            let lv = &self.levels[l - 1];
            (&lv.sys, &lv.inv, lv.lam)
        }
    }

    pub(crate) fn vcycle_into(&self, fine: &System, b: &[f64], out: &mut [f64], scratch: &mut MgScratch<1>) {
        self.vcycles_into(fine, [b], [out], &mut scratch.levels, &self.coarsest);
    }

    pub(crate) fn vcycle_into_with_coarsest(&self, fine: &System, b: &[f64], out: &mut [f64], scratch: &mut MgScratch<1>, coarsest: Option<&Coarsest>) {
        self.vcycles_into(fine, [b], [out], &mut scratch.levels, coarsest.unwrap_or(&self.coarsest));
    }

    /// A cycle on each of `b`, two at a time, each written whole (its smoothing starts from zero) over a
    /// vector of `spare` where one is left (`eigen::spare_of`).
    pub(crate) fn vcycle_each_with(&self, fine: &System, b: &[Vec<f64>], spare: &mut Vec<Vec<f64>>, scratch2: &mut MgScratch<2>, scratch1: &mut MgScratch<1>) -> Vec<Vec<f64>> {
        let mut out = Vec::with_capacity(b.len());
        for chunk in b.chunks(2) {
            match chunk {
                [b0, b1] => {
                    let mut x0 = spare_of(spare, fine.ndofs);
                    let mut x1 = spare_of(spare, fine.ndofs);
                    self.vcycles_into(fine, [b0, b1], [&mut x0, &mut x1], &mut scratch2.levels, &self.coarsest);
                    out.push(x0);
                    out.push(x1);
                }
                _ => {
                    let mut x0 = spare_of(spare, fine.ndofs);
                    self.vcycles_into(fine, [&chunk[0]], [&mut x0], &mut scratch1.levels, &self.coarsest);
                    out.push(x0);
                }
            }
        }
        out
    }

    fn vcycles_into<const M: usize>(&self, fine: &System, b: [&[f64]; M], out: [&mut [f64]; M], scratch: &mut [LevelScratch<M>], coarsest: &Coarsest) {
        let (cur, rest) = scratch.split_first_mut().expect("scratch level");
        self.cycle(0, fine, b, out, &mut cur.work, rest, coarsest);
    }

    /// A V-cycle from level `l` into the level's own `x`.
    fn vcycles_sub<const M: usize>(&self, l: usize, fine: &System, b: [&[f64]; M], scratch: &mut [LevelScratch<M>], coarsest: &Coarsest) {
        let (cur, rest) = scratch.split_first_mut().expect("scratch level");
        self.cycle(l, fine, b, muts(&mut cur.x), &mut cur.work, rest, coarsest);
    }

    fn cycle<const M: usize>(&self, l: usize, fine: &System, b: [&[f64]; M], mut out: [&mut [f64]; M], w: &mut Work<M>, rest: &mut [LevelScratch<M>], coarsest: &Coarsest) {
        let (sys, inv, lam) = self.level(l, fine);
        if l == self.levels.len() {
            match coarsest {
                Coarsest::Cholesky { n, l: chol } => {
                    let n = *n;
                    for v in 0..M {
                        let y = &mut out[v][..n];
                        y.copy_from_slice(&b[v][..n]);
                        for i in 0..n {
                            let row = &chol[i * n..i * n + i];
                            let mut s = 0.0;
                            for k in 0..i {
                                s += row[k] * y[k];
                            }
                            y[i] = (y[i] - s) / chol[i * n + i];
                        }
                        for i in (0..n).rev() {
                            y[i] /= chol[i * n + i];
                            let yi = y[i];
                            for (yk, lk) in y[..i].iter_mut().zip(&chol[i * n..i * n + i]) {
                                *yk -= lk * yi;
                            }
                        }
                    }
                }
                Coarsest::Skyline(sky) => sky.solve_many(b, &mut out, &mut w.r),
                Coarsest::Smooth => chebyshev_in(sys, inv, lam, 30, &mut out, b, &mut w.r, &mut w.d, &mut w.kx, &mut w.kd, true),
            }
            return;
        }
        let deg = CHEB_DEGREE;
        let patches = if l == 0 { self.fine_patches.as_ref() } else { None };
        chebyshev_in(sys, inv, lam, deg, &mut out, b, &mut w.r, &mut w.d, &mut w.kx, &mut w.kd, true);
        if let Some(p) = patches {
            p.sweep(sys, b, &mut out, true);
        }
        let out_r: [&[f64]; M] = std::array::from_fn(|v| &*out[v]);
        sys.applies_precond(out_r, muts(&mut w.kx));
        let t = &self.transfers[l];
        t.restrict_residual_many(sys.ndof, b, refs(&w.kx), muts(&mut w.rc));
        self.vcycles_sub(l + 1, fine, refs(&w.rc), rest, coarsest);
        t.prolong_add_many(sys.ndof, refs(&rest[0].x), &mut out);
        if let Some(p) = patches {
            p.sweep(sys, b, &mut out, false);
        }
        chebyshev_in(sys, inv, lam, deg, &mut out, b, &mut w.r, &mut w.d, &mut w.kx, &mut w.kd, false);
    }
}

pub(crate) struct PcgScratch {
    ap: Vec<f64>,
    r: Vec<f64>,
    z: Vec<f64>,
    p: Vec<f64>,
}

impl PcgScratch {
    pub(crate) fn new(n: usize) -> Self {
        Self { ap: vec![0.0; n], r: vec![0.0; n], z: vec![0.0; n], p: vec![0.0; n] }
    }
}

pub(crate) fn pcg(sys: &System, shift: &[f64], precond: &mut dyn FnMut(&[f64], &mut [f64]), b: &[f64], x: &mut [f64], tol: f64, max_iter: usize) -> (usize, f64) {
    let mut scratch = PcgScratch::new(b.len());
    pcg_inner(sys, shift, precond, b, x, tol, max_iter, &mut scratch, false)
}

pub(crate) fn pcg_with_scratch(
    sys: &System,
    shift: &[f64],
    precond: &mut dyn FnMut(&[f64], &mut [f64]),
    b: &[f64],
    x: &mut [f64],
    tol: f64,
    max_iter: usize,
    scratch: &mut PcgScratch,
) -> (usize, f64) {
    pcg_inner(sys, shift, precond, b, x, tol, max_iter, scratch, true)
}

fn pcg_inner(
    sys: &System,
    shift: &[f64],
    precond: &mut dyn FnMut(&[f64], &mut [f64]),
    b: &[f64],
    x: &mut [f64],
    tol: f64,
    max_iter: usize,
    scratch: &mut PcgScratch,
    reset_if_worse: bool,
) -> (usize, f64) {
    let apply = |p: &[f64], out: &mut [f64]| {
        sys.apply(p, out);
        if !shift.is_empty() {
            if out.len() >= PAR_DOFS {
                out.par_iter_mut().with_min_len(GRAIN).zip(p).zip(shift).for_each(|((o, p), s)| *o += s * p);
            } else {
                for ((o, &p), &s) in out.iter_mut().zip(p).zip(shift) {
                    *o += s * p;
                }
            }
        }
    };
    let n = b.len();
    let PcgScratch { ap, r, z, p } = scratch;
    let b2 = dot(b, b);
    let bnorm = b2.sqrt().max(1e-300);
    let has_x = x.iter().any(|&v| v != 0.0);
    let mut r2 = if has_x {
        apply(x, ap);
        if n >= PAR_DOFS {
            r.par_iter_mut().with_min_len(GRAIN).zip(b).zip(&*ap).for_each(|((r, &b), &a)| *r = b - a);
        } else {
            for ((r, &b), &a) in r.iter_mut().zip(b).zip(&*ap) {
                *r = b - a;
            }
        }
        let warm_r2 = dot(r, r);
        if reset_if_worse && (!warm_r2.is_finite() || warm_r2 > b2) {
            // If an extrapolated/interpolated guess increases the residual norm above zero-start, reset cleanly to 0.
            x.fill(0.0);
            r.copy_from_slice(b);
            b2
        } else {
            warm_r2
        }
    } else {
        r.copy_from_slice(b);
        b2
    };
    let mut res = r2.sqrt() / bnorm;
    if res <= tol || ink_kernel::stop::reached() {
        return (0, res);
    }
    precond(r, z);
    p.copy_from_slice(z);
    let mut rz = dot(r, z);
    let mut iters = 0;
    let (mut checkpoint, mut checkpoint_res) = (0usize, res);
    while iters < max_iter && res > tol {
        // The call's time limit: the caller's `halt` turns the unfinished solve into a stop.
        if ink_kernel::stop::reached() {
            break;
        }
        if iters - checkpoint >= 500 {
            if res > 0.5 * checkpoint_res {
                break;
            }
            (checkpoint, checkpoint_res) = (iters, res);
        }
        apply(p, ap);
        let pap = dot(p, ap);
        if !pap.is_finite() {
            res = f64::NAN;
            break;
        }
        if pap <= 0.0 {
            break;
        }
        let alpha = rz / pap;
        r2 = pcg_step_norm2(x, p, r, ap, alpha);
        iters += 1;
        res = r2.sqrt() / bnorm;
        if res <= tol || iters >= max_iter || ink_kernel::stop::reached() {
            break;
        }
        precond(r, z);
        let rz_new = dot(r, z);
        let beta = rz_new / rz;
        rz = rz_new;
        each_pair(p, z, |p, z| *p = z + beta * *p);
    }
    (iters, res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Physics;
    use crate::cells::{ALL, SimCell};
    use crate::element::{element_basis, full_moments};
    use ink_core::hash::FxMap;

    fn grid_system(ndof: usize, nx: i64, ny: i64, nz: i64, cut_x0: bool) -> (System, Vec<[i64; 3]>) {
        let phys = if ndof == 3 { Physics::Elastic { nu: 0.3 } } else { Physics::Heat };
        let basis = element_basis(phys);
        let k_ref = basis.matrix(phys, &full_moments(), 1.0);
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
        let mut k_cut = Vec::new();
        let stride = (8 * ndof) * (8 * ndof);
        for ix in 0..nx {
            for iy in 0..ny {
                for iz in 0..nz {
                    let nodes: [u32; 8] = std::array::from_fn(|k| get_node([ix + (k & 1) as i64, iy + ((k >> 1) & 1) as i64, iz + ((k >> 2) & 1) as i64]));
                    let is_cut = cut_x0 && ix == 0;
                    let cut = if is_cut {
                        let id = (k_cut.len() / stride) as u32;
                        k_cut.extend_from_slice(&k_ref);
                        // Scale cut-cell matrix by 100.0 so `coef = 1.0` matches uniform cells' `100.0`.
                        let start = k_cut.len() - stride;
                        for v in &mut k_cut[start..] {
                            *v *= 100.0;
                        }
                        id
                    } else {
                        u32::MAX
                    };
                    cells.push(SimCell {
                        idx: [ix, iy, iz],
                        nodes,
                        frac: 1.0,
                        coef: if is_cut { 1.0 } else { 100.0 },
                        cut,
                        tape: None,
                        mult: 1.0,
                        nu: if ndof == 3 { 0.3 } else { 0.0 },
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
        let mut sys = System::new(ndof, cells, vec![k_ref], k_cut, node_idx.len(), &[], &[], 1, true);
        sys.shift = vec![0.0; sys.ndofs];
        for (ni, &g) in node_idx.iter().enumerate() {
            if g[0] == 0 {
                for d in 0..ndof {
                    sys.shift[ni * ndof + d] = 1e4;
                }
            }
        }
        (sys, node_idx)
    }

    #[test]
    fn update_shift_matches_fresh_multigrid_vcycle() {
        let (mut sys, node_idx) = grid_system(1, 12, 12, 12, false);
        let mut mg = Multigrid::build(&sys, &node_idx).unwrap();
        assert!(!mg.levels.is_empty());
        // Simulate changing transient time-step diagonal shift `C / dt`.
        for (i, s) in sys.shift.iter_mut().enumerate() {
            *s += 25.0 + (i % 5) as f64;
        }
        mg.update_shift(&sys);
        let fresh = Multigrid::build(&sys, &node_idx).unwrap();
        let b: Vec<f64> = (0..sys.ndofs).map(|i| (i as f64 * 0.31).sin()).collect();
        let (mut z_inc, mut z_fresh) = (vec![0.0; sys.ndofs], vec![0.0; sys.ndofs]);
        let mut sc1 = mg.scratch::<1>(&sys);
        let mut sc2 = fresh.scratch::<1>(&sys);
        mg.vcycle_into(&sys, &b, &mut z_inc, &mut sc1);
        fresh.vcycle_into(&sys, &b, &mut z_fresh, &mut sc2);
        let norm = z_fresh.iter().map(|v| v * v).sum::<f64>().sqrt();
        let diff = z_inc.iter().zip(&z_fresh).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        assert!(diff <= 1e-12 * norm, "update_shift vs fresh V-cycle rel diff = {}", diff / norm);
    }

    #[test]
    fn update_cut_deltas_matches_fresh_multigrid_vcycle() {
        let (mut sys, node_idx) = grid_system(3, 12, 12, 12, true);
        let mut mg = Multigrid::build(&sys, &node_idx).unwrap();
        assert!(!mg.levels.is_empty());
        let mut deltas = Vec::new();
        for (ci, c) in sys.cells.iter().enumerate() {
            if c.cut != u32::MAX {
                let mut dk = [0.0; 576];
                for i in 0..8 {
                    for d in 0..3 {
                        dk[(i * 3 + d) * 24 + i * 3 + d] = if d == 0 { 500.0 } else { 250.0 };
                    }
                }
                deltas.push((ci, dk));
            }
        }
        for (ci, dk) in &deltas {
            assert!(sys.add_cut_cell_delta(*ci, dk));
        }
        assert!(mg.update_cut_deltas(&sys, &deltas));
        let fresh = Multigrid::build(&sys, &node_idx).unwrap();
        let b: Vec<f64> = (0..sys.ndofs).map(|i| (i as f64 * 0.23).cos()).collect();
        let (mut z_inc, mut z_fresh) = (vec![0.0; sys.ndofs], vec![0.0; sys.ndofs]);
        let mut sc1 = mg.scratch::<1>(&sys);
        let mut sc2 = fresh.scratch::<1>(&sys);
        mg.vcycle_into(&sys, &b, &mut z_inc, &mut sc1);
        fresh.vcycle_into(&sys, &b, &mut z_fresh, &mut sc2);
        let norm = z_fresh.iter().map(|v| v * v).sum::<f64>().sqrt();
        let diff = z_inc.iter().zip(&z_fresh).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        assert!(diff <= 1e-12 * norm, "update_cut_deltas vs fresh V-cycle rel diff = {}", diff / norm);
    }
}
