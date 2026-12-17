use crate::NODE_GRAIN;
use crate::numerics::PAR_DOFS;
use crate::system::Ptr;
use rayon::prelude::*;

/// The trilinear prolongation by fine rows (`rows`, `cols`, `w`) and its transpose by coarse rows (`t_`).
pub(crate) struct Transfer {
    pub(crate) rows: Vec<u32>,
    pub(crate) cols: Vec<u32>,
    pub(crate) w: Vec<f64>,
    pub(super) t_rows: Vec<u32>,
    pub(super) t_cols: Vec<u32>,
    pub(super) t_w: Vec<f64>,
}

impl Transfer {
    pub(super) fn prolong_add_many<const M: usize>(&self, nd: usize, coarse: [&[f64]; M], fine: &mut [&mut [f64]; M]) {
        if nd == 3 {
            let n_nodes = fine[0].len() / 3;
            let fp: [Ptr; M] = std::array::from_fn(|v| Ptr(fine[v].as_mut_ptr()));
            let do_node = |n: usize| {
                let s = self.rows[n] as usize;
                let e = self.rows[n + 1] as usize;
                let mut acc = [[0.0f64; 3]; M];
                for idx in s..e {
                    let base = self.cols[idx] as usize * 3;
                    let w = self.w[idx];
                    for v in 0..M {
                        let cv = coarse[v];
                        acc[v][0] += w * cv[base];
                        acc[v][1] += w * cv[base + 1];
                        acc[v][2] += w * cv[base + 2];
                    }
                }
                let dst = n * 3;
                for v in 0..M {
                    unsafe {
                        let p = fp[v].0.add(dst);
                        *p += acc[v][0];
                        *p.add(1) += acc[v][1];
                        *p.add(2) += acc[v][2];
                    }
                }
            };
            if fine[0].len() < PAR_DOFS {
                for n in 0..n_nodes {
                    do_node(n);
                }
            } else {
                (0..n_nodes).into_par_iter().with_min_len(NODE_GRAIN).for_each(do_node);
            }
            return;
        }
        for v in 0..M {
            self.prolong_add(nd, coarse[v], fine[v]);
        }
    }

    pub(super) fn restrict_residual_many<const M: usize>(&self, nd: usize, b: [&[f64]; M], kx: [&[f64]; M], mut out: [&mut [f64]; M]) {
        if nd == 3 {
            let n_coarse = out[0].len() / 3;
            let op: [Ptr; M] = std::array::from_fn(|v| Ptr(out[v].as_mut_ptr()));
            let do_coarse = |c: usize| {
                let s = self.t_rows[c] as usize;
                let e = self.t_rows[c + 1] as usize;
                let mut acc = [[0.0f64; 3]; M];
                for idx in s..e {
                    let base = self.t_cols[idx] as usize * 3;
                    let w = self.t_w[idx];
                    for v in 0..M {
                        let bv = b[v];
                        let kv = kx[v];
                        acc[v][0] += w * (bv[base] - kv[base]);
                        acc[v][1] += w * (bv[base + 1] - kv[base + 1]);
                        acc[v][2] += w * (bv[base + 2] - kv[base + 2]);
                    }
                }
                let dst = c * 3;
                for v in 0..M {
                    unsafe {
                        let p = op[v].0.add(dst);
                        *p = acc[v][0];
                        *p.add(1) = acc[v][1];
                        *p.add(2) = acc[v][2];
                    }
                }
            };
            if out[0].len() < PAR_DOFS {
                for c in 0..n_coarse {
                    do_coarse(c);
                }
            } else {
                (0..n_coarse).into_par_iter().with_min_len(NODE_GRAIN).for_each(do_coarse);
            }
            return;
        }
        for v in 0..M {
            let r: Vec<f64> = b[v].iter().zip(kx[v]).map(|(&bv, &k)| bv - k).collect();
            self.restrict_into(nd, &r, out[v]);
        }
    }

    fn prolong_add(&self, nd: usize, coarse: &[f64], fine: &mut [f64]) {
        let node = |(n, out): (usize, &mut [f64])| {
            for e in self.rows[n] as usize..self.rows[n + 1] as usize {
                let (c, w) = (self.cols[e] as usize, self.w[e]);
                let base = c * nd;
                for d in 0..nd {
                    out[d] += w * coarse[base + d];
                }
            }
        };
        if fine.len() < PAR_DOFS {
            fine.chunks_exact_mut(nd).enumerate().for_each(node);
        } else {
            fine.par_chunks_mut(nd).with_min_len(NODE_GRAIN).enumerate().for_each(node);
        }
    }

    fn restrict_into(&self, nd: usize, fine: &[f64], out: &mut [f64]) {
        let node = |(c, o): (usize, &mut [f64])| {
            for d in 0..nd {
                o[d] = 0.0;
            }
            for e in self.t_rows[c] as usize..self.t_rows[c + 1] as usize {
                let (n, w) = (self.t_cols[e] as usize, self.t_w[e]);
                let base = n * nd;
                for d in 0..nd {
                    o[d] += w * fine[base + d];
                }
            }
        };
        if out.len() < PAR_DOFS {
            out.chunks_exact_mut(nd).enumerate().for_each(node);
        } else {
            out.par_chunks_mut(nd).with_min_len(NODE_GRAIN).enumerate().for_each(node);
        }
    }

    pub(super) fn restrict(&self, nd: usize, fine: &[f64], ncoarse: usize) -> Vec<f64> {
        let mut out = vec![0.0; ncoarse * nd];
        self.restrict_into(nd, fine, &mut out);
        out
    }
}
