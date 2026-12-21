use super::{PAR_CELLS, Ptr, Simd, System, simd_tier};
use crate::CELL_GRAIN;
use rayon::prelude::*;

#[derive(Clone, Copy)]
struct InteriorNode {
    node: u32,
    mat: u16,
    nbrs: [u32; 27],
}

struct StencilMat {
    pair_diag_idx: [[u8; 2]; 13],
    pair_diag_len: usize,
    pair_diag: [[f64; 4]; 13],
    diag_idx: [u8; 27],
    diag_len: usize,
    diag: [[f64; 4]; 27],
    pair_full_idx: [[u8; 2]; 13],
    pair_full_len: usize,
    pair_cols: [[[f64; 4]; 3]; 13],
    full_idx: [u8; 27],
    full_len: usize,
    cols: [[[f64; 4]; 3]; 27],
}

pub(super) struct InteriorStencil {
    blocks: Vec<StencilMat>,
    nodes: Vec<InteriorNode>,
}

/// The stencil slot (of 27) of corner `k` of the cell whose corner `c_loc` is the stencil's node.
fn slot(c_loc: usize, k: usize) -> usize {
    let at = |i: usize, a: usize| ((i >> a) & 1) as isize;
    (0..3).map(|a| (at(k, a) - at(c_loc, a) + 1) * [1, 3, 9][a]).sum::<isize>() as usize
}

/// Whether a 3x3 block is zero (`None`), diagonal to rounding (`Some(true)`) or full (`Some(false)`).
fn diagonal(blk: &[f64; 9]) -> Option<bool> {
    let diag_max = blk[0].abs().max(blk[4].abs()).max(blk[8].abs());
    let off_max = blk[1].abs().max(blk[2].abs()).max(blk[3].abs()).max(blk[5].abs()).max(blk[6].abs()).max(blk[7].abs());
    if diag_max == 0.0 && off_max == 0.0 { None } else { Some(off_max <= 1e-15 * diag_max) }
}

fn columns(blk: &[f64; 9]) -> [[f64; 4]; 3] {
    [[blk[0], blk[3], blk[6], 0.0], [blk[1], blk[4], blk[7], 0.0], [blk[2], blk[5], blk[8], 0.0]]
}

fn build_stencil_mat(kref: &[f64], scale: f64) -> StencilMat {
    let mut b = [[0.0f64; 9]; 27];
    for c_loc in 0..8usize {
        for k in 0..8usize {
            let s_idx = slot(c_loc, k);
            for row in 0..3usize {
                for col in 0..3usize {
                    let kr = c_loc * 3 + row;
                    let kc = k * 3 + col;
                    b[s_idx][row * 3 + col] += scale * kref[kc * 24 + kr];
                }
            }
        }
    }
    let mut sm = StencilMat {
        pair_diag_idx: [[0; 2]; 13],
        pair_diag_len: 0,
        pair_diag: [[0.0; 4]; 13],
        diag_idx: [0; 27],
        diag_len: 0,
        diag: [[0.0; 4]; 27],
        pair_full_idx: [[0; 2]; 13],
        pair_full_len: 0,
        pair_cols: [[[0.0; 4]; 3]; 13],
        full_idx: [0; 27],
        full_len: 0,
        cols: [[[0.0; 4]; 3]; 27],
    };
    let mut done = [false; 27];
    let max_entry = b.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
    for s_idx in 0..27 {
        if done[s_idx] {
            continue;
        }
        done[s_idx] = true;
        let opp = 26 - s_idx;
        let blk = &b[s_idx];
        // A block equal to its opposite's (to rounding) is applied once to the pair's sum.
        if s_idx < opp && (0..9).all(|k| (blk[k] - b[opp][k]).abs() <= 1e-14 * max_entry) {
            done[opp] = true;
            let avg: [f64; 9] = std::array::from_fn(|k| 0.5 * (blk[k] + b[opp][k]));
            let pair = [s_idx as u8, opp as u8];
            match diagonal(&avg) {
                None => {}
                Some(true) => {
                    (sm.pair_diag_idx[sm.pair_diag_len], sm.pair_diag[sm.pair_diag_len]) = (pair, [avg[0], avg[4], avg[8], 0.0]);
                    sm.pair_diag_len += 1;
                }
                Some(false) => {
                    (sm.pair_full_idx[sm.pair_full_len], sm.pair_cols[sm.pair_full_len]) = (pair, columns(&avg));
                    sm.pair_full_len += 1;
                }
            }
        } else {
            match diagonal(blk) {
                None => {}
                Some(true) => {
                    (sm.diag_idx[sm.diag_len], sm.diag[sm.diag_len]) = (s_idx as u8, [blk[0], blk[4], blk[8], 0.0]);
                    sm.diag_len += 1;
                }
                Some(false) => {
                    (sm.full_idx[sm.full_len], sm.cols[sm.full_len]) = (s_idx as u8, columns(blk));
                    sm.full_len += 1;
                }
            }
        }
    }
    sm
}

/// Identifies interior 3-DOF nodes surrounded by 8 identical uniform full cells (at any refinement level)
/// with consistent 3x3x3 neighbor topology, replacing their 8-cell assembly with a 27-point nodal stencil.
pub(super) fn build_interior_stencil(sys: &System, nodes: usize) -> Option<(InteriorStencil, Vec<bool>)> {
    let mut eligible = vec![true; nodes];
    for (n, &h) in sys.hang_of.iter().enumerate() {
        if h != u32::MAX {
            eligible[n] = false;
            for &(m, _) in &sys.hang[h as usize] {
                eligible[m as usize] = false;
            }
        }
    }
    let mut touch = vec![0u8; nodes];
    let mut oct_cells = vec![[u32::MAX; 8]; nodes];
    for (ci, c) in sys.cells.iter().enumerate() {
        let uniform_full = c.cut == u32::MAX && (c.mat as usize) < sys.k_ref.len() && (c.coef * c.mult).is_finite() && !sys.hangs(c);
        if !uniform_full {
            for &n in &c.nodes {
                eligible[n as usize] = false;
            }
            continue;
        }
        for (corner, &n) in c.nodes.iter().enumerate() {
            let nu = n as usize;
            if eligible[nu] {
                if oct_cells[nu][corner] != u32::MAX {
                    eligible[nu] = false;
                } else {
                    oct_cells[nu][corner] = ci as u32;
                    touch[nu] = touch[nu].saturating_add(1);
                }
            }
        }
    }

    let check_node = |nu: usize| -> Option<(u32, u32, u64, [u32; 27])> {
        if !eligible[nu] || touch[nu] != 8 {
            return None;
        }
        let oct = oct_cells[nu];
        let c0 = &sys.cells[oct[0] as usize];
        let mat = c0.mat;
        let level0 = c0.level;
        let s0_bits = (c0.coef * c0.mult).to_bits();
        let mut nbrs = [u32::MAX; 27];
        for (c_loc, &ci) in oct.iter().enumerate() {
            let c = &sys.cells[ci as usize];
            if c.mat != mat || c.level != level0 || (c.coef * c.mult).to_bits() != s0_bits {
                return None;
            }
            for (k, &nb) in c.nodes.iter().enumerate() {
                let seen = &mut nbrs[slot(c_loc, k)];
                if *seen == u32::MAX {
                    *seen = nb;
                } else if *seen != nb {
                    return None;
                }
            }
        }
        if nbrs[13] != nu as u32 || nbrs.contains(&u32::MAX) {
            return None;
        }
        Some((nu as u32, mat, s0_bits, nbrs))
    };

    let raw: Vec<(u32, u32, u64, [u32; 27])> =
        if nodes >= 4096 { (0..nodes).into_par_iter().filter_map(check_node).collect() } else { (0..nodes).filter_map(check_node).collect() };
    if raw.len() < 32 {
        return None;
    }

    let mut is_interior = vec![false; nodes];
    let mut blocks: Vec<StencilMat> = Vec::new();
    let mut mat_keys: Vec<(u32, u64)> = Vec::new();
    let mut interior_nodes = Vec::with_capacity(raw.len());
    for (node, mat, s_bits, nbrs) in raw {
        let key = (mat, s_bits);
        let blk_id = match mat_keys.iter().position(|&k| k == key) {
            Some(id) => id,
            None => {
                if mat_keys.len() >= u16::MAX as usize {
                    continue;
                }
                let id = mat_keys.len();
                mat_keys.push(key);
                blocks.push(build_stencil_mat(&sys.k_ref[mat as usize], f64::from_bits(s_bits)));
                id
            }
        };
        is_interior[node as usize] = true;
        interior_nodes.push(InteriorNode { node, mat: blk_id as u16, nbrs });
    }
    if interior_nodes.len() < 32 {
        return None;
    }
    Some((InteriorStencil { blocks, nodes: interior_nodes }, is_interior))
}

pub(super) fn apply_stencil<const M: usize>(st: &InteriorStencil, x: &[&[f64]; M], yp: &[Ptr; M]) {
    let tier = simd_tier();
    let run_chunk = |chunk: &[InteriorNode]| match tier {
        #[cfg(target_arch = "x86_64")]
        Simd::Avx512 | Simd::Avx2 => unsafe { apply_stencil_chunk_avx2::<M>(chunk, &st.blocks, x, yp) },
        Simd::Scalar => apply_stencil_chunk_scalar::<M>(chunk, &st.blocks, x, yp),
    };
    if st.nodes.len() >= PAR_CELLS {
        st.nodes.par_chunks(CELL_GRAIN).for_each(run_chunk);
    } else {
        run_chunk(&st.nodes);
    }
}

fn apply_stencil_chunk_scalar<const M: usize>(chunk: &[InteriorNode], blocks: &[StencilMat], x: &[&[f64]; M], yp: &[Ptr; M]) {
    for inode in chunk {
        let sm = &blocks[inode.mat as usize];
        let mut acc = [[0.0f64; 3]; M];
        for k in 0..sm.pair_diag_len {
            let [s0, s1] = sm.pair_diag_idx[k];
            let b0 = inode.nbrs[s0 as usize] as usize * 3;
            let b1 = inode.nbrs[s1 as usize] as usize * 3;
            let d = sm.pair_diag[k];
            for v in 0..M {
                let xv = x[v];
                acc[v][0] += d[0] * (xv[b0] + xv[b1]);
                acc[v][1] += d[1] * (xv[b0 + 1] + xv[b1 + 1]);
                acc[v][2] += d[2] * (xv[b0 + 2] + xv[b1 + 2]);
            }
        }
        for k in 0..sm.diag_len {
            let base = inode.nbrs[sm.diag_idx[k] as usize] as usize * 3;
            let d = sm.diag[k];
            for v in 0..M {
                let xv = x[v];
                acc[v][0] += d[0] * xv[base];
                acc[v][1] += d[1] * xv[base + 1];
                acc[v][2] += d[2] * xv[base + 2];
            }
        }
        for k in 0..sm.pair_full_len {
            let [s0, s1] = sm.pair_full_idx[k];
            let b0 = inode.nbrs[s0 as usize] as usize * 3;
            let b1 = inode.nbrs[s1 as usize] as usize * 3;
            let c = sm.pair_cols[k];
            for v in 0..M {
                let xv = x[v];
                let (u0, u1, u2) = (xv[b0] + xv[b1], xv[b0 + 1] + xv[b1 + 1], xv[b0 + 2] + xv[b1 + 2]);
                acc[v][0] += c[0][0] * u0 + c[1][0] * u1 + c[2][0] * u2;
                acc[v][1] += c[0][1] * u0 + c[1][1] * u1 + c[2][1] * u2;
                acc[v][2] += c[0][2] * u0 + c[1][2] * u1 + c[2][2] * u2;
            }
        }
        for k in 0..sm.full_len {
            let base = inode.nbrs[sm.full_idx[k] as usize] as usize * 3;
            let c = sm.cols[k];
            for v in 0..M {
                let xv = x[v];
                let (u0, u1, u2) = (xv[base], xv[base + 1], xv[base + 2]);
                acc[v][0] += c[0][0] * u0 + c[1][0] * u1 + c[2][0] * u2;
                acc[v][1] += c[0][1] * u0 + c[1][1] * u1 + c[2][1] * u2;
                acc[v][2] += c[0][2] * u0 + c[1][2] * u1 + c[2][2] * u2;
            }
        }
        let dst = inode.node as usize * 3;
        for (p, av) in yp.iter().zip(&acc) {
            // SAFETY: every InteriorNode has a distinct node id and no other pass writes interior nodes.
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
unsafe fn apply_stencil_chunk_avx2<const M: usize>(chunk: &[InteriorNode], blocks: &[StencilMat], x: &[&[f64]; M], yp: &[Ptr; M]) {
    use std::arch::x86_64::*;
    let mut tmp = [0.0f64; 4];
    for inode in chunk {
        let sm = unsafe { blocks.get_unchecked(inode.mat as usize) };
        let mut acc = [_mm256_setzero_pd(); M];
        for k in 0..sm.pair_diag_len {
            let [s0, s1] = unsafe { *sm.pair_diag_idx.get_unchecked(k) };
            let b0 = unsafe { *inode.nbrs.get_unchecked(s0 as usize) } as usize * 3;
            let b1 = unsafe { *inode.nbrs.get_unchecked(s1 as usize) } as usize * 3;
            let dv = unsafe { _mm256_loadu_pd(sm.pair_diag.get_unchecked(k).as_ptr()) };
            for v in 0..M {
                let xp0 = unsafe { x[v].as_ptr().add(b0) };
                let xp1 = unsafe { x[v].as_ptr().add(b1) };
                let uv = unsafe { _mm256_setr_pd(*xp0 + *xp1, *xp0.add(1) + *xp1.add(1), *xp0.add(2) + *xp1.add(2), 0.0) };
                acc[v] = _mm256_fmadd_pd(dv, uv, acc[v]);
            }
        }
        for k in 0..sm.diag_len {
            let s_idx = unsafe { *sm.diag_idx.get_unchecked(k) } as usize;
            let base = unsafe { *inode.nbrs.get_unchecked(s_idx) } as usize * 3;
            let dv = unsafe { _mm256_loadu_pd(sm.diag.get_unchecked(k).as_ptr()) };
            for v in 0..M {
                let xp = unsafe { x[v].as_ptr().add(base) };
                let uv = unsafe { _mm256_setr_pd(*xp, *xp.add(1), *xp.add(2), 0.0) };
                acc[v] = _mm256_fmadd_pd(dv, uv, acc[v]);
            }
        }
        for k in 0..sm.pair_full_len {
            let [s0, s1] = unsafe { *sm.pair_full_idx.get_unchecked(k) };
            let b0 = unsafe { *inode.nbrs.get_unchecked(s0 as usize) } as usize * 3;
            let b1 = unsafe { *inode.nbrs.get_unchecked(s1 as usize) } as usize * 3;
            let col = unsafe { sm.pair_cols.get_unchecked(k) };
            let c0 = unsafe { _mm256_loadu_pd(col[0].as_ptr()) };
            let c1 = unsafe { _mm256_loadu_pd(col[1].as_ptr()) };
            let c2 = unsafe { _mm256_loadu_pd(col[2].as_ptr()) };
            for v in 0..M {
                let xp0 = unsafe { x[v].as_ptr().add(b0) };
                let xp1 = unsafe { x[v].as_ptr().add(b1) };
                let u0 = _mm256_set1_pd(unsafe { *xp0 + *xp1 });
                let u1 = _mm256_set1_pd(unsafe { *xp0.add(1) + *xp1.add(1) });
                let u2 = _mm256_set1_pd(unsafe { *xp0.add(2) + *xp1.add(2) });
                acc[v] = _mm256_fmadd_pd(c0, u0, acc[v]);
                acc[v] = _mm256_fmadd_pd(c1, u1, acc[v]);
                acc[v] = _mm256_fmadd_pd(c2, u2, acc[v]);
            }
        }
        for k in 0..sm.full_len {
            let s_idx = unsafe { *sm.full_idx.get_unchecked(k) } as usize;
            let base = unsafe { *inode.nbrs.get_unchecked(s_idx) } as usize * 3;
            let col = unsafe { sm.cols.get_unchecked(k) };
            let c0 = unsafe { _mm256_loadu_pd(col[0].as_ptr()) };
            let c1 = unsafe { _mm256_loadu_pd(col[1].as_ptr()) };
            let c2 = unsafe { _mm256_loadu_pd(col[2].as_ptr()) };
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
        let dst = inode.node as usize * 3;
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

struct StencilMat1 {
    pair_idx: [[u8; 2]; 13],
    pair_len: usize,
    pair_w: [f64; 13],
    single_idx: [u8; 27],
    single_len: usize,
    single_w: [f64; 27],
}

/// Contiguous stride-1 run of `len` interior 1-DOF nodes whose 27 neighbors all advance by `+1`
/// per step along the run, enabling unit-stride SIMD streaming without per-node index loads.
struct StencilRun1 {
    start: u32,
    len: u32,
    mat: u16,
    nbrs: [u32; 27],
}

pub(super) struct InteriorStencil1 {
    blocks: Vec<StencilMat1>,
    runs: Vec<StencilRun1>,
    nodes: Vec<InteriorNode>,
    total_nodes: usize,
}

fn build_stencil_mat1(kref: &[f64], scale: f64) -> StencilMat1 {
    let mut b = [0.0f64; 27];
    for c_loc in 0..8usize {
        for k in 0..8usize {
            b[slot(c_loc, k)] += scale * kref[k * 8 + c_loc];
        }
    }
    let mut sm = StencilMat1 { pair_idx: [[0; 2]; 13], pair_len: 0, pair_w: [0.0; 13], single_idx: [0; 27], single_len: 0, single_w: [0.0; 27] };
    let mut done = [false; 27];
    let max_entry = b.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    for s_idx in 0..27 {
        if done[s_idx] {
            continue;
        }
        done[s_idx] = true;
        let opp = 26 - s_idx;
        let w0 = b[s_idx];
        if s_idx < opp && (w0 - b[opp]).abs() <= 1e-14 * max_entry {
            done[opp] = true;
            let avg = 0.5 * (w0 + b[opp]);
            if avg != 0.0 {
                sm.pair_idx[sm.pair_len] = [s_idx as u8, opp as u8];
                sm.pair_w[sm.pair_len] = avg;
                sm.pair_len += 1;
            }
        } else if w0 != 0.0 {
            sm.single_idx[sm.single_len] = s_idx as u8;
            sm.single_w[sm.single_len] = w0;
            sm.single_len += 1;
        }
    }
    sm
}

/// Identifies interior 1-DOF (thermal) nodes surrounded by 8 identical uniform full cells
/// with consistent 3x3x3 neighbor topology, replacing their 8-cell assembly with a 27-point scalar stencil.
pub(super) fn build_interior_stencil1(sys: &System, nodes: usize) -> Option<(InteriorStencil1, Vec<bool>)> {
    let mut eligible = vec![true; nodes];
    for (n, &h) in sys.hang_of.iter().enumerate() {
        if h != u32::MAX {
            eligible[n] = false;
            for &(m, _) in &sys.hang[h as usize] {
                eligible[m as usize] = false;
            }
        }
    }
    let mut touch = vec![0u8; nodes];
    let mut oct_cells = vec![[u32::MAX; 8]; nodes];
    for (ci, c) in sys.cells.iter().enumerate() {
        let uniform_full = c.cut == u32::MAX && (c.mat as usize) < sys.k_ref.len() && (c.coef * c.mult).is_finite() && !sys.hangs(c);
        if !uniform_full {
            for &n in &c.nodes {
                eligible[n as usize] = false;
            }
            continue;
        }
        for (corner, &n) in c.nodes.iter().enumerate() {
            let nu = n as usize;
            if eligible[nu] {
                if oct_cells[nu][corner] != u32::MAX {
                    eligible[nu] = false;
                } else {
                    oct_cells[nu][corner] = ci as u32;
                    touch[nu] = touch[nu].saturating_add(1);
                }
            }
        }
    }

    let check_node = |nu: usize| -> Option<(u32, u32, u64, [u32; 27])> {
        if !eligible[nu] || touch[nu] != 8 {
            return None;
        }
        let oct = oct_cells[nu];
        let c0 = &sys.cells[oct[0] as usize];
        let mat = c0.mat;
        let level0 = c0.level;
        let s0_bits = (c0.coef * c0.mult).to_bits();
        let mut nbrs = [u32::MAX; 27];
        for (c_loc, &ci) in oct.iter().enumerate() {
            let c = &sys.cells[ci as usize];
            if c.mat != mat || c.level != level0 || (c.coef * c.mult).to_bits() != s0_bits {
                return None;
            }
            for (k, &nb) in c.nodes.iter().enumerate() {
                let seen = &mut nbrs[slot(c_loc, k)];
                if *seen == u32::MAX {
                    *seen = nb;
                } else if *seen != nb {
                    return None;
                }
            }
        }
        if nbrs[13] != nu as u32 || nbrs.contains(&u32::MAX) {
            return None;
        }
        Some((nu as u32, mat, s0_bits, nbrs))
    };

    let raw: Vec<(u32, u32, u64, [u32; 27])> =
        if nodes >= 4096 { (0..nodes).into_par_iter().filter_map(check_node).collect() } else { (0..nodes).filter_map(check_node).collect() };
    if raw.len() < 32 {
        return None;
    }

    let mut is_interior = vec![false; nodes];
    let mut blocks: Vec<StencilMat1> = Vec::new();
    let mut mat_keys: Vec<(u32, u64)> = Vec::new();
    let mut interior_nodes = Vec::with_capacity(raw.len());
    for (node, mat, s_bits, nbrs) in raw {
        let key = (mat, s_bits);
        let blk_id = match mat_keys.iter().position(|&k| k == key) {
            Some(id) => id,
            None => {
                if mat_keys.len() >= u16::MAX as usize {
                    continue;
                }
                let id = mat_keys.len();
                mat_keys.push(key);
                blocks.push(build_stencil_mat1(&sys.k_ref[mat as usize], f64::from_bits(s_bits)));
                id
            }
        };
        is_interior[node as usize] = true;
        interior_nodes.push(InteriorNode { node, mat: blk_id as u16, nbrs });
    }
    if interior_nodes.len() < 32 {
        return None;
    }
    let total_nodes = interior_nodes.len();
    // Compress consecutive stride-1 runs into L1-friendly `StencilRun1` segments (length 4..=256).
    const MIN_RUN: usize = 4;
    const MAX_RUN: usize = 256;
    let mut runs = Vec::new();
    let mut isolated = Vec::new();
    let mut i = 0;
    while i < interior_nodes.len() {
        let base = &interior_nodes[i];
        let mut len = 1usize;
        while i + len < interior_nodes.len() && len < MAX_RUN {
            let nxt = &interior_nodes[i + len];
            let step = len as u32;
            if nxt.node == base.node + step && nxt.mat == base.mat && (0..27).all(|s| nxt.nbrs[s] == base.nbrs[s] + step) {
                len += 1;
            } else {
                break;
            }
        }
        if len >= MIN_RUN {
            runs.push(StencilRun1 { start: base.node, len: len as u32, mat: base.mat, nbrs: base.nbrs });
        } else {
            isolated.extend_from_slice(&interior_nodes[i..i + len]);
        }
        i += len;
    }
    Some((InteriorStencil1 { blocks, runs, nodes: isolated, total_nodes }, is_interior))
}

#[inline]
fn apply_stencil1_runs_scalar<const M: usize>(runs: &[StencilRun1], blocks: &[StencilMat1], x: &[&[f64]; M], shift: &[f64], yp: &[Ptr; M]) {
    let has_shift = !shift.is_empty();
    for run in runs {
        let sm = &blocks[run.mat as usize];
        let start = run.start as usize;
        let len = run.len as usize;
        for v in 0..M {
            let xv = x[v];
            // SAFETY: every StencilRun1 covers a disjoint slice of interior nodes; no other pass writes them.
            let out = unsafe { std::slice::from_raw_parts_mut(yp[v].0.add(start), len) };
            let mut single_start = 0usize;
            if has_shift {
                let sh = &shift[start..start + len];
                let src = &xv[start..start + len];
                for ((o, &s), &x0) in out.iter_mut().zip(sh).zip(src) {
                    *o = s * x0;
                }
            } else if sm.single_len > 0 {
                let base = run.nbrs[sm.single_idx[0] as usize] as usize;
                let w = sm.single_w[0];
                let src = &xv[base..base + len];
                for (o, &s) in out.iter_mut().zip(src) {
                    *o = w * s;
                }
                single_start = 1;
            } else {
                out.fill(0.0);
            }
            for k in 0..sm.pair_len {
                let [s0, s1] = sm.pair_idx[k];
                let b0 = run.nbrs[s0 as usize] as usize;
                let b1 = run.nbrs[s1 as usize] as usize;
                let w = sm.pair_w[k];
                let a = &xv[b0..b0 + len];
                let b = &xv[b1..b1 + len];
                for ((o, &av), &bv) in out.iter_mut().zip(a).zip(b) {
                    *o += w * (av + bv);
                }
            }
            for k in single_start..sm.single_len {
                let base = run.nbrs[sm.single_idx[k] as usize] as usize;
                let w = sm.single_w[k];
                let src = &xv[base..base + len];
                for (o, &s) in out.iter_mut().zip(src) {
                    *o += w * s;
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn apply_stencil1_runs_avx2<const M: usize>(runs: &[StencilRun1], blocks: &[StencilMat1], x: &[&[f64]; M], shift: &[f64], yp: &[Ptr; M]) {
    use std::arch::x86_64::*;
    let has_shift = !shift.is_empty();
    let sp = shift.as_ptr();
    for run in runs {
        let sm = unsafe { blocks.get_unchecked(run.mat as usize) };
        let start = run.start as usize;
        let len = run.len as usize;
        for v in 0..M {
            let xp = x[v].as_ptr();
            let out = unsafe { yp[v].0.add(start) };
            let mut single_start = 0usize;
            if has_shift {
                let mut i = 0;
                while i + 4 <= len {
                    unsafe {
                        let r = _mm256_mul_pd(_mm256_loadu_pd(sp.add(start + i)), _mm256_loadu_pd(xp.add(start + i)));
                        _mm256_storeu_pd(out.add(i), r);
                    }
                    i += 4;
                }
                while i < len {
                    unsafe { *out.add(i) = *sp.add(start + i) * *xp.add(start + i) };
                    i += 1;
                }
            } else if sm.single_len > 0 {
                let base = unsafe { *run.nbrs.get_unchecked(*sm.single_idx.get_unchecked(0) as usize) } as usize;
                let w = unsafe { *sm.single_w.get_unchecked(0) };
                let vw = _mm256_set1_pd(w);
                let mut i = 0;
                while i + 4 <= len {
                    unsafe { _mm256_storeu_pd(out.add(i), _mm256_mul_pd(vw, _mm256_loadu_pd(xp.add(base + i)))) };
                    i += 4;
                }
                while i < len {
                    unsafe { *out.add(i) = w * *xp.add(base + i) };
                    i += 1;
                }
                single_start = 1;
            } else {
                unsafe { std::slice::from_raw_parts_mut(out, len).fill(0.0) };
            }
            // Stream two contiguous neighbor arrays at a time so hardware prefetchers stay saturated
            // while `out[0..len]` (<= 2 KB) stays resident in L1d.
            for k in 0..sm.pair_len {
                let [s0, s1] = unsafe { *sm.pair_idx.get_unchecked(k) };
                let b0 = unsafe { *run.nbrs.get_unchecked(s0 as usize) } as usize;
                let b1 = unsafe { *run.nbrs.get_unchecked(s1 as usize) } as usize;
                let w = unsafe { *sm.pair_w.get_unchecked(k) };
                let vw = _mm256_set1_pd(w);
                let mut i = 0;
                while i + 4 <= len {
                    unsafe {
                        let sum = _mm256_add_pd(_mm256_loadu_pd(xp.add(b0 + i)), _mm256_loadu_pd(xp.add(b1 + i)));
                        let o = _mm256_fmadd_pd(vw, sum, _mm256_loadu_pd(out.add(i)));
                        _mm256_storeu_pd(out.add(i), o);
                    }
                    i += 4;
                }
                while i < len {
                    unsafe { *out.add(i) += w * (*xp.add(b0 + i) + *xp.add(b1 + i)) };
                    i += 1;
                }
            }
            for k in single_start..sm.single_len {
                let base = unsafe { *run.nbrs.get_unchecked(*sm.single_idx.get_unchecked(k) as usize) } as usize;
                let w = unsafe { *sm.single_w.get_unchecked(k) };
                let vw = _mm256_set1_pd(w);
                let mut i = 0;
                while i + 4 <= len {
                    unsafe {
                        let o = _mm256_fmadd_pd(vw, _mm256_loadu_pd(xp.add(base + i)), _mm256_loadu_pd(out.add(i)));
                        _mm256_storeu_pd(out.add(i), o);
                    }
                    i += 4;
                }
                while i < len {
                    unsafe { *out.add(i) += w * *xp.add(base + i) };
                    i += 1;
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,fma")]
unsafe fn apply_stencil1_runs_avx512<const M: usize>(runs: &[StencilRun1], blocks: &[StencilMat1], x: &[&[f64]; M], shift: &[f64], yp: &[Ptr; M]) {
    use std::arch::x86_64::*;
    let has_shift = !shift.is_empty();
    let sp = shift.as_ptr();
    for run in runs {
        let sm = unsafe { blocks.get_unchecked(run.mat as usize) };
        let start = run.start as usize;
        let len = run.len as usize;
        for v in 0..M {
            let xp = x[v].as_ptr();
            let out = unsafe { yp[v].0.add(start) };
            let mut single_start = 0usize;
            if has_shift {
                let mut i = 0;
                while i + 8 <= len {
                    unsafe {
                        let r = _mm512_mul_pd(_mm512_loadu_pd(sp.add(start + i)), _mm512_loadu_pd(xp.add(start + i)));
                        _mm512_storeu_pd(out.add(i), r);
                    }
                    i += 8;
                }
                while i < len {
                    unsafe { *out.add(i) = *sp.add(start + i) * *xp.add(start + i) };
                    i += 1;
                }
            } else if sm.single_len > 0 {
                let base = unsafe { *run.nbrs.get_unchecked(*sm.single_idx.get_unchecked(0) as usize) } as usize;
                let w = unsafe { *sm.single_w.get_unchecked(0) };
                let vw = _mm512_set1_pd(w);
                let mut i = 0;
                while i + 8 <= len {
                    unsafe { _mm512_storeu_pd(out.add(i), _mm512_mul_pd(vw, _mm512_loadu_pd(xp.add(base + i)))) };
                    i += 8;
                }
                while i < len {
                    unsafe { *out.add(i) = w * *xp.add(base + i) };
                    i += 1;
                }
                single_start = 1;
            } else {
                unsafe { std::slice::from_raw_parts_mut(out, len).fill(0.0) };
            }
            for k in 0..sm.pair_len {
                let [s0, s1] = unsafe { *sm.pair_idx.get_unchecked(k) };
                let b0 = unsafe { *run.nbrs.get_unchecked(s0 as usize) } as usize;
                let b1 = unsafe { *run.nbrs.get_unchecked(s1 as usize) } as usize;
                let w = unsafe { *sm.pair_w.get_unchecked(k) };
                let vw = _mm512_set1_pd(w);
                let mut i = 0;
                while i + 8 <= len {
                    unsafe {
                        let sum = _mm512_add_pd(_mm512_loadu_pd(xp.add(b0 + i)), _mm512_loadu_pd(xp.add(b1 + i)));
                        let o = _mm512_fmadd_pd(vw, sum, _mm512_loadu_pd(out.add(i)));
                        _mm512_storeu_pd(out.add(i), o);
                    }
                    i += 8;
                }
                while i < len {
                    unsafe { *out.add(i) += w * (*xp.add(b0 + i) + *xp.add(b1 + i)) };
                    i += 1;
                }
            }
            for k in single_start..sm.single_len {
                let base = unsafe { *run.nbrs.get_unchecked(*sm.single_idx.get_unchecked(k) as usize) } as usize;
                let w = unsafe { *sm.single_w.get_unchecked(k) };
                let vw = _mm512_set1_pd(w);
                let mut i = 0;
                while i + 8 <= len {
                    unsafe {
                        let o = _mm512_fmadd_pd(vw, _mm512_loadu_pd(xp.add(base + i)), _mm512_loadu_pd(out.add(i)));
                        _mm512_storeu_pd(out.add(i), o);
                    }
                    i += 8;
                }
                while i < len {
                    unsafe { *out.add(i) += w * *xp.add(base + i) };
                    i += 1;
                }
            }
        }
    }
}

pub(super) fn apply_stencil1<const M: usize>(st: &InteriorStencil1, x: &[&[f64]; M], shift: &[f64], yp: &[Ptr; M]) {
    let tier = simd_tier();
    let has_shift = !shift.is_empty();
    let run_nodes = |chunk: &[InteriorNode]| {
        let blocks = &st.blocks;
        for inode in chunk {
            let sm = &blocks[inode.mat as usize];
            let dst = inode.node as usize;
            let mut acc: [f64; M] = if has_shift {
                let s = shift[dst];
                std::array::from_fn(|v| s * x[v][dst])
            } else {
                [0.0f64; M]
            };
            for k in 0..sm.pair_len {
                let [s0, s1] = sm.pair_idx[k];
                let b0 = inode.nbrs[s0 as usize] as usize;
                let b1 = inode.nbrs[s1 as usize] as usize;
                let w = sm.pair_w[k];
                for v in 0..M {
                    let xv = x[v];
                    acc[v] += w * (xv[b0] + xv[b1]);
                }
            }
            for k in 0..sm.single_len {
                let base = inode.nbrs[sm.single_idx[k] as usize] as usize;
                let w = sm.single_w[k];
                for v in 0..M {
                    acc[v] += w * x[v][base];
                }
            }
            for (p, &av) in yp.iter().zip(&acc) {
                // SAFETY: every InteriorNode has a distinct node id and no other pass writes interior nodes.
                unsafe { *p.0.add(dst) = av };
            }
        }
    };
    const PAR_STENCIL1: usize = 8192;
    const STENCIL1_CHUNK: usize = 4096;
    if !st.runs.is_empty() {
        let run_slice = |c: &[StencilRun1]| match tier {
            #[cfg(target_arch = "x86_64")]
            Simd::Avx512 => unsafe { apply_stencil1_runs_avx512(c, &st.blocks, x, shift, yp) },
            #[cfg(target_arch = "x86_64")]
            Simd::Avx2 => unsafe { apply_stencil1_runs_avx2(c, &st.blocks, x, shift, yp) },
            Simd::Scalar => apply_stencil1_runs_scalar(c, &st.blocks, x, shift, yp),
        };
        if st.total_nodes >= PAR_STENCIL1 && st.runs.len() >= 32 {
            // ~64 runs per parallel chunk (up to ~16k nodes), keeping Rayon overhead negligible.
            let chunk_runs = (st.runs.len() / 64).clamp(16, 128);
            st.runs.par_chunks(chunk_runs).for_each(run_slice);
        } else {
            run_slice(&st.runs);
        }
    }
    if !st.nodes.is_empty() {
        if st.nodes.len() >= PAR_STENCIL1 {
            st.nodes.par_chunks(STENCIL1_CHUNK).for_each(run_nodes);
        } else {
            run_nodes(&st.nodes);
        }
    }
}
