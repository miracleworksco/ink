use crate::Held;
use crate::cells::place;
use crate::element::shape_n;
use crate::eval::Ctx;
use crate::multigrid::{MgScratch, Multigrid, PcgScratch, pcg_with_scratch};
use crate::numerics::{DOTS, PAR_DOFS, dot, dots, max_nonfinite, sub_scaled_norm2};
use crate::occupancy::at_xi;
use crate::report::Warning;
use crate::system::System;
use crate::tape::Tape;
use crate::transient::{INTEGRAL_TOL, MAX_PIECES, integral_in_t, jumps_in_t};
use crate::{GRAIN, MAX_ITER, Physics, Transient};
use ink_core::graph::Var;
use ink_core::tape::Op;
use ink_core::{V3, eval, interval};
use ink_kernel::mesh::find;
use rayon::prelude::*;

use super::SolveError;
use super::assemble::{Mesh, Model, assemble};
use super::connect::Pieces;
use super::held::held_cells;
use super::holds::{Surfaces, hold_fixes};
use super::loads::Loads;
use super::readout::SurfaceReads;
use super::run::{Rhs, Run, lift as lift_of};
use super::study::Study;

/// True when `tape` depends only on `t` / constants / scalar params (no spatial `x, y, z`, forms,
/// tags, or dependent fields), so its value is spatially uniform at every instant `t`.
fn is_spatially_uniform(tape: &Tape, ctx: &Ctx) -> bool {
    if !tape.forms.is_empty() || !tape.opaque.is_empty() || !ctx.read_by(&[tape]).1.is_empty() {
        return false;
    }
    !tape.ssa.iter().any(|ins| matches!(ins.op, Op::Var(Var::X | Var::Y | Var::Z) | Op::Tag(_)))
}

/// Precomputed linear unit responses for spatially uniform, non-overlapping timed heat fixes so
/// every time step updates `f_held(t)` and `lift(t)` in O(boundary DOFs) without re-assembling.
struct UniformTimedHolds<'a> {
    /// Per timed fix: `(fix_idx, tape, val_at_end, sparse (dof, unit_f), sparse (dof, unit_lift_num))`.
    fixes: Vec<(usize, &'a Tape, f64, Vec<(usize, f64)>, Vec<(usize, f64)>)>,
    /// Static (non-timed) numerator and total denominator for `lift`.
    static_lift_num: Vec<f64>,
    lift_den: Vec<f64>,
    /// Static node/surface read templates for `hottest_now`.
    static_node_read: Vec<Option<f64>>,
    timed_node_fix: Vec<(usize, usize)>,
    static_surf_read: Vec<Option<f64>>,
    timed_surf_fix: Vec<(usize, usize)>,
}

impl<'a> UniformTimedHolds<'a> {
    fn try_build(model: &'a Model<'a>, sys: &System, tr: Transient, reads: &SurfaceReads) -> Option<Self> {
        let st = model.st;
        let Study { s, ctx, ndof, ne, ref distributing, .. } = *st;
        if ndof != 1 {
            return None;
        }
        // Require every timed fix to be spatially uniform and not share any cell with another fix
        // (so no time-dependent multi-fix contradiction can occur).
        for (fi, fx) in s.fixes.iter().enumerate().filter(|&(fi, _)| st.timed[fi]) {
            let Held::Field(tape) = &fx.value[0] else { return None };
            if !is_spatially_uniform(tape, ctx) || distributing[fi] {
                return None;
            }
        }
        if model.holds.tables.values().any(|ch| ch.fixes.len() > 1 && ch.fixes.iter().any(|&fi| st.timed[fi])) {
            return None;
        }
        // Check no cell has multiple clamps when any clamp on that cell is timed.
        let mut cell_fix: Vec<Option<usize>> = vec![None; sys.cells.len()];
        for &(cell, k) in &model.mesh.clamp_cells {
            let fi = model.holds.clamps[k].fix;
            match cell_fix[cell] {
                Some(prev) if prev != fi && (st.timed[prev] || st.timed[fi]) => return None,
                None => cell_fix[cell] = Some(fi),
                _ => {}
            }
        }
        let end_ctx = Ctx { t: tr.duration, ..ctx.clone() };
        let mut single = [(0u32, 1.0)];
        let mut fixes = Vec::new();
        for (fi, fx) in s.fixes.iter().enumerate().filter(|&(fi, _)| st.timed[fi]) {
            let Held::Field(tape) = &fx.value[0] else { unreachable!() };
            let val_end = eval::eval_point(tape, &end_ctx, [0.0; 3]);
            if !val_end.is_finite() {
                return None;
            }
            let mut f_unit = vec![0.0; sys.ndofs];
            let mut lift_unit = vec![0.0; sys.ndofs];
            for &(cell, k) in &model.mesh.clamp_cells {
                let cl = &model.holds.clamps[k];
                if cl.fix != fi {
                    continue;
                }
                let nodes = sys.cells[cell].nodes;
                // For ndof == 1 and spatially constant v = 1, gu_i(1) = sum_j kh[i*8 + j]
                // (both Nitsche and penalty/film) and lift_i(1) = sum_j mass[i*8 + j].
                for i in 0..8 {
                    let row_kh: f64 = cl.t.kh[i * 8..i * 8 + 8].iter().sum();
                    f_unit[nodes[i] as usize] += row_kh;
                }
                if fx.film.is_none() && cl.t.kh.iter().any(|&v| v != 0.0) {
                    for i in 0..8 {
                        let row_m: f64 = cl.t.mass[i * 8..i * 8 + 8].iter().sum();
                        lift_unit[nodes[i] as usize] += row_m;
                    }
                }
            }
            for l in model.lent.iter().filter(|l| l.fix == fi) {
                let to_cell = model.mesh.final_of[l.to] as usize;
                let nodes = sys.cells[to_cell].nodes;
                let pf = l.pf(1, ne);
                for col in 0..ne {
                    let masters = sys.node_masters(nodes[col], &mut single);
                    for &(q, wq) in masters {
                        f_unit[q as usize] -= l.w * pf[col] * wq;
                    }
                }
            }
            sys.fold(&mut f_unit, 1);
            let f_sparse: Vec<(usize, f64)> = f_unit.into_iter().enumerate().filter(|&(_, v)| v != 0.0).collect();
            let l_sparse: Vec<(usize, f64)> = lift_unit.into_iter().enumerate().filter(|&(_, v)| v != 0.0).collect();
            fixes.push((fi, &**tape, val_end, f_sparse, l_sparse));
        }
        let mut static_lift_num = vec![0.0; sys.ndofs];
        let mut lift_den = vec![0.0; sys.ndofs];
        for &(cell, k) in model.mesh.clamp_cells.iter().filter(|c| s.fixes[model.holds.clamps[c.1].fix].film.is_none() && model.holds.clamps[c.1].t.kh.iter().any(|&v| v != 0.0)) {
            let (cl, nodes) = (&model.holds.clamps[k], sys.cells[cell].nodes);
            if !s.fixes[cl.fix].dofs[0] {
                continue;
            }
            for i in 0..8 {
                let row: f64 = cl.t.mass[i * 8..i * 8 + 8].iter().sum();
                let n = nodes[i] as usize;
                lift_den[n] += row;
                if !st.timed[cl.fix] {
                    static_lift_num[n] += cl.t.lift[i];
                }
            }
        }
        let nn = model.mesh.nn;
        let mut static_node_read = vec![None; nn];
        let mut timed_node_fix = Vec::new();
        let mut static_surf_read = vec![None; reads.held.len()];
        let mut timed_surf_fix = Vec::new();
        for (fi, fx) in s.fixes.iter().enumerate() {
            if st.timed[fi] {
                let pos = fixes.iter().position(|x| x.0 == fi).unwrap();
                for &(n, f, _) in &model.mesh.held_nodes {
                    if f == fi {
                        timed_node_fix.push((n as usize, pos));
                    }
                }
                for (i, h) in reads.held_from.iter().enumerate() {
                    if let Some((f, _)) = h
                        && *f == fi
                    {
                        timed_surf_fix.push((i, pos));
                    }
                }
            } else {
                let nodes: Vec<u32> = model.mesh.held_nodes.iter().filter(|h| h.1 == fi).map(|h| h.0).collect();
                let at: Vec<V3> = nodes.iter().map(|&n| model.mesh.final_pos[n as usize]).collect();
                nodes.iter().zip(st.values_at(fx, &at)).for_each(|(&n, v)| static_node_read[n as usize] = Some(v[0]));
                let on: Vec<(usize, V3)> = reads.held_from.iter().enumerate().filter_map(|(i, h)| h.filter(|h| h.0 == fi).map(|h| (i, h.1))).collect();
                let at: Vec<V3> = on.iter().map(|h| h.1).collect();
                on.iter().zip(st.values_at(fx, &at)).for_each(|(&(i, _), v)| static_surf_read[i] = Some(v[0]));
            }
        }
        Some(Self { fixes, static_lift_num, lift_den, static_node_read, timed_node_fix, static_surf_read, timed_surf_fix })
    }

    fn eval_at(&self, ctx: &Ctx, t: f64) -> Vec<f64> {
        let c = Ctx { t, ..ctx.clone() };
        self.fixes.iter().map(|(_, tape, ..)| eval::eval_point(tape, &c, [0.0; 3])).collect()
    }

    fn add_delta_f(&self, vals: &[f64], b: &mut [f64]) {
        for (&val, &(_, _, val_end, ref f_sparse, _)) in vals.iter().zip(&self.fixes) {
            let dv = val - val_end;
            if dv != 0.0 {
                for &(dof, unit) in f_sparse {
                    b[dof] += dv * unit;
                }
            }
        }
    }

    fn lift_at(&self, vals: &[f64]) -> Vec<Option<f64>> {
        let mut num = self.static_lift_num.clone();
        for (&val, (_, _, _, _, l_sparse)) in vals.iter().zip(&self.fixes) {
            if val != 0.0 {
                for &(dof, unit) in l_sparse {
                    num[dof] += val * unit;
                }
            }
        }
        num.iter().zip(&self.lift_den).map(|(&n, &d)| (d > 0.0).then(|| n / d)).collect()
    }

    fn fill_reads(&self, vals: &[f64], node_read: &mut [Option<f64>], surf_read: &mut [Option<f64>]) {
        for &(n, pos) in &self.timed_node_fix {
            node_read[n] = Some(vals[pos]);
        }
        for &(i, pos) in &self.timed_surf_fix {
            surf_read[i] = Some(vals[pos]);
        }
    }
}

/// Memory budget for the transient `StepBasis` (`2 * n * 8` bytes per stored `(v_k, A v_k)` pair).
/// Caps peak basis memory at ~144 MiB (e.g. 9 pairs at 1M unknowns instead of 256 MiB) while keeping
/// full depth (`16`) up to ~589k unknowns.
const STEP_BASIS_MAX_BYTES: usize = 144 << 20;

/// Sliding A-orthonormal basis `V` (`v_i^T A v_j = delta_{ij}`, `w_i = A v_i`) for constant-`dt`
/// backward-Euler steps `(K + C/dt) dx = b`. Before PCG, projects `b` onto `span(V)` in the energy
/// norm (`c_i = v_i^T b`, `dx_0 = sum c_i v_i`). Only a fresh product of the projected step
/// can certify the residual `b - A dx_0` for skipping PCG.
struct StepBasis {
    v: Vec<Vec<f64>>,
    w: Vec<Vec<f64>>,
    last_weight: Vec<f64>,
    max_len: usize,
}

impl StepBasis {
    fn new(n: usize) -> Self {
        // If even a single pair won't fit, the ordinary extrapolated PCG solve needs no history.
        let max_len = (STEP_BASIS_MAX_BYTES / size_of::<[f64; 2]>()).checked_div(n).unwrap_or(0).min(16);
        Self { v: Vec::new(), w: Vec::new(), last_weight: Vec::new(), max_len }
    }

    fn clear(&mut self) {
        self.v.clear();
        self.w.clear();
        self.last_weight.clear();
    }

    fn project_and_check(&mut self, sys: &System, b: &[f64], out: &mut [f64], ax: &mut [f64], tol: f64) -> (bool, Option<f64>) {
        if self.v.is_empty() {
            return (false, None);
        }
        let m = self.v.len();
        let mut c = vec![0.0; m];
        for (ci, chunk) in self.v.chunks(DOTS).enumerate() {
            let refs: Vec<&[f64]> = chunk.iter().map(Vec::as_slice).collect();
            let ds = dots(&refs, b);
            c[ci * DOTS..ci * DOTS + ds.len()].copy_from_slice(&ds);
        }
        if c.iter().any(|x| !x.is_finite()) {
            return (false, None);
        }
        self.last_weight.clear();
        self.last_weight.extend(c.iter().map(|x| x.abs()));
        let project = |lo: usize, chunk: &mut [f64]| {
            chunk.fill(0.0);
            for (v, &ck) in self.v.iter().zip(&c) {
                if ck != 0.0 {
                    chunk.iter_mut().zip(&v[lo..]).for_each(|(o, &vj)| *o += ck * vj);
                }
            }
        };
        if out.len() >= PAR_DOFS {
            out.par_chunks_mut(GRAIN).enumerate().for_each(|(i, chunk)| project(i * GRAIN, chunk));
        } else {
            project(0, out);
        }
        // Near a null mode, even a rounded rescaling can change A dx appreciably.
        // A sum of stored products can claim zero residual for a step outside tolerance.
        let res = step_residual(sys, b, out, ax);
        if res.is_finite() && res <= 0.5 * tol { (true, Some(res)) } else { (true, None) }
    }

    fn add(&mut self, sys: &System, u: &mut [f64], wu_buf: &mut [f64]) {
        let n = u.len();
        if self.max_len == 0 || n == 0 {
            return;
        }
        let evict = if self.v.len() >= self.max_len {
            // Evict the least-contributing basis vector from the latest step so dominant modes stay.
            self.last_weight.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i)
        } else {
            None
        };
        // Two passes of classical Gram-Schmidt in the A-inner product for machine-precision orthogonality.
        let keep_idx: Vec<usize> = (0..self.v.len()).filter(|&i| Some(i) != evict).collect();
        let mut along = vec![0.0; keep_idx.len()];
        for _ in 0..2 {
            if keep_idx.is_empty() {
                break;
            }
            let mut alphas = vec![0.0; keep_idx.len()];
            for (ci, chunk) in keep_idx.chunks(DOTS).enumerate() {
                let refs: Vec<&[f64]> = chunk.iter().map(|&i| self.w[i].as_slice()).collect();
                let ds = dots(&refs, u);
                alphas[ci * DOTS..ci * DOTS + ds.len()].copy_from_slice(&ds);
            }
            if alphas.iter().any(|a| !a.is_finite()) {
                return;
            }
            along.iter_mut().zip(&alphas).for_each(|(t, a)| *t += a);
            if n >= PAR_DOFS {
                u.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, uc)| {
                    let lo = ci * GRAIN;
                    let len = uc.len();
                    for (&idx, &a) in keep_idx.iter().zip(&alphas) {
                        if a == 0.0 {
                            continue;
                        }
                        let vk = &self.v[idx][lo..lo + len];
                        for j in 0..len {
                            uc[j] -= a * vk[j];
                        }
                    }
                });
            } else {
                for (&idx, &a) in keep_idx.iter().zip(&alphas) {
                    if a == 0.0 {
                        continue;
                    }
                    u.iter_mut().zip(&self.v[idx]).for_each(|(uj, &vkj)| *uj -= a * vkj);
                }
            }
        }
        // Form A u directly. Near the span, subtracting stored products from A dx
        // loses the significant digits needed by subsequent orthogonalizations.
        sys.apply(u, wu_buf);
        let norm2 = dot(u, wu_buf);
        // `||dx||_A^2`: what was taken along the A-orthonormal `v_i`, plus what is left.
        let orig = along.iter().map(|t| t * t).sum::<f64>() + norm2;
        if !(norm2 > 1e-22 * orig && norm2.is_finite()) {
            return;
        }
        let inv = 1.0 / norm2.sqrt();
        let i = evict.unwrap_or_else(|| {
            self.v.push(vec![0.0; n]);
            self.w.push(vec![0.0; n]);
            self.last_weight.push(f64::INFINITY);
            self.v.len() - 1
        });
        self.last_weight[i] = f64::INFINITY;
        let (v, w) = (&mut self.v[i], &mut self.w[i]);
        if n >= PAR_DOFS {
            (v, w, u, wu_buf).into_par_iter().with_min_len(GRAIN).for_each(|(v, w, u, a)| {
                *v = *u * inv;
                *w = *a * inv;
            });
        } else {
            for j in 0..n {
                v[j] = u[j] * inv;
                w[j] = wu_buf[j] * inv;
            }
        }
    }
}

fn step_residual(sys: &System, b: &[f64], dx: &[f64], ax: &mut [f64]) -> f64 {
    sys.apply(dx, ax);
    sub_scaled_norm2(ax, 1.0, b).sqrt() / dot(b, b).sqrt().max(1e-300)
}

pub(super) fn transient(
    model: &Model,
    tr: Transient,
    sys: &mut System,
    rhs: &mut Rhs,
    loads: &mut Loads,
    joined: &mut Pieces,
    warnings: &mut Vec<Warning>,
    node_reliable: &[bool],
    lift: &[Option<f64>],
    reads: &SurfaceReads,
    surf: &Surfaces,
    run: &mut Run,
) -> Result<usize, SolveError> {
    let st = model.st;
    let Study { s, ndof, ref grid, .. } = *st;
    let Mesh { nn, ref final_idx, ref final_pos, ref held_nodes, .. } = *model.mesh;
    let m = heat_capacity(model, tr, sys, joined)?;
    let (breaks, held_jumps) = breaks_of(model, tr, &loads.timed)?;
    let Rhs { ref mut f, ref f_held, ref mut f_loads } = *rhs;
    let timed_loads = &loads.timed;
    let keep = &joined.keep;
    let SurfaceReads { own: ref surface_points, ref held, ref held_from, .. } = *reads;
    let Run { ref mut x, ref mut iters, ref mut res, ref mut history, ref mut peak_time, ref mut peak, ref mut time_levels, breaks: ref mut history_breaks } = *run;
    history_breaks.clone_from(&breaks);
    let floor = 1e-8 * m.iter().sum::<f64>() / nn as f64;
    let md: Vec<f64> = (0..sys.ndofs).map(|i| m[i / ndof].max(floor)).collect();
    let tol = s.tol.max(1e-6);
    // Each step takes its sources' mean over it (`integral_in_t`), so a pulse shorter than a step still puts its heat in.
    let mut spread = 0.0f64;
    let mut b_buf = vec![0.0; sys.ndofs];
    let mut fill_force_over = |a: f64, b_t: f64, out: &mut [f64]| -> Result<(), String> {
        out.copy_from_slice(f);
        if !timed_loads.is_empty() {
            let (totals, sp) = totals_over(st, timed_loads, a, b_t)?;
            spread = spread.max(sp);
            add_spread(out, timed_loads, &totals, ndof);
        }
        // Compare before adding time-varying held values. Sources on the same nodes can cancel.
        if !st.thermal_drive.load(std::sync::atomic::Ordering::Relaxed) && out != f_held {
            st.thermal_drive.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    };
    // A time-varying held temperature is held as at each step's end (backward Euler), its hold terms remade then;
    // read once at the start, NAFEMS T3 read 0 at 32 s for 36.6.
    let timed = st.timed.contains(&true);
    let uniform_timed = timed.then(|| UniformTimedHolds::try_build(model, sys, tr, reads)).flatten();
    let held_at_slow = |t: f64| -> Result<(Vec<f64>, Vec<Option<f64>>), SolveError> {
        st.hold_at(t);
        let mut again = Surfaces {
            pressure: None,
            measures: Vec::new(),
            split: surf.split.clone(),
            facets: surf.facets.clone(),
            samples: surf.samples.clone(),
            fix_samples: surf.fix_samples.clone(),
            conforming: surf.conforming.clone(),
        };
        let mut holds = hold_fixes(st, model.cells, &mut again)?;
        let mut held = held_cells(st, model.cells, &mut holds)?;
        // Only RHS `f_t` and `lift` are needed; skip full stiffness matrix assembly.
        let (sys_t, mut f_t, _, mesh_t) = assemble(st, model.cells, &holds, &mut held, keep, false)?;
        sys_t.fold(&mut f_t, ndof);
        if f_t.len() != f_held.len() {
            return Err("a held temperature made again at a step numbered the nodes otherwise".into());
        }
        f_t.iter_mut().zip(f_held).for_each(|(a, b)| *a -= b);
        let lifted = lift_of(&Model { st, cells: model.cells, holds: &holds, lent: &held.lent, mesh: &mesh_t }, &sys_t);
        Ok((f_t, lifted))
    };
    let any_reliable = node_reliable.iter().any(|&r| r);
    let held_reads = || -> (Vec<Option<f64>>, Vec<Option<f64>>) {
        let mut read = vec![None; nn];
        let mut surface = vec![None; held.len()];
        for (fi, fx) in s.fixes.iter().enumerate() {
            let nodes: Vec<u32> = held_nodes.iter().filter(|h| h.1 == fi).map(|h| h.0).collect();
            let at: Vec<V3> = nodes.iter().map(|&n| final_pos[n as usize]).collect();
            nodes.iter().zip(st.values_at(fx, &at)).for_each(|(&n, v)| read[n as usize] = Some(v[0]));
            let on: Vec<(usize, V3)> = held_from.iter().enumerate().filter_map(|(i, h)| h.filter(|h| h.0 == fi).map(|h| (i, h.1))).collect();
            let at: Vec<V3> = on.iter().map(|h| h.1).collect();
            on.iter().zip(st.values_at(fx, &at)).for_each(|(&(i, _), v)| surface[i] = Some(v[0]));
        }
        (read, surface)
    };
    let fixed = (!timed).then(|| {
        let mut read = vec![None; nn];
        held_nodes.iter().for_each(|&(n, _, g)| read[n as usize] = Some(g[0]));
        (read, held.iter().map(|h| h.map(|h| h.1[0])).collect::<Vec<_>>())
    });
    let mut uniform_node_read = uniform_timed.as_ref().map_or_else(Vec::new, |u| u.static_node_read.clone());
    let mut uniform_surf_read = uniform_timed.as_ref().map_or_else(Vec::new, |u| u.static_surf_read.clone());
    // Precompute cell-grouped trilinear surface evaluators once before the time loop so `hottest`
    // gathers each cell's 8 nodal values once and prunes cells whose nodal max lies strictly below
    // the running peak (exact because trilinear weights on `[-1, 1]^3` are a convex combination).
    struct SurfCellGroup {
        nodes: [u32; 8],
        start: u32,
        end: u32,
        all_convex: bool,
    }
    let surf_pts: Vec<(u32, usize, [f64; 8], V3, bool)> = surface_points
        .par_iter()
        .enumerate()
        .map(|(orig_i, &(ci, xi))| {
            let xi = xi.map(|v| v.clamp(-2.0, 2.0));
            let in_unit = xi.iter().all(|&v| (-1.0..=1.0).contains(&v));
            let c = &sys.cells[ci as usize];
            let (ctr, size) = place(grid, c);
            let w: [f64; 8] = std::array::from_fn(|k| shape_n(k, xi));
            (ci, orig_i, w, at_xi(ctr, size, xi), in_unit)
        })
        .collect();
    let mut surf_order: Vec<usize> = (0..surf_pts.len()).collect();
    surf_order.sort_unstable_by_key(|&i| (surf_pts[i].0, i));
    let mut surf_weights: Vec<[f64; 8]> = Vec::with_capacity(surf_pts.len());
    let mut surf_pos: Vec<V3> = Vec::with_capacity(surf_pts.len());
    let mut surf_orig: Vec<u32> = Vec::with_capacity(surf_pts.len());
    let mut surf_groups: Vec<SurfCellGroup> = Vec::new();
    for &idx in &surf_order {
        let (ci, orig_i, w, pos, in_unit) = surf_pts[idx];
        let pos_idx = surf_weights.len() as u32;
        surf_weights.push(w);
        surf_pos.push(pos);
        surf_orig.push(orig_i as u32);
        let has_held = held[orig_i].is_some() || held_from[orig_i].is_some();
        let convex = in_unit && !has_held;
        match surf_groups.last_mut() {
            Some(g) if g.nodes == sys.cells[ci as usize].nodes && surf_pts[surf_order[g.start as usize]].0 == ci => {
                g.end = pos_idx + 1;
                g.all_convex &= convex;
            }
            _ => surf_groups.push(SurfCellGroup { nodes: sys.cells[ci as usize].nodes, start: pos_idx, end: pos_idx + 1, all_convex: convex }),
        }
    }
    // Peak over surface points too, through their cell's field as `max_nodal`: nodes alone read a face-heated slab low.
    let hottest = |u: &[f64], read: &[Option<f64>], surface_held: &[Option<f64>]| -> (f64, V3) {
        let better = |a: (f64, V3), b: (f64, V3)| if b.0 > a.0 { b } else { a };
        let at_nodes = if nn >= PAR_DOFS {
            (0..nn).into_par_iter().filter(|&n| !any_reliable || node_reliable[n]).map(|n| (read[n].unwrap_or(u[n]), final_pos[n])).reduce(|| (f64::NEG_INFINITY, [0.0; 3]), better)
        } else {
            (0..nn).filter(|&n| !any_reliable || node_reliable[n]).map(|n| (read[n].unwrap_or(u[n]), final_pos[n])).fold((f64::NEG_INFINITY, [0.0; 3]), better)
        };
        let eval_groups = |groups: &[SurfCellGroup], init: (f64, V3)| -> (f64, V3) {
            let mut best = init;
            for g in groups {
                let un: [f64; 8] = std::array::from_fn(|k| u[g.nodes[k] as usize]);
                if g.all_convex {
                    let umax = un.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    if umax.is_finite() && umax + 8.0 * f64::EPSILON * umax.abs() < best.0 {
                        continue;
                    }
                }
                for p in g.start as usize..g.end as usize {
                    let v = surface_held[surf_orig[p] as usize].unwrap_or_else(|| {
                        let w = &surf_weights[p];
                        w[0] * un[0] + w[1] * un[1] + w[2] * un[2] + w[3] * un[3] + w[4] * un[4] + w[5] * un[5] + w[6] * un[6] + w[7] * un[7]
                    });
                    if v.is_finite() && v > best.0 {
                        best = (v, surf_pos[p]);
                    }
                }
            }
            best
        };
        if surf_groups.len() >= 1024 {
            let at_surf = surf_groups.par_chunks(256).map(|chunk| eval_groups(chunk, at_nodes)).reduce(|| at_nodes, better);
            better(at_nodes, at_surf)
        } else {
            eval_groups(&surf_groups, at_nodes)
        }
    };
    let mut hottest_now = |u: &[f64], uniform_vals: Option<&[f64]>| match (&fixed, &uniform_timed, uniform_vals) {
        (Some((r, s)), _, _) => hottest(u, r, s),
        (_, Some(ut), Some(vals)) => {
            ut.fill_reads(vals, &mut uniform_node_read, &mut uniform_surf_read);
            hottest(u, &uniform_node_read, &uniform_surf_read)
        }
        _ => {
            let (r, s) = held_reads();
            hottest(u, &r, &s)
        }
    };
    // Each step solves for dT from zero (or extrapolated previous dT), so its residual is relative to f - K T, not to the rhs the hold
    // penalty dominates (grows as 1/h^2; measured that way a held slab read 74% low).
    // A step ending at a held jump reads the value just before it: the float under the jump's span, no earlier than a.
    let held_before = |a: f64, t: f64| held_jumps.iter().find(|sp| sp.0 < t && t <= sp.1).map_or(t, |sp| sp.0.next_down().max(a));
    let same_dt = |a: f64, b: f64| (a - b).abs() <= 1e-12 * b.abs().max(1e-300);
    let levels = levels_of(tr);
    let mut ax = vec![0.0; sys.ndofs];
    let mut dx = vec![0.0; sys.ndofs];
    let mut prev_dx = vec![0.0; sys.ndofs];
    let mut prev2_dx = vec![0.0; sys.ndofs];
    let mut pcg_scratch = PcgScratch::new(sys.ndofs);
    let mut mg_levels = 1usize;
    sys.shift = vec![0.0; sys.ndofs];
    let set_shift = |shift: &mut [f64], step_dt: f64| {
        let inv = 1.0 / step_dt;
        if shift.len() >= PAR_DOFS {
            shift.par_iter_mut().with_min_len(GRAIN).zip(&md).for_each(|(s, &c)| *s = c * inv);
        } else {
            for (s, &c) in shift.iter_mut().zip(&md) {
                *s = c * inv;
            }
        }
    };
    let mut even_mg: Option<(Multigrid, MgScratch<1>)> = None;
    let mut other: Option<(f64, Multigrid, MgScratch<1>)> = None;
    let mut step_basis = StepBasis::new(sys.ndofs);
    for (li, &steps) in levels.iter().enumerate() {
        let own = li + 1 == levels.len();
        let (start, vals0) = if let Some(ut) = &uniform_timed {
            let vals = ut.eval_at(st.ctx, 0.0);
            st.temperatures(vals.iter().copied());
            (ut.lift_at(&vals), Some(vals))
        } else if timed {
            (held_at_slow(0.0)?.1, None)
        } else {
            (lift.to_vec(), None)
        };
        *x = start.iter().map(|v| v.unwrap_or(tr.initial)).collect();
        sys.expand(x, ndof);
        let (v0, n0) = hottest_now(x, vals0.as_deref());
        let mut best = (0.0, v0, n0);
        if own {
            history.push((0.0, v0));
        }
        let dt = tr.duration / steps as f64;
        let ends = step_ends(tr, &breaks, steps);
        set_shift(&mut sys.shift, dt);
        let mut cur_shift_dt = dt;
        let (even, even_scratch) = match &mut even_mg {
            Some((mg, sc)) => {
                mg.update_shift(sys);
                (mg, sc)
            }
            None => {
                let mg = Multigrid::build(sys, final_idx)?;
                let sc = mg.scratch::<1>(sys);
                even_mg = Some((mg, sc));
                let (mg, sc) = even_mg.as_mut().unwrap();
                (mg, sc)
            }
        };
        if own {
            mg_levels = even.levels.len() + 1;
        }
        step_basis.clear();
        let mut longest = 0.0f64;
        let mut prev_dt = 0.0f64;
        let mut prev2_dt = 0.0f64;
        for w in ends.windows(2) {
            super::halt()?;
            let (a, t) = (w[0], w[1]);
            let step_dt = t - a;
            longest = longest.max(step_dt);
            if step_dt != cur_shift_dt {
                set_shift(&mut sys.shift, step_dt);
                cur_shift_dt = step_dt;
            }
            let use_even = same_dt(step_dt, dt);
            if !use_even && other.as_ref().is_none_or(|m| !same_dt(step_dt, m.0)) {
                if let Some((odt, mg, _)) = &mut other {
                    mg.update_shift(sys);
                    *odt = step_dt;
                } else {
                    let m = Multigrid::build(sys, final_idx)?;
                    let sc = m.scratch::<1>(sys);
                    other = Some((step_dt, m, sc));
                }
            }
            // (K + C/dt) dT = f - K T
            fill_force_over(a, t, &mut b_buf)?;
            let now = held_before(a, t);
            let step_vals = if let Some(ut) = &uniform_timed {
                let vals = ut.eval_at(st.ctx, now);
                st.temperatures(vals.iter().copied());
                ut.add_delta_f(&vals, &mut b_buf);
                Some(vals)
            } else {
                if timed {
                    b_buf.iter_mut().zip(held_at_slow(now)?.0).for_each(|(b, d)| *b += d);
                }
                None
            };
            sys.apply_unshifted(x, &mut ax);
            if sys.ndofs >= PAR_DOFS {
                b_buf.par_iter_mut().with_min_len(GRAIN).zip(&ax).for_each(|(b, &a)| *b -= a);
            } else {
                for (b, &a) in b_buf.iter_mut().zip(&ax) {
                    *b -= a;
                }
            }
            // Warm-start dT: for uniform `dt` steps, project `b` onto the A-orthonormal history
            // subspace `StepBasis` (exact energy-norm optimal over the last steps); otherwise fall
            // back to linear/scaled extrapolation when not crossing a break.
            let at_break = breaks.iter().any(|&br| (a - br).abs() <= 1e-12 * tr.duration.max(1.0));
            let (projected, fast_res) = if use_even { step_basis.project_and_check(sys, &b_buf, &mut dx, &mut ax, tol) } else { (false, None) };
            if !projected {
                if prev2_dt > 0.0 && !at_break && same_dt(step_dt, prev_dt) && same_dt(prev_dt, prev2_dt) {
                    if sys.ndofs >= PAR_DOFS {
                        dx.par_iter_mut().with_min_len(GRAIN).zip(&prev_dx).zip(&prev2_dx).for_each(|((d, &p1), &p2)| *d = 2.0 * p1 - p2);
                    } else {
                        for ((d, &p1), &p2) in dx.iter_mut().zip(&prev_dx).zip(&prev2_dx) {
                            *d = 2.0 * p1 - p2;
                        }
                    }
                } else if prev_dt > 0.0 && !at_break {
                    let ratio = step_dt / prev_dt;
                    if sys.ndofs >= PAR_DOFS {
                        dx.par_iter_mut().with_min_len(GRAIN).zip(&prev_dx).for_each(|(d, &p)| *d = p * ratio);
                    } else {
                        for (d, &p) in dx.iter_mut().zip(&prev_dx) {
                            *d = p * ratio;
                        }
                    }
                } else {
                    dx.fill(0.0);
                    prev_dt = 0.0;
                }
            }
            let (it, r) = if let Some(fr) = fast_res {
                (0, fr)
            } else if use_even {
                let mut precond = |r: &[f64], z: &mut [f64]| even.vcycle_into(sys, r, z, even_scratch);
                pcg_with_scratch(sys, &[], &mut precond, &b_buf, &mut dx, tol, MAX_ITER, &mut pcg_scratch)
            } else {
                let (_, mg, sc) = other.as_mut().unwrap();
                let mut precond = |r: &[f64], z: &mut [f64]| mg.vcycle_into(sys, r, z, sc);
                pcg_with_scratch(sys, &[], &mut precond, &b_buf, &mut dx, tol, MAX_ITER, &mut pcg_scratch)
            };
            // An iterated PCG residual can drift from the residual of the returned step.
            let r = if it > 0 && r <= tol { step_residual(sys, &b_buf, &dx, &mut ax) } else { r };
            (*iters, *res) = (*iters + it, max_nonfinite(*res, r));
            if use_even && it > 0 && r <= tol && step_basis.max_len != 0 {
                // The next step overwrites the RHS. Reuse it for orthogonalization so
                // eviction never allocates an extra vector beyond the history budget.
                b_buf.copy_from_slice(&dx);
                step_basis.add(sys, &mut b_buf, &mut ax);
            }
            if sys.ndofs >= PAR_DOFS {
                x.par_iter_mut().with_min_len(GRAIN).zip(&dx).for_each(|(x, d)| *x += d);
            } else {
                for (xv, &d) in x.iter_mut().zip(&dx) {
                    *xv += d;
                }
            }
            std::mem::swap(&mut prev2_dx, &mut prev_dx);
            std::mem::swap(&mut prev_dx, &mut dx);
            prev2_dt = prev_dt;
            prev_dt = step_dt;
            sys.expand(x, ndof);
            let (v, n) = hottest_now(x, step_vals.as_deref());
            if v > best.1 {
                best = (t, v, n);
            }
            if own {
                history.push((t, v));
            }
        }
        time_levels.push((ends.len() - 1, best.1, longest));
        if own {
            *peak = Some(best);
        }
    }
    warnings.extend(spread_warning(spread).map(Warning::Plain));
    sys.shift = Vec::new();
    st.hold_at(tr.duration);
    let end = totals_at_end(st, tr, loads);
    add_spread(f, &loads.timed, &end, ndof);
    *f_loads = f.iter().zip(f_held).map(|(a, b)| a - b).collect();
    *peak_time = Some(tr.duration);
    Ok(mg_levels)
}

fn add_spread(out: &mut [f64], timed: &[(usize, Vec<f64>, Vec<f64>)], totals: &[[f64; 3]], ndof: usize) {
    for ((_, unit, _), tot) in timed.iter().zip(totals) {
        for (n, u) in unit.iter().enumerate() {
            for d in 0..ndof {
                out[n * ndof + d] += tot[d] * u;
            }
        }
    }
}

/// Refuses and warns exactly as `transient` would, with its end totals, without solving.
pub(super) fn set_up_transient(model: &Model, tr: Transient, sys: &System, loads: &mut Loads, joined: &mut Pieces, warnings: &mut Vec<Warning>) -> Result<(), SolveError> {
    heat_capacity(model, tr, sys, joined)?;
    let (breaks, _) = breaks_of(model, tr, &loads.timed)?;
    let mut spread = 0.0f64;
    for steps in levels_of(tr) {
        for w in step_ends(tr, &breaks, steps).windows(2) {
            spread = spread.max(totals_over(model.st, &loads.timed, w[0], w[1])?.1);
        }
    }
    warnings.extend(spread_warning(spread).map(Warning::Plain));
    totals_at_end(model.st, tr, loads);
    Ok(())
}

fn heat_capacity(model: &Model, tr: Transient, sys: &System, joined: &mut Pieces) -> Result<Vec<f64>, SolveError> {
    let s = model.st.s;
    let Mesh { nn, ref remap, .. } = *model.mesh;
    let Pieces { ref mut insulated, ref mut parent, .. } = *joined;
    if s.physics != Physics::Heat {
        return Err("a transient study is a heat study".into());
    }
    let rho = s.density.as_ref().ok_or("a transient study needs a density")?;
    let parts: Vec<([f64; 8], f64)> = sys.cells.par_iter().map(|c| model.sample_cell(c, None, Some(rho))).collect();
    let share = model.held_share(&sys.cells);
    let mut m = vec![0.0; nn];
    for (ci, (c, (nodal, _))) in sys.cells.iter().zip(&parts).enumerate() {
        let held = share.get(&ci);
        for k in 0..8 {
            m[c.nodes[k] as usize] += nodal[k] * 1e-9 * tr.capacity * (1.0 - held.map_or(0.0, |h| h[k][0]));
        }
    }
    // The mass floor must not invent capacity for an insulated piece: its constant mode needs real capacity on it.
    if !insulated.is_empty() {
        for (old, &new) in remap.iter().enumerate() {
            if new != u32::MAX && m[new as usize] > 0.0 {
                insulated.remove(&find(parent, old as u32));
            }
        }
        if !insulated.is_empty() {
            return Err(
                "an insulated piece has no positive heat capacity: give it a density and specific heat capacity, or connect it to a temperature fix or convection surface".into()
            );
        }
    }
    sys.fold(&mut m, 1);
    Ok(m)
}

/// Each run's step breaks inside the duration, and the held temperatures' jump spans.
fn breaks_of(model: &Model, tr: Transient, timed_loads: &[(usize, Vec<f64>, Vec<f64>)]) -> Result<(Vec<f64>, Vec<(f64, f64)>), SolveError> {
    let st = model.st;
    let Study { s, ctx, ref grid, .. } = *st;
    // Backward Euler is first order, so runs at 4x, 2x and 1x the step estimate the time error. Every run's steps end
    // at each moment a source may jump, else all three miss a pulse's peak alike and their differences hide it.
    let sources: Vec<&Tape> = timed_loads.iter().flat_map(|(li, _, _)| s.loads[*li].total_t.as_ref().unwrap().iter().map(|t| &**t)).collect();
    let most = tr.steps.max(1);
    let inside = |sp: &(f64, f64)| sp.1 < tr.duration;
    let Some(source_jumps) = jumps_in_t(&sources, ctx, [interval::I::point(0.0); 3], tr.duration, most) else {
        // A source with no value somewhere is refused for that first.
        totals_over(st, timed_loads, 0.0, tr.duration)?;
        return Err(format!("a source may switch more often than its {most} steps: take at least as many (steps n) as the times its power can jump").into());
    };
    // Held temperatures' jumps too, bounded over their fix's cells only (over the whole part a moving hold switched always).
    let mut held_jumps: Vec<(f64, f64)> = Vec::new();
    for (fi, fx) in s.fixes.iter().enumerate().filter(|x| st.timed[x.0]) {
        let cells = model.holds.clamps.iter().filter(|c| c.fix == fi).map(|c| place(grid, &model.cells.classified[c.cell]));
        let Some(over) = cells
            .map(|(ctr, size)| std::array::from_fn(|a| interval::I::new(ctr[a] - 0.5 * size, ctr[a] + 0.5 * size)))
            .reduce(|a: [interval::I; 3], b| std::array::from_fn(|k| interval::I::new(a[k].lo.min(b[k].lo), a[k].hi.max(b[k].hi))))
        else {
            continue;
        };
        let tapes: Vec<&Tape> = fx.value.iter().filter_map(|v| if let Held::Field(t) = v { Some(&**t) } else { None }).collect();
        let Some(found) = jumps_in_t(&tapes, ctx, over, tr.duration, most) else {
            return Err(format!("held temperature '{}' may switch more often than its {most} steps: take at least as many (steps n) as the times it can jump", fx.name).into());
        };
        held_jumps.extend(found);
    }
    let mut breaks: Vec<f64> = source_jumps.into_iter().chain(held_jumps.iter().copied()).filter(inside).map(ink_core::eval::span_mid).collect();
    breaks.sort_by(f64::total_cmp);
    breaks.dedup();
    if breaks.len() > most {
        return Err(format!("its sources and held temperatures may switch more often than its {most} steps: take at least as many (steps n) as the times they can jump").into());
    }
    Ok((breaks, held_jumps))
}

/// Each varying load's mean over [a, b], and the widest relative spread of those integrals.
fn totals_over(st: &Study, timed_loads: &[(usize, Vec<f64>, Vec<f64>)], a: f64, b: f64) -> Result<(Vec<[f64; 3]>, f64), String> {
    let Study { s, ctx, ndof, .. } = *st;
    let mut spread = 0.0f64;
    let mut totals = Vec::with_capacity(timed_loads.len());
    for (li, _, _) in timed_loads {
        let tt = s.loads[*li].total_t.as_ref().unwrap();
        let mut tot = [0.0; 3];
        for d in 0..ndof.min(3) {
            let (v, sp) = integral_in_t(&tt[d], ctx, a, b).map_err(|why| format!("{} '{}': {why}", if ndof == 1 { "source" } else { "load" }, s.loads[*li].name))?;
            tot[d] = v / (b - a);
            spread = spread.max(sp);
        }
        totals.push(tot);
    }
    Ok((totals, spread))
}

fn spread_warning(spread: f64) -> Option<String> {
    (spread > INTEGRAL_TOL).then(|| {
        format!(
            "a source's heat over a time step is known only to {:.2}% (its power bounded over pieces of the step, {MAX_PIECES} at most): it varies too sharply to bound closer",
            100.0 * spread
        )
    })
}

fn levels_of(tr: Transient) -> Vec<usize> {
    let mut levels = vec![tr.steps.max(1)];
    while levels.len() < 3 && levels[levels.len() - 1] > 1 {
        levels.push(levels[levels.len() - 1].div_ceil(2));
    }
    levels.reverse();
    levels
}

/// Steps laid back from each break and the end, so the step reading a jump halves exactly from run to run.
fn step_ends(tr: Transient, breaks: &[f64], steps: usize) -> Vec<f64> {
    let dt = tr.duration / steps as f64;
    let mut ends = vec![0.0];
    let starts = std::iter::once(0.0).chain(breaks.iter().copied());
    for (a, b) in starts.zip(breaks.iter().copied().chain([tr.duration])) {
        // Shrunk by 4 eps so a whole number of steps leaves no sliver to rounding.
        let k = ((b - a) / dt * (1.0 - 4.0 * f64::EPSILON)).ceil().max(1.0) as usize;
        ends.extend((0..k).rev().map(|j| b - j as f64 * dt).filter(|&e| e > a));
    }
    ends
}

/// Each varying load's total at the end (the reported state) into `applied` and its fixes' `held_load`.
fn totals_at_end(st: &Study, tr: Transient, loads: &mut Loads) -> Vec<[f64; 3]> {
    let Study { s, ctx, .. } = *st;
    let Loads { ref mut applied, ref mut held_load, ref timed, .. } = *loads;
    let body = usize::from(s.body.is_some());
    let c = Ctx { t: tr.duration, ..ctx.clone() };
    let mut totals = Vec::with_capacity(timed.len());
    for (li, _, held) in timed {
        let tt = s.loads[*li].total_t.as_ref().unwrap();
        let tot: [f64; 3] = std::array::from_fn(|d| crate::eval::eval_point(&tt[d], &c, [0.0; 3]));
        if let Some(e) = applied.get_mut(body + *li) {
            e.1 = tot;
        }
        for (w, share) in held_load.iter_mut().zip(held) {
            w[0] += tot[0] * share;
        }
        totals.push(tot);
    }
    totals
}

#[cfg(test)]
mod tests {
    use super::StepBasis;
    use crate::Physics;
    use crate::cells::{ALL, SimCell};
    use crate::element::{element_basis, full_moments};
    use crate::numerics::dot;
    use crate::system::System;

    /// A 4x4x4 heat cube with a uniform `C / dt` shift.
    fn heat_cube() -> System {
        let basis = element_basis(Physics::Heat);
        let k_ref = basis.matrix(Physics::Heat, &full_moments(), 1.0);
        let (nx, ny, nz) = (4i64, 4i64, 4i64);
        let nn = ((nx + 1) * (ny + 1) * (nz + 1)) as usize;
        let nid = |x: i64, y: i64, z: i64| (x + (nx + 1) * (y + (ny + 1) * z)) as u32;
        let mut cells = Vec::new();
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let nodes = std::array::from_fn(|k| nid(x + (k & 1) as i64, y + ((k >> 1) & 1) as i64, z + ((k >> 2) & 1) as i64));
                    cells.push(SimCell {
                        idx: [x, y, z],
                        nodes,
                        frac: 1.0,
                        coef: 10.0,
                        cut: u32::MAX,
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
            }
        }
        let mut sys = System::new(1, cells, vec![k_ref], Vec::new(), nn, &[], &[], 1, true);
        sys.shift = vec![5.0; nn];
        sys
    }

    #[test]
    fn step_basis_projects_in_a_norm_and_solves_in_span_with_zero_pcg_iters() {
        let sys = heat_cube();
        let nn = sys.ndofs;
        let mut sb = StepBasis::new(nn);
        let mut av = vec![0.0; nn];
        let mut known = Vec::new();
        for m in 0..4 {
            let v: Vec<f64> = (0..nn).map(|i| ((i as f64 + 1.0) * (m as f64 + 0.7)).sin()).collect();
            sb.add(&sys, &mut v.clone(), &mut av);
            known.push(v);
        }
        // Any linear combination in `span(known)` must be recovered to machine precision with `Some(res)`.
        let weights = [1.5, -0.7, 0.4, 2.1];
        let mut x_true = vec![0.0; nn];
        for (v, &w) in known.iter().zip(&weights) {
            for (o, &vi) in x_true.iter_mut().zip(v) {
                *o += w * vi;
            }
        }
        let mut b = vec![0.0; nn];
        sys.apply(&x_true, &mut b);
        let mut dx = vec![0.0; nn];
        let (projected, fast_res) = sb.project_and_check(&sys, &b, &mut dx, &mut av, 1e-6);
        assert!(projected);
        let res = fast_res.expect("exact in-span RHS should bypass PCG");
        assert!(res <= 1e-12, "in-span residual = {res:e}");
        let err = dx.iter().zip(&x_true).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        let norm = dot(&x_true, &x_true).sqrt();
        assert!(err <= 1e-12 * norm, "in-span solution rel err = {}", err / norm);
    }

    /// Building A u by subtracting stored products once left w 1.2e-5 off A v.
    #[test]
    fn step_basis_stores_a_v_itself_for_a_step_nearly_in_its_span() {
        let sys = heat_cube();
        let nn = sys.ndofs;
        let v1: Vec<f64> = (0..nn).map(|i| ((i as f64 + 1.0) * 0.7).sin()).collect();
        let noise: Vec<f64> = (0..nn).map(|i| ((i as f64 + 1.0) * 1.3).cos()).collect();
        for scale in [3e-11, 1e-10, 1e-9, 1e-7] {
            let mut sb = StepBasis::new(nn);
            let mut av = vec![0.0; nn];
            sb.add(&sys, &mut v1.clone(), &mut av);
            let mut dx: Vec<f64> = v1.iter().zip(&noise).map(|(a, b)| a + scale * b).collect();
            sb.add(&sys, &mut dx, &mut av);
            assert_eq!(sb.v.len(), 2, "scale {scale:e}: the step was dropped");
            for (v, w) in sb.v.iter().zip(&sb.w) {
                sys.apply(v, &mut av);
                let err = av.iter().zip(w).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
                let norm = dot(&av, &av).sqrt();
                assert!(err <= 1e-12 * norm, "scale {scale:e}: stored A v off by {:e}", err / norm);
            }
        }
    }

    #[test]
    fn step_basis_never_accepts_a_false_residual_near_the_constant_heat_mode() {
        let mut sys = heat_cube();
        sys.shift.fill(1e-10);
        let n = sys.ndofs;
        let mut sb = StepBasis::new(n);
        let mut ax = vec![0.0; n];
        sb.add(&sys, &mut vec![1.0; n], &mut ax);
        let mut dx = vec![0.0; n];
        let mut b = vec![0.0; n];
        let tol = 1e-6;
        for scale in [1.0, 1.1, 1.5, 2.7, 10.0] {
            b.iter_mut().zip(&sb.w[0]).for_each(|(b, &w)| *b = scale * w);
            let (projected, fast) = sb.project_and_check(&sys, &b, &mut dx, &mut ax, tol);
            assert!(projected);
            sys.apply(&dx, &mut ax);
            let r = (ax.iter().zip(&b).map(|(a, b)| (a - b).powi(2)).sum::<f64>() / dot(&b, &b)).sqrt();
            assert!(fast.is_none() || r <= tol, "accepted {fast:?} with true residual {r:e}");
        }
    }

    #[test]
    fn step_basis_stops_storing_history_when_even_one_pair_wont_fit() {
        let limit = super::STEP_BASIS_MAX_BYTES / size_of::<[f64; 2]>();
        assert_eq!(StepBasis::new(limit / 2 + 1).max_len, 1);
        assert_eq!(StepBasis::new(limit).max_len, 1);
        let mut sb = StepBasis::new(limit + 1);
        assert_eq!(sb.max_len, 0);
        let sys = heat_cube();
        let mut buf = vec![0.0; sys.ndofs];
        let dx = vec![1.0; sys.ndofs];
        sb.add(&sys, &mut dx.clone(), &mut buf);
        assert_eq!(sb.project_and_check(&sys, &dx, &mut buf, &mut vec![0.0; sys.ndofs], 1e-6), (false, None));
    }

    #[test]
    fn step_basis_caps_memory_at_large_ndofs_and_preserves_exact_a_v_on_eviction() {
        let large = StepBasis::new(1_000_000);
        let pair_bytes = 2 * 1_000_000 * std::mem::size_of::<f64>();
        assert!(large.max_len * pair_bytes <= super::STEP_BASIS_MAX_BYTES, "max_len={} exceeds {} bytes", large.max_len, super::STEP_BASIS_MAX_BYTES);
        assert!(large.max_len >= 4, "large problem still retains a useful step basis");

        // Force multiple evictions with buffer reuse and verify every stored `w_k == A v_k`.
        let sys = heat_cube();
        let nn = sys.ndofs;
        let mut sb = StepBasis::new(nn);
        sb.max_len = 4;
        let mut av = vec![0.0; nn];
        let mut dx = vec![0.0; nn];
        for m in 0..8 {
            let mut v: Vec<f64> = (0..nn).map(|i| ((i as f64 + 1.0) * (m as f64 + 0.53)).sin() + 0.2 * ((i as f64) * (m as f64 + 1.1)).cos()).collect();
            sys.apply(&v, &mut av);
            let _ = sb.project_and_check(&sys, &av, &mut dx, &mut vec![0.0; nn], 1e-6);
            sb.add(&sys, &mut v, &mut av);
            assert!(sb.v.len() <= sb.max_len);
            for (vk, wk) in sb.v.iter().zip(&sb.w) {
                sys.apply(vk, &mut av);
                let err = av.iter().zip(wk).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
                let norm = dot(&av, &av).sqrt();
                assert!(err <= 1e-12 * norm, "step {m}: stored A v off by {:e}", err / norm);
            }
        }
    }

    #[test]
    fn apply_unshifted_matches_system_without_shift() {
        let sys = heat_cube();
        let mut sys_no_shift = heat_cube();
        sys_no_shift.shift.clear();
        let x: Vec<f64> = (0..sys.ndofs).map(|i| ((i as f64 + 1.0) * 0.37).sin()).collect();
        let mut y_unshifted = vec![0.0; sys.ndofs];
        let mut y_ref = vec![0.0; sys.ndofs];
        sys.apply_unshifted(&x, &mut y_unshifted);
        sys_no_shift.apply(&x, &mut y_ref);
        let err = y_unshifted.iter().zip(&y_ref).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        let norm = dot(&y_ref, &y_ref).sqrt();
        assert!(err <= 1e-13 * norm, "apply_unshifted mismatch: {:e}", err / norm);
    }
}
