//! Numbering cells' nodes, and the pieces their sample masks split into.

use super::{ALL, K, Placed, in_cell, lattice, window};
use crate::gaps::parted;
use crate::occupancy::Classified;
use ink_core::hash::FxMap;
use ink_core::{V3, grid};
use ink_kernel::mesh::find;
use rayon::prelude::*;
use std::collections::HashMap;

pub(crate) const MAX_DEPTH: u8 = 3;

pub(crate) struct Numbering {
    pub(crate) cell_nodes: Vec<[u32; 8]>,
    pub(crate) node_idx: Vec<[i64; 3]>,
    pub(crate) hang: Vec<(u32, Vec<(u32, f64)>)>,
    /// Each hanging node's masters on the one coarser cell it lies on (`hang` resolves them on
    /// through the cells those hang on), by node.
    pub(crate) hung_on: Vec<(u32, Vec<u32>)>,
}

/// The cells' nodes, shared where their material touches (and no gap parts it: `gaps::parted`). `taken` pairs a sliver too thin to hold
/// its own nodes with the whole cell beside it that took it: the corners no other cell holds hang
/// on the taker's field carried on, so the sliver meets every cell it touches with their own field
/// (carried on over it whole, it met none of them and their nodes lay out of balance). `alone`:
/// the slivers meet their takers alone, joining no other cell (where one joins what the kept cells
/// hold apart, the study says so and solves it untied).
pub(crate) fn number(cells: &[Classified], dims: [i64; 3], depth: u8, taken: &[(usize, usize)], alone: bool) -> Numbering {
    number_with_barriers(cells, dims, depth, taken, alone, None)
}

/// Optional per-cell barrier predicate: `(has_barrier, blocked(ci, cj))`.
/// Cells with `has_barrier[ci]` receive per-cell slots, as cut cells do; no nodes are shared (or
/// hung) across pairs `(ci, cj)` where `blocked(ci, cj)` returns true.
pub(crate) fn number_with_barriers(
    cells: &[Classified],
    dims: [i64; 3],
    depth: u8,
    taken: &[(usize, usize)],
    alone: bool,
    barriers: Option<(&[bool], &(dyn Fn(usize, usize) -> bool + Sync))>,
) -> Numbering {
    let s = 1i64 << depth;
    let k = K as i64;
    let corner = |ci: usize, j: usize| -> [i64; 3] {
        let (lo, side) = lattice(&cells[ci], depth);
        std::array::from_fn(|a| lo[a] + ((j >> a) & 1) as i64 * side)
    };
    let mut child: FxMap<[i64; 3], (usize, usize)> = FxMap::default();
    for (i, c) in cells.iter().enumerate().filter(|(_, c)| c.level > 0) {
        child.entry(lattice(c, depth).0).and_modify(|r| r.1 = i + 1).or_insert((i, i + 1));
    }
    // Flat O(1) grid-cell index lookup when the bounding grid fits comfortably in memory.
    let dims_u = dims.map(|v| v as usize);
    let grid_ranges: Vec<(u32, u32)> = match dims_u[0].checked_mul(dims_u[1]).and_then(|v| v.checked_mul(dims_u[2])) {
        Some(n) if n <= 16_000_000 => {
            let mut gr = vec![(0u32, 0u32); n];
            let mut i = 0;
            while i < cells.len() {
                let idx = cells[i].idx;
                let start = i;
                i += 1;
                while i < cells.len() && cells[i].idx == idx {
                    i += 1;
                }
                if (0..3).all(|a| (0..dims[a]).contains(&idx[a])) {
                    gr[grid::index(idx.map(|v| v as usize), dims_u)] = (start as u32, i as u32);
                }
            }
            gr
        }
        _ => Vec::new(),
    };
    let cell_range = |g: [i64; 3]| -> std::ops::Range<usize> {
        if !grid_ranges.is_empty() {
            if (0..3).any(|a| !(0..dims[a]).contains(&g[a])) {
                return 0..0;
            }
            let (a, b) = grid_ranges[grid::index(g.map(|v| v as usize), dims_u)];
            a as usize..b as usize
        } else {
            in_cell(cells, dims, g)
        }
    };
    let nd = [dims[0] + 1, dims[1] + 1, dims[2] + 1];
    let nlin = |i: [i64; 3]| grid::index(i.map(|v| (v / s) as usize), nd.map(|v| v as usize));
    let mut nslots = (nd[0] * nd[1] * nd[2]) as usize;
    let mut cell_slots: Vec<[u32; 8]> = vec![[0; 8]; cells.len()];
    let mut off_grid: FxMap<[i64; 3], u32> = FxMap::default();
    let own_slots = |ci: usize| cells[ci].moments.is_some() || cells[ci].gap.is_some() || barriers.is_some_and(|(has, _)| has[ci]);
    let blocked = |ci: usize, cj: usize| parted(&cells[ci], &cells[cj]) || barriers.is_some_and(|(_, f)| f(ci, cj));
    for (ci, c) in cells.iter().enumerate() {
        if own_slots(ci) {
            let base = nslots as u32;
            nslots += 8;
            cell_slots[ci] = std::array::from_fn(|j| base + j as u32);
        } else if c.level > 0 {
            let (lo, side) = lattice(c, depth);
            for j in 0..8 {
                let p = [lo[0] + ((j & 1) as i64) * side, lo[1] + (((j >> 1) & 1) as i64) * side, lo[2] + (((j >> 2) & 1) as i64) * side];
                cell_slots[ci][j] = if (p[0] | p[1] | p[2]) & (s - 1) == 0 {
                    nlin(p) as u32
                } else {
                    *off_grid.entry(p).or_insert_with(|| {
                        let id = nslots as u32;
                        nslots += 1;
                        id
                    })
                };
            }
        } else {
            let lo = c.idx;
            for j in 0..8 {
                let p = [lo[0] + (j & 1) as i64, lo[1] + ((j >> 1) & 1) as i64, lo[2] + ((j >> 2) & 1) as i64];
                cell_slots[ci][j] = grid::index(p.map(|v| v as usize), nd.map(|v| v as usize)) as u32;
            }
        }
    }
    let slot = |ci: usize, j: usize| -> usize { cell_slots[ci][j] as usize };
    let mut parent: Vec<u32> = (0..nslots as u32).collect();
    let mut join = |a: usize, b: usize| {
        let (ra, rb) = (find(&mut parent, a as u32), find(&mut parent, b as u32));
        parent[ra as usize] = rb;
    };
    let mut is_taken = vec![false; cells.len()];
    taken.iter().for_each(|&(sl, _)| is_taken[sl] = true);
    let mut hanging: Vec<(usize, i64, Vec<(usize, f64)>)> = Vec::new();
    let offsets: [[i64; 3]; 26] = {
        let mut arr = [[0i64; 3]; 26];
        let mut idx = 0;
        for d in 0..27i64 {
            let o = [d % 3 - 1, (d / 3) % 3 - 1, d / 9 - 1];
            if o != [0, 0, 0] {
                arr[idx] = o;
                idx += 1;
            }
        }
        arr
    };
    let process_chunk = |range: std::ops::Range<usize>| -> (Vec<(u32, u32)>, Vec<(usize, i64, Vec<(usize, f64)>)>) {
        let mut joins = Vec::new();
        let mut hangs = Vec::new();
        for ci in range {
            let c = &cells[ci];
            let own = own_slots(ci);
            if c.level == 0 && !own || alone && is_taken[ci] {
                continue;
            }
            let (lo, side) = lattice(c, depth);
            for off in offsets {
                let nlo: [i64; 3] = [lo[0] + off[0] * side, lo[1] + off[1] * side, lo[2] + off[2] * side];
                let mut found = None;
                let mut up = side;
                while up < s {
                    let at: [i64; 3] = [nlo[0].div_euclid(up) * up, nlo[1].div_euclid(up) * up, nlo[2].div_euclid(up) * up];
                    if let Some(&(a, b)) = child.get(&at) {
                        if lattice(&cells[a], depth).1 >= up {
                            found = Some(a..b);
                        }
                        break;
                    }
                    up *= 2;
                }
                let others = match found {
                    Some(r) => r,
                    None if up < s => continue,
                    None => {
                        let grid_cell: [i64; 3] = [nlo[0].div_euclid(s), nlo[1].div_euclid(s), nlo[2].div_euclid(s)];
                        let r = cell_range(grid_cell);
                        if r.is_empty() || cells[r.start].level > 0 {
                            continue;
                        }
                        r
                    }
                };
                for cj in others.filter(|&cj| !(alone && is_taken[cj])) {
                    let o = &cells[cj];
                    let (olo, oside) = lattice(o, depth);
                    if oside == side {
                        if !own || own_slots(cj) && cj < ci || !touch(c.mask, o.mask, off) || blocked(ci, cj) {
                            continue;
                        }
                        for j in 0..8 {
                            let g = corner(ci, j);
                            let d: [i64; 3] = std::array::from_fn(|a| g[a] - olo[a]);
                            if d.iter().all(|&v| v == 0 || v == side) {
                                let j2 = (0..3).map(|a| ((d[a] / side) as usize) << a).sum();
                                joins.push((slot(ci, j) as u32, slot(cj, j2) as u32));
                            }
                        }
                        continue;
                    }
                    if !touch(c.mask, window(o.mask, olo, oside, nlo.map(|v| v * k), side), off) || blocked(ci, cj) {
                        continue;
                    }
                    for j in 0..8 {
                        let g = corner(ci, j);
                        if (0..3).any(|a| g[a] != nlo[a] && g[a] != nlo[a] + side) {
                            continue;
                        }
                        let rel: [i64; 3] = std::array::from_fn(|a| g[a] - olo[a]);
                        let mut free = [0usize; 3];
                        let mut nfree = 0usize;
                        for a in 0..3 {
                            if rel[a] != 0 && rel[a] != oside {
                                free[nfree] = a;
                                nfree += 1;
                            }
                        }
                        let at_corner = |b: [i64; 3]| (0..3).map(|a| (b[a] as usize) << a).sum::<usize>();
                        if nfree == 0 {
                            joins.push((slot(ci, j) as u32, slot(cj, at_corner(rel.map(|v| v / oside))) as u32));
                            continue;
                        }
                        let mut masters = Vec::with_capacity(1usize << nfree);
                        for m in 0..1usize << nfree {
                            let mut b = rel.map(|v| v / oside);
                            let mut w = 1.0;
                            for q in 0..nfree {
                                let a = free[q];
                                let t = rel[a] as f64 / oside as f64;
                                b[a] = (m >> q & 1) as i64;
                                w *= if b[a] == 1 { t } else { 1.0 - t };
                            }
                            masters.push((slot(cj, at_corner(b)), w));
                        }
                        hangs.push((slot(ci, j), oside, masters));
                    }
                }
            }
        }
        (joins, hangs)
    };
    const NUM_CHUNK: usize = 2048;
    let parts: Vec<_> = if cells.len() >= 4096 {
        (0..cells.len().div_ceil(NUM_CHUNK)).into_par_iter().map(|k| process_chunk(k * NUM_CHUNK..((k + 1) * NUM_CHUNK).min(cells.len()))).collect()
    } else {
        vec![process_chunk(0..cells.len())]
    };
    for (joins, hangs) in parts {
        for (a, b) in joins {
            join(a as usize, b as usize);
        }
        hanging.extend(hangs);
    }
    // A node joined from hangs on cells of two sizes hangs on the larger alone: re-find the largest
    // until nothing joins (one pass left a node hanging on itself and overflowed the stack).
    loop {
        for h in hanging.iter_mut() {
            h.0 = find(&mut parent, h.0 as u32) as usize;
        }
        hanging.sort_by_key(|h| (h.0, std::cmp::Reverse(h.1)));
        hanging.dedup_by(|b, a| a.0 == b.0 && a.1 > b.1);
        let mut joined = false;
        for at in hanging.chunk_by(|a, b| a.0 == b.0) {
            for h in &at[1..] {
                for (a, b) in at[0].2.iter().zip(&h.2) {
                    let (ra, rb) = (find(&mut parent, a.0 as u32), find(&mut parent, b.0 as u32));
                    parent[ra as usize] = rb;
                    joined |= ra != rb;
                }
            }
        }
        if !joined {
            break;
        }
    }
    if !taken.is_empty() {
        let mut held = vec![false; nslots];
        for ci in (0..cells.len()).filter(|&ci| !is_taken[ci]) {
            for j in 0..8 {
                held[find(&mut parent, slot(ci, j) as u32) as usize] = true;
            }
        }
        hanging.iter().for_each(|h| held[h.0] = true);
        // The coarser takers first: a corner slivers of two sizes share, hung on the finer's, would hang on nodes
        // that hang on the coarser's, that corner one of them.
        let mut coarse_first: Vec<(usize, usize)> = taken.to_vec();
        coarse_first.sort_by_key(|&(_, by)| std::cmp::Reverse(lattice(&cells[by], depth).1));
        for (sl, by) in coarse_first {
            let (lo, side) = lattice(&cells[by], depth);
            for j in 0..8 {
                let r = find(&mut parent, slot(sl, j) as u32) as usize;
                if std::mem::replace(&mut held[r], true) {
                    continue;
                }
                let g = corner(sl, j);
                let t: [f64; 3] = std::array::from_fn(|a| (g[a] - lo[a]) as f64 / side as f64);
                let masters = (0..8).map(|b| (slot(by, b), (0..3).map(|a| if b >> a & 1 == 1 { t[a] } else { 1.0 - t[a] }).product::<f64>())).filter(|m| m.1 != 0.0).collect();
                hanging.push((r, side, masters));
            }
        }
    }
    hanging.dedup_by_key(|h| h.0);
    let mut node_of = vec![u32::MAX; nslots];
    let mut node_idx: Vec<[i64; 3]> = Vec::new();
    let mut cell_nodes: Vec<[u32; 8]> = vec![[0; 8]; cells.len()];
    for ci in 0..cells.len() {
        for j in 0..8 {
            let r = find(&mut parent, slot(ci, j) as u32) as usize;
            if node_of[r] == u32::MAX {
                node_of[r] = node_idx.len() as u32;
                node_idx.push(corner(ci, j));
            }
            cell_nodes[ci][j] = node_of[r];
        }
    }
    let direct: HashMap<u32, Vec<(u32, f64)>> = hanging
        .into_iter()
        .map(|(r, _, masters)| {
            let n = node_of[find(&mut parent, r as u32) as usize];
            (n, masters.into_iter().map(|(m, w)| (node_of[find(&mut parent, m as u32) as usize], w)).collect())
        })
        .collect();
    // Terminates: a hanging node's masters lie on a coarser lattice than it, or are a taker's
    // corners, which are held, so hang (if at all) on a coarser lattice.
    fn free(n: u32, w: f64, direct: &HashMap<u32, Vec<(u32, f64)>>, out: &mut Vec<(u32, f64)>) {
        match direct.get(&n) {
            Some(m) => m.iter().for_each(|&(m, v)| free(m, w * v, direct, out)),
            None => out.push((n, w)),
        }
    }
    let mut hang: Vec<(u32, Vec<(u32, f64)>)> = direct
        .keys()
        .map(|&n| {
            let mut out = Vec::new();
            free(n, 1.0, &direct, &mut out);
            out.sort_unstable_by_key(|m| m.0);
            out.dedup_by(|b, a| {
                let same = a.0 == b.0;
                if same {
                    a.1 += b.1;
                }
                same
            });
            (n, out)
        })
        .collect();
    hang.sort_unstable_by_key(|h| h.0);
    let mut hung_on: Vec<(u32, Vec<u32>)> = direct.into_iter().map(|(n, m)| (n, m.into_iter().map(|m| m.0).collect())).collect();
    hung_on.sort_unstable_by_key(|h| h.0);
    Numbering { cell_nodes, node_idx, hang, hung_on }
}

pub(super) fn grow(mut m: u64) -> u64 {
    const NOT_HI: [u64; 3] = [0x7777_7777_7777_7777, 0x0FFF_0FFF_0FFF_0FFF, 0x0000_FFFF_FFFF_FFFF];
    const NOT_LO: [u64; 3] = [0xEEEE_EEEE_EEEE_EEEE, 0xFFF0_FFF0_FFF0_FFF0, 0xFFFF_FFFF_FFFF_0000];
    for (a, step) in [1u32, 4, 16].into_iter().enumerate() {
        m |= ((m & NOT_HI[a]) << step) | ((m & NOT_LO[a]) >> step);
    }
    m
}

pub(crate) fn pieces(material: u64) -> Vec<u64> {
    let (mut left, mut out) = (material, Vec::new());
    while left != 0 {
        let mut piece = left & left.wrapping_neg();
        loop {
            let g = grow(piece) & material;
            if g == piece {
                break;
            }
            piece = g;
        }
        out.push(piece);
        left &= !piece;
    }
    out
}

pub(crate) fn touch(a: u64, b: u64, off: [i64; 3]) -> bool {
    if a == 0 || b == 0 {
        return false;
    }
    if a == ALL && b == ALL {
        return true;
    }
    let mut m = a;
    m = match off[0] {
        1 => (m & 0x8888_8888_8888_8888) >> 3,
        -1 => (m & 0x1111_1111_1111_1111) << 3,
        _ => m | ((m & 0x7777_7777_7777_7777) << 1) | ((m & 0xEEEE_EEEE_EEEE_EEEE) >> 1),
    };
    m = match off[1] {
        1 => (m & 0xF000_F000_F000_F000) >> 12,
        -1 => (m & 0x000F_000F_000F_000F) << 12,
        _ => m | ((m & 0x0FFF_0FFF_0FFF_0FFF) << 4) | ((m & 0xFFF0_FFF0_FFF0_FFF0) >> 4),
    };
    m = match off[2] {
        1 => (m & 0xFFFF_0000_0000_0000) >> 48,
        -1 => (m & 0x0000_0000_0000_FFFF) << 48,
        _ => m | ((m & 0x0000_FFFF_FFFF_FFFF) << 16) | ((m & 0xFFFF_FFFF_FFFF_0000) >> 16),
    };
    (m & b) != 0
}

fn samples(mut mask: u64) -> impl Iterator<Item = [i64; 3]> {
    std::iter::from_fn(move || {
        (mask != 0).then(|| {
            let i = mask.trailing_zeros() as i64;
            mask &= mask - 1;
            sample_at(i)
        })
    })
}

pub(super) fn sample_at(i: i64) -> [i64; 3] {
    let k = K as i64;
    [i % k, (i / k) % k, i / (k * k)]
}

fn holds_in(mask: u64, r: [(i64, i64); 3]) -> bool {
    let k = K as i64;
    (r[2].0..=r[2].1).any(|z| (r[1].0..=r[1].1).any(|y| (r[0].0..=r[0].1).any(|x| mask >> (x + k * y + k * k * z) & 1 == 1)))
}

/// Whether two cells' material touches: samples of it side by side, and no gap between them.
pub(crate) fn touching(a: &impl Placed, b: &impl Placed) -> bool {
    let k = K as i64;
    let (alo, au) = lattice(a, MAX_DEPTH);
    let (blo, bu) = lattice(b, MAX_DEPTH);
    let (alo, blo) = (alo.map(|v| v * k), blo.map(|v| v * k));
    if (0..3).any(|x| alo[x] > blo[x] + k * bu || blo[x] > alo[x] + k * au) {
        return false;
    }
    if a.mask() == ALL && b.mask() == ALL {
        return !parted(a, b); // The closed cell boxes intersect and every sample is present.
    }
    let touch = samples(a.mask()).any(|p| {
        holds_in(
            b.mask(),
            std::array::from_fn(|x| {
                let s = alo[x] + p[x] * au - blo[x];
                ((s - 1).div_euclid(bu).max(0), (s + au).div_euclid(bu).min(k - 1))
            }),
        )
    });
    touch && !parted(a, b)
}

/// The pairs of whole cells, of any sizes, that meet by an edge or a corner alone and that no whole cells there join
/// face to face. Whether their material is one is the shape's to say: neither has a sample a surface crosses, by
/// which a cut cell's are asked.
pub(crate) fn meet_by_an_edge(cells: &[Classified], dims: [i64; 3]) -> Vec<(usize, usize)> {
    const NONE: u32 = u32::MAX;
    let n = 1i64 << MAX_DEPTH;
    let whole = |c: &Classified| c.moments.is_none();
    let in_grid = |g: [i64; 3]| (0..3).all(|a| (0..dims[a]).contains(&g[a])).then(|| grid::index(g.map(|v| v as usize), dims.map(|v| v as usize)));
    let mut of_grid = vec![NONE; dims.iter().product::<i64>() as usize];
    let mut children: FxMap<[i64; 3], usize> = FxMap::default();
    for (i, c) in cells.iter().enumerate().filter(|x| whole(x.1)) {
        if c.level > 0 {
            children.insert(lattice(c, MAX_DEPTH).0, i);
        } else if let Some(g) = in_grid(c.idx) {
            of_grid[g] = i as u32;
        }
    }
    // The whole cell over a unit of the finest lattice.
    let over = |u: [i64; 3]| -> Option<usize> {
        let i = of_grid[in_grid(u.map(|v| v.div_euclid(n)))?];
        if i != NONE {
            return Some(i as usize);
        }
        (1..=MAX_DEPTH).filter(|_| !children.is_empty()).find_map(|level| {
            let side = n >> level;
            children.get(&u.map(|v| v.div_euclid(side) * side)).copied().filter(|&i| cells[i].level == level)
        })
    };
    (0..cells.len())
        .into_par_iter()
        .filter(|&i| whole(&cells[i]))
        .flat_map_iter(|i| {
            let (lo, side) = lattice(&cells[i], MAX_DEPTH);
            let over = &over;
            (0..27i64).map(|d| [d % 3 - 1, d / 3 % 3 - 1, d / 9 - 1]).filter(|o| o.iter().filter(|v| **v != 0).count() > 1).filter_map(move |off| {
                // The unit in the corner of `i` nearest the other, and the one past it along each axis of `past`.
                let unit = |along: i64, past: usize| -> [i64; 3] {
                    std::array::from_fn(|a| {
                        lo[a]
                            + match (off[a], past >> a & 1 == 1) {
                                (0, _) => along,
                                (1, false) => side - 1,
                                (1, true) => side,
                                (_, false) => 0,
                                (_, true) => -1,
                            }
                    })
                };
                let all = (0..3).filter(|&a| off[a] != 0).fold(0usize, |m, a| m | 1 << a);
                let j = over(unit(0, all))?;
                let (olo, oside) = lattice(&cells[j], MAX_DEPTH);
                // (the finer of two asks, the first of two alike)
                if oside < side || oside == side && j < i || (0..3).any(|a| off[a] != 0 && olo[a] < lo[a] + side && lo[a] < olo[a] + oside) {
                    return None;
                }
                let joined = (0..if all.count_ones() == 2 { side } else { 1 }).any(|along| {
                    let held = |past: usize| over(unit(along, past)).is_some();
                    let one = |m: usize| (0..3).map(move |a| m & !(1 << a)).filter(move |&p| p != m);
                    if all.count_ones() == 2 { one(all).any(held) } else { one(all).any(|two| held(two) && one(two).any(held)) }
                });
                (!joined).then_some((i, j))
            })
        })
        .collect()
}

pub(crate) fn nearest_piece(masks: impl Iterator<Item = u64>, xi: V3) -> usize {
    let k = K as i64;
    let q: [i64; 3] = std::array::from_fn(|a| (((xi[a] + 1.0) * 0.5 * K as f64).floor() as i64).clamp(0, k - 1));
    let mut best = (0, i64::MAX);
    for (pi, bits) in masks.enumerate() {
        for p in samples(bits) {
            let d: i64 = (0..3).map(|a| (p[a] - q[a]).pow(2)).sum();
            if d < best.1 {
                best = (pi, d);
            }
        }
    }
    best.0
}

pub(crate) fn masked(mut w: Vec<f64>, mask: u64) -> Vec<f64> {
    if mask != ALL {
        for (i, v) in w.iter_mut().enumerate() {
            if mask >> i & 1 == 0 {
                *v = 0.0;
            }
        }
    }
    w
}
