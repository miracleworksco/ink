//! What is read off the solution: surface stress points, reactions, cell fields, supports, buckling, held values.

use crate::buckle::{BucklePrestress, buckle_with_prestress};
use crate::cells::{SimCell, place};
use crate::element::{b_matrix, d_matrix, laminate_mean, shape_dn};
use crate::multigrid::Multigrid;
use crate::numerics::dot;
use crate::occupancy::{at_xi, surface_cell};
use crate::report::{Footprint, Gather, Incomplete, SurfaceMeasure};
use crate::solution::NO_FIX;
use crate::system::System;
use crate::{Boundary, Held, Physics, RegionSel};
use ink_core::{V3, eval, v3};
use rayon::prelude::*;

use super::assemble::{Mesh, Model};
use super::freeing::{Freed, release_terms};
use super::held::Lent;
use super::holds::Surfaces;
use super::loads::{Loads, add_axis_moment};
use super::rigid::{Rigid, mechanisms};
use super::study::Study;
use super::{SolveError, flat_normal_hold, thin_normal_restraint};

/// Each facet's centroid, read in the cell holding it if at least half material, else in the one under it.
#[derive(Default)]
pub(super) struct SurfaceReads {
    pub(super) points: Vec<(u32, V3)>,
    /// The cell the point lies in, where a value (not a gradient) is read.
    pub(super) own: Vec<(u32, V3)>,
    pub(super) normals: Vec<V3>,
    pub(super) held: Vec<Option<(u8, [f64; 3])>>,
    pub(super) held_from: Vec<Option<(usize, V3)>>,
}

pub(super) fn surface_reads(model: &Model, sys: &System, surf: &Surfaces) -> SurfaceReads {
    let Model { st, holds, mesh, .. } = *model;
    let Study { s, ctx, ref grid, ref distributing, .. } = *st;
    type Held = Option<((u8, [f64; 3]), (usize, V3))>;
    let finest_level = sys.cells.iter().map(|c| c.level).max().unwrap_or(0);
    let active_field_fixes: Vec<(usize, &crate::tape::Tape, u8)> = holds
        .field
        .iter()
        .copied()
        .filter(|&fi| !distributing[fi] && s.fixes[fi].free.is_empty())
        .filter_map(|fi| {
            let fx = &s.fixes[fi];
            let RegionSel::Field(rt) = &fx.region else { return None };
            let mask = (0..3).fold(0u8, |m, d| if fx.dofs[d] { m | 1 << d } else { m });
            Some((fi, rt.as_ref(), mask))
        })
        .collect();
    let all_mask: u8 = if st.ndof == 3 { 0b111 } else { 0b1 };
    let mut out = SurfaceReads::default();
    let mut read = |facets: &[crate::surface::Facet]| {
        let pts: Vec<_> = facets
            .par_chunks(256)
            .flat_map_iter(|chunk| {
                let mut found: Vec<((u32, V3), (u32, V3), V3, V3)> = Vec::with_capacity(chunk.len());
                let free = |ci: usize| !mesh.held_geometry[ci].as_deref().is_some_and(|g| g.0[0] == 0.0);
                for fc in chunk {
                    // A cell under half full reads from the one under it, unless that one is all held (its field
                    // is the held value) and its own holds free material.
                    let read = |takes: &dyn Fn(usize) -> bool| surface_cell(&sys.cells, &|i| model.cells_at(&sys.cells, i), grid, finest_level, fc.at, fc.normal, takes);
                    let (under, own) = (read(&|ci| sys.cells[ci].frac >= 0.5), read(&|_| true));
                    let Some(stress) = (match (under, own) {
                        (Some(u), Some(o)) if u.0 != o.0 && !free(u.0) && free(o.0) => Some(o),
                        (u, _) => u,
                    }) else {
                        continue;
                    };
                    // A value, not a gradient, is read in the cell the point lies in: carried from the cell under
                    // it, that cell's slope misread a curving field (0.7 K high on a heated bar's end).
                    let own = own.unwrap_or(stress);
                    found.push(((stress.0 as u32, stress.1), (own.0 as u32, own.1), fc.normal, fc.at));
                }
                let mut held: Vec<Held> = vec![None; found.len()];
                if !found.is_empty() && !active_field_fixes.is_empty() {
                    let mut remaining: Vec<usize> = (0..found.len()).collect();
                    let mut pts_buf: Vec<V3> = Vec::with_capacity(found.len());
                    let mut vals_buf: Vec<f64> = Vec::with_capacity(found.len());
                    for &(fi, rt, mask) in &active_field_fixes {
                        if remaining.is_empty() {
                            break;
                        }
                        pts_buf.clear();
                        pts_buf.extend(remaining.iter().map(|&idx| found[idx].3));
                        eval::eval_points(rt, ctx, &pts_buf, &mut vals_buf);
                        let mut hit_idx = Vec::new();
                        let mut hit_pts = Vec::new();
                        let mut next_rem = Vec::new();
                        for (&idx, &v) in remaining.iter().zip(&vals_buf) {
                            if v <= 0.0 {
                                hit_idx.push(idx);
                                hit_pts.push(found[idx].3);
                            } else {
                                next_rem.push(idx);
                            }
                        }
                        if !hit_idx.is_empty() {
                            let fx = &s.fixes[fi];
                            let vals = st.values_at(fx, &hit_pts);
                            for (&idx, val) in hit_idx.iter().zip(vals) {
                                match &mut held[idx] {
                                    Some(((m, v), _)) => {
                                        for d in 0..st.ndof {
                                            if (mask >> d & 1 == 1) && (*m >> d & 1 == 0) {
                                                v[d] = val[d];
                                            }
                                        }
                                        *m |= mask;
                                        if *m != all_mask {
                                            next_rem.push(idx);
                                        }
                                    }
                                    None => {
                                        held[idx] = Some(((mask, val), (fi, found[idx].3)));
                                        if mask != all_mask {
                                            next_rem.push(idx);
                                        }
                                    }
                                }
                            }
                        }
                        remaining = next_rem;
                    }
                }
                found.into_iter().zip(held).map(|((stress, own, normal, _), h)| (stress, own, normal, h))
            })
            .collect();
        for (point, own, normal, held) in pts {
            out.points.push(point);
            out.own.push(own);
            out.normals.push(normal);
            out.held.push(held.map(|h| h.0));
            if s.transient.is_some() {
                out.held_from.push(held.map(|h| h.1));
            }
        }
    };
    if let Some(facets) = &surf.facets {
        for batch in facets.chunks(65536) {
            read(batch);
        }
    } else {
        crate::surface::visit_part_surface(&s.shape, Some(&st.local), ctx, grid, s.lo, s.hi, &surf.split, None, &mut read);
    }
    out.group_by_cell(sys.cells.len());
    out
}

impl SurfaceReads {
    /// Stable counting sort. Ties keep facet order, including the first of
    /// equal peaks. Reorder one column at a time instead of sorting and
    /// copying a second full set of point, normal and hold records.
    fn group_by_cell(&mut self, cells: usize) {
        let mut next = vec![0; cells + 1];
        for &(ci, _) in &self.points {
            next[ci as usize + 1] += 1;
        }
        for i in 0..cells {
            next[i + 1] += next[i];
        }
        let mut order = vec![0; self.points.len()];
        for (i, &(ci, _)) in self.points.iter().enumerate() {
            let slot = &mut next[ci as usize];
            order[*slot] = i;
            *slot += 1;
        }
        fn reorder<T: Copy>(values: &mut Vec<T>, order: &[usize]) {
            *values = order.iter().map(|&i| values[i]).collect();
        }
        reorder(&mut self.points, &order);
        reorder(&mut self.own, &order);
        reorder(&mut self.normals, &order);
        reorder(&mut self.held, &order);
        if !self.held_from.is_empty() {
            reorder(&mut self.held_from, &order);
        }
    }
}

#[test]
fn grouping_surface_reads_keeps_facet_order_and_transient_holds_together() {
    let mut reads = SurfaceReads::default();
    for (i, cell) in [3, 0, 3, 2, 0].into_iter().enumerate() {
        let p = [i as f64; 3];
        reads.points.push((cell, p));
        reads.own.push((i as u32, p));
        reads.normals.push(p);
        reads.held.push(Some((1, p)));
        reads.held_from.push(Some((i, p)));
    }
    reads.group_by_cell(4);
    for (k, (cell, i)) in [(0, 1), (0, 4), (2, 3), (3, 0), (3, 2)].into_iter().enumerate() {
        let p = [i as f64; 3];
        assert_eq!(reads.points[k], (cell, p));
        assert_eq!(reads.own[k], (i as u32, p));
        assert_eq!(reads.normals[k], p);
        assert_eq!(reads.held[k], Some((1, p)));
        assert_eq!(reads.held_from[k], Some((i, p)));
    }
}

pub(super) struct Reactions {
    pub(super) reactions: Vec<(String, [f64; 3])>,
    pub(super) reaction_moments: Vec<[f64; 3]>,
    pub(super) free_motions: Vec<(String, Vec<(String, f64)>)>,
    pub(super) free_motion_fixes: Vec<usize>,
    pub(super) amplitudes: Vec<Option<Vec<f64>>>,
}

// Reactions: uw^T u + ww w per hold (w = g + Phi q, q = C^+ (B^T u - Phi^T ww g) its free motions'
// amplitudes), each scaled as its cell's material, plus what loads its held material (`held_load`).
pub(super) fn reactions(model: &Model, sys: &System, u: &[f64], freed: &[Freed], loads: &Loads) -> Reactions {
    let Model { st, holds, lent, mesh, .. } = *model;
    let Study { s, ndof, ne, ref grid, ref distributing, .. } = *st;
    let clamps = &holds.clamps;
    let cross = &holds.cross;
    let Mesh { ref final_of, ref final_pos, ref clamp_cells, ref cross_cells, .. } = *mesh;
    let Loads { ref held_load, ref held_moment, .. } = *loads;
    let mut reactions: Vec<(String, [f64; 3])> = s.fixes.iter().zip(held_load).map(|(f, w)| (f.name.clone(), w.map(|v| -v))).collect();
    let mut reaction_moments: Vec<[f64; 3]> = held_moment.iter().map(|m| m.map(|v| -v)).collect();
    let mut amplitudes: Vec<Option<Vec<f64>>> = vec![None; s.fixes.len()];
    for fr in freed.iter() {
        let k = fr.b.len();
        let btu: Vec<f64> = fr.b.iter().zip(&fr.moved).map(|(b, m)| dot(b, u) - m).collect();
        let q: Vec<f64> = (0..k).map(|i| (0..k).map(|j| fr.cpinv[i * k + j] * btu[j]).sum()).collect();
        for &(fi, off, len) in &fr.fixes {
            amplitudes[fi] = Some(q[off..off + len].to_vec());
        }
    }
    let mut free_motions = Vec::new();
    let mut free_motion_fixes = Vec::new();
    for (fi, q) in amplitudes.iter().enumerate() {
        if let Some(q) = q {
            let fx = &s.fixes[fi];
            free_motions.push((fx.name.clone(), fx.free.iter().map(|m| m.describe()).zip(q.iter().copied()).collect::<Vec<_>>()));
            free_motion_fixes.push(fi);
        }
    }
    for fr in freed.iter() {
        let fi = fr.fixes[0].0;
        for (g, v) in fr.mean.iter().flat_map(|m| &m.held) {
            let c = v - dot(g, u);
            for (j, g) in g.iter().enumerate() {
                let force = c * g;
                reactions[fi].1[j % ndof] += force;
                add_axis_moment(ndof, &mut reaction_moments[fi], final_pos[j / ndof], j % ndof, force);
            }
        }
    }
    for &(cell, k) in clamp_cells.iter().filter(|cc| !distributing[clamps[cc.1].fix]) {
        let mult = sys.cells[cell].mult;
        let cl = &clamps[k];
        let fx = &s.fixes[cl.fix];
        let nodes = sys.cells[cell].nodes;
        let ue: Vec<f64> = (0..ne).map(|i| u[nodes[i / ndof] as usize * ndof + i % ndof]).collect();
        let (uw, ww) = (cl.t.kuw(), cl.t.kww());
        let mut push = cl.t.gw.clone();
        for (j, p) in push.iter_mut().enumerate() {
            *p += (0..ne).map(|i| uw[i * ne + j] * ue[i]).sum::<f64>();
        }
        if let Some(q) = &amplitudes[cl.fix] {
            let w: Vec<f64> = (0..ne).map(|i| fx.free.iter().zip(q).map(|(mo, q)| q * mo.at(final_pos[nodes[i / ndof] as usize])[i % ndof]).sum()).collect();
            for (j, p) in push.iter_mut().enumerate() {
                *p += (0..ne).map(|i| ww[j * ne + i] * w[i]).sum::<f64>();
            }
        }
        for (j, p) in push.iter().enumerate() {
            let force = mult * p;
            let pos = final_pos[nodes[j / ndof] as usize];
            reactions[cl.fix].1[j % ndof] += force;
            add_axis_moment(ndof, &mut reaction_moments[cl.fix], pos, j % ndof, force);
            if let Some(by) = cl.other {
                reactions[by].1[j % ndof] -= force;
                add_axis_moment(ndof, &mut reaction_moments[by], pos, j % ndof, -force);
            }
        }
    }
    for &(cell, k) in cross_cells {
        let mult = sys.cells[cell].mult;
        let cr = &cross[k];
        let nodes = sys.cells[cell].nodes;
        let mut add_push = |target: usize, other: usize, transpose: bool| {
            let Some(q) = &amplitudes[other] else { return };
            let fx = &s.fixes[other];
            let w: Vec<f64> = (0..ne).map(|i| fx.free.iter().zip(q).map(|(mo, q)| q * mo.at(final_pos[nodes[i / ndof] as usize])[i % ndof]).sum()).collect();
            for j in 0..ne {
                let p: f64 = if transpose { (0..ne).map(|i| cr.kww[i * ne + j] * w[i]).sum() } else { (0..ne).map(|i| cr.kww[j * ne + i] * w[i]).sum() };
                let force = mult * p;
                let pos = final_pos[nodes[j / ndof] as usize];
                reactions[target].1[j % ndof] += force;
                add_axis_moment(ndof, &mut reaction_moments[target], pos, j % ndof, force);
            }
        };
        add_push(cr.fix_a, cr.fix_b, false);
        add_push(cr.fix_b, cr.fix_a, true);
    }
    let pull = |l: &Lent| -> (V3, V3) {
        let nodes = sys.cells[final_of[l.to] as usize].nodes;
        let (ctr, size) = place(grid, &sys.cells[final_of[l.from] as usize]);
        let pf = l.pf(ndof, ne);
        let force = |a: usize| model.lent_scale(sys, l) * l.w * (0..ne).map(|col| pf[a * ne + col] * u[nodes[col / ndof] as usize * ndof + col % ndof]).sum::<f64>();
        (at_xi(ctr, size, l.t.xi), std::array::from_fn(|a| if a < ndof { force(a) } else { 0.0 }))
    };
    for some in lent.chunks(1 << 16) {
        let pulls: Vec<(V3, V3)> = some.par_iter().map(pull).collect();
        for (l, (pos, force)) in some.iter().zip(pulls) {
            for a in 0..ndof {
                reactions[l.fix].1[a] += force[a];
                add_axis_moment(ndof, &mut reaction_moments[l.fix], pos, a, force[a]);
            }
        }
    }
    Reactions { reactions, reaction_moments, free_motions, free_motion_fixes, amplitudes }
}

pub(super) fn field_of(st: &Study, sys: &System, c: &SimCell, u: &[f64]) -> [f64; 6] {
    let Study { s, ref grid, .. } = *st;
    let d = sys.dofs(c);
    let size = place(grid, c).1;
    let mut out = [0.0; 6];
    match s.physics {
        Physics::Elastic { .. } => {
            let b = b_matrix([0.0; 3]);
            let dm = d_matrix(c.nu);
            let ue: [f64; 24] = std::array::from_fn(|j| u[d[j] as usize]);
            let mut eps = [0.0; 6];
            for (k, e) in eps.iter_mut().enumerate() {
                *e = (0..24).map(|j| b[k][j] * ue[j]).sum::<f64>() * 2.0 / size;
            }
            if let Some(lam) = &c.lam {
                return laminate_mean(lam, true, &eps).map(|v| v * c.mult);
            }
            for (k, o) in out.iter_mut().enumerate() {
                *o = c.coef * c.mult * (0..6).map(|j| dm[k][j] * eps[j]).sum::<f64>();
            }
        }
        Physics::Heat => {
            let mut grad = [0.0; 3];
            for i in 0..8 {
                let g = shape_dn(i, [0.0; 3]);
                for a in 0..3 {
                    grad[a] += g[a] * 2.0 / size * u[d[i] as usize];
                }
            }
            if let Some(lam) = &c.lam {
                return laminate_mean(lam, false, &grad).map(|v| v * c.mult);
            }
            for a in 0..3 {
                out[a] = -c.coef * c.mult * grad[a];
            }
        }
    }
    out
}

/// Each cell's nearest non-plane fix within the support margin (`NO_FIX`: none), and which fixes are planes or cuts.
pub(super) struct Supports {
    pub(super) near_support: Vec<u16>,
    pub(super) clear: Vec<u8>,
    pub(super) possible_cuts: Vec<(usize, usize, f64)>,
    pub(super) unstated_holds: Vec<usize>,
    pub(super) cuts: Vec<usize>,
    pub(super) planes: Vec<bool>,
}

pub(super) fn supports(model: &Model, sys: &System, surf: &mut Surfaces) -> Supports {
    let st = model.st;
    let Study { s, ctx, ndof, h, ref grid, .. } = *model.st;
    let clamps = &model.holds.clamps;
    let centers: Vec<V3> = sys.cells.iter().map(|c| place(grid, c).0).collect();
    let mut near_support = vec![NO_FIX; sys.cells.len()];
    let mut possible_cuts = Vec::new();
    let mut unstated_holds = Vec::new();
    let mut cuts = Vec::new();
    let planes: Vec<bool> = if ndof != 3 {
        s.fixes
            .iter()
            .enumerate()
            .map(|(i, fx)| {
                if matches!(fx.boundary, Boundary::Mirror { .. }) {
                    cuts.push(i);
                    true
                } else {
                    false
                }
            })
            .collect()
    } else {
        let (facets, samples, _) = surf.sampled_for_fixes(st);
        let mut held_volume = vec![0.0; s.fixes.len()];
        for cl in clamps.iter() {
            held_volume[cl.fix] += cl.vol;
        }
        s.fixes
            .iter()
            .zip(held_volume)
            .enumerate()
            .map(|(i, (fx, volume))| {
                if matches!(fx.boundary, Boundary::Mirror { .. }) {
                    cuts.push(i);
                    return true;
                }
                if fx.boundary == Boundary::Unspecified && fx.value.iter().all(|v| matches!(v, Held::Number(0.0))) {
                    // Held at zero on one direction and not said to be a support: it may be a symmetry cut;
                    // a whole flat face so held is solved as one (`possible_cuts`), any other only said.
                    let one_way = fx.normal || fx.dofs.iter().filter(|d| **d).count() == 1;
                    match flat_normal_hold(fx, facets, samples, ctx, h) {
                        Some((axis, at)) => possible_cuts.push((i, axis, at)),
                        None if one_way && fx.free.is_empty() => unstated_holds.push(i),
                        None => {}
                    }
                }
                thin_normal_restraint(fx, volume, facets, samples, ctx, h)
            })
            .collect()
    };
    let mut clear = vec![2u8; if s.physics.ndof() == 3 { centers.len() } else { 0 }];
    for (k, fx) in s.fixes.iter().enumerate().filter(|(k, _)| s.physics.ndof() == 3 && !planes[*k]) {
        for (flag, near) in near_support.iter_mut().zip(fx.region.near(ctx, &centers, s.support_margin.max(2.0 * h))) {
            if near && *flag == NO_FIX {
                *flag = k.min(NO_FIX as usize - 1) as u16;
            }
        }
        for (level, cells) in [(1, 8.0), (0, 4.0)] {
            for (clear, near) in clear.iter_mut().zip(fx.region.near(ctx, &centers, s.support_margin.max(cells * h))) {
                if near {
                    *clear = level.min(*clear);
                }
            }
        }
    }
    Supports { near_support, clear, possible_cuts, unstated_holds, cuts, planes }
}

/// `near_support` for `at` alone: a fix's plane-ness (which reads the part's surface) is asked only of
/// a fix some point is near, as surveying every cell took a minute.
pub(super) fn near_support_at(model: &Model, at: &[V3], surf: &mut Surfaces) -> Vec<bool> {
    let st = model.st;
    let Study { s, ctx, ndof, h, .. } = *st;
    let mut near = vec![false; at.len()];
    if ndof != 3 {
        return near;
    }
    for (k, fx) in s.fixes.iter().enumerate().filter(|(_, fx)| !matches!(fx.boundary, Boundary::Mirror { .. })) {
        let by: Vec<bool> = fx.region.near(ctx, at, s.support_margin.max(2.0 * h)).into_iter().zip(&near).map(|(by, was)| by && !was).collect();
        if !by.contains(&true) {
            continue;
        }
        let volume: f64 = model.holds.clamps.iter().filter(|cl| cl.fix == k).map(|cl| cl.vol).sum();
        let (facets, samples, _) = surf.sampled_for_fixes(st);
        if !thin_normal_restraint(fx, volume, facets, samples, ctx, h) {
            near.iter_mut().zip(by).for_each(|(n, by)| *n |= by);
        }
    }
    near
}

/// Where each fix holds: the surface in its region, else (inside the part) its held cells.
pub(super) fn fix_footprints(model: &Model, sys: &System, surf: &mut Surfaces) -> Vec<Option<Footprint>> {
    let st = model.st;
    let Study { s, ctx, h, ref grid, .. } = *st;
    let mut held: Vec<Gather> = s.fixes.iter().map(|_| Gather::new()).collect();
    for &(cell, k) in &model.mesh.clamp_cells {
        let cl = &model.holds.clamps[k];
        let (ctr, size) = place(grid, &sys.cells[cell]);
        let g = &mut held[cl.fix];
        g.cell(ctr, size);
        g.weigh(ctr, cl.vol);
        g.volume += cl.vol;
    }
    let need_surface =
        s.fixes.iter().enumerate().any(|(fi, fx)| !matches!(fx.boundary, Boundary::Mirror { .. }) && model.holds.surface_gathers.get(fi).and_then(|g| g.as_ref()).is_none());
    let active_sub: Option<(Vec<crate::surface::Facet>, Vec<V3>)> = if need_surface {
        let (facets, samples, active) = surf.sampled_for_fixes(st);
        active.map(|mask| {
            let mut fs = Vec::new();
            let mut ss = Vec::new();
            for (i, &keep) in mask.iter().enumerate() {
                if keep {
                    fs.push(facets[i]);
                    ss.extend_from_slice(&samples[4 * i..4 * i + 4]);
                }
            }
            (fs, ss)
        })
    } else {
        None
    };
    let (use_facets, use_samples): (&[crate::surface::Facet], &[V3]) = if !need_surface {
        (&[], &[])
    } else if let Some((fs, ss)) = &active_sub {
        (fs, ss)
    } else {
        (surf.facets.as_deref().unwrap_or(&[]), surf.samples.as_deref().unwrap_or(&[]))
    };
    s.fixes
        .iter()
        .zip(held)
        .enumerate()
        .map(|(fi, (fx, held))| {
            if matches!(fx.boundary, Boundary::Mirror { .. }) {
                return None;
            }
            let mut on = if let Some(pre) = model.holds.surface_gathers.get(fi).and_then(|g| g.as_ref()) {
                pre.clone()
            } else {
                let mut on = Gather::new();
                for (f, (share, at)) in use_facets.iter().zip(fx.region.on_surface(ctx, use_facets, use_samples, h)) {
                    if share <= 0.0 {
                        continue;
                    }
                    if share >= 1.0 {
                        f.corners.iter().for_each(|c| on.reach(*c));
                    } else {
                        on.reach(at);
                    }
                    on.weigh(at, share * f.area);
                    on.area += share * f.area;
                }
                on
            };
            if on.area <= 0.0 {
                return held.footprint((s.lo, s.hi));
            }
            // A film's clamps weigh by the area they cool (`Clamp::vol`), which is no volume held.
            if fx.film.is_none() {
                on.volume = held.volume;
            }
            on.footprint((s.lo, s.hi))
        })
        .collect()
}

// Each cell's material share held on every dof with no free motion: a load there moves nothing.
pub(super) fn fully_held(model: &Model, sys: &System) -> Vec<f64> {
    let Study { s, ndof, ref grid, .. } = *model.st;
    let mut held = vec![0.0; sys.cells.len()];
    // The table splits a cell once across all fixes. Adding the volume
    // of each clamp separately counted the same material twice.
    for (i, cell) in sys.cells.iter().enumerate() {
        let Some(table) = model.holds.tables.get(&model.mesh.classified_of[i]) else { continue };
        let fixed = |b: usize| {
            let fx = &s.fixes[table.fixes[b]];
            fx.film.is_none() && !fx.normal && fx.free.is_empty() && fx.dofs[..ndof].iter().all(|&d| d)
        };
        let volume: f64 = table.held.iter().filter(|(mask, ..)| (0..table.fixes.len()).any(|b| mask >> b & 1 != 0 && fixed(b))).map(|p| p.2).sum();
        held[i] = volume / (cell.frac * place(grid, cell).1.powi(3)).max(1e-300);
    }
    held
}

pub(super) struct Buckled {
    pub(super) buckle_out: Option<crate::report::Buckle>,
    pub(super) buckle_reversed: Option<crate::report::Buckle>,
    pub(super) modeled_buckle: Option<crate::report::Buckle>,
    pub(super) parity_sectors: usize,
}

// Linear buckling of a static elastic solve; its stress must be a converged solution's.
pub(super) fn buckling(
    model: &Model,
    sys: &mut System,
    mg: Option<Multigrid>,
    u: &[f64],
    res: f64,
    redesigned: bool,
    cell_field: &[[f64; 6]],
    rigid: &Rigid,
    freed: &[Freed],
    cuts: &[usize],
    incomplete: &[Incomplete],
    measures: &[SurfaceMeasure],
    warm: Option<&crate::Solution>,
    mode_shapes: &mut Vec<Vec<f64>>,
) -> Result<Buckled, SolveError> {
    let Study { s, h, .. } = *model.st;
    let Mesh { ref final_idx, ref final_pos, ref held_geometry, ref clamp_cells, .. } = *model.mesh;
    let (clamps, shared_free) = (&model.holds.clamps, &model.holds.shared_free);
    let Rigid { ref pieces, ref holds, ref rotations, support_terms } = *rigid;
    let mut buckle_out = None;
    let mut buckle_reversed = None;
    let mut modeled_buckle = None;
    let mut parity_sectors = 0;
    let solved = res.is_finite() && res <= s.tol && u.iter().all(|v| v.is_finite());
    if s.modes == 0 && s.transient.is_none() && s.physics.ndof() == 3 && !redesigned && solved {
        let mut mg = mg.expect("static elastic solve built multigrid");
        let pre = rayon::scope(|_| BucklePrestress::build(sys, u, cell_field, held_geometry, h));
        super::halt()?;
        let warm_mode = warm.filter(|prev| cuts.is_empty() && prev.physics.ndof() == 3 && !prev.mode_shapes.is_empty() && prev.report.modes.is_empty()).map(|prev| {
            let mut v = vec![0.0; sys.ndofs];
            prev.interpolate_field_into(&prev.mode_shapes[0], final_pos, &mut v);
            v
        });
        let (mut b, shapes) = buckle_with_prestress(sys, &mg, &pre, 1.0, final_pos, rotations.iter().map(|&i| &holds[i]), warm_mode.as_deref());
        super::halt()?;
        *mode_shapes = shapes;
        parity_sectors = 1;
        // Loads reversed: this solution negated (not for a mirror-cut part, whose sectors each take their own).
        if s.both_ways && cuts.is_empty() {
            buckle_reversed = Some(buckle_with_prestress(sys, &mg, &pre, -1.0, final_pos, rotations.iter().map(|&i| &holds[i]), None).0);
        }
        if !cuts.is_empty() {
            modeled_buckle = Some(b.clone());
            // A stalled sector can still contain the first mode unless another sector buckles below its checked load.
            let mut stalled_low = if b.stalled { b.low } else { f64::INFINITY };
            if !incomplete.is_empty() {
                b.failure = Some("the reflected part needs a resolved base study".into());
            } else if let Some((m, why)) = measures.iter().find_map(|m| m.unseen().map(|why| (m, why))) {
                b.failure = Some(format!("the reflected part's prestress is unresolved: {why}"));
                b.unseen = Some(Box::new(m.clone()));
            }
            // K and KG commute with each mirror reflection, so their +/-1 subspaces exhaust all displacements:
            // per sector, freeze u and its stresses and flip only the trace penalty; supports stay in every sector.
            sys.lowrank.truncate(support_terms);
            let releases = sys.lowrank.take();
            let mut reversed = vec![false; s.fixes.len()];
            let zero = vec![0.0; sys.ndofs];
            for mask in 1..(1 << cuts.len()) {
                super::halt()?;
                if b.failure.is_some() {
                    mode_shapes.clear();
                    break;
                }
                let mut cell_deltas: ink_core::hash::FxMap<usize, [f64; 576]> = ink_core::hash::FxMap::default();
                for (bit, &fi) in cuts.iter().enumerate() {
                    let flip = mask & (1 << bit) != 0;
                    if flip == reversed[fi] {
                        continue;
                    }
                    let signs: [f64; 3] = std::array::from_fn(|d| if flip == s.fixes[fi].dofs[d] { -1.0 } else { 1.0 });
                    for &(cell, k) in clamp_cells.iter().filter(|(_, k)| clamps[*k].fix == fi) {
                        let dk = cell_deltas.entry(cell).or_insert([0.0; 576]);
                        let mass = &clamps[k].t.mass;
                        for i in 0..8 {
                            for j in 0..8 {
                                let mij = mass[i * 8 + j];
                                if mij != 0.0 {
                                    for d in 0..3 {
                                        // Column-major: row i * 3 + d, column j * 3 + d.
                                        dk[(j * 3 + d) * 24 + i * 3 + d] += signs[d] * mij;
                                    }
                                }
                            }
                        }
                    }
                    reversed[fi] = flip;
                }
                let mut deltas: Vec<(usize, [f64; 576])> = cell_deltas.into_iter().collect();
                deltas.sort_unstable_by_key(|x| x.0);
                let mut fast_ok = true;
                for (cell, dk) in &deltas {
                    if !sys.add_cut_cell_delta(*cell, dk) {
                        fast_ok = false;
                    }
                }
                if !fast_ok {
                    sys.rebuild_fast_op();
                }
                let mut odd_axes = 0;
                for &fi in cuts.iter() {
                    if reversed[fi]
                        && let Boundary::Mirror { axis, .. } = s.fixes[fi].boundary
                    {
                        odd_axes |= 1 << axis;
                    }
                }
                // A shared even motion has zero amplitude in an odd sector: omit its low-rank release there.
                sys.lowrank = freed
                    .iter()
                    .flat_map(|fr| {
                        if let Some(mean) = &fr.mean {
                            let fi = fr.fixes[0].0;
                            if shared_free[fi] & odd_axes == 0 { releases[fr.terms.clone()].to_vec() } else { mean.all.clone() }
                        } else {
                            let active: Vec<usize> = fr.fixes.iter().filter(|&&(fi, _, _)| shared_free[fi] & odd_axes == 0).flat_map(|&(_, off, len)| off..off + len).collect();
                            if active.len() == fr.b.len() {
                                releases[fr.terms.clone()].to_vec()
                            } else if active.is_empty() {
                                Vec::new()
                            } else {
                                let k = fr.b.len();
                                let ka = active.len();
                                let mut ca = vec![0.0; ka * ka];
                                for (i, &ri) in active.iter().enumerate() {
                                    for (j, &cj) in active.iter().enumerate() {
                                        ca[i * ka + j] = fr.c[ri * k + cj];
                                    }
                                }
                                let mut sub_terms = Vec::new();
                                release_terms(&ca, ka, &active, &fr.b, sys.ndofs, &mut sub_terms);
                                sys.folded(sub_terms)
                            }
                        }
                    })
                    .collect();
                let (rigid, _, rotates) = mechanisms(model, pieces, sys, clamps, &zero, &reversed)?;
                sys.hold(&rigid);
                let inc_ok = fast_ok && mg.update_cut_deltas(sys, &deltas);
                if !inc_ok {
                    mg = Multigrid::build(sys, final_idx)?;
                }
                let (next, shapes) = buckle_with_prestress(sys, &mg, &pre, 1.0, final_pos, rotates.iter().map(|&i| &rigid[i]), None);
                parity_sectors += 1;
                if next.failure.is_some() {
                    b = next;
                    mode_shapes.clear();
                    break;
                }
                let low = b.low.min(next.low);
                if next.stalled {
                    stalled_low = stalled_low.min(next.low);
                }
                let iterations = b.iterations + next.iterations;
                let ms = b.ms + next.ms;
                if next.factor < b.factor {
                    b = next;
                    for &fi in cuts.iter() {
                        if let Boundary::Mirror { axis, .. } = s.fixes[fi].boundary {
                            b.antisymmetric[axis] = reversed[fi];
                        }
                    }
                    *mode_shapes = shapes;
                }
                b.low = low;
                b.iterations = iterations;
                b.ms = ms;
            }
            b.stalled = stalled_low.is_finite() && stalled_low <= b.factor;
        }
        buckle_out = Some(b);
    }
    Ok(Buckled { buckle_out, buckle_reversed, modeled_buckle, parity_sectors })
}

// Held nodes read the held value moved by its free motions, carrying the free field's extension past the
// region's edge; only cells whose nodes are all held read their stress from it.
pub(super) fn held_reads(model: &Model, sys: &System, u: &[f64], amplitudes: &[Option<Vec<f64>>], cell_field: &mut [[f64; 6]]) -> Vec<(u32, [f64; 3])> {
    let st = model.st;
    let Study { s, ndof, .. } = *st;
    let Mesh { ref final_pos, ref held_nodes, .. } = *model.mesh;
    let held: Vec<(u32, [f64; 3])> = if s.modes > 0 {
        Vec::new()
    } else {
        let mut v: Vec<(u32, [f64; 3])> = Vec::new();
        for &(n, fi, g) in held_nodes.iter() {
            let fx = &s.fixes[fi];
            let p = final_pos[n as usize];
            let moved = amplitudes[fi].as_ref().map(|q| fx.free.iter().zip(q).fold([0.0; 3], |a, (mo, q)| v3::add(a, v3::scale(mo.at(p), *q)))).unwrap_or([0.0; 3]);
            if v.last().is_none_or(|x| x.0 != n) {
                v.push((n, std::array::from_fn(|d| if d < ndof { u[n as usize * ndof + d] } else { 0.0 })));
            }
            let e = &mut v.last_mut().expect("a node").1;
            (0..ndof).filter(|&d| fx.dofs[d]).for_each(|d| e[d] = g[d] + moved[d]);
        }
        v
    };
    if !held.is_empty() {
        let mut read = u.to_vec();
        held.iter().for_each(|&(n, g)| (0..ndof).for_each(|d| read[n as usize * ndof + d] = g[d]));
        let is_held = |n: &u32| held.binary_search_by_key(n, |h| h.0).is_ok();
        cell_field.par_iter_mut().zip(&sys.cells).filter(|(_, c)| c.nodes.iter().all(is_held)).for_each(|(f, c)| *f = field_of(st, sys, c, &read));
    }
    held
}
