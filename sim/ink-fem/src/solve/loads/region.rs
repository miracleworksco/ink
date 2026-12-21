//! Region loads: a total spread over the material its region reaches.

use crate::Load;
use crate::cells::{K, place};
use crate::element::shape_n;
use crate::occupancy::at_xi;
use crate::report::{Gather, NamedMessage, Subject};
use crate::solve::assemble::{Mesh, Model};
use crate::solve::study::Study;
use crate::solve::{SolveError, torque_turn};
use crate::system::System;
use ink_core::interval::add_dir;
use ink_core::v3;
use rayon::prelude::*;

use super::{Loads, add_axis_moment};

pub(super) fn region_load(
    model: &Model,
    sys: &System,
    f: &mut [f64],
    f_loads_abs: &mut [f64],
    out: &mut Loads,
    li: usize,
    l: &Load,
    (dropped_cells, dropped_volume): (usize, f64),
) -> Result<(), SolveError> {
    let Model { st, mesh, .. } = *model;
    let Mesh { ref final_pos, nn, .. } = *mesh;
    let Study { s, ndof, h, ref grid, .. } = *st;
    let Loads { ref mut applied, ref mut applied_moments, ref mut held_load, ref mut held_moment, ref mut timed, ref mut landed, ref mut footprints, .. } = *out;
    let parts: Vec<Option<([f64; 8], f64)>> = sys
        .cells
        .par_iter()
        .map(|c| crate::solve::halt().map(|()| st.region_overlaps(&l.region, c.idx).then(|| model.sample_cell(c, Some(&l.region), None))))
        .collect::<Result<_, _>>()?;
    let vol: f64 = parts.iter().flatten().map(|p| p.1).sum();
    if vol <= 0.0 {
        if dropped_cells > 0 {
            return Err(SolveError::named(
                s,
                NamedMessage::with_subject(
                    "load '",
                    Subject::Load(li),
                    format!(
                        "' region holds no material joined to a support: {dropped_cells} cells ({dropped_volume:.4} mm3) joined to no fix were dropped as \
                         floating, and the load lies on none of the rest (a part parted from the one held: a pin in a clearance hole, a gap the \
                         cells part). Join it to the held part with material, or hold it"
                    ),
                ),
            ));
        }
        let near = parts.iter().flatten().count();
        if near > 0 {
            return Err(SolveError::named(
                s,
                NamedMessage::with_subject(
                    "load '",
                    Subject::Load(li),
                    format!(
                        "' region lies in {near} cells but on none of their samples ({K} a side, {} mm apart on cells of {h} mm): it is smaller \
                         than the cells can see where they fall. Refine (res r) until a sample lies in it, or give the region the size of what presses there",
                        h / K as f64
                    ),
                ),
            ));
        }
        return Err(SolveError::named(s, NamedMessage::with_subject("load '", Subject::Load(li), "' region contains no material")));
    }
    landed[li] = parts.iter().enumerate().filter_map(|(ci, p)| p.as_ref().map(|p| (ci, p.1))).filter(|p| p.1 > 0.0).collect();
    let mut footprint = Gather::new();
    for (c, p) in sys.cells.iter().zip(&parts) {
        let Some((nodal, v)) = p.as_ref().filter(|p| p.1 > 0.0) else { continue };
        let (ctr, size) = place(grid, c);
        footprint.cell(ctr, size);
        footprint.volume += v;
        for k in 0..8 {
            footprint.weigh(final_pos[c.nodes[k] as usize], nodal[k]);
        }
    }
    footprints.push(footprint.footprint((s.lo, s.hi)));
    if let Some(tq) = l.torque {
        let mut wn = vec![0.0; nn];
        for (c, p) in sys.cells.iter().zip(&parts) {
            let Some((nodal, _)) = p else { continue };
            for k in 0..8 {
                wn[c.nodes[k] as usize] += nodal[k];
            }
        }
        let nodes: Vec<(u32, f64)> = (0..nn as u32).map(|n| (n, wn[n as usize])).filter(|n| n.1 != 0.0).collect();
        let (centre, omega) = torque_turn(&nodes, |n| final_pos[n as usize], tq);
        let turn = |n: usize| v3::cross(omega, v3::sub(final_pos[n], centre));
        let mut total_m = [0.0; 3];
        for &(n, w) in &nodes {
            let (pos, fv) = (final_pos[n as usize], v3::scale(turn(n as usize), w));
            for d in 0..3 {
                let dof = n as usize * ndof + d;
                f[dof] += fv[d];
                f_loads_abs[dof] = add_dir(f_loads_abs[dof], fv[d].abs(), true);
                add_axis_moment(ndof, &mut total_m, pos, d, fv[d]);
            }
        }
        for (i, (c, p)) in sys.cells.iter().zip(&parts).enumerate() {
            if p.is_none() {
                continue;
            }
            for d in 0..3 {
                for (fi, xi, w) in model.held_still(c, i, d, Some(&l.region), None) {
                    for k in 0..8 {
                        let n = c.nodes[k] as usize;
                        let v = turn(n)[d] * w * shape_n(k, xi);
                        let dof = n * ndof + d;
                        f[dof] -= v;
                        f_loads_abs[dof] = add_dir(f_loads_abs[dof], v.abs(), true);
                        held_load[fi][d] += v;
                        add_axis_moment(ndof, &mut held_moment[fi], final_pos[n], d, v);
                    }
                }
            }
        }
        applied.push((l.name.clone(), [0.0; 3]));
        applied_moments.push(total_m);
        return Ok(());
    }
    if l.total_t.is_some() {
        let mut unit = vec![0.0; nn];
        let mut held = vec![0.0; s.fixes.len()];
        for (i, (c, p)) in sys.cells.iter().zip(&parts).enumerate() {
            let Some((nodal, _)) = p else { continue };
            for k in 0..8 {
                unit[c.nodes[k] as usize] += nodal[k] / vol;
            }
            for (fi, xi, w) in model.held_still(c, i, 0, Some(&l.region), None) {
                for k in 0..8 {
                    unit[c.nodes[k] as usize] -= w / vol * shape_n(k, xi);
                }
                held[fi] += w / vol;
            }
        }
        sys.fold(&mut unit, 1);
        timed.push((li, unit, held));
        applied.push((l.name.clone(), [0.0; 3]));
        applied_moments.push([0.0; 3]);
        return Ok(());
    }
    let mut total_m = [0.0; 3];
    for (i, (c, p)) in sys.cells.iter().zip(&parts).enumerate() {
        let Some((nodal, _)) = p else { continue };
        let (ctr, size) = place(grid, c);
        for k in 0..8 {
            let pos = final_pos[c.nodes[k] as usize];
            for d in 0..ndof {
                let v = l.total[d] * nodal[k] / vol;
                let dof = c.nodes[k] as usize * ndof + d;
                f[dof] += v;
                f_loads_abs[dof] = add_dir(f_loads_abs[dof], v.abs(), true);
                add_axis_moment(ndof, &mut total_m, pos, d, v);
            }
        }
        for d in (0..ndof).filter(|&d| l.total[d] != 0.0) {
            for (fi, xi, w) in model.held_still(c, i, d, Some(&l.region), None) {
                for k in 0..8 {
                    let dof = c.nodes[k] as usize * ndof + d;
                    let v = l.total[d] * w / vol * shape_n(k, xi);
                    f[dof] -= v;
                    f_loads_abs[dof] = add_dir(f_loads_abs[dof], v.abs(), true);
                }
                held_load[fi][d] += l.total[d] * w / vol;
                add_axis_moment(ndof, &mut held_moment[fi], at_xi(ctr, size, xi), d, l.total[d] * w / vol);
            }
        }
    }
    applied.push((l.name.clone(), l.total));
    applied_moments.push(total_m);
    Ok(())
}
