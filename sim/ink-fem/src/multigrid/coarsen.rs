//! Coarse levels: exact Galerkin products P^T K P of the trilinear prolongation, and the coarsest's dense Cholesky.

use super::{Coarsest, Transfer};
use crate::cells::{ALL, SimCell};
use crate::system::{Simd, System, simd_tier};
use ink_core::hash::FxMap;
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
    trilinear_weights_step(p, g, 2 * sc)
}

#[inline]
fn trilinear_weights_step(p: [i64; 3], g: [i64; 3], step: i64) -> [f64; 8] {
    let inv = 1.0 / step as f64;
    let tx = (g[0] - p[0] * step) as f64 * inv;
    let ty = (g[1] - p[1] * step) as f64 * inv;
    let tz = (g[2] - p[2] * step) as f64 * inv;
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

pub(crate) struct CoarsePlan {
    children: Vec<Vec<u32>>,
    cidx: Vec<[i64; 3]>,
    /// Precomputed column-major `P_oct^T K_ref[m] P_oct` (8 * stride entries per used reference matrix).
    oct_galerkin_col: Vec<Option<Vec<f64>>>,
    inc: Option<crate::system::BsrIncidence>,
}

/// Like `coarsen`, keeping every coarse cell in `k_cut` and returning a `CoarsePlan` so redesign
/// iterations can update coarse Galerkin matrices and BSR values in place without re-coarsening.
pub(crate) fn coarsen_for_redesign(fine: &System, node_idx: &[[i64; 3]]) -> (System, Vec<[i64; 3]>, Transfer, CoarsePlan) {
    let (nd, ne) = (fine.ndof, fine.ne);
    let stride = ne * ne;
    let sc = fine.scale;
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
    let mut cell_of: FxMap<[i64; 3], usize> = FxMap::default();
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
    let mut first: FxMap<u32, u32> = FxMap::default();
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
    let mut need_oct = vec![false; fine.k_ref.len()];
    for (k, ch) in children.iter().enumerate() {
        let p = cidx[k];
        for &ci in ch {
            let c = &fine.cells[ci as usize];
            if c.cut == u32::MAX && c.level == 0 && (c.mat as usize) < fine.k_ref.len() {
                let ox = c.idx[0] - 2 * p[0];
                let oy = c.idx[1] - 2 * p[1];
                let oz = c.idx[2] - 2 * p[2];
                if (0..=1).contains(&ox) && (0..=1).contains(&oy) && (0..=1).contains(&oz) {
                    need_oct[c.mat as usize] = true;
                }
            }
        }
    }
    let oct_galerkin_col: Vec<Option<Vec<f64>>> = (0..fine.k_ref.len())
        .map(|m| {
            if !need_oct[m] {
                return None;
            }
            let a = &fine.k_ref[m];
            let mut mats = vec![0.0; 8 * stride];
            let mut b = vec![0.0; stride];
            for oct in 0..8usize {
                let (ox, oy, oz) = ((oct & 1) as i64, ((oct >> 1) & 1) as i64, ((oct >> 2) & 1) as i64);
                let mut w = [[0.0; 8]; 8];
                for (k, wk) in w.iter_mut().enumerate() {
                    let g = [ox + ((k & 1) as i64), oy + (((k >> 1) & 1) as i64), oz + (((k >> 2) & 1) as i64)];
                    *wk = trilinear_weights([0, 0, 0], g, 1);
                }
                let dst = &mut mats[oct * stride..(oct + 1) * stride];
                galerkin_accumulate(a, 1.0, &w, nd, ne, &mut b, dst);
                // Store column-major so numeric updates accumulate directly into `System::k_cut`.
                for i in 0..ne {
                    for j in i + 1..ne {
                        dst.swap(i * ne + j, j * ne + i);
                    }
                }
            }
            Some(mats)
        })
        .collect();
    let mut node_of = vec![u32::MAX; parent.len()];
    let mut cnode_idx: Vec<[i64; 3]> = Vec::new();
    let mut cells = Vec::with_capacity(cidx.len());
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
        cells.push(SimCell {
            idx: *p,
            nodes,
            frac: 1.0,
            coef: 1.0,
            cut: k as u32,
            tape: None,
            mult: 1.0,
            nu: 0.0,
            mat: 0,
            material: None,
            mask: ALL,
            level: 0,
            sub: [0; 3],
            lam: None,
        });
    }
    let ncoarse = cnode_idx.len();
    let k_cut = vec![0.0; cidx.len() * stride];
    let mut sys = System::new(nd, cells, Vec::new(), k_cut, ncoarse, &[], &[], 1, true);
    let mut plan = CoarsePlan { children, cidx, oct_galerkin_col, inc: None };
    let (mut rows, mut cols, mut w) = (vec![0u32], Vec::new(), Vec::new());
    for (n, &g) in node_idx.iter().enumerate() {
        let piece = first_piece[n];
        if piece != u32::MAX && fine.hang_of.get(n).is_none_or(|&h| h == u32::MAX) {
            let p = plan.cidx[piece as usize];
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
    update_coarse_numeric(fine, &mut sys, &t, &plan);
    plan.inc = sys.init_redesign_fast_op();
    (sys, cnode_idx, t, plan)
}

/// Recomputes coarse `k_cut`, BSR3 values, `lowrank`, `shift`, and `across` in place from `fine`.
pub(crate) fn update_coarse_numeric(fine: &System, coarse: &mut System, t: &Transfer, plan: &CoarsePlan) {
    let (nd, ne) = (fine.ndof, fine.ne);
    let stride = ne * ne;
    let sc = fine.scale;
    let ncoarse = coarse.ndofs / nd;
    let k_cut = coarse.k_cut_all_mut();
    let build_one = |(k, out): (usize, &mut [f64])| {
        let ch = &plan.children[k];
        let p = plan.cidx[k];
        let mut col_sum = [0.0; 576];
        let kc_col = &mut col_sum[..stride];
        let mut row_sum = [0.0; 576];
        let mut has_row = false;
        let mut b = [0.0; 576];
        let b_slice = &mut b[..stride];
        for &ci in ch {
            let c = &fine.cells[ci as usize];
            if c.cut == u32::MAX
                && c.level == 0
                && let Some(mats) = plan.oct_galerkin_col.get(c.mat as usize).and_then(|o| o.as_deref())
            {
                let ox = c.idx[0] - 2 * p[0];
                let oy = c.idx[1] - 2 * p[1];
                let oz = c.idx[2] - 2 * p[2];
                if (0..=1).contains(&ox) && (0..=1).contains(&oy) && (0..=1).contains(&oz) {
                    let oct = (ox | (oy << 1) | (oz << 2)) as usize;
                    let scale = c.coef * c.mult;
                    let src = &mats[oct * stride..(oct + 1) * stride];
                    for idx in 0..stride {
                        kc_col[idx] += scale * src[idx];
                    }
                    continue;
                }
            }
            has_row = true;
            let (a, scale) = fine.matrix(c);
            let side = sc >> c.level;
            let mut w = [[0.0; 8]; 8];
            for (corner_k, wk) in w.iter_mut().enumerate() {
                let g: [i64; 3] = std::array::from_fn(|x| c.idx[x] * sc + c.sub[x] as i64 * side + ((corner_k >> x) & 1) as i64 * side);
                *wk = trilinear_weights(p, g, sc);
            }
            galerkin_accumulate(a, scale, &w, nd, ne, b_slice, &mut row_sum[..stride]);
        }
        if has_row {
            // `row_sum` is row-major; transpose-add into column-major `kc_col`.
            for r in 0..ne {
                for c in 0..ne {
                    kc_col[c * ne + r] += row_sum[r * ne + c];
                }
            }
        }
        out.copy_from_slice(kc_col);
    };
    if plan.children.len() >= 256 {
        k_cut.par_chunks_mut(stride).enumerate().for_each(build_one);
    } else {
        k_cut.chunks_mut(stride).enumerate().for_each(build_one);
    }
    if let Some(inc) = &plan.inc {
        coarse.update_bsr_fast_op(inc);
    }
    if !fine.shift.is_empty() {
        coarse.shift = t.restrict(nd, &fine.shift, ncoarse);
    }
    coarse.lowrank = fine.lowrank.iter().map(|(w, g)| (*w, t.restrict(nd, g, ncoarse))).collect();
    coarse.across = fine.across.as_ref().map(|e| e.coarsen(t, ncoarse, nd));
}

/// Mapping from each fine cell index to its parent coarse cell index and the coarse step used,
/// enabling O(changed cells) incremental Galerkin updates (e.g. across mirror parity sectors).
pub(crate) struct CoarseMap {
    piece_of: Vec<u32>,
    coarse_step: i64,
}

/// Propagates sparse 3-DOF fine cut-cell deltas (`delta_col`, column-major 24x24, unscaled by `mult`)
/// into `coarse` via `P^T (mult * delta_K) P`, updating `coarse.k_cut` and `ExteriorBsr3` in place.
/// Returns `None` if any touched coarse cell is not in `k_cut` or misses a BSR block.
pub(crate) fn propagate_cell_deltas(fine: &System, coarse: &mut System, map: &CoarseMap, fine_deltas: &[(usize, [f64; 576])]) -> Option<Vec<(usize, [f64; 576])>> {
    if fine.ndof != 3 || coarse.ndof != 3 {
        return None;
    }
    let sc = fine.scale;
    let coarse_step = map.coarse_step;
    let mut grouped: FxMap<usize, [f64; 576]> = FxMap::default();
    let mut b_buf = [0.0f64; 576];
    let mut row_sum = [0.0f64; 576];
    for (ci, dk_col) in fine_deltas {
        let c = &fine.cells[*ci];
        let k = map.piece_of[*ci] as usize;
        if coarse.cells[k].cut == u32::MAX {
            return None;
        }
        let p = coarse.cells[k].idx;
        let scale = c.mult;
        let entry = grouped.entry(k).or_insert([0.0; 576]);
        let side = sc >> c.level;
        if side == coarse_step {
            for idx in 0..576 {
                entry[idx] += scale * dk_col[idx];
            }
            continue;
        }
        let mut w = [[0.0; 8]; 8];
        for (corner_k, wk) in w.iter_mut().enumerate() {
            let g: [i64; 3] = std::array::from_fn(|x| c.idx[x] * sc + c.sub[x] as i64 * side + ((corner_k >> x) & 1) as i64 * side);
            *wk = trilinear_weights_step(p, g, coarse_step);
        }
        row_sum.fill(0.0);
        galerkin_accumulate(dk_col, scale, &w, 3, 24, &mut b_buf, &mut row_sum);
        for r in 0..24 {
            for col in 0..24 {
                entry[col * 24 + r] += row_sum[r * 24 + col];
            }
        }
    }
    let mut out: Vec<(usize, [f64; 576])> = grouped.into_iter().collect();
    out.sort_unstable_by_key(|x| x.0);
    for (k, dk) in &out {
        if !coarse.add_cut_cell_delta(*k, dk) {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
pub(crate) fn coarsen(fine: &System, node_idx: &[[i64; 3]]) -> (System, Vec<[i64; 3]>, Transfer) {
    let (sys, cidx, t, _) = coarsen_with_map(fine, node_idx);
    (sys, cidx, t)
}

pub(crate) fn coarsen_with_map(fine: &System, node_idx: &[[i64; 3]]) -> (System, Vec<[i64; 3]>, Transfer, CoarseMap) {
    let sc = fine.scale;
    if sc > 1 && !fine.cells.is_empty() {
        let min_level = fine.cells.iter().map(|c| c.level).min().unwrap_or(0);
        let max_side = sc >> min_level;
        let refined = fine.cells.iter().filter(|c| c.level > min_level).count();
        // When many cells are octree-refined below `min_level` (including mixed level-0/1/2 meshes
        // such as thin trailing edges), coarsen to an intermediate conforming lattice (`max_side`,
        // or `2 * max_side` when `min_level > 0`) instead of jumping 4x-16x straight to `2 * sc`.
        let candidate = if refined * 3 >= fine.cells.len() {
            max_side
        } else if min_level > 0 {
            (2 * max_side).min(2 * sc)
        } else {
            2 * sc
        };
        if candidate < 2 * sc
            && let Some(res) = coarsen_step(fine, node_idx, candidate, true)
        {
            return res;
        }
    }
    coarsen_step(fine, node_idx, 2 * sc, false).expect("standard 2*sc coarsening always succeeds")
}

fn coarsen_step(fine: &System, node_idx: &[[i64; 3]], coarse_step: i64, require_shrink: bool) -> Option<(System, Vec<[i64; 3]>, Transfer, CoarseMap)> {
    let (nd, ne) = (fine.ndof, fine.ne);
    let stride = ne * ne;
    let sc = fine.scale;
    let is_standard = coarse_step == 2 * sc;
    let parent_of = |c: &SimCell| -> [i64; 3] {
        if is_standard {
            [c.idx[0].div_euclid(2), c.idx[1].div_euclid(2), c.idx[2].div_euclid(2)]
        } else {
            let side = sc >> c.level;
            std::array::from_fn(|a| (c.idx[a] * sc + c.sub[a] as i64 * side).div_euclid(coarse_step))
        }
    };
    // The nodes a cell's field rests on within its coarse cell: a taken sliver's corners hang on
    // its taker's, which may lie past it (and are reached there by the taker).
    let reach = |c: &SimCell| -> Vec<u32> {
        let p = parent_of(c);
        let lo: [i64; 3] = std::array::from_fn(|a| p[a] * coarse_step);
        let within = |n: &u32| (0..3).all(|a| (lo[a]..=lo[a] + coarse_step).contains(&node_idx[*n as usize][a]));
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
    let mut cell_of: FxMap<[i64; 3], usize> = FxMap::default();
    let mut groups: Vec<Vec<u32>> = Vec::new();
    let mut gidx: Vec<[i64; 3]> = Vec::new();
    for (i, c) in fine.cells.iter().enumerate() {
        let p = parent_of(c);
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
    let mut first: FxMap<u32, u32> = FxMap::default();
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
    if require_shrink {
        let mut ncoarse = 0usize;
        for i in 0..parent.len() {
            if find(&mut parent, i as u32) as usize == i {
                ncoarse += 1;
            }
        }
        if ncoarse * nd * 10 > fine.ndofs * 7 {
            return None;
        }
    }
    // Precompute coarse reference matrices for uniform full coarse cells: either a single full child
    // matching `coarse_step` (copied `k_ref`, preserving `InteriorStencil` across intermediate octree
    // coarsening) or 8 uniform full octant children of side `coarse_step / 2`.
    #[derive(Clone, Copy)]
    enum Uniform {
        Same(u32, f64),
        Oct8(u32, f64),
    }
    let mut uniform_of: Vec<Option<Uniform>> = Vec::with_capacity(cidx.len());
    let mut cut_jobs: Vec<usize> = Vec::new();
    let mut used_same = vec![false; fine.k_ref.len()];
    let mut used_oct8 = vec![false; fine.k_ref.len()];
    for (k, (ch, &p)) in children.iter().zip(&cidx).enumerate() {
        let mut uniform = None;
        if !fine.k_ref.is_empty() && !ch.is_empty() {
            let c0 = &fine.cells[ch[0] as usize];
            if c0.cut == u32::MAX && (c0.mat as usize) < fine.k_ref.len() {
                let side0 = sc >> c0.level;
                if ch.len() == 1 && side0 == coarse_step {
                    let origin_ok = (0..3).all(|a| c0.idx[a] * sc + c0.sub[a] as i64 * side0 == p[a] * coarse_step);
                    if origin_ok {
                        used_same[c0.mat as usize] = true;
                        uniform = Some(Uniform::Same(c0.mat, c0.coef * c0.mult));
                    }
                } else if ch.len() == 8 && side0 * 2 == coarse_step {
                    let mat = c0.mat;
                    let s0 = c0.coef * c0.mult;
                    let mut oct_mask = 0u8;
                    let mut ok = true;
                    for &ci in ch {
                        let c = &fine.cells[ci as usize];
                        let side = sc >> c.level;
                        if c.cut != u32::MAX || side != side0 || c.mat != mat || (c.coef * c.mult).to_bits() != s0.to_bits() {
                            ok = false;
                            break;
                        }
                        let dx = c.idx[0] * sc + c.sub[0] as i64 * side - p[0] * coarse_step;
                        let dy = c.idx[1] * sc + c.sub[1] as i64 * side - p[1] * coarse_step;
                        let dz = c.idx[2] * sc + c.sub[2] as i64 * side - p[2] * coarse_step;
                        if (dx != 0 && dx != side) || (dy != 0 && dy != side) || (dz != 0 && dz != side) {
                            ok = false;
                            break;
                        }
                        let (ox, oy, oz) = (i64::from(dx != 0), i64::from(dy != 0), i64::from(dz != 0));
                        oct_mask |= 1u8 << (ox | (oy << 1) | (oz << 2));
                    }
                    if ok && oct_mask == 0xFF {
                        used_oct8[mat as usize] = true;
                        uniform = Some(Uniform::Oct8(mat, s0));
                    }
                }
            }
        }
        uniform_of.push(uniform);
        if uniform.is_none() {
            cut_jobs.push(k);
        }
    }
    // Precompute P_oct^T K_ref[m] P_oct for each used reference matrix and octant (0..8).
    // Any full child of half the coarse step in `cut_jobs` (e.g. non-uniform density in topology
    // optimization or beside cut/boundary cells) then reduces from 20k-FLOP Galerkin multiply to 576 FMAs.
    let mut need_oct = used_oct8.clone();
    for &k in &cut_jobs {
        let p = cidx[k];
        for &ci in &children[k] {
            let c = &fine.cells[ci as usize];
            let side = sc >> c.level;
            if c.cut == u32::MAX && side * 2 == coarse_step && (c.mat as usize) < fine.k_ref.len() {
                let dx = c.idx[0] * sc + c.sub[0] as i64 * side - p[0] * coarse_step;
                let dy = c.idx[1] * sc + c.sub[1] as i64 * side - p[1] * coarse_step;
                let dz = c.idx[2] * sc + c.sub[2] as i64 * side - p[2] * coarse_step;
                if (dx == 0 || dx == side) && (dy == 0 || dy == side) && (dz == 0 || dz == side) {
                    need_oct[c.mat as usize] = true;
                }
            }
        }
    }
    let oct_galerkin: Vec<Option<Vec<f64>>> = (0..fine.k_ref.len())
        .map(|m| {
            if !need_oct[m] {
                return None;
            }
            let a = &fine.k_ref[m];
            let mut mats = vec![0.0; 8 * stride];
            let mut b = vec![0.0; stride];
            for oct in 0..8usize {
                let (ox, oy, oz) = ((oct & 1) as i64, ((oct >> 1) & 1) as i64, ((oct >> 2) & 1) as i64);
                let mut w = [[0.0; 8]; 8];
                for (k, wk) in w.iter_mut().enumerate() {
                    let g = [ox + ((k & 1) as i64), oy + (((k >> 1) & 1) as i64), oz + (((k >> 2) & 1) as i64)];
                    *wk = trilinear_weights([0, 0, 0], g, 1);
                }
                galerkin_accumulate(a, 1.0, &w, nd, ne, &mut b, &mut mats[oct * stride..(oct + 1) * stride]);
            }
            Some(mats)
        })
        .collect();
    let mut same_remap = vec![u32::MAX; fine.k_ref.len()];
    let mut oct8_remap = vec![u32::MAX; fine.k_ref.len()];
    let mut coarse_k_ref: Vec<Vec<f64>> = Vec::new();
    for (m, &used) in used_same.iter().enumerate() {
        if !used {
            continue;
        }
        same_remap[m] = coarse_k_ref.len() as u32;
        let a = &fine.k_ref[m];
        let mut kc = vec![0.0; stride];
        for r in 0..ne {
            for col in 0..ne {
                kc[r * ne + col] = a[col * ne + r];
            }
        }
        coarse_k_ref.push(kc);
    }
    for (m, &used) in used_oct8.iter().enumerate() {
        if !used {
            continue;
        }
        oct8_remap[m] = coarse_k_ref.len() as u32;
        let mats = oct_galerkin[m].as_ref().expect("precomputed octants");
        let mut kc = vec![0.0; stride];
        for oct in 0..8 {
            let src = &mats[oct * stride..(oct + 1) * stride];
            for idx in 0..stride {
                kc[idx] += src[idx];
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
            Some(Uniform::Same(m, s0)) => (u32::MAX, same_remap[m as usize], s0),
            Some(Uniform::Oct8(m, s0)) => (u32::MAX, oct8_remap[m as usize], s0),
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
            let side = sc >> c.level;
            if c.cut == u32::MAX
                && side * 2 == coarse_step
                && let Some(mats) = oct_galerkin.get(c.mat as usize).and_then(|o| o.as_deref())
            {
                let dx = c.idx[0] * sc + c.sub[0] as i64 * side - p[0] * coarse_step;
                let dy = c.idx[1] * sc + c.sub[1] as i64 * side - p[1] * coarse_step;
                let dz = c.idx[2] * sc + c.sub[2] as i64 * side - p[2] * coarse_step;
                if (dx == 0 || dx == side) && (dy == 0 || dy == side) && (dz == 0 || dz == side) {
                    let (ox, oy, oz) = (usize::from(dx != 0), usize::from(dy != 0), usize::from(dz != 0));
                    let oct = ox | (oy << 1) | (oz << 2);
                    let scale = c.coef * c.mult;
                    let src = &mats[oct * stride..(oct + 1) * stride];
                    for idx in 0..stride {
                        kc[idx] += scale * src[idx];
                    }
                    continue;
                }
            }
            let (a, scale) = fine.matrix(c);
            if side == coarse_step {
                for r in 0..ne {
                    for col in 0..ne {
                        kc[r * ne + col] += scale * a[col * ne + r];
                    }
                }
                continue;
            }
            let mut w = [[0.0; 8]; 8];
            for (corner_k, wk) in w.iter_mut().enumerate() {
                let g: [i64; 3] = std::array::from_fn(|x| c.idx[x] * sc + c.sub[x] as i64 * side + ((corner_k >> x) & 1) as i64 * side);
                *wk = trilinear_weights_step(p, g, coarse_step);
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
            let ws = trilinear_weights_step(p, g, coarse_step);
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
    Some((sys, cnode_idx, t, CoarseMap { piece_of, coarse_step }))
}

pub(super) fn assemble_dense(sys: &System) -> Vec<f64> {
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
    a
}

pub(super) fn dense_cholesky(sys: &System) -> Option<Coarsest> {
    let n = sys.ndofs;
    let a = assemble_dense(sys);
    factor_dense(n, a)
}

pub(super) fn factor_dense(n: usize, mut a: Vec<f64>) -> Option<Coarsest> {
    // Blocked right-looking Cholesky (NB = 32) with AVX-512 / AVX2 register-blocked SYRK.
    const NB: usize = 32;
    let tier = simd_tier();
    let mut panel = vec![0.0; n * NB];
    let mut k0 = 0;
    while k0 < n {
        let k1 = (k0 + NB).min(n);
        let kb = k1 - k0;
        // 1. Unblocked Cholesky on diagonal block [k0..k1, k0..k1].
        for j in k0..k1 {
            let row_j = j * n;
            let mut v = a[row_j + j];
            for k in k0..j {
                let ljk = a[row_j + k];
                v -= ljk * ljk;
            }
            if !(v > 0.0) {
                return None;
            }
            v = v.sqrt();
            a[row_j + j] = v;
            let inv_v = 1.0 / v;
            for i in (j + 1)..k1 {
                let row_i = i * n;
                let mut s = a[row_i + j];
                for k in k0..j {
                    s -= a[row_i + k] * a[row_j + k];
                }
                a[row_i + j] = s * inv_v;
            }
        }
        if k1 == n {
            break;
        }
        // 2. Triangular solve on panel L[k1..n, k0..k1] and pack zero-padded rows (stride NB) into `panel`.
        let m = n - k1;
        let (head, tail) = a.split_at_mut(k1 * n);
        let diag_blk = &head[k0 * n..k1 * n];
        for (row, prow) in tail.chunks_mut(n).zip(panel[..m * NB].chunks_mut(NB)) {
            for j in 0..kb {
                let dj = &diag_blk[j * n + k0..j * n + k0 + j];
                let mut s = row[k0 + j];
                for k in 0..j {
                    s -= prow[k] * dj[k];
                }
                let val = s / diag_blk[j * n + k0 + j];
                row[k0 + j] = val;
                prow[j] = val;
            }
            prow[kb..NB].fill(0.0);
        }
        // 3. Trailing symmetric rank-k update: A[k1+ri, k1+rj] -= dot(panel[ri], panel[rj]) for rj <= ri.
        let p_slice = &panel[..m * NB];
        let run_band = |(bi, band): (usize, &mut [f64])| {
            let ri0 = bi * 16;
            let rows = band.len() / n;
            match tier {
                #[cfg(target_arch = "x86_64")]
                Simd::Avx512 => unsafe { syrk_band_avx512::<NB>(band, n, k1, ri0, rows, p_slice) },
                #[cfg(target_arch = "x86_64")]
                Simd::Avx2 => unsafe { syrk_band_avx2::<NB>(band, n, k1, ri0, rows, p_slice) },
                Simd::Scalar => syrk_band_scalar::<NB>(band, n, k1, ri0, rows, kb, p_slice),
            }
        };
        if m >= 192 {
            tail.par_chunks_mut(16 * n).enumerate().for_each(run_band);
        } else {
            tail.chunks_mut(16 * n).enumerate().for_each(run_band);
        }
        k0 = k1;
    }
    Some(Coarsest::Cholesky { n, l: a })
}

fn syrk_band_scalar<const NB: usize>(band: &mut [f64], n: usize, k1: usize, ri0: usize, rows: usize, kb: usize, p: &[f64]) {
    for r in 0..rows {
        let ri = ri0 + r;
        let pi = &p[ri * NB..ri * NB + kb];
        let dst = &mut band[r * n + k1..=r * n + k1 + ri];
        let mut rj = 0;
        while rj + 4 <= ri + 1 {
            let pj0 = &p[rj * NB..rj * NB + kb];
            let pj1 = &p[(rj + 1) * NB..(rj + 1) * NB + kb];
            let pj2 = &p[(rj + 2) * NB..(rj + 2) * NB + kb];
            let pj3 = &p[(rj + 3) * NB..(rj + 3) * NB + kb];
            let (mut s0, mut s1, mut s2, mut s3) = (0.0, 0.0, 0.0, 0.0);
            for k in 0..kb {
                let x = pi[k];
                s0 += x * pj0[k];
                s1 += x * pj1[k];
                s2 += x * pj2[k];
                s3 += x * pj3[k];
            }
            dst[rj] -= s0;
            dst[rj + 1] -= s1;
            dst[rj + 2] -= s2;
            dst[rj + 3] -= s3;
            rj += 4;
        }
        while rj <= ri {
            let pj = &p[rj * NB..rj * NB + kb];
            let mut s = 0.0;
            for k in 0..kb {
                s += pi[k] * pj[k];
            }
            dst[rj] -= s;
            rj += 1;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,fma")]
unsafe fn syrk_band_avx512<const NB: usize>(band: &mut [f64], n: usize, k1: usize, ri0: usize, rows: usize, p: &[f64]) {
    use std::arch::x86_64::*;
    debug_assert_eq!(NB, 32);
    let pp = p.as_ptr();
    let bp = band.as_mut_ptr();
    let mut r = 0;
    while r + 4 <= rows {
        let ri = ri0 + r;
        let pi0 = unsafe { pp.add(ri * NB) };
        let pi1 = unsafe { pp.add((ri + 1) * NB) };
        let pi2 = unsafe { pp.add((ri + 2) * NB) };
        let pi3 = unsafe { pp.add((ri + 3) * NB) };
        let d0 = unsafe { bp.add(r * n + k1) };
        let d1 = unsafe { bp.add((r + 1) * n + k1) };
        let d2 = unsafe { bp.add((r + 2) * n + k1) };
        let d3 = unsafe { bp.add((r + 3) * n + k1) };
        // Full 4x4 interior blocks for rj + 4 <= ri + 1 (all 4 rows have rj+3 <= ri+u).
        let mut rj = 0;
        while rj + 4 <= ri + 1 {
            let pj0 = unsafe { pp.add(rj * NB) };
            let pj1 = unsafe { pp.add((rj + 1) * NB) };
            let pj2 = unsafe { pp.add((rj + 2) * NB) };
            let pj3 = unsafe { pp.add((rj + 3) * NB) };
            let mut c00 = _mm512_setzero_pd();
            let mut c01 = _mm512_setzero_pd();
            let mut c02 = _mm512_setzero_pd();
            let mut c03 = _mm512_setzero_pd();
            let mut c10 = _mm512_setzero_pd();
            let mut c11 = _mm512_setzero_pd();
            let mut c12 = _mm512_setzero_pd();
            let mut c13 = _mm512_setzero_pd();
            let mut c20 = _mm512_setzero_pd();
            let mut c21 = _mm512_setzero_pd();
            let mut c22 = _mm512_setzero_pd();
            let mut c23 = _mm512_setzero_pd();
            let mut c30 = _mm512_setzero_pd();
            let mut c31 = _mm512_setzero_pd();
            let mut c32 = _mm512_setzero_pd();
            let mut c33 = _mm512_setzero_pd();
            let mut k = 0;
            while k < NB {
                unsafe {
                    let a0 = _mm512_loadu_pd(pi0.add(k));
                    let a1 = _mm512_loadu_pd(pi1.add(k));
                    let a2 = _mm512_loadu_pd(pi2.add(k));
                    let a3 = _mm512_loadu_pd(pi3.add(k));
                    let b0 = _mm512_loadu_pd(pj0.add(k));
                    let b1 = _mm512_loadu_pd(pj1.add(k));
                    let b2 = _mm512_loadu_pd(pj2.add(k));
                    let b3 = _mm512_loadu_pd(pj3.add(k));
                    c00 = _mm512_fmadd_pd(a0, b0, c00);
                    c01 = _mm512_fmadd_pd(a0, b1, c01);
                    c02 = _mm512_fmadd_pd(a0, b2, c02);
                    c03 = _mm512_fmadd_pd(a0, b3, c03);
                    c10 = _mm512_fmadd_pd(a1, b0, c10);
                    c11 = _mm512_fmadd_pd(a1, b1, c11);
                    c12 = _mm512_fmadd_pd(a1, b2, c12);
                    c13 = _mm512_fmadd_pd(a1, b3, c13);
                    c20 = _mm512_fmadd_pd(a2, b0, c20);
                    c21 = _mm512_fmadd_pd(a2, b1, c21);
                    c22 = _mm512_fmadd_pd(a2, b2, c22);
                    c23 = _mm512_fmadd_pd(a2, b3, c23);
                    c30 = _mm512_fmadd_pd(a3, b0, c30);
                    c31 = _mm512_fmadd_pd(a3, b1, c31);
                    c32 = _mm512_fmadd_pd(a3, b2, c32);
                    c33 = _mm512_fmadd_pd(a3, b3, c33);
                }
                k += 8;
            }
            unsafe {
                *d0.add(rj) -= _mm512_reduce_add_pd(c00);
                *d0.add(rj + 1) -= _mm512_reduce_add_pd(c01);
                *d0.add(rj + 2) -= _mm512_reduce_add_pd(c02);
                *d0.add(rj + 3) -= _mm512_reduce_add_pd(c03);
                *d1.add(rj) -= _mm512_reduce_add_pd(c10);
                *d1.add(rj + 1) -= _mm512_reduce_add_pd(c11);
                *d1.add(rj + 2) -= _mm512_reduce_add_pd(c12);
                *d1.add(rj + 3) -= _mm512_reduce_add_pd(c13);
                *d2.add(rj) -= _mm512_reduce_add_pd(c20);
                *d2.add(rj + 1) -= _mm512_reduce_add_pd(c21);
                *d2.add(rj + 2) -= _mm512_reduce_add_pd(c22);
                *d2.add(rj + 3) -= _mm512_reduce_add_pd(c23);
                *d3.add(rj) -= _mm512_reduce_add_pd(c30);
                *d3.add(rj + 1) -= _mm512_reduce_add_pd(c31);
                *d3.add(rj + 2) -= _mm512_reduce_add_pd(c32);
                *d3.add(rj + 3) -= _mm512_reduce_add_pd(c33);
            }
            rj += 4;
        }
        // Remaining triangular tail for each of the 4 rows.
        for u in 0..4 {
            let riu = ri + u;
            let piu = unsafe { pp.add(riu * NB) };
            let du = unsafe { bp.add((r + u) * n + k1) };
            for j in rj..=riu {
                let pj = unsafe { pp.add(j * NB) };
                let mut acc = _mm512_setzero_pd();
                let mut k = 0;
                while k < NB {
                    unsafe { acc = _mm512_fmadd_pd(_mm512_loadu_pd(piu.add(k)), _mm512_loadu_pd(pj.add(k)), acc) };
                    k += 8;
                }
                unsafe { *du.add(j) -= _mm512_reduce_add_pd(acc) };
            }
        }
        r += 4;
    }
    while r < rows {
        let ri = ri0 + r;
        let pi = unsafe { pp.add(ri * NB) };
        let dst = unsafe { bp.add(r * n + k1) };
        for j in 0..=ri {
            let pj = unsafe { pp.add(j * NB) };
            let mut acc = _mm512_setzero_pd();
            let mut k = 0;
            while k < NB {
                unsafe { acc = _mm512_fmadd_pd(_mm512_loadu_pd(pi.add(k)), _mm512_loadu_pd(pj.add(k)), acc) };
                k += 8;
            }
            unsafe { *dst.add(j) -= _mm512_reduce_add_pd(acc) };
        }
        r += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn syrk_band_avx2<const NB: usize>(band: &mut [f64], n: usize, k1: usize, ri0: usize, rows: usize, p: &[f64]) {
    use std::arch::x86_64::*;
    debug_assert_eq!(NB, 32);
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn hsum256(v: __m256d) -> f64 {
        let hi = _mm256_extractf128_pd::<1>(v);
        let lo = _mm256_castpd256_pd128(v);
        let sum = _mm_add_pd(lo, hi);
        let shuf = _mm_unpackhi_pd(sum, sum);
        _mm_cvtsd_f64(_mm_add_sd(sum, shuf))
    }
    let pp = p.as_ptr();
    let bp = band.as_mut_ptr();
    let mut r = 0;
    while r + 2 <= rows {
        let ri = ri0 + r;
        let pi0 = unsafe { pp.add(ri * NB) };
        let pi1 = unsafe { pp.add((ri + 1) * NB) };
        let d0 = unsafe { bp.add(r * n + k1) };
        let d1 = unsafe { bp.add((r + 1) * n + k1) };
        let mut rj = 0;
        while rj + 4 <= ri + 1 {
            let pj0 = unsafe { pp.add(rj * NB) };
            let pj1 = unsafe { pp.add((rj + 1) * NB) };
            let pj2 = unsafe { pp.add((rj + 2) * NB) };
            let pj3 = unsafe { pp.add((rj + 3) * NB) };
            let mut c00 = _mm256_setzero_pd();
            let mut c01 = _mm256_setzero_pd();
            let mut c02 = _mm256_setzero_pd();
            let mut c03 = _mm256_setzero_pd();
            let mut c10 = _mm256_setzero_pd();
            let mut c11 = _mm256_setzero_pd();
            let mut c12 = _mm256_setzero_pd();
            let mut c13 = _mm256_setzero_pd();
            let mut k = 0;
            while k < NB {
                unsafe {
                    let a0 = _mm256_loadu_pd(pi0.add(k));
                    let a1 = _mm256_loadu_pd(pi1.add(k));
                    let b0 = _mm256_loadu_pd(pj0.add(k));
                    let b1 = _mm256_loadu_pd(pj1.add(k));
                    let b2 = _mm256_loadu_pd(pj2.add(k));
                    let b3 = _mm256_loadu_pd(pj3.add(k));
                    c00 = _mm256_fmadd_pd(a0, b0, c00);
                    c01 = _mm256_fmadd_pd(a0, b1, c01);
                    c02 = _mm256_fmadd_pd(a0, b2, c02);
                    c03 = _mm256_fmadd_pd(a0, b3, c03);
                    c10 = _mm256_fmadd_pd(a1, b0, c10);
                    c11 = _mm256_fmadd_pd(a1, b1, c11);
                    c12 = _mm256_fmadd_pd(a1, b2, c12);
                    c13 = _mm256_fmadd_pd(a1, b3, c13);
                }
                k += 4;
            }
            unsafe {
                *d0.add(rj) -= hsum256(c00);
                *d0.add(rj + 1) -= hsum256(c01);
                *d0.add(rj + 2) -= hsum256(c02);
                *d0.add(rj + 3) -= hsum256(c03);
                *d1.add(rj) -= hsum256(c10);
                *d1.add(rj + 1) -= hsum256(c11);
                *d1.add(rj + 2) -= hsum256(c12);
                *d1.add(rj + 3) -= hsum256(c13);
            }
            rj += 4;
        }
        for u in 0..2 {
            let riu = ri + u;
            let piu = unsafe { pp.add(riu * NB) };
            let du = unsafe { bp.add((r + u) * n + k1) };
            for j in rj..=riu {
                let pj = unsafe { pp.add(j * NB) };
                let mut acc = _mm256_setzero_pd();
                let mut k = 0;
                while k < NB {
                    unsafe { acc = _mm256_fmadd_pd(_mm256_loadu_pd(piu.add(k)), _mm256_loadu_pd(pj.add(k)), acc) };
                    k += 4;
                }
                unsafe { *du.add(j) -= hsum256(acc) };
            }
        }
        r += 2;
    }
    while r < rows {
        let ri = ri0 + r;
        let pi = unsafe { pp.add(ri * NB) };
        let dst = unsafe { bp.add(r * n + k1) };
        for j in 0..=ri {
            let pj = unsafe { pp.add(j * NB) };
            let mut acc = _mm256_setzero_pd();
            let mut k = 0;
            while k < NB {
                unsafe { acc = _mm256_fmadd_pd(_mm256_loadu_pd(pi.add(k)), _mm256_loadu_pd(pj.add(k)), acc) };
                k += 4;
            }
            unsafe { *dst.add(j) -= hsum256(acc) };
        }
        r += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Physics;
    use crate::element::{element_basis, full_moments};
    use crate::numerics::dot;

    #[test]
    fn intermediate_octree_coarsen_is_exact_galerkin() {
        // 4 x 2 x 2 grid of level-1 cells (min_level = 1, max_level = 2, sc = 4):
        // intermediate coarsening picks coarse_step = 2 instead of jumping straight to 2 * sc = 8.
        let basis = element_basis(Physics::Elastic { nu: 0.3 });
        let k_l1 = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 0.5);
        let k_l2 = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 0.25);
        let sc = 4i64;
        let mut node_map: FxMap<[i64; 3], u32> = FxMap::default();
        let mut node_idx: Vec<[i64; 3]> = Vec::new();
        let mut get_node = |g: [i64; 3]| -> u32 {
            *node_map.entry(g).or_insert_with(|| {
                let id = node_idx.len() as u32;
                node_idx.push(g);
                id
            })
        };
        let mut cells = Vec::new();
        for ix in 0..2i64 {
            for sx in 0..2u16 {
                for sy in 0..2u16 {
                    for sz in 0..2u16 {
                        if ix == 0 && sx == 0 {
                            // Refine into 8 level-2 sub-cells (side = 1).
                            for rx in 0..2u16 {
                                for ry in 0..2u16 {
                                    for rz in 0..2u16 {
                                        let sub = [sx * 2 + rx, sy * 2 + ry, sz * 2 + rz];
                                        let lo = [ix * sc + sub[0] as i64, sub[1] as i64, sub[2] as i64];
                                        let nodes: [u32; 8] =
                                            std::array::from_fn(|k| get_node([lo[0] + (k & 1) as i64, lo[1] + ((k >> 1) & 1) as i64, lo[2] + ((k >> 2) & 1) as i64]));
                                        cells.push(SimCell {
                                            idx: [ix, 0, 0],
                                            nodes,
                                            frac: 1.0,
                                            coef: 100.0,
                                            cut: u32::MAX,
                                            tape: None,
                                            mult: 1.0,
                                            nu: 0.3,
                                            mat: 1,
                                            material: None,
                                            mask: ALL,
                                            level: 2,
                                            sub,
                                            lam: None,
                                        });
                                    }
                                }
                            }
                        } else {
                            // Level-1 cell (side = 2).
                            let sub = [sx, sy, sz];
                            let lo = [ix * sc + sub[0] as i64 * 2, sub[1] as i64 * 2, sub[2] as i64 * 2];
                            let nodes: [u32; 8] =
                                std::array::from_fn(|k| get_node([lo[0] + (k & 1) as i64 * 2, lo[1] + ((k >> 1) & 1) as i64 * 2, lo[2] + ((k >> 2) & 1) as i64 * 2]));
                            cells.push(SimCell {
                                idx: [ix, 0, 0],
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
                                level: 1,
                                sub,
                                lam: None,
                            });
                        }
                    }
                }
            }
        }
        // Build hanging constraints for level-2 nodes on the x = 2 interface face.
        let mut hang = Vec::new();
        for (ni, &g) in node_idx.iter().enumerate() {
            if g[0] == 2 && (g[1] & 1 != 0 || g[2] & 1 != 0) {
                let by = (g[1] / 2) * 2;
                let bz = (g[2] / 2) * 2;
                let ty = (g[1] - by) as f64 * 0.5;
                let tz = (g[2] - bz) as f64 * 0.5;
                let mut ms = Vec::new();
                for dy in 0..=1i64 {
                    for dz in 0..=1i64 {
                        let w = (if dy == 0 { 1.0 - ty } else { ty }) * (if dz == 0 { 1.0 - tz } else { tz });
                        if w > 0.0 {
                            ms.push((node_map[&[2, by + dy * 2, bz + dz * 2]], w));
                        }
                    }
                }
                hang.push((ni as u32, ms));
            }
        }
        let fine = System::new(3, cells, vec![k_l1, k_l2], Vec::new(), node_idx.len(), &hang, &[], sc, true);
        let (coarse, _, t) = coarsen(&fine, &node_idx);
        // Intermediate coarsening to level-1 lattice gives 4 x 2 x 2 = 16 coarse cells (not 1 coarse cell).
        assert_eq!(coarse.cells.len(), 16);
        let nc = coarse.ndofs;
        let nf = fine.ndofs;
        let xc: Vec<f64> = (0..nc).map(|i| (i as f64 * 0.31).sin()).collect();
        let yc: Vec<f64> = (0..nc).map(|i| (i as f64 * 0.57).cos()).collect();
        let mut kxc = vec![0.0; nc];
        coarse.apply(&xc, &mut kxc);
        let lhs = dot(&yc, &kxc);
        let mut pxc = vec![0.0; nf];
        let mut pyc = vec![0.0; nf];
        t.prolong_add_many(3, [&xc], &mut [&mut pxc]);
        t.prolong_add_many(3, [&yc], &mut [&mut pyc]);
        let mut kpx = vec![0.0; nf];
        fine.apply(&pxc, &mut kpx);
        let rhs = dot(&pyc, &kpx);
        assert!((lhs - rhs).abs() <= 1e-12 * rhs.abs().max(1.0), "Galerkin mismatch: lhs={lhs:e} rhs={rhs:e}");
    }

    #[test]
    fn mixed_level_zero_intermediate_coarsen_is_exact_galerkin() {
        // 2 x 2 x 1 grid with one level-0 cell (x=1) and one cell refined into 8 level-1 cells (x=0):
        // min_level = 0, refined = 8/9 >= 1/3 -> intermediate coarsening targets coarse_step = sc = 2.
        let basis = element_basis(Physics::Elastic { nu: 0.3 });
        let k_l0 = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 1.0);
        let k_l1 = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 0.5);
        let sc = 2i64;
        let mut node_map: FxMap<[i64; 3], u32> = FxMap::default();
        let mut node_idx: Vec<[i64; 3]> = Vec::new();
        let mut get_node = |g: [i64; 3]| -> u32 {
            *node_map.entry(g).or_insert_with(|| {
                let id = node_idx.len() as u32;
                node_idx.push(g);
                id
            })
        };
        let mut cells = Vec::new();
        for ix in 0..2i64 {
            for iy in 0..2i64 {
                if ix == 0 {
                    for sx in 0..2u16 {
                        for sy in 0..2u16 {
                            for sz in 0..2u16 {
                                let lo = [ix * sc + sx as i64, iy * sc + sy as i64, sz as i64];
                                let nodes: [u32; 8] = std::array::from_fn(|k| get_node([lo[0] + (k & 1) as i64, lo[1] + ((k >> 1) & 1) as i64, lo[2] + ((k >> 2) & 1) as i64]));
                                cells.push(SimCell {
                                    idx: [ix, iy, 0],
                                    nodes,
                                    frac: 1.0,
                                    coef: 100.0,
                                    cut: u32::MAX,
                                    tape: None,
                                    mult: 1.0,
                                    nu: 0.3,
                                    mat: 1,
                                    material: None,
                                    mask: ALL,
                                    level: 1,
                                    sub: [sx, sy, sz],
                                    lam: None,
                                });
                            }
                        }
                    }
                } else {
                    let lo = [ix * sc, iy * sc, 0];
                    let nodes: [u32; 8] = std::array::from_fn(|k| get_node([lo[0] + (k & 1) as i64 * sc, lo[1] + ((k >> 1) & 1) as i64 * sc, lo[2] + ((k >> 2) & 1) as i64 * sc]));
                    cells.push(SimCell {
                        idx: [ix, iy, 0],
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
        let mut hang = Vec::new();
        for (ni, &g) in node_idx.iter().enumerate() {
            if g[0] == sc && (g[1] & 1 != 0 || g[2] & 1 != 0) {
                let by = (g[1] / sc) * sc;
                let bz = (g[2] / sc) * sc;
                let ty = (g[1] - by) as f64 / sc as f64;
                let tz = (g[2] - bz) as f64 / sc as f64;
                let mut ms = Vec::new();
                for dy in 0..=1i64 {
                    for dz in 0..=1i64 {
                        let w = (if dy == 0 { 1.0 - ty } else { ty }) * (if dz == 0 { 1.0 - tz } else { tz });
                        if w > 0.0 {
                            ms.push((node_map[&[sc, by + dy * sc, bz + dz * sc]], w));
                        }
                    }
                }
                hang.push((ni as u32, ms));
            }
        }
        let fine = System::new(3, cells, vec![k_l0, k_l1], Vec::new(), node_idx.len(), &hang, &[], sc, true);
        let (coarse, _, t) = coarsen(&fine, &node_idx);
        // Intermediate coarsening to level-0 lattice produces 2 x 2 x 1 = 4 coarse cells (not 1),
        // preserving both level-0 (`Same`) and 8-octant (`Oct8`) reference matrices with zero cut cells.
        assert_eq!(coarse.cells.len(), 4);
        assert!(coarse.cells.iter().all(|c| c.cut == u32::MAX), "uniform coarse cells should use k_ref");
        assert_eq!(coarse.k_ref.len(), 2, "expected one Same and one Oct8 coarse k_ref");
        let (nc, nf) = (coarse.ndofs, fine.ndofs);
        let xc: Vec<f64> = (0..nc).map(|i| (i as f64 * 0.27).sin()).collect();
        let yc: Vec<f64> = (0..nc).map(|i| (i as f64 * 0.61).cos()).collect();
        let mut kxc = vec![0.0; nc];
        coarse.apply(&xc, &mut kxc);
        let lhs = dot(&yc, &kxc);
        let (mut pxc, mut pyc) = (vec![0.0; nf], vec![0.0; nf]);
        t.prolong_add_many(3, [&xc], &mut [&mut pxc]);
        t.prolong_add_many(3, [&yc], &mut [&mut pyc]);
        let mut kpx = vec![0.0; nf];
        fine.apply(&pxc, &mut kpx);
        let rhs = dot(&pyc, &kpx);
        assert!((lhs - rhs).abs() <= 1e-12 * rhs.abs().max(1.0), "mixed level-0 Galerkin mismatch: lhs={lhs:e} rhs={rhs:e}");
    }
}
