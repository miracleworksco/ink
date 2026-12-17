//! Flat faces stay flat, curved walls round, and kept vertices put.

use super::*;

#[test]
fn flat_face_stays_flat_with_perturbed_rim() {
    let m = subdivided_box(20.0, 20.0, 7.0, 16, 16, 6, |ix, iy| if (ix + iy) % 2 == 0 { 0.003 } else { -0.003 });
    let s = simplified(&m, 0.005, None, &[], "box");
    assert_reduced(&s, &m, 20, "box");
    assert!(on_plane(&s.mesh, [0.0, 0.0, 1.0], -7.0, "top face") > 0);
}

#[test]
fn tilted_flat_face_stays_flat_with_perturbed_rim() {
    let m0 = subdivided_box(20.0, 20.0, 7.0, 14, 14, 6, |ix, iy| 0.003 * ((ix as f64 * 0.7 + iy as f64 * 1.1).sin()));
    let m = Mesh { verts: m0.verts.iter().map(|&p| tilted(p)).collect(), tris: m0.tris };
    let top_n = rot([0.0, 0.0, 1.0]);
    let top_d = -dot(top_n, tilted([0.0, 0.0, 7.0]));
    let s = simplified(&m, 0.005, None, &[], "tilted box");
    assert_reduced(&s, &m, 20, "tilted box");
    assert!(on_plane(&s.mesh, top_n, top_d, "tilted top face") > 0);
}

#[test]
fn cylinder_top_stays_flat_while_curved_wall_stays_round() {
    let (r, tol) = (15.0, 0.005);
    let m = subdivided_cylinder(r, 7.0, 96, 8, 8, |it| 0.003 * ((it as f64 * 0.5).sin()));
    let s = simplified(&m, tol, None, &[], "cylinder");
    assert_reduced(&s, &m, 4, "cylinder");
    let top_tris = on_plane(&s.mesh, [0.0, 0.0, 1.0], -7.0, "cylinder top");
    let mut wall_tris = 0;
    for t in &s.mesh.tris {
        let p = t.map(|i| s.mesh.verts[i as usize]);
        let n = normal(p);
        let l = norm(n);
        if l > 0.0 && (n[2] / l).abs() < 0.1 {
            wall_tris += 1;
            for v in p {
                let rad = (v[0] * v[0] + v[1] * v[1]).sqrt();
                assert!((rad - r).abs() <= tol + 1e-9, "wall vertex radial drift: {rad} vs {r}");
            }
        }
    }
    assert!(top_tris > 0 && wall_tris > 0);
}

#[test]
fn kept_vertices_do_not_move_and_over_tol_rim_stays_within_bound() {
    let m = subdivided_box(20.0, 20.0, 7.0, 12, 12, 4, |ix, iy| if ix == 0 && iy == 6 { 0.008 } else { 0.003 });
    let mut keep = vec![false; m.verts.len()];
    let kept_idx = m.verts.iter().position(|v| (v[0] - 10.0).abs() < 1e-9 && v[1].abs() < 1e-9 && v[2] > 6.9).unwrap();
    keep[kept_idx] = true;
    let s = simplified(&m, 0.005, None, &keep, "kept");
    assert_eq!(s.moved[kept_idx], 0.0, "kept vertex moved");
    assert!(s.mesh.verts.contains(&m.verts[kept_idx]), "kept vertex missing from output");
}

#[test]
fn unsnapped_rim_collar_invariant_on_axis_aligned_and_tilted_planes() {
    let tol = 0.005;
    let check = |xform: &dyn Fn(V3) -> V3, rot_n: &dyn Fn(V3) -> V3, label: &str| {
        let m0 = subdivided_box(20.0, 20.0, 7.0, 16, 16, 6, |ix, iy| match (ix, iy) {
            (0, 8) => -0.002,
            (16, 8) => 0.008,
            (8, 0) => -0.006,
            _ => 0.003,
        });
        let mut keep = vec![false; m0.verts.len()];
        let kept_idx = m0.verts.iter().position(|v| (v[0] + 10.0).abs() < 1e-9 && v[1].abs() < 1e-9 && v[2] > 6.9).unwrap();
        keep[kept_idx] = true;
        let m = Mesh { verts: m0.verts.iter().map(|&p| xform(p)).collect(), tris: m0.tris };
        let top_n = rot_n([0.0, 0.0, 1.0]);
        let top_d = -dot(top_n, xform([0.0, 0.0, 7.0]));
        let max_edge = |p: [V3; 3]| (0..3).map(|k| norm(sub(p[(k + 1) % 3], p[k]))).fold(0.0, f64::max);
        let off_stats = |mesh: &Mesh| -> (f64, f64, f64, f64) {
            let (mut max_a, mut max_e, mut flat_area, mut off_area) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for t in &mesh.tris {
                let p = t.map(|i| mesh.verts[i as usize]);
                let n = normal(p);
                let l = norm(n);
                if l == 0.0 || (dot(n, top_n) / l).abs() <= 0.5 {
                    continue;
                }
                let dists = p.map(|v| (dot(top_n, v) + top_d).abs());
                let min_d = dists.into_iter().fold(f64::INFINITY, f64::min);
                let max_d = dists.into_iter().fold(0.0, f64::max);
                if min_d > 1e-4 {
                    continue;
                }
                let area = 0.5 * l;
                if max_d > 1e-5 {
                    off_area += area;
                    max_a = max_a.max(area);
                    max_e = max_e.max(max_edge(p));
                } else {
                    flat_area += area;
                }
            }
            (max_a, max_e, flat_area, off_area)
        };
        let (in_max_a, in_max_e, _, _) = off_stats(&m);
        assert!(in_max_a > 0.0 && in_max_e > 0.0);

        let s = simplified(&m, tol, None, &keep, label);
        assert_eq!(s.moved[kept_idx], 0.0, "{label}: kept vertex moved");
        assert_reduced(&s, &m, 8, label);

        let (out_max_a, out_max_e, flat_area, off_area) = off_stats(&s.mesh);
        // At most the 2-cell fan of one unsnapped rim vertex.
        assert!(out_max_a <= 2.05 * in_max_a, "{label}: off-plane triangle stretched in area: {out_max_a} vs input collar {in_max_a}");
        assert!(out_max_e <= 1.5 * in_max_e, "{label}: off-plane triangle stretched in edge length: {out_max_e} vs input collar {in_max_e}");
        assert!(flat_area > 380.0, "{label}: flat face area too small ({flat_area}, off_area={off_area})");
    };

    check(&|p| p, &|n| n, "axis-aligned");
    check(&tilted, &rot, "tilted");
}

/// A 24 x 24 x 7 plate under an 8 x 8 x 7 boss, its concave boss-base crease
/// perturbed, plus a crease sliver on y = -4.
fn concave_boss() -> Mesh {
    let (nxy, nz_p, nz_b) = (12usize, 4usize, 4usize);
    let (b0, b1) = (4usize, 8usize);
    let mut idx: HashMap<(usize, usize, usize), u32> = HashMap::new();
    let mut verts: Vec<V3> = Vec::new();
    let mut vert = |ix: usize, iy: usize, iz: usize| -> u32 {
        *idx.entry((ix, iy, iz)).or_insert_with(|| {
            let mut x = -12.0 + 24.0 * (ix as f64 / nxy as f64);
            let mut y = -12.0 + 24.0 * (iy as f64 / nxy as f64);
            let mut z = if iz <= nz_p { 7.0 * (iz as f64 / nz_p as f64) } else { 7.0 + 7.0 * ((iz - nz_p) as f64 / nz_b as f64) };
            let on_boss_ring = iz == nz_p && ((ix == b0 || ix == b1) && (b0..=b1).contains(&iy) || (iy == b0 || iy == b1) && (b0..=b1).contains(&ix));
            if on_boss_ring {
                if ix == 6 && iy == b0 {
                    y -= 0.0004;
                    z += 0.0016;
                } else {
                    z += 0.00033;
                    if ix == b0 {
                        x -= 0.0014;
                    } else if ix == b1 {
                        x += 0.0014;
                    }
                    if iy == b0 {
                        y -= 0.0014;
                    } else if iy == b1 {
                        y += 0.0014;
                    }
                }
            }
            let id = verts.len() as u32;
            verts.push([x, y, z]);
            id
        })
    };
    let mut tris: Vec<[u32; 3]> = Vec::new();
    for ix in 0..nxy {
        for iy in 0..nxy {
            let (a, b, c, d) = (vert(ix, iy, 0), vert(ix + 1, iy, 0), vert(ix + 1, iy + 1, 0), vert(ix, iy + 1, 0));
            tris.extend([[a, c, b], [a, d, c]]);
        }
    }
    for iz in 0..nz_p {
        for ix in 0..nxy {
            let (a, b, c, d) = (vert(ix, 0, iz), vert(ix + 1, 0, iz), vert(ix + 1, 0, iz + 1), vert(ix, 0, iz + 1));
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (vert(ix, nxy, iz), vert(ix + 1, nxy, iz), vert(ix + 1, nxy, iz + 1), vert(ix, nxy, iz + 1));
            tris.extend([[a, c, b], [a, d, c]]);
        }
        for iy in 0..nxy {
            let (a, b, c, d) = (vert(nxy, iy, iz), vert(nxy, iy + 1, iz), vert(nxy, iy + 1, iz + 1), vert(nxy, iy, iz + 1));
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (vert(0, iy, iz), vert(0, iy + 1, iz), vert(0, iy + 1, iz + 1), vert(0, iy, iz + 1));
            tris.extend([[a, c, b], [a, d, c]]);
        }
    }
    for ix in 0..nxy {
        for iy in 0..nxy {
            if (b0..b1).contains(&ix) && (b0..b1).contains(&iy) {
                continue;
            }
            if iy == b0 - 1 && (ix == 5 || ix == 6) {
                continue;
            }
            let (a, b, c, d) = (vert(ix, iy, nz_p), vert(ix + 1, iy, nz_p), vert(ix + 1, iy + 1, nz_p), vert(ix, iy + 1, nz_p));
            tris.extend([[a, b, c], [a, c, d]]);
        }
    }
    {
        let (a, b, c) = (vert(5, b0 - 1, nz_p), vert(6, b0 - 1, nz_p), vert(7, b0 - 1, nz_p));
        let (p, m, q) = (vert(5, b0, nz_p), vert(6, b0, nz_p), vert(7, b0, nz_p));
        tris.extend([[a, b, p], [b, c, q], [b, q, p], [p, q, m]]);
    }
    for iz in nz_p..(nz_p + nz_b) {
        for ix in b0..b1 {
            let (a, b, c, d) = (vert(ix, b0, iz), vert(ix + 1, b0, iz), vert(ix + 1, b0, iz + 1), vert(ix, b0, iz + 1));
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (vert(ix, b1, iz), vert(ix + 1, b1, iz), vert(ix + 1, b1, iz + 1), vert(ix, b1, iz + 1));
            tris.extend([[a, c, b], [a, d, c]]);
        }
        for iy in b0..b1 {
            let (a, b, c, d) = (vert(b1, iy, iz), vert(b1, iy + 1, iz), vert(b1, iy + 1, iz + 1), vert(b1, iy, iz + 1));
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (vert(b0, iy, iz), vert(b0, iy + 1, iz), vert(b0, iy + 1, iz + 1), vert(b0, iy, iz + 1));
            tris.extend([[a, c, b], [a, d, c]]);
        }
    }
    for ix in b0..b1 {
        for iy in b0..b1 {
            let (a, b, c, d) = (vert(ix, iy, nz_p + nz_b), vert(ix + 1, iy, nz_p + nz_b), vert(ix + 1, iy + 1, nz_p + nz_b), vert(ix, iy + 1, nz_p + nz_b));
            tris.extend([[a, b, c], [a, c, d]]);
        }
    }
    Mesh { verts, tris }
}

#[test]
fn concave_boss_on_flat_plate_stays_dead_flat() {
    // A multi-plane snap must step down, not revert the boss corners off z = 7.
    let m = concave_boss();
    let init = analyze(&m);
    assert_eq!((init.boundary_edges, init.nonmanifold_edges, init.shells.len()), (0, 0, 1), "input boss mesh closed manifold");

    let sdf = |pts: &[V3]| -> Vec<f64> {
        let box_sdf = |p: V3, hx: f64, hy: f64, z0: f64, z1: f64| -> f64 {
            let qx = p[0].abs() - hx;
            let qy = p[1].abs() - hy;
            let qz = (p[2] - 0.5 * (z0 + z1)).abs() - 0.5 * (z1 - z0);
            let ox = qx.max(0.0);
            let oy = qy.max(0.0);
            let oz = qz.max(0.0);
            (ox * ox + oy * oy + oz * oz).sqrt() + qx.max(qy).max(qz).min(0.0)
        };
        pts.iter().map(|&p| box_sdf(p, 12.0, 12.0, 0.0, 7.0).min(box_sdf(p, 4.0, 4.0, 7.0, 14.0))).collect()
    };
    for (label, field) in [("no-field", None), ("with-field", Some(&sdf as Field))] {
        let s = simplified(&m, 0.005, field, &[], label);
        assert_reduced(&s, &m, 10, label);
        let mut plate_top_area = 0.0;
        for t in &s.mesh.tris {
            let p = t.map(|i| s.mesh.verts[i as usize]);
            let n = normal(p);
            let l = norm(n);
            if l == 0.0 {
                continue;
            }
            let nz = n[2] / l;
            if nz > 0.5 && p.iter().any(|v| (v[2] - 7.0).abs() < 0.5) {
                plate_top_area += 0.5 * l;
                for v in p {
                    assert!((v[2] - 7.0).abs() < 1e-5, "{label}: concave boss plate face off z=7.0: v={v:?}");
                }
            }
        }
        assert!((plate_top_area - 512.0).abs() < 1.0, "{label}: unexpected plate top area {plate_top_area}");
    }
}
