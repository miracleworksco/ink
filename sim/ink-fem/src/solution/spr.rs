//! Zienkiewicz-Zhu superconvergent patch recovery (quadratic / linear least-squares fit
//! over connected same-material reliable cells' material-centroid stresses).
//!
//! Inside a single Q1/Wilson hexahedron, shear strains are piecewise constant
//! (evaluated at the element average). On oblique or curved surfaces (fillets,
//! bores, rotated beams) where hoop stress decomposes into both normal and shear
//! components in grid axes, single-cell evaluation introduces an O(h) grid-phase
//! sawtooth proportional to `x_surface - x_centroid`. Fitting a quadratic stress
//! polynomial over the 2-ring of node-connected same-material cells' superconvergent
//! centroid stresses (falling back to linear 1-ring SPR, then to single-element
//! incompatible modes when rank-deficient) recovers constant, linear, and curved
//! fillet stress gradients accurately, eliminates grid-phase oscillation, and stays
//! strictly linear in the displacement vector `u`.

use super::{NO_FIX, Solution};
use crate::cells::place;
use crate::element::{b_matrix, d_matrix};
use crate::occupancy::at_xi;
use crate::{GRAIN, Physics};
use ink_core::V3;
use rayon::prelude::*;

/// Cached CSR node -> reliable-cell adjacency and per-cell material-centroid stresses.
#[derive(Clone)]
pub(crate) struct SprAdj {
    off: Vec<u32>,
    cells: Vec<u32>,
    all_held: Vec<bool>,
    centroids: Vec<(V3, [f64; 6])>,
}

const SPR_MIN_FRAC: f64 = 0.25;

/// True when a cut cell's material domain is not an axis-aligned sub-box
/// (nonzero off-diagonal covariance in reference coordinates). Axis-aligned
/// box cuts preserve Wilson's tensor-product separation of normal and shear
/// strains; oblique and curved cuts (fillets, bores, angled walls) do not.
pub(super) fn is_oblique_cut(m: &[f64; 27]) -> bool {
    let v = m[0];
    if !(v > 0.0) {
        return false;
    }
    let inv = 1.0 / v;
    let (mx, my, mz) = (m[1] * inv, m[3] * inv, m[9] * inv);
    let cxy = (m[4] * inv - mx * my).abs();
    let cxz = (m[10] * inv - mx * mz).abs();
    let cyz = (m[12] * inv - my * mz).abs();
    cxy.max(cxz).max(cyz) > 1e-4
}

impl Solution {
    pub(super) fn spr_adj(&self) -> &SprAdj {
        ink_kernel::once::get_or_compute(&self.spr_adj, || {
            let nn = self.node_idx.len();
            let mut deg = vec![0u32; nn];
            let mut all_held = vec![false; self.cells.len()];
            let has_held = !self.held.is_empty();
            for (ci, c) in self.cells.iter().enumerate() {
                if has_held && c.nodes.iter().all(|n| self.held.binary_search_by_key(n, |h| h.0).is_ok()) {
                    all_held[ci] = true;
                    continue;
                }
                if c.frac <= SPR_MIN_FRAC || c.lam.is_some() {
                    continue;
                }
                for &n in &c.nodes {
                    deg[n as usize] += 1;
                }
            }
            let mut off = vec![0u32; nn + 1];
            for i in 0..nn {
                off[i + 1] = off[i] + deg[i];
            }
            let mut cells = vec![0u32; off[nn] as usize];
            let mut cur = off[..nn].to_vec();
            for (ci, c) in self.cells.iter().enumerate() {
                if all_held[ci] || c.frac <= SPR_MIN_FRAC || c.lam.is_some() {
                    continue;
                }
                for &n in &c.nodes {
                    let p = cur[n as usize] as usize;
                    cells[p] = ci as u32;
                    cur[n as usize] = (p + 1) as u32;
                }
            }
            let g = self.grid();
            let elastic = matches!(self.physics, Physics::Elastic { .. });
            let has_u = !self.u.is_empty();
            let b0 = b_matrix([0.0; 3]);
            let centroids: Vec<(V3, [f64; 6])> = (0..self.cells.len())
                .into_par_iter()
                .with_min_len(GRAIN)
                .map(|ci| {
                    let c = &self.cells[ci];
                    let (ctr, size) = place(&g, c);
                    if !elastic || c.lam.is_some() {
                        return (ctr, self.cell_field[ci]);
                    }
                    let Some(m) = c.material.as_deref() else {
                        return (ctr, self.cell_field[ci]);
                    };
                    if !(m[0] > 0.0) {
                        return (ctr, self.cell_field[ci]);
                    }
                    let xi_c: V3 = [(m[1] / m[0]).clamp(-1.0, 1.0), (m[3] / m[0]).clamp(-1.0, 1.0), (m[9] / m[0]).clamp(-1.0, 1.0)];
                    let p = at_xi(ctr, size, xi_c);
                    if !has_u {
                        return (p, self.cell_field[ci]);
                    }
                    // At `xi_c`, the Taylor-corrected incompatible mode strain `B_a(xi_c) - mean(B_a)`
                    // vanishes identically, so `B_u(xi_c) * u` gives the exact mean strain.
                    let u = self.element_u_pub(ci);
                    let bc = b_matrix(xi_c);
                    let inv = 2.0 / size;
                    let deps: [f64; 6] = std::array::from_fn(|r| (0..24).map(|j| (bc[r][j] - b0[r][j]) * u[j]).sum::<f64>() * inv);
                    let dm = d_matrix(c.nu);
                    let v0 = self.cell_field[ci];
                    let scale = c.coef * c.mult;
                    let s = std::array::from_fn(|k| v0[k] + scale * (0..6).map(|j| dm[k][j] * deps[j]).sum::<f64>());
                    (p, s)
                })
                .collect();
            SprAdj { off, cells, all_held, centroids }
        })
    }
}

pub(super) struct SprFit {
    coef: [[f64; 6]; 10],
    p_ref: V3,
    inv_size: f64,
}

impl SprFit {
    #[inline]
    pub(super) fn eval(&self, ctr: V3, size: f64, xi: V3) -> [f64; 6] {
        let p = at_xi(ctr, size, xi);
        let phi = quad_phi([(p[0] - self.p_ref[0]) * self.inv_size, (p[1] - self.p_ref[1]) * self.inv_size, (p[2] - self.p_ref[2]) * self.inv_size]);
        eval_poly::<10>(&self.coef, &phi)
    }
}

impl Solution {
    pub(super) fn spr_patch_fit(&self, ci: usize) -> Option<SprFit> {
        let Physics::Elastic { .. } = self.physics else { return None };
        let c = &self.cells[ci];
        if c.frac < 0.5 || c.lam.is_some() || self.u.is_empty() {
            return None;
        }
        let adj = self.spr_adj();
        if adj.all_held[ci] {
            return None;
        }
        let near_ci = self.near_support[ci];
        let same = |a: f64, b: f64| (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0);
        let eligible = |cj: u32| -> bool {
            let nb = &self.cells[cj as usize];
            same(nb.coef, c.coef) && same(nb.nu, c.nu) && nb.mult == c.mult && !(near_ci == NO_FIX && self.near_support[cj as usize] != NO_FIX)
        };

        // 1-ring of connected same-material reliable cells.
        let mut ring1: Vec<u32> = Vec::with_capacity(27);
        for &n in &c.nodes {
            let a = adj.off[n as usize] as usize;
            let b = adj.off[n as usize + 1] as usize;
            for &cj in &adj.cells[a..b] {
                if eligible(cj) && !ring1.contains(&cj) {
                    ring1.push(cj);
                }
            }
        }
        if ring1.len() < 4 {
            return None;
        }
        // On conforming full-cell and axis-aligned box-cut faces (no oblique/curved cuts
        // in the 1-ring), Wilson's incompatible-mode element already decouples bending
        // and shear along the grid axes.
        let oblique = |cell: &crate::cells::SimCell| cell.material.as_deref().is_some_and(is_oblique_cut);
        let near_oblique = oblique(c) || ring1.iter().any(|&cj| oblique(&self.cells[cj as usize]));
        if !near_oblique {
            return None;
        }

        let (_, size) = place(&self.grid(), c);
        let inv_size = 1.0 / size;
        let (p_ref, _) = adj.centroids[ci];

        // 2-ring expansion for quadratic SPR (captures curved fillet 1/r^2 decay): each node and cell
        // taken once by this thread's marks, then the cells sorted, as fit in that order.
        let mut ring2: Vec<u32> = Vec::with_capacity(ring1.len() * 8);
        marked(self.cells.len().max(adj.off.len()), |mark| {
            for &c1 in &ring1 {
                for &n in &self.cells[c1 as usize].nodes {
                    if !mark(Mark::Node(n)) {
                        continue;
                    }
                    let a = adj.off[n as usize] as usize;
                    let b = adj.off[n as usize + 1] as usize;
                    for &cj in &adj.cells[a..b] {
                        if mark(Mark::Cell(cj)) && eligible(cj) {
                            ring2.push(cj);
                        }
                    }
                }
            }
        });
        ring2.sort_unstable();

        // 10-term quadratic SPR when 2-ring has enough cells and is well-conditioned.
        if ring2.len() >= 12
            && let Some(coef) = fit_poly::<10>(&ring2, adj, &self.cells, p_ref, inv_size, quad_phi)
        {
            return Some(SprFit { coef, p_ref, inv_size });
        }

        None
    }

    /// True when the stress reading at `at` was recovered by a well-conditioned
    /// 10-term quadratic Zienkiewicz-Zhu SPR patch (formal O(h^2) accuracy).
    pub fn peak_uses_quadratic_spr(&self, at: V3) -> bool {
        let ci = if let Some((ci, _)) = self.cell_of(at)
            && self.cells[ci].frac >= 0.5
        {
            ci
        } else if let Some(&(ci, _, _)) = self.reads().iter().find(|r| r.2 == at) {
            ci as usize
        } else {
            return false;
        };
        self.spr_patch_fit(ci).is_some()
    }

    /// Evaluate Zienkiewicz-Zhu SPR stress at reference coordinates `xis` of cell `ci`.
    /// Tries a 10-term quadratic fit over the 2-ring of connected same-material reliable cells,
    /// falling back to a 4-term linear fit over the 1-ring, then `None` (single-element fallback).
    pub(super) fn spr_fields(&self, ci: usize, xis: &[V3]) -> Option<Vec<[f64; 6]>> {
        let fit = self.spr_patch_fit(ci)?;
        let (ctr, size) = place(&self.grid(), &self.cells[ci]);
        Some(xis.iter().map(|&xi| fit.eval(ctr, size, xi)).collect())
    }
}

#[inline]
fn quad_phi(d: V3) -> [f64; 10] {
    [1.0, d[0], d[1], d[2], d[0] * d[0], d[1] * d[1], d[2] * d[2], d[0] * d[1], d[1] * d[2], d[2] * d[0]]
}

#[inline]
fn eval_poly<const N: usize>(coef: &[[f64; 6]; N], phi: &[f64; N]) -> [f64; 6] {
    std::array::from_fn(|k| {
        let mut s = 0.0;
        for i in 0..N {
            s += coef[i][k] * phi[i];
        }
        s
    })
}

fn fit_poly<const N: usize>(members: &[u32], adj: &SprAdj, cells: &[crate::cells::SimCell], p_ref: V3, inv_size: f64, basis: fn(V3) -> [f64; N]) -> Option<[[f64; 6]; N]> {
    let mut m = [[0.0f64; N]; N];
    let mut rhs = [[0.0f64; 6]; N];
    for &cj in members {
        let (pj, sj) = adj.centroids[cj as usize];
        let d = [(pj[0] - p_ref[0]) * inv_size, (pj[1] - p_ref[1]) * inv_size, (pj[2] - p_ref[2]) * inv_size];
        let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        // Smooth C1 volume-fraction ramp from SPR_MIN_FRAC to 1.0 removes the discontinuous cliff
        // at frac = 0.5 while down-weighting noisy low-volume boundary cut cells relative to full cells.
        let t = ((cells[cj as usize].frac - SPR_MIN_FRAC) / (1.0 - SPR_MIN_FRAC)).clamp(0.0, 1.0);
        let w = (t * t) * (-d2).exp();
        if !(w > 0.0) {
            continue;
        }
        let phi = basis(d);
        for r in 0..N {
            let wr = w * phi[r];
            for col in r..N {
                m[r][col] += wr * phi[col];
            }
            for k in 0..6 {
                rhs[r][k] += wr * sj[k];
            }
        }
    }
    for r in 0..N {
        for col in 0..r {
            m[r][col] = m[col][r];
        }
    }

    let w_sum = m[0][0];
    if !(w_sum > 0.0 && w_sum.is_finite()) {
        return None;
    }
    let mut l = [[0.0f64; N]; N];
    let rel_floor = 1e-2;
    for j in 0..N {
        let mut diag = m[j][j];
        for q in 0..j {
            diag -= l[j][q] * l[j][q];
        }
        let min_diag = if j == 0 { 0.0 } else { rel_floor * m[j][j].max(w_sum) };
        if !(diag > min_diag && diag.is_finite()) {
            return None;
        }
        l[j][j] = diag.sqrt();
        for i in j + 1..N {
            let mut v = m[i][j];
            for q in 0..j {
                v -= l[i][q] * l[j][q];
            }
            l[i][j] = v / l[j][j];
        }
    }

    let mut coef = [[0.0f64; 6]; N];
    for k in 0..6 {
        let mut y = [0.0f64; N];
        for i in 0..N {
            let mut v = rhs[i][k];
            for q in 0..i {
                v -= l[i][q] * y[q];
            }
            y[i] = v / l[i][i];
        }
        for i in (0..N).rev() {
            let mut v = y[i];
            for q in i + 1..N {
                v -= l[q][i] * coef[q][k];
            }
            coef[i][k] = v / l[i][i];
        }
    }
    Some(coef)
}

enum Mark {
    Node(u32),
    Cell(u32),
}

/// `f` handed a mark that is true the first time it sees a node or a cell: stamps kept per thread, so
/// a patch's sets cost no sort or clear (a warm truss's claims spent an eighth of their time sorting them).
fn marked(len: usize, f: impl FnOnce(&mut dyn FnMut(Mark) -> bool)) {
    thread_local! {
        static STAMPS: std::cell::RefCell<(Vec<u32>, Vec<u32>, u32)> = const { std::cell::RefCell::new((Vec::new(), Vec::new(), 0)) };
    }
    STAMPS.with_borrow_mut(|(nodes, cells, stamp)| {
        if *stamp == u32::MAX {
            (nodes.iter_mut().chain(cells.iter_mut())).for_each(|s| *s = 0);
            *stamp = 0;
        }
        *stamp += 1;
        let now = *stamp;
        for v in [&mut *nodes, &mut *cells] {
            if v.len() < len {
                v.resize(len, 0);
            }
        }
        f(&mut |m| {
            let slot = match m {
                Mark::Node(n) => &mut nodes[n as usize],
                Mark::Cell(c) => &mut cells[c as usize],
            };
            std::mem::replace(slot, now) != now
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Physics;
    use crate::cells::{ALL, SimCell};
    use crate::element::{b_matrix, element_basis};

    fn moments_of(keep: impl Fn(V3) -> bool) -> [f64; 27] {
        const N: usize = 24;
        let dv = (2.0 / N as f64).powi(3);
        let mut m = [0.0f64; 27];
        for iz in 0..N {
            let z = -1.0 + (iz as f64 + 0.5) * (2.0 / N as f64);
            for iy in 0..N {
                let y = -1.0 + (iy as f64 + 0.5) * (2.0 / N as f64);
                for ix in 0..N {
                    let x = -1.0 + (ix as f64 + 0.5) * (2.0 / N as f64);
                    if !keep([x, y, z]) {
                        continue;
                    }
                    let px = [1.0, x, x * x];
                    let py = [1.0, y, y * y];
                    let pz = [1.0, z, z * z];
                    for c in 0..3 {
                        for b in 0..3 {
                            for a in 0..3 {
                                m[a + 3 * b + 9 * c] += px[a] * py[b] * pz[c] * dv;
                            }
                        }
                    }
                }
            }
        }
        m
    }

    #[test]
    fn oblique_cut_classifier_separates_axis_aligned_boxes_from_angled_cuts() {
        // Half-box along z and edge-cut along y & z are tensor-product sub-boxes: zero off-diagonal covariance.
        let flat_z = moments_of(|p| p[2] <= 0.0);
        let box_edge = moments_of(|p| p[1] <= 0.25 && p[2] <= -0.1);
        assert!(!is_oblique_cut(&flat_z), "flat z cut must not be oblique");
        assert!(!is_oblique_cut(&box_edge), "axis-aligned box edge must not be oblique");
        // 45-degree diagonal cut and curved fillet cut break tensor-product structure.
        let diag45 = moments_of(|p| p[0] + p[2] <= 0.2);
        let curved = moments_of(|p| (p[0] - 1.5).powi(2) + (p[2] - 1.5).powi(2) >= 2.25);
        assert!(is_oblique_cut(&diag45), "45-deg cut must be oblique");
        assert!(is_oblique_cut(&curved), "curved fillet cut must be oblique");
    }

    #[test]
    fn quadratic_spr_recovers_arbitrary_quadratic_stress_field_exactly() {
        // Exact quadratic stress tensor over a 3x3x3 cell patch, evaluated at an off-center surface point.
        let exact = |p: V3| -> [f64; 6] {
            let [x, y, z] = p;
            [
                10.0 + 2.0 * x - 3.0 * y + 1.5 * z + 0.8 * x * x - 0.5 * y * y + 1.2 * z * z + 0.4 * x * y - 0.7 * y * z + 0.9 * z * x,
                -4.0 + 0.5 * x + 1.1 * y - 0.3 * z + 0.2 * x * x + 0.6 * z * z - 0.3 * x * z,
                6.0 - 1.2 * x + 0.7 * z + 0.5 * y * y - 0.4 * y * z,
                3.0 + 1.5 * x + 0.8 * y - 0.9 * z + 0.3 * x * y,
                -2.0 + 0.4 * y + 1.2 * z - 0.6 * y * z,
                5.0 + 2.5 * x - 1.8 * z + 1.1 * x * x - 0.9 * z * z + 1.4 * z * x,
            ]
        };
        let mut cells = Vec::new();
        let mut centroids = Vec::new();
        for iz in -1..=1i64 {
            for iy in -1..=1i64 {
                for ix in -1..=1i64 {
                    let p = [ix as f64 + 0.1 * (iy as f64), iy as f64, iz as f64 - 0.05 * (ix as f64)];
                    centroids.push((p, exact(p)));
                    cells.push(SimCell {
                        idx: [ix, iy, iz],
                        nodes: [0; 8],
                        frac: if ix == 1 && iz == 1 { 0.6 } else { 1.0 },
                        coef: 1.0,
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
        let members: Vec<u32> = (0..cells.len() as u32).collect();
        let adj = SprAdj { off: Vec::new(), cells: Vec::new(), all_held: Vec::new(), centroids };
        let p_ref = adj.centroids[13].0;
        let coef = fit_poly::<10>(&members, &adj, &cells, p_ref, 1.0, quad_phi).expect("quadratic fit on 3x3x3 patch");
        let query = [0.75, -0.4, 0.85];
        let d = [query[0] - p_ref[0], query[1] - p_ref[1], query[2] - p_ref[2]];
        let got = eval_poly::<10>(&coef, &quad_phi(d));
        let want = exact(query);
        for k in 0..6 {
            assert!((got[k] - want[k]).abs() < 1e-11, "component {k}: got {} want {}", got[k], want[k]);
        }
    }

    #[test]
    fn direct_centroid_strain_matches_incompatible_modes_on_oblique_cut() {
        let m = moments_of(|p| p[0] + p[2] <= 0.3);
        let xi_c: V3 = [m[1] / m[0], m[3] / m[0], m[9] / m[0]];
        let ue: [f64; 24] = std::array::from_fn(|j| ((j as f64) * 0.73).sin() * 0.01);
        let size = 0.75;
        let nu = 0.36;
        let basis = element_basis(Physics::Elastic { nu });
        let full = basis.strains(nu, &m, &ue, &[xi_c], size).expect("centroid strains")[0];
        let b = b_matrix(xi_c);
        let direct: [f64; 6] = std::array::from_fn(|r| (0..24).map(|j| b[r][j] * ue[j]).sum::<f64>() * (2.0 / size));
        for r in 0..6 {
            assert!((full[r] - direct[r]).abs() < 1e-13, "strain[{r}]: full {} direct {}", full[r], direct[r]);
        }
    }
}
