//! Open port mouths: the cells a flow's solver strips at its ports, filled back in for display.

use super::{finite3, norm3};

/// Identify exact stripped port-region cells: `NaN` cells in `sol.velocity` whose centers lie
/// strictly inside both the flow's fluid shape (`shape < 0`) and at least one port region (`region < 0`).
/// This cleanly distinguishes genuine open port mouths from solid metal walls AND from outer
/// bounding-box padding air cells (which sit outside `shape`).
pub(super) fn compute_flow_port_mask(
    doc: &ink::lang::Doc,
    ctx: &ink::eval::Ctx,
    shape_node: ink::graph::NodeId,
    port_nodes: &[ink::graph::NodeId],
    sol: &ink::flow::Solution,
) -> Vec<bool> {
    let [nx, ny, nz] = sol.dims;
    // A grid the velocities do not fill masks nothing (`extrapolate_port_mouths` ignores a mask of another length).
    let Some(n) = nx.checked_mul(ny).and_then(|v| v.checked_mul(nz)).filter(|&n| n == sol.velocity.len()) else { return Vec::new() };
    let mut mask = vec![false; n];
    if n == 0 || port_nodes.is_empty() {
        return mask;
    }
    let shape_tape = ink::tape::Tape::new(&doc.g, shape_node);
    let port_tapes: Vec<_> = port_nodes.iter().map(|&r| ink::tape::Tape::new(&doc.g, r)).collect();
    for iz in 0..nz {
        let z = sol.origin[2] + (iz as f64 + 0.5) * sol.h;
        for iy in 0..ny {
            let y = sol.origin[1] + (iy as f64 + 0.5) * sol.h;
            for ix in 0..nx {
                let idx = ix + nx * (iy + ny * iz);
                if finite3(sol.velocity[idx]) {
                    continue;
                }
                let p = [sol.origin[0] + (ix as f64 + 0.5) * sol.h, y, z];
                if ink::eval::eval_point(&shape_tape, ctx, p) < 0.0 && port_tapes.iter().any(|pt| ink::eval::eval_point(pt, ctx, p) < 0.0) {
                    mask[idx] = true;
                }
            }
        }
    }
    mask
}

/// Continue velocity and pressure cleanly across stripped open port-mouth slabs so cut-planes
/// and streamlines meet the solid port faces flush without seams, blotches, or air overhang.
///
/// When `port_mask` is supplied (exact `shape < 0 && any(port < 0)` geometry mask), ONLY genuine
/// stripped port cells are filled — never interior solid walls, T-junction corners, or trailing
/// bounding-box air padding — and every wall-corner column of narrow branches is included.
/// Pulling velocity from 2 cells inward and averaging transverse cross-section pressure across
/// the port mouth eliminates LBM boundary-skin jumps, checkerboard wall-pressure ringing, and
/// hard black caps at narrow branch outlets.
pub(super) fn extrapolate_port_mouths(dims: [usize; 3], vel: &mut [[f64; 3]], press: &mut [f64], layers: usize, port_mask: Option<&[bool]>) {
    let [nx, ny, nz] = dims;
    let Some(n) = nx.checked_mul(ny).and_then(|v| v.checked_mul(nz)) else { return };
    if n == 0 || vel.len() != n || press.len() != n || layers == 0 {
        return;
    }
    let port_mask = port_mask.filter(|m| m.len() == n);
    let is_fin = finite3;
    let max_spd = vel.iter().filter(|&&u| is_fin(u)).map(|&u| norm3(u)).fold(0.0f64, f64::max);
    if max_spd <= 1e-9 {
        return;
    }
    let spd_thresh = 0.015 * max_spd;
    let orig_v = vel.to_vec();
    let orig_p = press.to_vec();

    let cell = |(qx, qy, qz): (isize, isize, isize)| -> Option<usize> {
        let inside = qx >= 0 && qx < nx as isize && qy >= 0 && qy < ny as isize && qz >= 0 && qz < nz as isize;
        inside.then(|| qx as usize + nx * (qy as usize + ny * qz as usize))
    };
    let step_idx = |ix: usize, iy: usize, iz: usize, dir: [isize; 3], k: isize| cell((ix as isize + dir[0] * k, iy as isize + dir[1] * k, iz as isize + dir[2] * k));

    // Return how many stripped port cells lie directly ahead of `(ix, iy, iz)` along `out_dir`.
    // With exact `port_mask`, count contiguous `port_mask` NaN cells (stopping strictly before
    // any padding air or solid wall cell). Without `port_mask`, fall back to outer grid-face slabs.
    let open_port_depth = |ix: usize, iy: usize, iz: usize, out_dir: [isize; 3]| -> Option<usize> {
        if let Some(mask) = port_mask {
            let mut port_steps = 0usize;
            for step in 1..=(layers as isize + 1) {
                match step_idx(ix, iy, iz, out_dir, step) {
                    Some(qidx) if !is_fin(orig_v[qidx]) && mask[qidx] => {
                        port_steps += 1;
                    }
                    _ => break,
                }
            }
            return (port_steps >= 1 && port_steps <= layers).then_some(port_steps);
        }
        let mut nan_steps = 0usize;
        for step in 1..=(layers as isize + 1) {
            match step_idx(ix, iy, iz, out_dir, step) {
                None => return (nan_steps >= 1 && nan_steps <= layers).then_some(nan_steps),
                Some(qidx) => {
                    if is_fin(orig_v[qidx]) {
                        return None;
                    }
                    nan_steps += 1;
                }
            }
        }
        None
    };

    // Transverse local cross-section mean pressure at a slice `k` cells inward along `in_dir`,
    // smoothing out 1-cell LBM wall-corner pressure ringing in narrow branches.
    let cross_section_pressure = |ix: usize, iy: usize, iz: usize, axis: usize, in_dir: [isize; 3], k: isize| -> Option<f64> {
        let cx = ix as isize + in_dir[0] * k;
        let cy = iy as isize + in_dir[1] * k;
        let cz = iz as isize + in_dir[2] * k;
        let mut sum = 0.0f64;
        let mut cnt = 0.0f64;
        for dt1 in -2..=2isize {
            for dt2 in -2..=2isize {
                let q = match axis {
                    0 => (cx, cy + dt1, cz + dt2),
                    1 => (cx + dt1, cy, cz + dt2),
                    _ => (cx + dt1, cy + dt2, cz),
                };
                let Some(qidx) = cell(q) else { continue };
                if is_fin(orig_v[qidx]) && orig_p[qidx].is_finite() {
                    sum += orig_p[qidx];
                    cnt += 1.0;
                }
            }
        }
        (cnt > 0.0).then_some(sum / cnt)
    };

    let dirs: [([isize; 3], usize); 6] = [([-1, 0, 0], 0), ([1, 0, 0], 0), ([0, -1, 0], 1), ([0, 1, 0], 1), ([0, 0, -1], 2), ([0, 0, 1], 2)];

    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let idx = ix + nx * (iy + ny * iz);
                let u0 = orig_v[idx];
                if !is_fin(u0) {
                    continue;
                }
                let spd = norm3(u0);
                if port_mask.is_none() && spd < spd_thresh {
                    continue;
                }
                for (out_dir, axis) in dirs {
                    let Some(depth) = open_port_depth(ix, iy, iz, out_dir) else { continue };
                    if port_mask.is_none() && u0[axis].abs() < 0.45 * spd {
                        continue;
                    }
                    let in_dir = [-out_dir[0], -out_dir[1], -out_dir[2]];
                    let in1 = step_idx(ix, iy, iz, in_dir, 1).filter(|&i| is_fin(orig_v[i]));
                    let in2 = step_idx(ix, iy, iz, in_dir, 2).filter(|&i| is_fin(orig_v[i]));
                    let Some(dev_idx) = in2.or(in1) else { continue };
                    let v_dev = orig_v[dev_idx];
                    // Smooth out the 1-cell LBM port-BC velocity jump at `idx` and continue cleanly to the port mouth.
                    vel[idx] = v_dev;

                    // Uniform cross-section monotone pressure ramp across the last 2 interior cells + port mouth
                    // (eliminates narrow-branch wall ringing and hard black caps at 0 Pa outlets).
                    let p_bc = cross_section_pressure(ix, iy, iz, axis, in_dir, 0).unwrap_or(0.0);
                    let p_in2 = cross_section_pressure(ix, iy, iz, axis, in_dir, 2).unwrap_or(p_bc);
                    let total_steps = (2 + depth) as f64;
                    let p_at_in1 = p_in2 + (p_bc - p_in2) * (1.0 / total_steps);
                    let p_at_skin = p_in2 + (p_bc - p_in2) * (2.0 / total_steps);
                    if let Some(i2) = in2 {
                        press[i2] = p_in2;
                    }
                    if let Some(i1) = in1 {
                        press[i1] = p_at_in1;
                    }
                    press[idx] = p_at_skin;

                    for step in 1..=depth as isize {
                        let Some(qidx) = step_idx(ix, iy, iz, out_dir, step) else { break };
                        vel[qidx] = v_dev;
                        let t = (2.0 + step as f64) / total_steps;
                        press[qidx] = p_in2 + (p_bc - p_in2) * t;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_extrapolation_stops_before_padding_air_and_covers_slow_wall_corners() {
        // 11-cell pipe along +X: ix=0,1 inlet port; ix=2..=7 solved fluid; ix=8,9 outlet port; ix=10 padding air outside fluid.
        let dims = [11usize, 3, 3];
        let [nx, ny, nz] = dims;
        let n = nx * ny * nz;
        let mut vel = vec![[f64::NAN; 3]; n];
        let mut press = vec![f64::NAN; n];
        let mut mask = vec![false; n];
        for iz in 0..nz {
            for iy in 0..ny {
                let is_corner = (iy == 0 || iy == 2) && (iz == 0 || iz == 2);
                let vx = if is_corner { 0.5 } else { 200.0 }; // slow corner < 0.015 * max_spd
                for ix in 0..nx {
                    let idx = ix + nx * (iy + ny * iz);
                    if (2..=7).contains(&ix) {
                        vel[idx] = [vx, 0.0, 0.0];
                        press[idx] = (7 - ix) as f64 * 10.0;
                    } else if ix <= 1 || ix == 8 || ix == 9 {
                        mask[idx] = true;
                    }
                    // ix == 10 stays NaN AND mask == false (padding air cell past outlet face).
                }
            }
        }
        extrapolate_port_mouths(dims, &mut vel, &mut press, 4, Some(&mask));
        for iz in 0..nz {
            for iy in 0..ny {
                let idx_in = nx * (iy + ny * iz);
                let idx_out = 9 + nx * (iy + ny * iz);
                let idx_air = 10 + nx * (iy + ny * iz);
                assert!(vel[idx_in][0].is_finite() && press[idx_in].is_finite(), "inlet port (iy={iy}, iz={iz}) must be filled including slow corners");
                assert!(vel[idx_out][0].is_finite() && press[idx_out].is_finite(), "outlet port (iy={iy}, iz={iz}) must be filled including slow corners");
                assert!(vel[idx_air][0].is_nan() && press[idx_air].is_nan(), "padding air cell ix=10 must never be filled");
            }
        }
    }
}
