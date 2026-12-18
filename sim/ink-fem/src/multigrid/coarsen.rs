//! Coarse levels: exact Galerkin products P^T K P of the trilinear prolongation, and the coarsest's dense Cholesky.

use super::{Coarsest, Transfer};
use crate::cells::{ALL, SimCell};
use crate::numerics::FxHashMap;
use crate::system::System;
use ink_kernel::mesh::find;
use rayon::prelude::*;

/// The cells but `loose` (sorted), in colours and runs of grid cells sharing no nodes.
pub(crate) fn color_cells(cells: &[SimCell], loose: &[u32]) -> (Vec<Vec<u32>>, Vec<Vec<(u32, u32)>>) {
    let mut colors: Vec<Vec<u32>> = vec![Vec::new(); 8];
    let mut runs: Vec<Vec<(u32, u32)>> = vec![Vec::new(); 8];
    let parity = |c: &SimCell| ((c.idx[0] & 1) | ((c.idx[1] & 1) << 1) | ((c.idx[2] & 1) << 2)) as usize;
    let mut rank = 0;
    for (i, c) in cells.iter().enumerate() {
        if loose.binary_search(&(i as u32)).is_ok() {
            continue;
        }
        if c.level > 0 {
            // A grid cell's run that a loose cell splits goes on in a later colour, apart from its first part.
            let mut k = parity(c);
            loop {
                if runs.len() <= k {
                    runs.resize(k + 1, Vec::new());
                }
                match runs[k].last_mut() {
                    Some(r) if cells[r.1 as usize - 1].idx == c.idx && r.1 as usize == i => r.1 += 1,
                    Some(r) if cells[r.1 as usize - 1].idx == c.idx => {
                        k += 8;
                        continue;
                    }
                    _ => runs[k].push((i as u32, i as u32 + 1)),
                }
                break;
            }
            continue;
        }
        rank = if i > 0 && cells[i - 1].idx == c.idx { rank + 1 } else { 0 };
        let k = parity(c) + 8 * rank;
        if colors.len() <= k {
            colors.resize(k + 1, Vec::new());
        }
        colors[k].push(i as u32);
    }
    (colors, runs)
}

#[inline]
fn trilinear_weights(p: [i64; 3], g: [i64; 3], sc: i64) -> [f64; 8] {
    let inv = 1.0 / (2 * sc) as f64;
    let tx = (g[0] - 2 * p[0] * sc) as f64 * inv;
    let ty = (g[1] - 2 * p[1] * sc) as f64 * inv;
    let tz = (g[2] - 2 * p[2] * sc) as f64 * inv;
    let wx = [1.0 - tx, tx];
    let wy = [1.0 - ty, ty];
    let wz = [1.0 - tz, tz];
    [
        wx[0] * wy[0] * wz[0],
        wx[1] * wy[0] * wz[0],
        wx[0] * wy[1] * wz[0],
        wx[1] * wy[1] * wz[0],
        wx[0] * wy[0] * wz[1],
        wx[1] * wy[0] * wz[1],
        wx[0] * wy[1] * wz[1],
        wx[1] * wy[1] * wz[1],
    ]
}

fn galerkin_accumulate(a: &[f64], scale: f64, w: &[[f64; 8]; 8], nd: usize, ne: usize, b: &mut [f64], kc: &mut [f64]) {
    // Column-major `a`: a[col * ne + row] = K[row, col].
    // b[r * ne + j * nd + d] = scale * sum_k K[r, k * nd + d] * w[k][j]
    let mut nz_col = [[0u8; 8]; 8];
    let mut nz_col_len = [0usize; 8];
    for j in 0..8 {
        let mut len = 0;
        for k in 0..8 {
            if w[k][j] != 0.0 {
                nz_col[j][len] = k as u8;
                len += 1;
            }
        }
        nz_col_len[j] = len;
    }
    b.fill(0.0);
    for j in 0..8 {
        let ks = &nz_col[j][..nz_col_len[j]];
        for d in 0..nd {
            let col_out = j * nd + d;
            for &k_u8 in ks {
                let k = k_u8 as usize;
                let wk = scale * w[k][j];
                let a_col = &a[(k * nd + d) * ne..(k * nd + d + 1) * ne];
                for r in 0..ne {
                    b[r * ne + col_out] += a_col[r] * wk;
                }
            }
        }
    }
    for i in 0..8 {
        let ks = &nz_col[i][..nz_col_len[i]];
        for di in 0..nd {
            let dst = &mut kc[(i * nd + di) * ne..(i * nd + di + 1) * ne];
            for &k_u8 in ks {
                let k = k_u8 as usize;
                let wk = w[k][i];
                let src = &b[(k * nd + di) * ne..(k * nd + di + 1) * ne];
                for col in 0..ne {
                    dst[col] += wk * src[col];
                }
            }
        }
    }
}

pub(crate) fn coarsen(fine: &System, node_idx: &[[i64; 3]]) -> (System, Vec<[i64; 3]>, Transfer) {
    let (nd, ne) = (fine.ndof, fine.ne);
    let stride = ne * ne;
    let sc = fine.scale;
    // The nodes a cell's field rests on within its coarse cell: a taken sliver's corners hang on
    // its taker's, which may lie past it (and are reached there by the taker).
    let reach = |c: &SimCell| -> Vec<u32> {
        let lo: [i64; 3] = std::array::from_fn(|a| c.idx[a].div_euclid(2) * 2 * sc);
        let within = |n: &u32| (0..3).all(|a| (lo[a]..=lo[a] + 2 * sc).contains(&node_idx[*n as usize][a]));
        let mut v: Vec<u32> = c
            .nodes
            .iter()
            .flat_map(|&n| match fine.hang_of.get(n as usize) {
                Some(&h) if h != u32::MAX => fine.hang[h as usize].iter().map(|m| m.0).collect(),
                _ => vec![n],
            })
            .filter(within)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let reached: Vec<Vec<u32>> = fine.cells.par_iter().map(reach).collect();
    let mut cell_of: FxHashMap<[i64; 3], usize> = FxHashMap::default();
    let mut groups: Vec<Vec<u32>> = Vec::new();
    let mut gidx: Vec<[i64; 3]> = Vec::new();
    for (i, c) in fine.cells.iter().enumerate() {
        let p = [c.idx[0].div_euclid(2), c.idx[1].div_euclid(2), c.idx[2].div_euclid(2)];
        let slot = *cell_of.entry(p).or_insert_with(|| {
            groups.push(Vec::new());
            gidx.push(p);
            gidx.len() - 1
        });
        groups[slot].push(i as u32);
    }
    let mut children: Vec<Vec<u32>> = Vec::new();
    let mut cidx: Vec<[i64; 3]> = Vec::new();
    let mut piece_of = vec![0u32; fine.cells.len()];
    let mut first: FxHashMap<u32, u32> = FxHashMap::default();
    for (g, ch) in groups.iter().enumerate() {
        let mut local: Vec<u32> = (0..ch.len() as u32).collect();
        first.clear();
        for (i, &ci) in ch.iter().enumerate() {
            for &n in &reached[ci as usize] {
                match first.get(&n) {
                    Some(&j) => {
                        let (ri, rj) = (find(&mut local, i as u32), find(&mut local, j));
                        local[ri as usize] = rj;
                    }
                    None => _ = first.insert(n, i as u32),
                }
            }
        }
        let mut roots: Vec<u32> = Vec::new();
        for (i, &ci) in ch.iter().enumerate() {
            let r = find(&mut local, i as u32);
            let k = match roots.iter().position(|&x| x == r) {
                Some(k) => k,
                None => {
                    roots.push(r);
                    children.push(Vec::new());
                    cidx.push(gidx[g]);
                    roots.len() - 1
                }
            };
            let piece = children.len() - roots.len() + k;
            children[piece].push(ci);
            piece_of[ci as usize] = piece as u32;
        }
    }
    let corner = |p: [i64; 3], j: usize| [p[0] + (j & 1) as i64, p[1] + ((j >> 1) & 1) as i64, p[2] + ((j >> 2) & 1) as i64];
    let mut parent: Vec<u32> = (0..8 * cidx.len() as u32).collect();
    let mut first_piece = vec![u32::MAX; fine.ndofs / nd];
    for (ci, nodes) in reached.iter().enumerate() {
        let a = piece_of[ci] as usize;
        for &n in nodes {
            let slot = &mut first_piece[n as usize];
            if *slot == u32::MAX {
                *slot = a as u32;
                continue;
            }
            let b = *slot as usize;
            if a == b {
                continue;
            }
            for j in 0..8 {
                let g = corner(cidx[a], j);
                let d: [i64; 3] = std::array::from_fn(|x| g[x] - cidx[b][x]);
                if d.iter().all(|&v| v == 0 || v == 1) {
                    let k = (d[0] | d[1] << 1 | d[2] << 2) as usize;
                    let (ra, rb) = (find(&mut parent, (8 * a + j) as u32), find(&mut parent, (8 * b + k) as u32));
                    parent[ra as usize] = rb;
                }
            }
        }
    }
    // Precompute coarse reference matrices for uniform 8-octant full coarse cells.
    let mut uniform_of: Vec<Option<(u32, f64)>> = Vec::with_capacity(cidx.len());
    let mut cut_jobs: Vec<usize> = Vec::new();
    let mut used_ref = vec![false; fine.k_ref.len()];
    for (k, (ch, &p)) in children.iter().zip(&cidx).enumerate() {
        let mut uniform = None;
        if ch.len() == 8 && !fine.k_ref.is_empty() {
            let c0 = &fine.cells[ch[0] as usize];
            if c0.cut == u32::MAX && c0.level == 0 {
                let mat = c0.mat;
                let s0 = c0.coef * c0.mult;
                let mut oct_mask = 0u8;
                let mut ok = true;
                for &ci in ch {
                    let c = &fine.cells[ci as usize];
                    if c.cut != u32::MAX || c.level != 0 || c.mat != mat || (c.coef * c.mult).to_bits() != s0.to_bits() {
                        ok = false;
                        break;
                    }
                    let ox = c.idx[0] - 2 * p[0];
                    let oy = c.idx[1] - 2 * p[1];
                    let oz = c.idx[2] - 2 * p[2];
                    if !(0..=1).contains(&ox) || !(0..=1).contains(&oy) || !(0..=1).contains(&oz) {
                        ok = false;
                        break;
                    }
                    oct_mask |= 1u8 << (ox | (oy << 1) | (oz << 2));
                }
                if ok && oct_mask == 0xFF {
                    used_ref[mat as usize] = true;
                    uniform = Some((mat, s0));
                }
            }
        }
        uniform_of.push(uniform);
        if uniform.is_none() {
            cut_jobs.push(k);
        }
    }
    let mut ref_remap = vec![u32::MAX; fine.k_ref.len()];
    let mut coarse_k_ref: Vec<Vec<f64>> = Vec::new();
    for (m, &used) in used_ref.iter().enumerate() {
        if !used {
            continue;
        }
        ref_remap[m] = coarse_k_ref.len() as u32;
        let mut kc = vec![0.0; stride];
        let mut b = vec![0.0; stride];
        let a = &fine.k_ref[m];
        for oz in 0..2i64 {
            for oy in 0..2i64 {
                for ox in 0..2i64 {
                    let mut w = [[0.0; 8]; 8];
                    for (k, wk) in w.iter_mut().enumerate() {
                        let g = [ox + ((k & 1) as i64), oy + (((k >> 1) & 1) as i64), oz + (((k >> 2) & 1) as i64)];
                        *wk = trilinear_weights([0, 0, 0], g, 1);
                    }
                    galerkin_accumulate(a, 1.0, &w, nd, ne, &mut b, &mut kc);
                }
            }
        }
        coarse_k_ref.push(kc);
    }

    let mut node_of = vec![u32::MAX; parent.len()];
    let mut cnode_idx: Vec<[i64; 3]> = Vec::new();
    let mut cells = Vec::with_capacity(cidx.len());
    let mut next_cut = 0u32;
    for (k, p) in cidx.iter().enumerate() {
        let mut nodes = [0u32; 8];
        for (j, n) in nodes.iter_mut().enumerate() {
            let r = find(&mut parent, (8 * k + j) as u32) as usize;
            if node_of[r] == u32::MAX {
                node_of[r] = cnode_idx.len() as u32;
                cnode_idx.push(corner(*p, j));
            }
            *n = node_of[r];
        }
        let (cut, mat, coef) = match uniform_of[k] {
            Some((m, s0)) => (u32::MAX, ref_remap[m as usize], s0),
            None => {
                let c = next_cut;
                next_cut += 1;
                (c, 0, 1.0)
            }
        };
        cells.push(SimCell { idx: *p, nodes, frac: 1.0, coef, cut, tape: None, mult: 1.0, nu: 0.0, mat, material: None, mask: ALL, level: 0, sub: [0; 3], lam: None });
    }
    // Each coarse block is summed on the stack and written once: summed in place, its first touch of
    // the fresh (zeroed, unmapped) `k_cut` is a read, and every page then faults twice, the second a
    // copy that flushes every thread's TLB (a 0.6 mm plate's coarsening: 11 s of kernel time in 3.6 s).
    let mut k_cut = vec![0.0; cut_jobs.len() * stride];
    let build_cut = |(out, &k): (&mut [f64], &usize)| {
        let ch = &children[k];
        let p = cidx[k];
        let mut b = [0.0; 576];
        let b_slice = &mut b[..stride];
        let mut sum = [0.0; 576];
        let kc = &mut sum[..stride];
        for &ci in ch {
            let c = &fine.cells[ci as usize];
            let (a, scale) = fine.matrix(c);
            let side = sc >> c.level;
            let mut w = [[0.0; 8]; 8];
            for (corner_k, wk) in w.iter_mut().enumerate() {
                let g: [i64; 3] = std::array::from_fn(|x| c.idx[x] * sc + c.sub[x] as i64 * side + ((corner_k >> x) & 1) as i64 * side);
                *wk = trilinear_weights(p, g, sc);
            }
            galerkin_accumulate(a, scale, &w, nd, ne, b_slice, kc);
        }
        out.copy_from_slice(kc);
    };
    if cut_jobs.len() >= 256 {
        k_cut.par_chunks_mut(stride).zip(cut_jobs.par_iter()).for_each(build_cut);
    } else {
        k_cut.chunks_mut(stride).zip(cut_jobs.iter()).for_each(build_cut);
    }
    let ncoarse = cnode_idx.len();
    let mut sys = System::new(nd, cells, coarse_k_ref, k_cut, ncoarse, &[], &[], 1, true);
    let (mut rows, mut cols, mut w) = (vec![0u32], Vec::new(), Vec::new());
    for (n, &g) in node_idx.iter().enumerate() {
        let piece = first_piece[n];
        if piece != u32::MAX && fine.hang_of.get(n).is_none_or(|&h| h == u32::MAX) {
            let p = cidx[piece as usize];
            let ws = trilinear_weights(p, g, sc);
            for (j, &v) in ws.iter().enumerate() {
                if v != 0.0 {
                    cols.push(sys.cells[piece as usize].nodes[j]);
                    w.push(v);
                }
            }
        }
        rows.push(cols.len() as u32);
    }
    let mut count = vec![0u32; ncoarse + 1];
    for &c in &cols {
        count[c as usize + 1] += 1;
    }
    for i in 0..ncoarse {
        count[i + 1] += count[i];
    }
    let t_rows = count.clone();
    let mut fill = count;
    let (mut t_cols, mut t_w) = (vec![0u32; cols.len()], vec![0.0; cols.len()]);
    for n in 0..node_idx.len() {
        for e in rows[n] as usize..rows[n + 1] as usize {
            let c = cols[e] as usize;
            let slot = fill[c] as usize;
            t_cols[slot] = n as u32;
            t_w[slot] = w[e];
            fill[c] += 1;
        }
    }
    let t = Transfer { rows, cols, w, t_rows, t_cols, t_w };
    if !fine.shift.is_empty() {
        sys.shift = t.restrict(nd, &fine.shift, ncoarse);
    }
    // P^T (w g g^T) P = w (P^T g) (P^T g)^T: exact.
    sys.lowrank = fine.lowrank.iter().map(|(w, g)| (*w, t.restrict(nd, g, ncoarse))).collect();
    sys.across = fine.across.as_ref().map(|e| e.coarsen(&t, ncoarse, nd));
    (sys, cnode_idx, t)
}

pub(super) fn dense_cholesky(sys: &System) -> Option<Coarsest> {
    let n = sys.ndofs;
    let nd = sys.ndof;
    let mut a = vec![0.0; n * n];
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
                        for di in 0..nd {
                            let i = ni * nd + di;
                            let row = (ga as usize * nd + di) * n;
                            for dj in 0..nd {
                                let j = nj * nd + dj;
                                a[row + gb as usize * nd + dj] += sw * k[j * sys.ne + i];
                            }
                        }
                    }
                }
            }
        }
    }
    for (m, &h) in sys.hang_of.iter().enumerate() {
        if h != u32::MAX {
            for d in 0..sys.ndof {
                a[(m * sys.ndof + d) * (n + 1)] = 1.0;
            }
        }
    }
    if let Some(e) = &sys.across {
        for (r, c, v) in e.entries() {
            a[r * n + c] += v;
        }
    }
    for (i, s) in sys.shift.iter().enumerate() {
        a[i * n + i] += s;
    }
    for (w, g) in sys.lowrank.iter() {
        for i in (0..n).filter(|&i| g[i] != 0.0) {
            for j in 0..n {
                a[i * n + j] += w * g[i] * g[j];
            }
        }
    }
    for j in 0..n {
        let mut v = a[j * n + j] - (0..j).map(|k| a[j * n + k] * a[j * n + k]).sum::<f64>();
        if v <= 0.0 {
            return None;
        }
        v = v.sqrt();
        a[j * n + j] = v;
        let (head, tail) = a.split_at_mut((j + 1) * n);
        let rowj = &head[j * n..j * n + j];
        if n - j > 64 {
            tail.par_chunks_mut(n).for_each(|row| {
                let s: f64 = (0..j).map(|k| row[k] * rowj[k]).sum();
                row[j] = (row[j] - s) / v;
            });
        } else {
            tail.chunks_mut(n).for_each(|row| {
                let s: f64 = (0..j).map(|k| row[k] * rowj[k]).sum();
                row[j] = (row[j] - s) / v;
            });
        }
    }
    Some(Coarsest::Cholesky { n, l: a })
}
