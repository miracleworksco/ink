use crate::buckle::HeldGeometry;
use crate::cells::{ALPHA, MIN_FRACTION, SimCell, place, void_stiffness};
use crate::element::{element_basis, full_moments, laminate_matrix, shape_n, uncondensed};
use crate::numerics::max_nonfinite;
use crate::system::{DofMatrix, System};
use crate::{Physics, RegionSel};
use ink_core::V3;
use ink_core::interval::add_dir;
use rayon::prelude::*;

use super::SolveError;
use super::held::{HeldCells, Lent};
use super::holds::Holds;
use super::settle::Cells;
use super::study::Study;

pub(super) struct Mesh {
    pub(super) final_idx: Vec<[i64; 3]>,
    pub(super) final_pos: Vec<V3>,
    pub(super) nn: usize,
    /// u32::MAX: dropped.
    pub(super) final_of: Vec<u32>,
    pub(super) classified_of: Vec<usize>,
    /// u32::MAX: dropped.
    pub(super) remap: Vec<u32>,
    /// First final cell at each grid cell (u32::MAX: none).
    pub(super) cell_at: Vec<u32>,
    pub(super) hang: Vec<(u32, Vec<(u32, f64)>)>,
    pub(super) clamp_cells: Vec<(usize, usize)>,
    pub(super) cross_cells: Vec<(usize, usize)>,
    pub(super) held_geometry: Vec<Option<Box<HeldGeometry>>>,
    /// Nodes inside held material, read as the held value, not the free field's extension past the
    /// region's edge (a region held at 100 C read 101.4 C there).
    pub(super) held_nodes: Vec<(u32, usize, [f64; 3])>,
    pub(super) n_full: usize,
    pub(super) n_cut: usize,
    pub(super) volume: f64,
}

pub(super) struct Model<'a> {
    pub(super) st: &'a Study<'a>,
    pub(super) cells: &'a Cells,
    pub(super) holds: &'a Holds,
    pub(super) lent: &'a [Lent],
    pub(super) mesh: &'a Mesh,
}

impl Model<'_> {
    pub(super) fn lent_scale(&self, sys: &System, l: &Lent) -> f64 {
        lent_scale(&self.mesh.final_of, sys, l)
    }

    pub(super) fn across_of(&self, sys: &System) -> Option<DofMatrix> {
        across_of(self.st, self.cells, self.lent, &self.mesh.final_of, &self.mesh.remap, self.mesh.nn, sys)
    }
}

pub(super) fn assemble(
    st: &Study,
    settled: &Cells,
    holds: &Holds,
    held: &mut HeldCells,
    keep: &[bool],
    build_stiffness: bool,
) -> Result<(System, Vec<f64>, Vec<f64>, Mesh), SolveError> {
    let Study { s, ctx, ndof, ne, h, lo, total_cells, ref grid, ref distributing, .. } = *st;
    let Cells { ref classified, depth, ref cell_nodes, ref node_idx, ref hang, .. } = *settled;
    let clamps = &holds.clamps;
    let HeldCells { ref mut lent, ref mut free_matrix, ref mut free_material, .. } = *held;
    let mut held_geometry: Vec<Option<Box<HeldGeometry>>> = Vec::new();
    let mut classified_of: Vec<usize> = Vec::new();
    let basis = element_basis(s.physics);
    let with_nu = |nu: f64| match s.physics {
        Physics::Elastic { .. } => Physics::Elastic { nu },
        p => p,
    };
    let mut mats: Vec<(f64, u8)> = classified.iter().filter(|c| c.moments.is_none() && c.lam.is_none()).map(|c| (c.nu, c.level)).collect();
    let by = |a: &(f64, u8), b: &(f64, u8)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
    mats.sort_by(by);
    mats.dedup();
    let fm = full_moments();
    let half = |level: u8| 0.5 * h / (1u64 << level) as f64;
    let k_ref: Vec<Vec<f64>> = if build_stiffness {
        st.budget.assembly(s, node_idx.len(), mats.len())?;
        mats.iter().map(|&(nu, level)| super::halt().map(|()| basis.matrix(with_nu(nu), &fm, half(level)))).collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };
    let mat_of = |nu: f64, level: u8| mats.binary_search_by(|m| by(m, &(nu, level))).ok();
    let mut clamp_of: Vec<Vec<usize>> = vec![Vec::new(); classified.len()];
    for (k, cl) in clamps.iter().enumerate() {
        clamp_of[cl.cell].push(k);
    }
    let mut remap = vec![u32::MAX; node_idx.len()];
    let mut final_idx: Vec<[i64; 3]> = Vec::new();
    let mut cells = Vec::new();
    let mut cut_jobs = Vec::new();
    let mut cell_at = vec![u32::MAX; total_cells as usize];
    let mut f = Vec::new();
    let mut f_abs = Vec::new();
    let mut clamp_cells: Vec<(usize, usize)> = Vec::new();
    let (mut n_full, mut n_cut, mut volume) = (0, 0, 0.0);
    let mut final_of = vec![u32::MAX; classified.len()];
    for (ci, c) in classified.iter().enumerate() {
        if ci % 1024 == 0 {
            super::halt()?;
        }
        if !keep[ci] {
            continue;
        }
        final_of[ci] = cells.len() as u32;
        let mut nodes = [0u32; 8];
        for k in 0..8 {
            let old = cell_nodes[ci][k] as usize;
            if remap[old] == u32::MAX {
                remap[old] = final_idx.len() as u32;
                final_idx.push(node_idx[old]);
                f.extend(std::iter::repeat_n(0.0, ndof));
                f_abs.extend(std::iter::repeat_n(0.0, ndof));
            }
            nodes[k] = remap[old];
        }
        let size = place(grid, c).1;
        let explicit = c.moments.is_some() || c.lam.is_some() || !clamp_of[ci].is_empty() || free_matrix.contains_key(&ci);
        let cut = if !explicit {
            n_full += 1;
            u32::MAX
        } else {
            if c.moments.is_some() {
                n_cut += 1;
            } else {
                n_full += 1;
            }
            for &k in &clamp_of[ci] {
                let cl = &clamps[k];
                clamp_cells.push((cells.len(), k));
                if distributing[cl.fix] {
                    continue;
                }
                for (i, (&g, &ga)) in cl.t.gu.iter().zip(&cl.t.gu_abs).enumerate() {
                    let dof = nodes[i / ndof] as usize * ndof + i % ndof;
                    f[dof] += g;
                    f_abs[dof] = add_dir(f_abs[dof], ga, true);
                }
            }
            let cut_idx = cut_jobs.len() as u32;
            cut_jobs.push((ci, free_matrix.remove(&ci)));
            cut_idx
        };
        volume += c.frac * size * size * size;
        if cell_at[st.lin(c.idx)] == u32::MAX {
            cell_at[st.lin(c.idx)] = cells.len() as u32;
        }
        held_geometry.push(free_material.remove(&ci));
        classified_of.push(ci);
        let mat = mat_of(c.nu, c.level).unwrap_or(0);
        // Slivers included as in the stiffness: buckling's geometric stiffness is built from these
        // (without them a column's factor read high by the slivers' share).
        let material: Option<Box<[f64; 27]>> = c.moments.map(|m| Box::new(m.map(|v| v / c.coef)));
        cells.push(SimCell {
            idx: c.idx,
            nodes,
            frac: c.frac,
            coef: c.coef,
            cut,
            tape: c.tape.clone(),
            mult: 1.0,
            nu: c.nu,
            mat: mat as u32,
            material,
            mask: c.mask,
            level: c.level,
            sub: c.sub,
            lam: c.lam.clone(),
        });
    }
    super::halt()?;
    let stride = ne * ne;
    let k_cut: Vec<f64> = if build_stiffness {
        st.budget.assembly(s, final_idx.len(), mats.len() + cut_jobs.len())?;
        let mut flat = vec![0.0; cut_jobs.len() * stride];
        flat.par_chunks_mut(stride).zip(cut_jobs.into_par_iter()).try_for_each(|(dst, (ci, free_mat))| {
            super::halt()?;
            let c = &classified[ci];
            let mut ke = if let Some(kf) = free_mat {
                std::sync::Arc::unwrap_or_clone(kf)
            } else {
                match &c.moments {
                    _ if c.lam.is_some() => {
                        let lam = c.lam.as_deref().expect("a laminate");
                        let m = c.moments.map_or_else(full_moments, |m| m.map(|v| v / c.coef));
                        let mut ke = laminate_matrix(lam, s.physics, &m, half(c.level));
                        if c.moments.is_some() {
                            for (a, b) in ke.iter_mut().zip(laminate_matrix(lam, s.physics, &fm, half(c.level))) {
                                *a += ALPHA * b;
                            }
                        }
                        ke
                    }
                    Some(m) => {
                        let mut ke = if c.frac < MIN_FRACTION && ndof == 3 {
                            uncondensed(&basis.extended(c.nu, m).expect("an elastic basis").0, half(c.level))
                        } else {
                            basis.matrix(with_nu(c.nu), m, half(c.level))
                        };
                        let full = match mat_of(c.nu, c.level) {
                            Some(k) => std::borrow::Cow::Borrowed(&k_ref[k]),
                            None => std::borrow::Cow::Owned(basis.matrix(with_nu(c.nu), &fm, half(c.level))),
                        };
                        let void = void_stiffness(c.frac) * c.coef;
                        for (a, b) in ke.iter_mut().zip(full.iter()) {
                            *a += void * b;
                        }
                        ke
                    }
                    None => k_ref[mat_of(c.nu, c.level).expect("a full cell's nu")].iter().map(|v| v * c.coef).collect(),
                }
            };
            for &k in &clamp_of[ci] {
                let cl = &clamps[k];
                if distributing[cl.fix] {
                    continue;
                }
                ke.iter_mut().zip(&cl.t.kh).for_each(|(k, v)| *k += v);
            }
            dst.copy_from_slice(&ke);
            Ok::<_, SolveError>(())
        })?;
        flat
    } else {
        Vec::new()
    };
    let nn = final_idx.len();
    let mut hang: Vec<(u32, Vec<(u32, f64)>)> =
        hang.iter().filter(|h| remap[h.0 as usize] != u32::MAX).map(|(n, m)| (remap[*n as usize], m.iter().map(|&(m, w)| (remap[m as usize], w)).collect())).collect();
    hang.sort_unstable_by_key(|h| h.0);
    // Cells the grid's colours do not hold apart: a grid cell (whose nodes the colours take for its own)
    // hanging at all, or a cell hanging on a node past its grid cell (a taken sliver's corner on its
    // taker's, and what hangs on that).
    let side = 1i64 << depth;
    let past = |c: &SimCell, m: u32| c.level == 0 || (0..3).any(|a| !(c.idx[a] * side..=c.idx[a] * side + side).contains(&final_idx[m as usize][a]));
    let hung = |n: u32| hang.binary_search_by_key(&n, |h| h.0).ok().map(|i| &hang[i].1);
    let loose: Vec<u32> =
        (0..cells.len() as u32).filter(|&i| cells[i as usize].nodes.iter().any(|&n| hung(n).is_some_and(|m| m.iter().any(|&(m, _)| past(&cells[i as usize], m))))).collect();
    super::halt()?;
    let mut sys = System::new(ndof, cells, k_ref, k_cut, nn, &hang, &loose, 1 << depth, build_stiffness);
    lent.retain(|l| final_of[l.from] != u32::MAX && final_of[l.to] != u32::MAX);
    let lent = &*lent;
    if build_stiffness {
        sys.across = across_of(st, settled, lent, &final_of, &remap, nn, &sys);
    }
    // Held-value work at unit scale: a redesign refuses moved fixes, so it is never rescaled.
    for l in lent.iter().filter(|l| l.t.v != [0.0; 3]) {
        let pf = l.pf(ndof, ne);
        for col in 0..ne {
            let to = masters(&sys, sys.cells[final_of[l.to] as usize].nodes[col / ndof]);
            for a in 0..ndof {
                for &(q, wq) in &to {
                    let dof = q as usize * ndof + col % ndof;
                    let term = l.w * pf[a * ne + col] * l.t.v[a] * wq;
                    f[dof] -= term;
                    let t_abs = ink_core::interval::mul_dir(
                        ink_core::interval::mul_dir(ink_core::interval::mul_dir(l.w.abs(), pf[a * ne + col].abs(), true), l.t.v[a].abs(), true),
                        wq.abs(),
                        true,
                    );
                    let ta = max_nonfinite(t_abs, term.abs());
                    f_abs[dof] = add_dir(f_abs[dof], ta, true);
                }
            }
        }
    }
    super::halt()?;
    let step = h / (1i64 << depth) as f64;
    let lattice_pos = |i: [i64; 3]| -> V3 { std::array::from_fn(|a| lo[a] + step * i[a] as f64) };
    let final_pos: Vec<V3> = final_idx.par_iter().map(|&g| lattice_pos(g)).collect();
    let held_nodes: Vec<(u32, usize, [f64; 3])> = if build_stiffness {
        let mut on: Vec<(u32, usize)> = clamp_cells
            .iter()
            .filter(|&&(_, k)| clamps[k].hn.iter().flatten().any(|v| *v > 0.0))
            .flat_map(|&(cell, k)| sys.cells[cell].nodes.map(|n| (n, clamps[k].fix)))
            .collect();
        on.sort_unstable();
        on.dedup();
        let pts: Vec<V3> = on.iter().map(|x| final_pos[x.0 as usize]).collect();
        let inside = crate::eval::eval_points_par(&s.shape, ctx, &pts);
        let mut out = Vec::new();
        for (fi, fx) in s.fixes.iter().enumerate() {
            let RegionSel::Field(t) = &fx.region else { continue };
            // A node on the part's face can read outside it by rounding (one read 0.10074 for a held 0.1).
            let mine: Vec<usize> = (0..on.len()).filter(|&i| on[i].1 == fi && inside[i] <= 1e-9 * h).collect();
            let at: Vec<V3> = mine.iter().map(|&i| pts[i]).collect();
            let within = crate::eval::eval_points_par(t, ctx, &at);
            let values = st.values_at(fx, &at);
            out.extend(mine.iter().zip(within).zip(values).filter(|((_, r), _)| *r < -1e-9 * h).map(|((&i, _), v)| (on[i].0, fi, v)));
        }
        out.sort_unstable_by_key(|x| x.0);
        out
    } else {
        Vec::new()
    };
    let cross_cells: Vec<(usize, usize)> = holds.cross.iter().enumerate().filter(|(_, cr)| final_of[cr.cell] != u32::MAX).map(|(k, cr)| (final_of[cr.cell] as usize, k)).collect();
    let mesh = Mesh { final_idx, final_pos, nn, final_of, classified_of, remap, cell_at, hang, clamp_cells, cross_cells, held_geometry, held_nodes, n_full, n_cut, volume };
    Ok((sys, f, f_abs, mesh))
}

fn lent_scale(final_of: &[u32], sys: &System, l: &Lent) -> f64 {
    (sys.cells[final_of[l.from] as usize].mult * sys.cells[final_of[l.to] as usize].mult).sqrt()
}

fn masters(sys: &System, n: u32) -> Vec<(u32, f64)> {
    match sys.hang_of.get(n as usize) {
        Some(&h) if h != u32::MAX => sys.hang[h as usize].clone(),
        _ => vec![(n, 1.0)],
    }
}

/// Lent tractions -w N_i (P t), symmetrised, scaled by the geometric mean of the two cells' redesign
/// multipliers so the term stays bounded between them.
fn across_of(st: &Study, cells: &Cells, lent: &[Lent], final_of: &[u32], remap: &[u32], nn: usize, sys: &System) -> Option<DofMatrix> {
    if lent.is_empty() {
        return None;
    }
    let Study { ndof, ne, .. } = *st;
    let cell_nodes = &cells.cell_nodes;
    let mut order: Vec<usize> = (0..lent.len()).collect();
    order.sort_unstable_by_key(|&i| (lent[i].from, lent[i].to, i));
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    while start < order.len() {
        let key = (lent[order[start]].from, lent[order[start]].to);
        let mut end = start + 1;
        while end < order.len() && (lent[order[end]].from, lent[order[end]].to) == key {
            end += 1;
        }
        groups.push((start, end));
        start = end;
    }
    let mut blocks = vec![0.0; groups.len() * ne * ne];
    blocks.par_chunks_mut(ne * ne).zip(&groups).for_each(|(blk, &(a, b))| {
        let scale = lent_scale(final_of, sys, &lent[order[a]]);
        for l in order[a..b].iter().map(|&i| &lent[i]) {
            let sw = -scale * l.w;
            let ns: [f64; 8] = std::array::from_fn(|i| sw * shape_n(i, l.t.xi));
            let pf = l.pf(ndof, ne);
            for col in 0..ne {
                for ax in 0..ndof {
                    let pf = pf[ax * ne + col];
                    if pf == 0.0 {
                        continue;
                    }
                    for i in 0..8 {
                        blk[(i * ndof + ax) * ne + col] += ns[i] * pf;
                    }
                }
            }
        }
    });
    // The entries group `g` adds in the rows `band`.
    let entries = |g: usize, band: &std::ops::Range<u32>, out: &mut Vec<(u32, u32, f64)>| {
        let first = &lent[order[groups[g].0]];
        let blk = &blocks[g * ne * ne..(g + 1) * ne * ne];
        let (mut s_p, mut s_q) = ([(0u32, 1.0)], [(0u32, 1.0)]);
        for i in 0..8 {
            let mp = sys.node_masters(remap[cell_nodes[first.from][i] as usize], &mut s_p);
            for ax in 0..ndof {
                for col in 0..ne {
                    let v = blk[(i * ndof + ax) * ne + col];
                    if v == 0.0 {
                        continue;
                    }
                    let mq = sys.node_masters(remap[cell_nodes[first.to][col / ndof] as usize], &mut s_q);
                    let d = (col % ndof) as u32;
                    for &(p, wp) in mp {
                        let r = p * ndof as u32 + ax as u32;
                        for &(q, wq) in mq {
                            let c = q * ndof as u32 + d;
                            let val = v * wp * wq;
                            out.extend([(r, c, val), (c, r, val)].into_iter().filter(|e| band.contains(&e.0)));
                        }
                    }
                }
            }
        }
    };
    // A band of rows at a time, by the groups that reach it: all their entries at once, before the many that
    // fall on one another are summed, took several times what is left of them.
    let rows = (nn * ndof) as u32;
    let bands = rows.div_ceil(BAND_ROWS) as usize;
    let mut reach: Vec<Vec<u32>> = vec![Vec::new(); bands];
    for (g, &(a, _)) in groups.iter().enumerate() {
        let l = &lent[order[a]];
        let mut single = [(0u32, 1.0)];
        for n in cell_nodes[l.from].iter().chain(&cell_nodes[l.to]) {
            for &(m, _) in sys.node_masters(remap[*n as usize], &mut single) {
                for band in (m * ndof as u32) / BAND_ROWS..=(m * ndof as u32 + ndof as u32 - 1) / BAND_ROWS {
                    let to = &mut reach[band as usize];
                    if to.last() != Some(&(g as u32)) {
                        to.push(g as u32);
                    }
                }
            }
        }
    }
    let banded: Vec<Vec<(u32, u32, f64)>> = reach
        .into_par_iter()
        .enumerate()
        .map(|(band, of)| {
            let at = band as u32 * BAND_ROWS..(band as u32 + 1) * BAND_ROWS;
            let mut out = Vec::new();
            of.iter().for_each(|&g| entries(g as usize, &at, &mut out));
            // In the groups' order where one entry has several terms (the sort is stable), so summed alike.
            out.sort_by_key(|e| (e.0, e.1));
            out.dedup_by(|e, kept| {
                let same = (e.0, e.1) == (kept.0, kept.1);
                if same {
                    kept.2 += e.2;
                }
                same
            });
            out.shrink_to_fit();
            out
        })
        .collect();
    Some(DofMatrix::from_bands(rows as usize, banded))
}

/// Rows of the lent tractions' matrix made at a time.
const BAND_ROWS: u32 = 3 * 1024;
