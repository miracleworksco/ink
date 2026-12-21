//! Block Gauss-Seidel on the cut cells the Chebyshev-Jacobi smoother cannot smooth.
//!
//! A cell holding a sliver of material (a countersink's rim, a hole's edge on a held face) has motions of
//! almost no energy against its own diagonal: its corners move about a nearly rigid sliver. Chebyshev damps
//! only what lies above `lam / 30` of D^-1 K, and the trilinear coarse grid cannot represent such a local
//! motion, so CG removes them one at a time (an optical carriage on 0.4 mm cells: 293 iterations, for 34 on
//! 0.5 mm). Each such cell's 24 dofs are solved exactly against the assembled matrix: an energy projection,
//! which never lengthens the error. Patches sweep in colours whose patches read no dof another writes
//! (deterministic, in parallel), forward after pre-smoothing and backward before post-smoothing, so the
//! V-cycle stays symmetric. What PCG converges to, and when it stops, are unchanged. A block whose factor
//! rounding cannot resolve (a pivot under `PIVOT_FLOOR` of its diagonal) is left to the smoother: its
//! inverse would be rounding, and could make the preconditioner indefinite.

use crate::system::System;
use rayon::prelude::*;

const N: usize = 24;
const PACKED: usize = N * (N + 1) / 2;
/// Patches in a colour past which a sweep runs in parallel.
const PAR_PATCHES: usize = 64;
/// A factor's pivot, relative to its own diagonal entry, under which the block is taken as unresolved.
/// The optical carriage's sliver blocks keep theirs above 8e-6; two dofs alike to an ulp give 4e-16.
const PIVOT_FLOOR: f64 = 1e-10;
/// Patches per dof at most: their factors then take no more than about 12 values a dof (a few vectors').
const DOFS_PER_PATCH: usize = 24;
/// Cells a pass of `build` reads before it checks the cap.
const BUILD_CHUNK: usize = 1 << 14;

struct Patch {
    rows: [u32; 8],
    nodes: [u32; 8],
    /// sqrt of the inverse diagonal of each dof: the factor is of D^-1/2 K_bb D^-1/2.
    scale: [f64; N],
    /// Its Cholesky factor, lower, packed by rows.
    chol: [f64; PACKED],
}

pub(crate) struct Patches {
    patches: Vec<Patch>,
    colors: Vec<Vec<u32>>,
}

/// `K_bb` scaled by `scale` on both sides, symmetrised, from the assembled exterior rows of the cell's nodes.
fn scaled_block(sys: &System, rows: &[u32; 8], nodes: &[u32; 8], scale: &[f64; N]) -> [[f64; N]; N] {
    let mut k = [[0.0; N]; N];
    for a in 0..8 {
        let (cols, vals) = sys.exterior_row(rows[a] as usize);
        for b in 0..8 {
            if let Ok(e) = cols.binary_search(&nodes[b]) {
                let blk = &vals[e * 9..e * 9 + 9];
                for r in 0..3 {
                    for c in 0..3 {
                        k[a * 3 + r][b * 3 + c] = blk[c * 3 + r];
                    }
                }
            }
        }
    }
    if !sys.shift.is_empty() {
        for a in 0..8 {
            for d in 0..3 {
                k[a * 3 + d][a * 3 + d] += sys.shift[nodes[a] as usize * 3 + d];
            }
        }
    }
    if let Some(across) = &sys.across {
        for i in 0..N {
            let (cols, vals) = across.row(nodes[i / 3] as usize * 3 + i % 3);
            for (&c, &v) in cols.iter().zip(vals) {
                if let Some(b) = nodes.iter().position(|&n| n == c / 3) {
                    k[i][b * 3 + c as usize % 3] += v;
                }
            }
        }
    }
    for i in 0..N {
        for j in 0..i {
            let m = 0.5 * (k[i][j] + k[j][i]) * scale[i] * scale[j];
            (k[i][j], k[j][i]) = (m, m);
        }
        k[i][i] *= scale[i] * scale[i];
    }
    k
}

/// Packed lower Cholesky factor of `k - shift I`, or None where a pivot is not over `floor` times its
/// diagonal entry (0: not positive definite), or where the diagonally-scaled inverse trace
/// `tr(D^{1/2} (k - shift I)^{-1} D^{1/2})` exceeds `1 / floor` (catching nested weak pivots).
fn cholesky(k: &[[f64; N]; N], shift: f64, floor: f64) -> Option<[f64; PACKED]> {
    let mut l = [0.0; PACKED];
    let at = |i: usize, j: usize| i * (i + 1) / 2 + j;
    for i in 0..N {
        for j in 0..=i {
            let mut s = k[i][j] - if i == j { shift } else { 0.0 };
            for p in 0..j {
                s -= l[at(i, p)] * l[at(j, p)];
            }
            if i == j {
                if !(s > floor * (k[i][i] - shift)) || !(s > 0.0) || !s.is_finite() {
                    return None;
                }
                l[at(i, i)] = s.sqrt();
            } else {
                l[at(i, j)] = s / l[at(j, j)];
            }
        }
    }
    if floor > 0.0 {
        let mut inv_norm2 = 0.0;
        let max_inv_norm2 = 1.0 / floor;
        for col in 0..N {
            let d_col = k[col][col] - shift;
            let mut y = [0.0; N];
            y[col] = 1.0;
            for i in col..N {
                let mut s = y[i];
                for p in col..i {
                    s -= l[at(i, p)] * y[p];
                }
                let v = s / l[at(i, i)];
                y[i] = v;
                inv_norm2 += d_col * v * v;
            }
            if !(inv_norm2 <= max_inv_norm2) || !inv_norm2.is_finite() {
                return None;
            }
        }
    }
    Some(l)
}

fn solve(l: &[f64; PACKED], y: &mut [f64; N]) {
    let at = |i: usize, j: usize| i * (i + 1) / 2 + j;
    for i in 0..N {
        let mut s = y[i];
        for p in 0..i {
            s -= l[at(i, p)] * y[p];
        }
        y[i] = s / l[at(i, i)];
    }
    for i in (0..N).rev() {
        let mut s = y[i];
        for p in i + 1..N {
            s -= l[at(p, i)] * y[p];
        }
        y[i] = s / l[at(i, i)];
    }
}

impl Patches {
    /// The cut cells whose scaled block has an eigenvalue under `tau` (Chebyshev's floor), at most one
    /// per `DOFS_PER_PATCH` dofs (the first, in cell order), skipping cells that touch any low-rank term
    /// (since `scaled_block` and `sweep` read the sparse assembled matrix alone).
    pub(crate) fn build(sys: &System, inv: &[f64], tau: f64) -> Option<Patches> {
        if sys.ndof != 3 || !sys.has_fast_op() {
            return None;
        }
        let lowrank_touched = (!sys.lowrank.is_empty()).then(|| sys.lowrank.touched_nodes(sys.ndofs / 3, 3));
        if lowrank_touched.as_ref().is_some_and(|t| t.iter().all(|&b| b)) {
            return None;
        }
        let patch = |c: &crate::cells::SimCell| -> Option<Patch> {
            if c.cut == u32::MAX || c.level > 0 || sys.hangs(c) {
                return None;
            }
            if let Some(touched) = &lowrank_touched
                && c.nodes.iter().any(|&n| touched[n as usize])
            {
                return None;
            }
            let mut rows = [0u32; 8];
            for a in 0..8 {
                rows[a] = sys.exterior_row_of(c.nodes[a])? as u32;
            }
            let scale: [f64; N] = std::array::from_fn(|i| inv[c.nodes[i / 3] as usize * 3 + i % 3].sqrt());
            if scale.iter().any(|s| !(*s > 0.0) || !s.is_finite()) {
                return None;
            }
            let k = scaled_block(sys, &rows, &c.nodes, &scale);
            if cholesky(&k, tau, 0.0).is_some() {
                return None;
            }
            Some(Patch { rows, nodes: c.nodes, scale, chol: cholesky(&k, 0.0, PIVOT_FLOOR)? })
        };
        let cap = sys.ndofs / DOFS_PER_PATCH;
        let mut patches: Vec<Patch> = Vec::new();
        for cells in sys.cells.chunks(BUILD_CHUNK) {
            if patches.len() >= cap {
                break;
            }
            patches.par_extend(cells.par_iter().with_min_len(256).filter_map(patch));
        }
        patches.truncate(cap);
        if patches.is_empty() {
            return None;
        }
        let colors = color(sys, &patches);
        Some(Patches { patches, colors })
    }

    /// One sweep of `x += K_bb^-1 (b - K x)_b` over the patches, colour by colour, forward or backward.
    pub(crate) fn sweep<const M: usize>(&self, sys: &System, b: [&[f64]; M], x: &mut [&mut [f64]; M], forward: bool) {
        self.sweep_from(sys, b, x, forward, PAR_PATCHES);
    }

    /// `sweep`, a colour in parallel from `par_from` patches. Each colour's steps are found from `x` as it
    /// stood, then added in patch order: with no patch reading a dof another of its colour writes (`color`),
    /// that is each patch's own step in turn; with any other system, it is still race-free and the same
    /// whatever the threads.
    pub(crate) fn sweep_from<const M: usize>(&self, sys: &System, b: [&[f64]; M], x: &mut [&mut [f64]; M], forward: bool, par_from: usize) {
        for v in 0..M {
            assert!(b[v].len() == sys.ndofs && x[v].len() == sys.ndofs, "a patch sweep's vectors are its system's");
        }
        let mut steps: Vec<[[f64; N]; M]> = Vec::new();
        let mut run = |color: &Vec<u32>| {
            {
                let xs: [&[f64]; M] = std::array::from_fn(|v| &*x[v]);
                let step = |&pi: &u32| -> [[f64; N]; M] {
                    let p = &self.patches[pi as usize];
                    std::array::from_fn(|v| {
                        let xv = xs[v];
                        let mut y = [0.0; N];
                        for a in 0..8 {
                            let (cols, vals) = sys.exterior_row(p.rows[a] as usize);
                            let mut acc = [0.0; 3];
                            for (e, &m) in cols.iter().enumerate() {
                                let blk = &vals[e * 9..e * 9 + 9];
                                let u = &xv[m as usize * 3..m as usize * 3 + 3];
                                for r in 0..3 {
                                    acc[r] += blk[r] * u[0] + blk[3 + r] * u[1] + blk[6 + r] * u[2];
                                }
                            }
                            let n = p.nodes[a] as usize * 3;
                            for d in 0..3 {
                                if !sys.shift.is_empty() {
                                    acc[d] += sys.shift[n + d] * xv[n + d];
                                }
                                if let Some(across) = &sys.across {
                                    let (cols, vals) = across.row(n + d);
                                    acc[d] += cols.iter().zip(vals).map(|(&c, &v)| v * xv[c as usize]).sum::<f64>();
                                }
                                y[a * 3 + d] = (b[v][n + d] - acc[d]) * p.scale[a * 3 + d];
                            }
                        }
                        solve(&p.chol, &mut y);
                        std::array::from_fn(|i| y[i] * p.scale[i])
                    })
                };
                steps.clear();
                if color.len() >= par_from {
                    color.par_iter().with_min_len(par_from.clamp(1, 16)).map(step).collect_into_vec(&mut steps);
                } else {
                    steps.extend(color.iter().map(step));
                }
            }
            for (&pi, step) in color.iter().zip(&steps) {
                let p = &self.patches[pi as usize];
                for v in 0..M {
                    for a in 0..8 {
                        for d in 0..3 {
                            x[v][p.nodes[a] as usize * 3 + d] += step[v][a * 3 + d];
                        }
                    }
                }
            }
        };
        if forward {
            self.colors.iter().for_each(&mut run);
        } else {
            self.colors.iter().rev().for_each(&mut run);
        }
    }

    /// Each colour's patches' nodes.
    #[cfg(test)]
    pub(crate) fn colours(&self) -> Vec<Vec<[u32; 8]>> {
        self.colors.iter().map(|c| c.iter().map(|&p| self.patches[p as usize].nodes).collect()).collect()
    }
}

/// Greedy colours, in patch order: two patches share one only where neither writes a node the other's rows read.
fn color(sys: &System, patches: &[Patch]) -> Vec<Vec<u32>> {
    let nodes = sys.ndofs / 3;
    // The nodes a patch's rows read: its exterior rows' columns and its dofs' couplings across.
    let reads = |p: &Patch| -> Vec<u32> {
        let mut r: Vec<u32> = p.rows.iter().flat_map(|&r| sys.exterior_row(r as usize).0.iter().copied()).collect();
        if let Some(across) = &sys.across {
            for &n in &p.nodes {
                for d in 0..3 {
                    r.extend(across.row(n as usize * 3 + d).0.iter().map(|c| c / 3));
                }
            }
        }
        r.sort_unstable();
        r.dedup();
        r
    };
    let (mut owners, mut readers): (Vec<Vec<u32>>, Vec<Vec<u32>>) = (vec![Vec::new(); nodes], vec![Vec::new(); nodes]);
    let mut colour_of: Vec<u32> = Vec::with_capacity(patches.len());
    let mut colors: Vec<Vec<u32>> = Vec::new();
    let mut taken: Vec<bool> = Vec::new();
    for (pi, p) in patches.iter().enumerate() {
        taken.iter_mut().for_each(|t| *t = false);
        let mut mark = |q: u32| taken[colour_of[q as usize] as usize] = true;
        let read = reads(p);
        for &m in &read {
            owners[m as usize].iter().copied().for_each(&mut mark);
        }
        for &n in &p.nodes {
            readers[n as usize].iter().copied().for_each(&mut mark);
        }
        let k = taken.iter().position(|t| !t).unwrap_or_else(|| {
            taken.push(false);
            colors.push(Vec::new());
            colors.len() - 1
        });
        colour_of.push(k as u32);
        colors[k].push(pi as u32);
        for &n in &p.nodes {
            owners[n as usize].push(pi as u32);
        }
        for &m in &read {
            readers[m as usize].push(pi as u32);
        }
    }
    colors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_cholesky_solves_its_matrix() {
        // A diagonally dominant symmetric matrix and a known solution.
        let mut k = [[0.0; N]; N];
        for i in 0..N {
            for j in 0..N {
                k[i][j] = if i == j { 30.0 + i as f64 } else { 1.0 / (1.0 + (i + j) as f64) };
            }
        }
        let want: [f64; N] = std::array::from_fn(|i| (i as f64 * 0.37).sin());
        let mut y: [f64; N] = std::array::from_fn(|i| (0..N).map(|j| k[i][j] * want[j]).sum());
        solve(&cholesky(&k, 0.0, PIVOT_FLOOR).unwrap(), &mut y);
        for i in 0..N {
            assert!((y[i] - want[i]).abs() < 1e-13, "{i}: {} for {}", y[i], want[i]);
        }
        // Its eigenvalues lie within 4 of its diagonal's (Gershgorin): shifted by 20 it stays positive definite, by 60 not.
        assert!(cholesky(&k, 20.0, 0.0).is_some());
        assert!(cholesky(&k, 60.0, 0.0).is_none());
    }

    #[test]
    fn a_block_rounding_cannot_resolve_is_refused() {
        // Two dofs alike to an ulp: positive definite in floats, its pivot 4e-16 of its diagonal. Its inverse
        // would be rounding: r = (1, -1, 0..) met -1.44e16 (r^T z) through two sweeps and Chebyshev.
        let mut k = [[0.0; N]; N];
        for i in 0..N {
            k[i][i] = 5.0;
        }
        (k[0][1], k[1][0]) = (5.0_f64.next_down(), 5.0_f64.next_down());
        assert!(cholesky(&k, 0.0, 0.0).is_some());
        assert!(cholesky(&k, 0.0, PIVOT_FLOOR).is_none());
        // A sliver's block: as near singular as a carriage's (an eigenvalue 1e-6 of its diagonal), resolved.
        (k[0][1], k[1][0]) = (5.0 * (1.0 - 1e-6), 5.0 * (1.0 - 1e-6));
        let l = cholesky(&k, 0.0, PIVOT_FLOOR).expect("a resolved block");
        let mut z = [0.0; N];
        (z[0], z[1]) = (1.0, -1.0);
        let r = z;
        solve(&l, &mut z);
        let rz: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
        assert!(rz > 0.0 && ((rz - 2.0 / (5.0 * 1e-6)) / rz).abs() < 1e-6, "{rz}");
        // Three-spring chain with stiffnesses 1 : 1e-8 : 1e-15: each individual pivot exceeds
        // PIVOT_FLOOR (1.0, ~1e-8, ~2e-7), yet the inverse blows up to ~5e14. The trace bound
        // catches both the raw and diagonally-scaled blocks.
        let (c, g) = (1e-8, 1e-15);
        let mut chain = [[0.0; N]; N];
        for i in 0..N {
            chain[i][i] = 1.0;
        }
        chain[0][0] = 1.0 + g;
        chain[0][1] = -1.0;
        chain[1][0] = -1.0;
        chain[1][1] = 1.0 + g + c;
        chain[1][2] = -c;
        chain[2][1] = -c;
        chain[2][2] = c;
        assert!(cholesky(&chain, 0.0, 0.0).is_some());
        assert!(cholesky(&chain, 0.0, PIVOT_FLOOR).is_none());
        let inv_sqrt: [f64; N] = std::array::from_fn(|i| 1.0 / chain[i][i].sqrt());
        let mut scaled = [[0.0; N]; N];
        for i in 0..N {
            for j in 0..N {
                scaled[i][j] = chain[i][j] * inv_sqrt[i] * inv_sqrt[j];
            }
        }
        assert!(cholesky(&scaled, 0.0, 0.0).is_some());
        assert!(cholesky(&scaled, 0.0, PIVOT_FLOOR).is_none());
    }
}
