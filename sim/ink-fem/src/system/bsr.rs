//! Assembled 3x3 blocks for the nodes the interior stencil leaves, and the row tools the geometric
//! stiffness shares: the rows, each row's incident cells, rows built in parallel chunks.

use super::{PAR_CELLS, Ptr, Simd, System};
use crate::cells::SimCell;
use rayon::prelude::*;
use std::ops::Range;

pub(super) struct ExteriorBsr3 {
    row_nodes: Vec<u32>,
    row_ptr: Vec<u32>,
    col_idx: Vec<u32>,
    /// Column-major 3x3 blocks (`9` f64s per block) plus 1 trailing `0.0` for safe 4-wide loads.
    vals: Vec<f64>,
}

impl ExteriorBsr3 {
    /// The row of node `n`, if it has one (rows ascend by node).
    pub(super) fn row_of(&self, n: u32) -> Option<usize> {
        self.row_nodes.binary_search(&n).ok()
    }

    /// Row `r`'s column nodes (ascending) and their 3x3 blocks, column-major, 9 values each.
    pub(super) fn row(&self, r: usize) -> (&[u32], &[f64]) {
        let (s, e) = (self.row_ptr[r] as usize, self.row_ptr[r + 1] as usize);
        (&self.col_idx[s..e], &self.vals[s * 9..e * 9])
    }
}

/// The non-hanging nodes `keep` keeps, in order, and each node's row (`u32::MAX`: none).
pub(crate) fn rows(sys: &System, nodes: usize, keep: impl Fn(usize) -> bool) -> (Vec<u32>, Vec<u32>) {
    let mut row_nodes = Vec::new();
    let mut row_of = vec![u32::MAX; nodes];
    let has_hang = !sys.hang_of.is_empty();
    for n in 0..nodes {
        if keep(n) && (!has_hang || sys.hang_of[n] == u32::MAX) {
            row_of[n] = row_nodes.len() as u32;
            row_nodes.push(n as u32);
        }
    }
    (row_nodes, row_of)
}

/// The rows a cell writes: a plain cell's once per corner, a hanging cell's once per row its masters reach.
fn rows_of_cell(sys: &System, row_of: &[u32], c: &SimCell, single: &mut [(u32, f64); 1], touched: &mut Vec<u32>) {
    touched.clear();
    if !sys.hangs(c) {
        touched.extend(c.nodes.iter().map(|&n| row_of[n as usize]).filter(|&r| r != u32::MAX));
        return;
    }
    for &n in &c.nodes {
        for &(m, _) in sys.node_masters(n, single) {
            let r = row_of[m as usize];
            if r != u32::MAX && !touched.contains(&r) {
                touched.push(r);
            }
        }
    }
}

/// Each row's incident cells in CSR (`cell_off`, `cell_list`), cells ascending.
pub(crate) fn incident_cells(sys: &System, row_of: &[u32], n_rows: usize) -> (Vec<u32>, Vec<u32>) {
    let mut deg = vec![0u32; n_rows];
    let mut active_cells: Vec<u32> = Vec::new();
    let mut touched: Vec<u32> = Vec::with_capacity(32);
    let mut single = [(0u32, 1.0)];
    for (ci, c) in sys.cells.iter().enumerate() {
        rows_of_cell(sys, row_of, c, &mut single, &mut touched);
        if !touched.is_empty() {
            active_cells.push(ci as u32);
            for &r in &touched {
                deg[r as usize] += 1;
            }
        }
    }
    let mut cell_off = vec![0u32; n_rows + 1];
    for i in 0..n_rows {
        cell_off[i + 1] = cell_off[i] + deg[i];
    }
    let mut cell_list = vec![0u32; cell_off[n_rows] as usize];
    let mut cursor = cell_off[..n_rows].to_vec();
    for &ci in &active_cells {
        rows_of_cell(sys, row_of, &sys.cells[ci as usize], &mut single, &mut touched);
        for &r in &touched {
            let pos = cursor[r as usize] as usize;
            cell_list[pos] = ci;
            cursor[r as usize] = (pos + 1) as u32;
        }
    }
    (cell_off, cell_list)
}

/// A CSR matrix built in parallel chunks of rows: `chunk(rows, lens, cols, vals)` pushes each row's entry
/// count, its columns and `per` values per entry. `vals` keeps room for one more value.
pub(crate) fn chunked_rows(
    n_rows: usize,
    per_row: usize,
    per: usize,
    chunk: impl Fn(Range<usize>, &mut Vec<u32>, &mut Vec<u32>, &mut Vec<f64>) + Sync,
) -> (Vec<u32>, Vec<u32>, Vec<f64>) {
    const ROW_CHUNK: usize = 512;
    let build = |i: usize| {
        let rows = i * ROW_CHUNK..((i + 1) * ROW_CHUNK).min(n_rows);
        let len = rows.len();
        let (mut lens, mut cols, mut vals) = (Vec::with_capacity(len), Vec::with_capacity(len * per_row), Vec::with_capacity(len * per_row * per));
        chunk(rows, &mut lens, &mut cols, &mut vals);
        (lens, cols, vals)
    };
    let n_chunks = n_rows.div_ceil(ROW_CHUNK);
    let parts: Vec<(Vec<u32>, Vec<u32>, Vec<f64>)> = if n_rows >= PAR_CELLS { (0..n_chunks).into_par_iter().map(build).collect() } else { (0..n_chunks).map(build).collect() };
    let total_nnz: usize = parts.iter().map(|p| p.1.len()).sum();
    let mut row_ptr = Vec::with_capacity(n_rows + 1);
    let mut col_idx = Vec::with_capacity(total_nnz);
    let mut vals = Vec::with_capacity(total_nnz * per + 1);
    let mut acc = 0u32;
    row_ptr.push(0);
    for (lens, cols, v) in parts {
        for l in lens {
            acc += l;
            row_ptr.push(acc);
        }
        col_idx.extend_from_slice(&cols);
        vals.extend_from_slice(&v);
    }
    (row_ptr, col_idx, vals)
}

pub(super) fn build_exterior_bsr3(sys: &System, nodes: usize, is_interior: &[bool]) -> ExteriorBsr3 {
    let (row_nodes, ext_id) = rows(sys, nodes, |n| !is_interior[n]);
    let n_ext = row_nodes.len();
    if n_ext == 0 {
        return ExteriorBsr3 { row_nodes, row_ptr: vec![0], col_idx: Vec::new(), vals: vec![0.0] };
    }
    let (cell_off, cell_list) = incident_cells(sys, &ext_id, n_ext);
    // Per-row 3x3 block assembly.
    let (row_ptr, col_idx, mut vals) = chunked_rows(n_ext, 18, 9, |rows, lens, cols, vals| {
        let mut nbrs: Vec<(u32, [f64; 9])> = Vec::with_capacity(32);
        let mut single_a = [(0u32, 1.0)];
        let mut single_b = [(0u32, 1.0)];

        /// Adds `w` times corner pair (a, b)'s 3x3 block of `k` to column `col`'s.
        #[inline(always)]
        fn add_block(nbrs: &mut Vec<(u32, [f64; 9])>, col: u32, k: &[f64], a: usize, b: usize, w: f64) {
            let add: [f64; 9] = std::array::from_fn(|i| w * k[(b * 3 + i / 3) * 24 + a * 3 + i % 3]);
            match nbrs.iter_mut().find(|nb| nb.0 == col) {
                Some((_, blk)) => blk.iter_mut().zip(add).for_each(|(x, y)| *x += y),
                None => nbrs.push((col, add)),
            }
        }

        for eid in rows {
            let ga = row_nodes[eid];
            nbrs.clear();
            let cs = &cell_list[cell_off[eid] as usize..cell_off[eid + 1] as usize];
            for &ci in cs {
                let c = &sys.cells[ci as usize];
                let (k, s) = sys.matrix(c);
                if !sys.hangs(c) {
                    for a in 0..8 {
                        if c.nodes[a] == ga {
                            for b in 0..8 {
                                add_block(&mut nbrs, c.nodes[b], k, a, b, s);
                            }
                        }
                    }
                } else {
                    for a in 0..8 {
                        let ma = sys.node_masters(c.nodes[a], &mut single_a);
                        for &(m, wa) in ma {
                            if m == ga {
                                let swa = s * wa;
                                for b in 0..8 {
                                    let mb = sys.node_masters(c.nodes[b], &mut single_b);
                                    for &(gb, wb) in mb {
                                        add_block(&mut nbrs, gb, k, a, b, swa * wb);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            nbrs.sort_unstable_by_key(|x| x.0);
            let mut count = 0u32;
            for &(col, blk) in &nbrs {
                if blk.iter().any(|&v| v != 0.0) {
                    cols.push(col);
                    vals.extend_from_slice(&blk);
                    count += 1;
                }
            }
            lens.push(count);
        }
    });
    vals.push(0.0);
    ExteriorBsr3 { row_nodes, row_ptr, col_idx, vals }
}

pub(super) fn apply_bsr3<const M: usize>(bsr: &ExteriorBsr3, x: &[&[f64]; M], yp: &[Ptr; M], tier: Simd) {
    let n_rows = bsr.row_nodes.len();
    if n_rows == 0 {
        return;
    }
    let run_range = |lo: usize, hi: usize| match tier {
        #[cfg(target_arch = "x86_64")]
        Simd::Avx512 | Simd::Avx2 => unsafe { apply_bsr3_range_avx2::<M>(bsr, lo, hi, x, yp) },
        Simd::Scalar => apply_bsr3_range_scalar::<M>(bsr, lo, hi, x, yp),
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

fn apply_bsr3_range_scalar<const M: usize>(bsr: &ExteriorBsr3, lo: usize, hi: usize, x: &[&[f64]; M], yp: &[Ptr; M]) {
    let vals = &bsr.vals;
    let cols = &bsr.col_idx;
    let ptr = &bsr.row_ptr;
    let rnodes = &bsr.row_nodes;
    for r in lo..hi {
        let s = ptr[r] as usize;
        let e = ptr[r + 1] as usize;
        let mut acc = [[0.0f64; 3]; M];
        for idx in s..e {
            let base = cols[idx] as usize * 3;
            let vp = idx * 9;
            let (b00, b10, b20) = (vals[vp], vals[vp + 1], vals[vp + 2]);
            let (b01, b11, b21) = (vals[vp + 3], vals[vp + 4], vals[vp + 5]);
            let (b02, b12, b22) = (vals[vp + 6], vals[vp + 7], vals[vp + 8]);
            for v in 0..M {
                let xv = x[v];
                let (u0, u1, u2) = (xv[base], xv[base + 1], xv[base + 2]);
                acc[v][0] += b00 * u0 + b01 * u1 + b02 * u2;
                acc[v][1] += b10 * u0 + b11 * u1 + b12 * u2;
                acc[v][2] += b20 * u0 + b21 * u1 + b22 * u2;
            }
        }
        let dst = rnodes[r] as usize * 3;
        for (p, av) in yp.iter().zip(&acc) {
            // SAFETY: every row in ExteriorBsr3 has a distinct non-interior node id.
            unsafe {
                *p.0.add(dst) = av[0];
                *p.0.add(dst + 1) = av[1];
                *p.0.add(dst + 2) = av[2];
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn apply_bsr3_range_avx2<const M: usize>(bsr: &ExteriorBsr3, lo: usize, hi: usize, x: &[&[f64]; M], yp: &[Ptr; M]) {
    use std::arch::x86_64::*;
    let vals_ptr = bsr.vals.as_ptr();
    let cols_ptr = bsr.col_idx.as_ptr();
    let ptr = bsr.row_ptr.as_ptr();
    let rnodes = bsr.row_nodes.as_ptr();
    let mut tmp = [0.0f64; 4];
    for r in lo..hi {
        let s = unsafe { *ptr.add(r) } as usize;
        let e = unsafe { *ptr.add(r + 1) } as usize;
        let mut acc = [_mm256_setzero_pd(); M];
        for idx in s..e {
            let base = unsafe { *cols_ptr.add(idx) } as usize * 3;
            // SAFETY: `vals` has length `nnz * 9 + 1`, so loading 4 f64s at `idx*9 + 6` stays in bounds.
            let vp = unsafe { vals_ptr.add(idx * 9) };
            let c0 = unsafe { _mm256_loadu_pd(vp) };
            let c1 = unsafe { _mm256_loadu_pd(vp.add(3)) };
            let c2 = unsafe { _mm256_loadu_pd(vp.add(6)) };
            for v in 0..M {
                let xp = unsafe { x[v].as_ptr().add(base) };
                let u0 = _mm256_set1_pd(unsafe { *xp });
                let u1 = _mm256_set1_pd(unsafe { *xp.add(1) });
                let u2 = _mm256_set1_pd(unsafe { *xp.add(2) });
                acc[v] = _mm256_fmadd_pd(c0, u0, acc[v]);
                acc[v] = _mm256_fmadd_pd(c1, u1, acc[v]);
                acc[v] = _mm256_fmadd_pd(c2, u2, acc[v]);
            }
        }
        let dst = unsafe { *rnodes.add(r) } as usize * 3;
        for v in 0..M {
            unsafe {
                _mm256_storeu_pd(tmp.as_mut_ptr(), acc[v]);
                let dstp = yp[v].0.add(dst);
                *dstp = tmp[0];
                *dstp.add(1) = tmp[1];
                *dstp.add(2) = tmp[2];
            }
        }
    }
}
