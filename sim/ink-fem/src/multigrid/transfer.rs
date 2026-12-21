use crate::NODE_GRAIN;
use crate::numerics::PAR_DOFS;
use crate::system::Ptr;
use rayon::prelude::*;

/// The trilinear prolongation by fine rows (`rows`, `cols`, `w`) and its transpose by coarse rows (`t_`).
pub(crate) struct Transfer {
    pub(crate) rows: Vec<u32>,
    pub(crate) cols: Vec<u32>,
    pub(crate) w: Vec<f64>,
    pub(crate) t_rows: Vec<u32>,
    pub(crate) t_cols: Vec<u32>,
    pub(crate) t_w: Vec<f64>,
}

impl Transfer {
    pub(super) fn prolong_add_many<const M: usize>(&self, nd: usize, coarse: [&[f64]; M], fine: &mut [&mut [f64]; M]) {
        match nd {
            1 => self.prolong_add_nd::<M, 1>(coarse, fine),
            3 => self.prolong_add_nd::<M, 3>(coarse, fine),
            _ => unreachable!("a node holds 1 or 3 unknowns"),
        }
    }

    pub(super) fn restrict_residual_many<const M: usize>(&self, nd: usize, b: [&[f64]; M], kx: [&[f64]; M], out: [&mut [f64]; M]) {
        match nd {
            1 => self.restrict_residual_nd::<M, 1>(b, kx, out),
            3 => self.restrict_residual_nd::<M, 3>(b, kx, out),
            _ => unreachable!("a node holds 1 or 3 unknowns"),
        }
    }

    /// `fine += P coarse`, each fine node's row of `P` read once for all `M` vectors.
    fn prolong_add_nd<const M: usize, const ND: usize>(&self, coarse: [&[f64]; M], fine: &mut [&mut [f64]; M]) {
        let n_dofs = fine[0].len();
        let fp: [Ptr; M] = std::array::from_fn(|v| Ptr(fine[v].as_mut_ptr()));
        let do_node = |n: usize| {
            let mut acc = [[0.0f64; ND]; M];
            for idx in self.rows[n] as usize..self.rows[n + 1] as usize {
                let base = self.cols[idx] as usize * ND;
                let w = self.w[idx];
                for v in 0..M {
                    for d in 0..ND {
                        acc[v][d] += w * coarse[v][base + d];
                    }
                }
            }
            for v in 0..M {
                for d in 0..ND {
                    // SAFETY: each node writes only its own `ND` entries.
                    unsafe { *fp[v].0.add(n * ND + d) += acc[v][d] };
                }
            }
        };
        if n_dofs < PAR_DOFS {
            (0..n_dofs / ND).for_each(do_node);
        } else {
            (0..n_dofs / ND).into_par_iter().with_min_len(NODE_GRAIN).for_each(do_node);
        }
    }

    /// `out = P^T (b - kx)`, each coarse node's column of `P` read once for all `M` vectors.
    fn restrict_residual_nd<const M: usize, const ND: usize>(&self, b: [&[f64]; M], kx: [&[f64]; M], mut out: [&mut [f64]; M]) {
        let n_dofs = out[0].len();
        let op: [Ptr; M] = std::array::from_fn(|v| Ptr(out[v].as_mut_ptr()));
        let do_coarse = |c: usize| {
            let mut acc = [[0.0f64; ND]; M];
            for idx in self.t_rows[c] as usize..self.t_rows[c + 1] as usize {
                let base = self.t_cols[idx] as usize * ND;
                let w = self.t_w[idx];
                for v in 0..M {
                    for d in 0..ND {
                        acc[v][d] += w * (b[v][base + d] - kx[v][base + d]);
                    }
                }
            }
            for v in 0..M {
                for d in 0..ND {
                    // SAFETY: each coarse node writes only its own `ND` entries.
                    unsafe { *op[v].0.add(c * ND + d) = acc[v][d] };
                }
            }
        };
        if n_dofs < PAR_DOFS {
            (0..n_dofs / ND).for_each(do_coarse);
        } else {
            (0..n_dofs / ND).into_par_iter().with_min_len(NODE_GRAIN).for_each(do_coarse);
        }
    }

    pub(crate) fn restrict(&self, nd: usize, fine: &[f64], ncoarse: usize) -> Vec<f64> {
        let mut out = vec![0.0; ncoarse * nd];
        let node = |(c, o): (usize, &mut [f64])| {
            for e in self.t_rows[c] as usize..self.t_rows[c + 1] as usize {
                let (n, w) = (self.t_cols[e] as usize, self.t_w[e]);
                for d in 0..nd {
                    o[d] += w * fine[n * nd + d];
                }
            }
        };
        if out.len() < PAR_DOFS {
            out.chunks_exact_mut(nd).enumerate().for_each(node);
        } else {
            out.par_chunks_mut(nd).with_min_len(NODE_GRAIN).enumerate().for_each(node);
        }
        out
    }
}
