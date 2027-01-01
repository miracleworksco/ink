use super::*;
use crate::Physics;
use crate::cells::ALL;
use crate::element::{element_basis, full_moments};

fn make_grid_system(nx: i64, ny: i64, nz: i64, with_cut: bool, with_slit: bool) -> System {
    let basis = element_basis(Physics::Elastic { nu: 0.3 });
    let k_full = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 0.5);
    let mut k_cut = Vec::new();
    let stride = 24 * 24;
    let nn_base = ((nx + 1) * (ny + 1) * (nz + 1)) as usize;
    let mut next_node = nn_base as u32;
    let nid = |x: i64, y: i64, z: i64| (x + (nx + 1) * (y + (ny + 1) * z)) as u32;
    // Optional slit duplicates one node on the positive-z half of the center plane.
    let slit_node = if with_slit {
        let s = next_node;
        next_node += 1;
        Some(s)
    } else {
        None
    };
    let mut cells = Vec::new();
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let mut nodes = [0u32; 8];
                for k in 0..8usize {
                    let gx = x + (k & 1) as i64;
                    let gy = y + ((k >> 1) & 1) as i64;
                    let gz = z + ((k >> 2) & 1) as i64;
                    let mut n = nid(gx, gy, gz);
                    if let Some(sn) = slit_node
                        && z >= nz / 2
                        && gx == nx / 2
                        && gy == ny / 2
                        && gz == nz / 2 + 1
                    {
                        n = sn;
                    }
                    nodes[k] = n;
                }
                let is_cut = with_cut && x == 2 && y == 2 && z == 2;
                let cut = if is_cut {
                    let id = (k_cut.len() / stride) as u32;
                    k_cut.extend(k_full.iter().map(|v| v * 0.37));
                    id
                } else {
                    u32::MAX
                };
                cells.push(SimCell {
                    idx: [x, y, z],
                    nodes,
                    frac: if is_cut { 0.37 } else { 1.0 },
                    coef: 1.0e3,
                    cut,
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
    System::new(3, cells, vec![k_full], k_cut, next_node as usize, &[], &[], 1, true)
}

#[test]
fn interior_stencil_matches_ebe() {
    for (with_cut, with_slit) in [(false, false), (true, false), (false, true), (true, true)] {
        let sys = make_grid_system(6, 6, 6, with_cut, with_slit);
        assert!(sys.fast.is_some(), "expected fast_op on 6x6x6 grid");
        assert!(matches!(sys.fast.as_ref(), Some(FastOp::Dof3 { stencil: Some(_), .. })), "expected interior stencil on 6x6x6 grid");
        let n = sys.ndofs;
        let x0: Vec<f64> = (0..n).map(|i| (i as f64 * 0.37).sin() + 0.25 * (i as f64 * 1.13).cos()).collect();
        let x1: Vec<f64> = (0..n).map(|i| (i as f64 * 0.71).cos() - 0.5 * (i as f64 * 0.19).sin()).collect();
        let (mut y0_st, mut y1_st) = (vec![0.0; n], vec![0.0; n]);
        sys.applies_precond([&x0, &x1], [&mut y0_st, &mut y1_st]);
        let mut y_single_st = vec![0.0; n];
        sys.applies_precond([&x0], [&mut y_single_st]);

        let (mut y0_ebe, mut y1_ebe) = (vec![0.0; n], vec![0.0; n]);
        sys.applies([&x0, &x1], [&mut y0_ebe, &mut y1_ebe]);

        for (label, got, want) in [("m2[0]", &y0_st, &y0_ebe), ("m2[1]", &y1_st, &y1_ebe), ("m1", &y_single_st, &y0_ebe)] {
            let norm = want.iter().map(|v| v * v).sum::<f64>().sqrt();
            let diff = got.iter().zip(want).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
            assert!(diff <= 1e-13 * norm, "cut={with_cut} slit={with_slit} {label}: rel diff = {}", diff / norm);
        }
    }
}

#[test]
fn fast_op_matches_ebe_with_hanging_nodes() {
    let basis = element_basis(Physics::Elastic { nu: 0.3 });
    let k_l0 = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 0.5);
    let k_l1 = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 0.25);
    // 4x4x4 base grid with cell (2,2,2) replaced by 2 refined subcells having hanging nodes whose masters overlap cell corners.
    let (nx, ny, nz) = (4i64, 4i64, 4i64);
    let nid = |x: i64, y: i64, z: i64| (x + (nx + 1) * (y + (ny + 1) * z)) as u32;
    let mut next_node = ((nx + 1) * (ny + 1) * (nz + 1)) as u32;
    let mut cells = Vec::new();
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                if x == 2 && y == 2 && z == 2 {
                    continue;
                }
                let nodes = std::array::from_fn(|k| nid(x + (k & 1) as i64, y + ((k >> 1) & 1) as i64, z + ((k >> 2) & 1) as i64));
                cells.push(SimCell {
                    idx: [x, y, z],
                    nodes,
                    frac: 1.0,
                    coef: 1.0e3,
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
    // Add a refined level-1 cell at (2,2,2), sub=[0,0,0]: corner 0 is shared with coarse nid(2,2,2),
    // corners 1..7 are hanging on the coarse cell's corners.
    let mut hang = Vec::new();
    let mut sub_nodes = [0u32; 8];
    let coarse_c: [u32; 8] = std::array::from_fn(|k| nid(2 + (k & 1) as i64, 2 + ((k >> 1) & 1) as i64, 2 + ((k >> 2) & 1) as i64));
    sub_nodes[0] = coarse_c[0];
    for k in 1..8usize {
        let hn = next_node;
        next_node += 1;
        sub_nodes[k] = hn;
        let tx = if (k & 1) != 0 { 0.5 } else { 0.0 };
        let ty = if ((k >> 1) & 1) != 0 { 0.5 } else { 0.0 };
        let tz = if ((k >> 2) & 1) != 0 { 0.5 } else { 0.0 };
        let wx = [1.0 - tx, tx];
        let wy = [1.0 - ty, ty];
        let wz = [1.0 - tz, tz];
        let mut masters = Vec::new();
        for m in 0..8usize {
            let w = wx[m & 1] * wy[(m >> 1) & 1] * wz[(m >> 2) & 1];
            if w > 0.0 {
                masters.push((coarse_c[m], w));
            }
        }
        hang.push((hn, masters));
    }
    cells.push(SimCell {
        idx: [2, 2, 2],
        nodes: sub_nodes,
        frac: 1.0,
        coef: 1.0e3,
        cut: u32::MAX,
        tape: None,
        mult: 1.0,
        nu: 0.3,
        mat: 1,
        material: None,
        mask: ALL,
        level: 1,
        sub: [0; 3],
        lam: None,
    });
    let sys = System::new(3, cells, vec![k_l0, k_l1], Vec::new(), next_node as usize, &hang, &[], 2, true);
    assert!(sys.fast.is_some());
    let n = sys.ndofs;
    let x: Vec<f64> = (0..n).map(|i| (i as f64 * 0.41).sin() + 0.3 * (i as f64 * 0.93).cos()).collect();
    let mut y_fast = vec![99.0; n]; // non-zero sentinel to verify full overwrite + hanging zeroing
    sys.applies_precond([&x], [&mut y_fast]);
    let mut y_ebe = vec![0.0; n];
    sys.apply(&x, &mut y_ebe);
    let norm = y_ebe.iter().map(|v| v * v).sum::<f64>().sqrt();
    let diff = y_fast.iter().zip(&y_ebe).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
    assert!(diff <= 1e-13 * norm, "hanging fast_op rel diff = {}", diff / norm);
}

/// A release (zero but at its fix's dofs) applied at those dofs alone, and whole terms applied
/// together, give each dof the sum the terms give one at a time over every dof.
#[test]
fn terms_applied_where_they_are_not_zero_or_together_are_as_each_alone() {
    // Past `PAR_DOFS` and under it.
    for dims in [(40, 30, 12), (6, 6, 6)] {
        let mut sys = make_grid_system(dims.0, dims.1, dims.2, false, false);
        let n = sys.ndofs;
        let wave = |a: f64, b: f64| -> Vec<f64> { (0..n).map(|i| (i as f64 * a).sin() + b).collect() };
        // Across several of `dot`'s chunks, and none of others.
        let few = |from: usize, every: usize| -> Vec<f64> { (0..n).map(|i| if i >= from && i < from + n / 2 && i % every == 0 { (i as f64 * 0.3).cos() } else { 0.0 }).collect() };
        let terms = vec![(-1.0, few(100, 97)), (0.5, wave(0.37, 0.1)), (2.0, wave(0.11, -0.2)), (-0.25, few(n / 3, 41)), (1.5, wave(0.53, 0.0))];
        let x = wave(0.71, 0.05);
        let mut want = vec![0.0; n];
        sys.apply(&x, &mut want);
        for (w, g) in &terms {
            let c = w * dot(g, &x);
            want.iter_mut().zip(g).for_each(|(y, g)| *y += c * g);
        }
        sys.lowrank = terms.into();
        assert_eq!(sys.lowrank.each().map(|t| t.2.is_some()).collect::<Vec<_>>(), [true, false, false, true, false]);
        let mut got = vec![0.0; n];
        sys.apply(&x, &mut got);
        assert!(got.iter().zip(&want).all(|(a, b)| a.to_bits() == b.to_bits()), "{dims:?}: the exact product");
        let mut fast = vec![0.0; n];
        sys.applies_precond([&x], [&mut fast]);
        let mut bare = vec![0.0; n];
        sys.lowrank = Terms::default();
        sys.applies_precond([&x], [&mut bare]);
        for (w, g) in [(-1.0, few(100, 97)), (0.5, wave(0.37, 0.1)), (2.0, wave(0.11, -0.2)), (-0.25, few(n / 3, 41)), (1.5, wave(0.53, 0.0))] {
            let c = w * dot(&g, &x);
            bare.iter_mut().zip(&g).for_each(|(y, g)| *y += c * g);
        }
        assert!(fast.iter().zip(&bare).all(|(a, b)| a.to_bits() == b.to_bits()), "{dims:?}: the preconditioner's product");
    }
}

#[test]
fn thermal_fast_op_runs_and_csr1_match_ebe_apply() {
    let basis = element_basis(Physics::Heat);
    let k_full = basis.matrix(Physics::Heat, &full_moments(), 0.5);
    let (nx, ny, nz) = (10i64, 6i64, 6i64);
    let nn = ((nx + 1) * (ny + 1) * (nz + 1)) as usize;
    let nid = |x: i64, y: i64, z: i64| (x + (nx + 1) * (y + (ny + 1) * z)) as u32;
    let mut k_cut = Vec::new();
    let mut cells = Vec::new();
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let mut nodes = [0u32; 8];
                for k in 0..8usize {
                    nodes[k] = nid(x + (k & 1) as i64, y + ((k >> 1) & 1) as i64, z + ((k >> 2) & 1) as i64);
                }
                let is_cut = x == 3 && y == 2 && z == 2;
                let cut = if is_cut {
                    let id = (k_cut.len() / 64) as u32;
                    k_cut.extend(k_full.iter().map(|v| v * 0.42));
                    id
                } else {
                    u32::MAX
                };
                cells.push(SimCell {
                    idx: [x, y, z],
                    nodes,
                    frac: if is_cut { 0.42 } else { 1.0 },
                    coef: 25.0,
                    cut,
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
    let mut sys = System::new(1, cells, vec![k_full], k_cut, nn, &[], &[], 1, true);
    assert!(matches!(sys.fast.as_ref(), Some(FastOp::Dof1 { stencil: Some(_), .. })), "expected a thermal stencil alongside the cut cell");
    let x: Vec<f64> = (0..nn).map(|i| (i as f64 * 0.37).sin() + 0.5 * (i as f64 * 0.13).cos()).collect();
    let mut y_fast = vec![99.0; nn];
    sys.apply(&x, &mut y_fast);
    sys.fast = None;
    let mut y_ebe = vec![0.0; nn];
    sys.apply(&x, &mut y_ebe);
    let norm = y_ebe.iter().map(|v| v * v).sum::<f64>().sqrt();
    let diff = y_fast.iter().zip(&y_ebe).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
    assert!(diff <= 1e-13 * norm, "thermal fast_op rel diff = {}", diff / norm);

    // Also verify fused diagonal shift in `apply_stencil1` + `apply_csr1` against EBE `apply`.
    sys.rebuild_fast_op();
    sys.shift = (0..nn).map(|i| 1.5 + 0.1 * (i % 7) as f64).collect();
    let mut y_fast_sh = vec![-77.0; nn];
    sys.apply(&x, &mut y_fast_sh);
    sys.fast = None;
    let mut y_ebe_sh = vec![0.0; nn];
    sys.apply(&x, &mut y_ebe_sh);
    let norm_sh = y_ebe_sh.iter().map(|v| v * v).sum::<f64>().sqrt();
    let diff_sh = y_fast_sh.iter().zip(&y_ebe_sh).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
    assert!(diff_sh <= 1e-13 * norm_sh, "shifted thermal fast_op rel diff = {}", diff_sh / norm_sh);

    // The element path (also used below 32 nodes) must omit C/dt even when adding it
    // and subtracting it again would erase the entire conductive product.
    sys.shift.fill(1e25);
    sys.apply_unshifted(&x, &mut y_ebe_sh);
    assert!(y_ebe_sh == y_ebe, "large shift changed the unshifted element product");
}

#[test]
fn add_cut_cell_delta_matches_rebuild_fast_op() {
    let mut sys = make_grid_system(6, 5, 5, true, false);
    assert!(sys.has_fast_op());
    let cut_ci = sys.cells.iter().position(|c| c.cut != u32::MAX).expect("cut cell");
    let mut delta = [0.0; 576];
    for i in 0..8 {
        for j in 0..8 {
            let v = if i == j { 12.5 } else { -1.25 };
            for d in 0..3 {
                delta[(j * 3 + d) * 24 + i * 3 + d] = v * (d as f64 + 1.0);
            }
        }
    }
    assert!(sys.add_cut_cell_delta(cut_ci, &delta));
    let n = sys.ndofs;
    let x: Vec<f64> = (0..n).map(|i| (i as f64 * 0.29).sin()).collect();
    let mut y_inc = vec![0.0; n];
    sys.applies_precond([&x], [&mut y_inc]);
    sys.rebuild_fast_op();
    let mut y_ref = vec![0.0; n];
    sys.applies_precond([&x], [&mut y_ref]);
    let norm = y_ref.iter().map(|v| v * v).sum::<f64>().sqrt();
    let diff = y_inc.iter().zip(&y_ref).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
    assert!(diff <= 1e-13 * norm, "incremental cut delta rel diff = {}", diff / norm);
}
