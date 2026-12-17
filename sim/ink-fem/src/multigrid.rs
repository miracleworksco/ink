//! Geometric multigrid preconditioner for CG: coarse matrices are exact Galerkin products P^T K P, since
//! trilinear coarse functions are exact on the fine grid. Chebyshev-Jacobi smoothing, dense Cholesky at the bottom.

mod coarsen;
mod patch;
mod smooth;
mod transfer;

use crate::GRAIN;
use crate::eigen::spare_of;
use crate::numerics::{PAR_DOFS, dot, each_pair, pcg_step_norm2};
use crate::system::System;
use coarsen::dense_cholesky;
pub(crate) use coarsen::{coarsen, color_cells};
pub(crate) use patch::Patches;
use rayon::prelude::*;
use smooth::{chebyshev_in, inverse_diagonal, max_eigen};
pub(crate) use transfer::Transfer;

const CHEB_DEGREE: usize = 3;
/// Chebyshev damps D^-1 K's spectrum from its largest eigenvalue down to this fraction of it.
const CHEB_SPAN: f64 = 30.0;
const COARSEST_DOFS: usize = 1000;

pub(crate) struct Level {
    sys: System,
    inv: Vec<f64>,
    lam: f64,
}

enum Coarsest {
    Cholesky { n: usize, l: Vec<f64> },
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

impl Multigrid {
    pub(crate) fn build(fine: &System, node_idx: &[[i64; 3]]) -> Multigrid {
        let fine_inv = inverse_diagonal(fine);
        let fine_lam = max_eigen(fine, &fine_inv);
        let (mut levels, mut transfers) = (Vec::new(), Vec::new());
        let mut idx = node_idx.to_vec();
        let mut prev_dofs = fine.ndofs;
        loop {
            let last = levels.last().map(|l: &Level| &l.sys).unwrap_or(fine);
            if last.ndofs <= COARSEST_DOFS {
                break;
            }
            let (sys, cidx, t) = coarsen(last, &idx);
            let shrunk = sys.ndofs as f64 / prev_dofs as f64;
            prev_dofs = sys.ndofs;
            let inv = inverse_diagonal(&sys);
            let lam = max_eigen(&sys, &inv);
            levels.push(Level { sys, inv, lam });
            transfers.push(t);
            idx = cidx;
            if shrunk > 0.75 {
                break;
            }
        }
        // With no coarser level the fine one is the bottom's, solved without smoothing.
        let fine_patches = if levels.is_empty() { None } else { Patches::build(fine, &fine_inv, fine_lam / CHEB_SPAN) };
        let bottom = levels.last().map(|l| &l.sys).unwrap_or(fine);
        let coarsest = if bottom.ndofs <= COARSEST_DOFS { dense_cholesky(bottom).unwrap_or(Coarsest::Smooth) } else { Coarsest::Smooth };
        Multigrid { fine_inv, fine_lam, fine_patches, levels, transfers, coarsest }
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
        self.vcycles_into(fine, [b], [out], &mut scratch.levels);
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
                    self.vcycles_into(fine, [b0, b1], [&mut x0, &mut x1], &mut scratch2.levels);
                    out.push(x0);
                    out.push(x1);
                }
                _ => {
                    let mut x0 = spare_of(spare, fine.ndofs);
                    self.vcycles_into(fine, [&chunk[0]], [&mut x0], &mut scratch1.levels);
                    out.push(x0);
                }
            }
        }
        out
    }

    fn vcycles_into<const M: usize>(&self, fine: &System, b: [&[f64]; M], out: [&mut [f64]; M], scratch: &mut [LevelScratch<M>]) {
        let (cur, rest) = scratch.split_first_mut().expect("scratch level");
        self.cycle(0, fine, b, out, &mut cur.work, rest);
    }

    /// A V-cycle from level `l` into the level's own `x`.
    fn vcycles_sub<const M: usize>(&self, l: usize, fine: &System, b: [&[f64]; M], scratch: &mut [LevelScratch<M>]) {
        let (cur, rest) = scratch.split_first_mut().expect("scratch level");
        self.cycle(l, fine, b, muts(&mut cur.x), &mut cur.work, rest);
    }

    fn cycle<const M: usize>(&self, l: usize, fine: &System, b: [&[f64]; M], mut out: [&mut [f64]; M], w: &mut Work<M>, rest: &mut [LevelScratch<M>]) {
        let (sys, inv, lam) = self.level(l, fine);
        if l == self.levels.len() {
            match &self.coarsest {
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
        self.vcycles_sub(l + 1, fine, refs(&w.rc), rest);
        t.prolong_add_many(sys.ndof, refs(&rest[0].x), &mut out);
        if let Some(p) = patches {
            p.sweep(sys, b, &mut out, false);
        }
        chebyshev_in(sys, inv, lam, deg, &mut out, b, &mut w.r, &mut w.d, &mut w.kx, &mut w.kd, false);
    }
}

pub(crate) fn pcg(sys: &System, shift: &[f64], precond: &mut dyn FnMut(&[f64], &mut [f64]), b: &[f64], x: &mut [f64], tol: f64, max_iter: usize) -> (usize, f64) {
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
    let mut ap = vec![0.0; n];
    apply(x, &mut ap);
    let mut r = vec![0.0; n];
    if n >= PAR_DOFS {
        r.par_iter_mut().with_min_len(GRAIN).zip(b).zip(&ap).for_each(|((r, &b), &a)| *r = b - a);
    } else {
        for ((r, &b), &a) in r.iter_mut().zip(b).zip(&ap) {
            *r = b - a;
        }
    }
    let bnorm = dot(b, b).sqrt().max(1e-300);
    let mut res = dot(&r, &r).sqrt() / bnorm;
    if res <= tol {
        return (0, res);
    }
    let mut z = vec![0.0; n];
    precond(&r, &mut z);
    let mut p = z.clone();
    let mut rz = dot(&r, &z);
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
        apply(&p, &mut ap);
        let pap = dot(&p, &ap);
        if !pap.is_finite() {
            res = f64::NAN;
            break;
        }
        if pap <= 0.0 {
            break;
        }
        let alpha = rz / pap;
        let r2 = pcg_step_norm2(x, &p, &mut r, &ap, alpha);
        iters += 1;
        res = r2.sqrt() / bnorm;
        if res <= tol || iters >= max_iter {
            break;
        }
        precond(&r, &mut z);
        let rz_new = dot(&r, &z);
        let beta = rz_new / rz;
        rz = rz_new;
        each_pair(&mut p, &z, |p, z| *p = z + beta * *p);
    }
    (iters, res)
}
