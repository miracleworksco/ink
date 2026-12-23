use super::*;
use ink_kernel::mesh::analyze;
use std::collections::HashMap;

mod flat;
mod probes;

#[test]
fn collar_checks_plane_inherited_from_removed_vertex() {
    let pos = [[0.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.01], [0.0, 1.0, 0.0]];
    let mut state = State::new(&pos, pos.to_vec(), vec![[0, 2, 3]]);
    state.planes = Arc::from([([0.0, 0.0, 1.0], 0.0)]);
    state.vert_planes[0] = [0, NONE, NONE];
    state.plane_eps = 1e-6;
    state.tol = 0.1;
    let old = [pos[0], pos[2], pos[3]];
    let new = [pos[1], pos[2], pos[3]];
    assert!(!state.keeps_planar_collar(0, 1, [1, 2, 3], old, new, normal(old), normal(new)));
}

#[test]
fn snapping_rejects_inverted_collinear_sliver() {
    let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.01], [2.0, 0.0, 0.02], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-2.0, 0.0, 0.0], [-1.0, -1.0, 0.0], [-1.0, 0.0, 0.0]];
    let tris = vec![[0, 1, 2], [2, 0, 3], [0, 1, 4], [7, 0, 4], [7, 4, 5], [7, 5, 6], [7, 6, 0]];
    let mut state = State::new(&pos, pos.to_vec(), tris);
    state.fixed = vec![true, false, true, true, true, true, true, false];
    let original = state.tri([0, 1, 2]);
    let inverted = [pos[0], [1.0, 0.0, 0.0], pos[2]];
    assert!(!has_area(original, normal(original)));
    assert!(dot(normal(inverted), normal(state.tri([2, 0, 3]))) < 0.0);

    state.snap_planar_rims(0.015, None);

    assert_eq!(state.planes.len(), 1);
    assert_eq!(state.pos[1], pos[1]);

    let mut tris = state.tris;
    tris[0].swap(1, 2);
    let mut state = State::new(&pos, pos.to_vec(), tris);
    state.fixed = vec![true, false, true, true, true, true, true, false];
    state.snap_planar_rims(0.015, None);
    assert_eq!(state.pos[1], inverted[1]);
}

#[test]
fn snapping_refuses_to_flatten_an_inverted_triangle_into_a_coplanar_fold() {
    // Vertices 0..=4 form a flat patch on z = 0 (strict interior vertex 0, normal +z).
    // Collar triangle (1, 5, 6) has normal nearly +z (> COS_COLLAR), so z = 0 floods
    // to vertex 5. Triangle (2, 1, 5) lies on the same side of edge (1, 2) as (0, 1, 2)
    // with normal -z, so snapping vertex 5 onto z = 0 would fold (2, 1, 5) 180 degrees
    // onto (0, 1, 2).
    let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.2, 0.2, 0.002], [0.2, -0.2, 0.002]];
    let tris = vec![
        [0, 1, 2],
        [0, 2, 3],
        [0, 3, 4],
        [0, 4, 1],
        // Inverted cap triangle sharing edge (1, 2) with (0, 1, 2), and collar triangle (1, 5, 6).
        [2, 1, 5],
        [1, 5, 6],
    ];
    let mut state = State::new(&pos, pos.to_vec(), tris);
    state.fixed = vec![false, true, true, true, true, false, true];
    state.snap_planar_rims(0.01, None);
    assert!(
        ink_kernel::mesh::folded_faces(&Mesh { verts: state.pos.clone(), tris: state.tris.clone() }, ink_kernel::mesh::Coordinates::Binary, || false).unwrap().is_none(),
        "snap_planar_rims must not create a coplanar fold"
    );
}

fn subdivided_box(wx: f64, wy: f64, h: f64, nx: usize, ny: usize, nz: usize, rim_dz: impl Fn(usize, usize) -> f64) -> Mesh {
    let mut idx: HashMap<(usize, usize, usize), u32> = HashMap::new();
    let mut verts: Vec<V3> = Vec::new();
    let mut vert = |ix: usize, iy: usize, iz: usize| -> u32 {
        *idx.entry((ix, iy, iz)).or_insert_with(|| {
            let x = -0.5 * wx + wx * (ix as f64 / nx as f64);
            let y = -0.5 * wy + wy * (iy as f64 / ny as f64);
            let mut z = h * (iz as f64 / nz as f64);
            if iz == nz && (ix == 0 || ix == nx || iy == 0 || iy == ny) {
                z += rim_dz(ix, iy);
            }
            let id = verts.len() as u32;
            verts.push([x, y, z]);
            id
        })
    };
    let mut tris: Vec<[u32; 3]> = Vec::new();
    for ix in 0..nx {
        for iy in 0..ny {
            let (a, b, c, d) = (vert(ix, iy, nz), vert(ix + 1, iy, nz), vert(ix + 1, iy + 1, nz), vert(ix, iy + 1, nz));
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (vert(ix, iy, 0), vert(ix + 1, iy, 0), vert(ix + 1, iy + 1, 0), vert(ix, iy + 1, 0));
            tris.extend([[a, c, b], [a, d, c]]);
        }
    }
    for ix in 0..nx {
        for iz in 0..nz {
            let (a, b, c, d) = (vert(ix, 0, iz), vert(ix + 1, 0, iz), vert(ix + 1, 0, iz + 1), vert(ix, 0, iz + 1));
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (vert(ix, ny, iz), vert(ix + 1, ny, iz), vert(ix + 1, ny, iz + 1), vert(ix, ny, iz + 1));
            tris.extend([[a, c, b], [a, d, c]]);
        }
    }
    for iy in 0..ny {
        for iz in 0..nz {
            let (a, b, c, d) = (vert(nx, iy, iz), vert(nx, iy + 1, iz), vert(nx, iy + 1, iz + 1), vert(nx, iy, iz + 1));
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (vert(0, iy, iz), vert(0, iy + 1, iz), vert(0, iy + 1, iz + 1), vert(0, iy, iz + 1));
            tris.extend([[a, c, b], [a, d, c]]);
        }
    }
    Mesh { verts, tris }
}

fn subdivided_cylinder(r: f64, h: f64, n_theta: usize, n_r: usize, n_z: usize, rim_dz: impl Fn(usize) -> f64) -> Mesh {
    let mut verts: Vec<V3> = Vec::new();
    let top_c = verts.len() as u32;
    verts.push([0.0, 0.0, h]);
    let bot_c = verts.len() as u32;
    verts.push([0.0, 0.0, 0.0]);

    let mut top_ring = vec![vec![0u32; n_theta]; n_r + 1];
    let mut bot_ring = vec![vec![0u32; n_theta]; n_r + 1];
    for ir in 1..=n_r {
        let rad = r * (ir as f64 / n_r as f64);
        for it in 0..n_theta {
            let ang = std::f64::consts::TAU * (it as f64 / n_theta as f64);
            let (x, y) = (rad * ang.cos(), rad * ang.sin());
            let dz = if ir == n_r { rim_dz(it) } else { 0.0 };
            top_ring[ir][it] = verts.len() as u32;
            verts.push([x, y, h + dz]);
            bot_ring[ir][it] = verts.len() as u32;
            verts.push([x, y, 0.0]);
        }
    }
    let mut wall = vec![vec![0u32; n_theta]; n_z + 1];
    for it in 0..n_theta {
        wall[0][it] = bot_ring[n_r][it];
        wall[n_z][it] = top_ring[n_r][it];
    }
    for iz in 1..n_z {
        let z = h * (iz as f64 / n_z as f64);
        for it in 0..n_theta {
            let ang = std::f64::consts::TAU * (it as f64 / n_theta as f64);
            wall[iz][it] = verts.len() as u32;
            verts.push([r * ang.cos(), r * ang.sin(), z]);
        }
    }
    let mut tris: Vec<[u32; 3]> = Vec::new();
    for it in 0..n_theta {
        let it1 = (it + 1) % n_theta;
        tris.push([top_c, top_ring[1][it], top_ring[1][it1]]);
        tris.push([bot_c, bot_ring[1][it1], bot_ring[1][it]]);
        for ir in 1..n_r {
            let (a, b, c, d) = (top_ring[ir][it], top_ring[ir + 1][it], top_ring[ir + 1][it1], top_ring[ir][it1]);
            tris.extend([[a, b, c], [a, c, d]]);
            let (a, b, c, d) = (bot_ring[ir][it], bot_ring[ir + 1][it], bot_ring[ir + 1][it1], bot_ring[ir][it1]);
            tris.extend([[a, c, b], [a, d, c]]);
        }
        for iz in 0..n_z {
            let (a, b, c, d) = (wall[iz][it], wall[iz][it1], wall[iz + 1][it1], wall[iz + 1][it]);
            tris.extend([[a, b, c], [a, c, d]]);
        }
    }
    Mesh { verts, tris }
}

fn rot(p: V3) -> V3 {
    let (a, b, c) = (0.61f64, 0.43f64, 0.87f64);
    let (sa, ca, sb, cb, sc, cc) = (a.sin(), a.cos(), b.sin(), b.cos(), c.sin(), c.cos());
    let p1 = [p[0], ca * p[1] - sa * p[2], sa * p[1] + ca * p[2]];
    let p2 = [cb * p1[0] + sb * p1[2], p1[1], -sb * p1[0] + cb * p1[2]];
    [cc * p2[0] - sc * p2[1], sc * p2[0] + cc * p2[1], p2[2]]
}

fn tilted(p: V3) -> V3 {
    let r = rot(p);
    [r[0] + 13.7, r[1] - 4.2, r[2] + 8.1]
}

fn brute_max_dist(out: &Mesh, pts: &[V3]) -> f64 {
    let nears: Vec<Near> = out.tris.iter().map(|t| Near::new(t.map(|i| out.verts[i as usize]))).collect();
    pts.iter().map(|&p| nears.iter().map(|n| n.dist2(p)).fold(f64::INFINITY, f64::min).sqrt()).fold(0.0, f64::max)
}

/// `simplify(m, tol, field, None, keep, None)`, checked a closed manifold that keeps every
/// input vertex within `tol`, by its own bound and by brute force.
fn simplified(m: &Mesh, tol: f64, field: Option<Field>, keep: &[bool], label: &str) -> Simplified {
    let s = simplify(m, tol, field, None, keep, None);
    let a = analyze(&s.mesh);
    assert_eq!((a.boundary_edges, a.nonmanifold_edges, a.shells.len()), (0, 0, 1), "{label}: closed manifold");
    assert!(s.moved.iter().all(|&d| d <= tol + 1e-12), "{label}: moved bound violated");
    assert!(brute_max_dist(&s.mesh, &m.verts) <= tol + 1e-9, "{label}: brute-force distance exceeded tol");
    s
}

/// Asserts `s` has under `1 / ratio` of `m`'s triangles.
fn assert_reduced(s: &Simplified, m: &Mesh, ratio: usize, label: &str) {
    assert!(s.mesh.tris.len() * ratio < m.tris.len(), "{label}: weak reduction: {} of {}", s.mesh.tris.len(), m.tris.len());
}

/// The triangles facing within ~8 degrees of `n`, each asserted to lie within 1e-5 of the plane `n.p + d = 0`.
fn on_plane(m: &Mesh, n: V3, d: f64, label: &str) -> usize {
    let mut count = 0;
    for t in &m.tris {
        let p = t.map(|i| m.verts[i as usize]);
        let tn = normal(p);
        let l = norm(tn);
        if l > 0.0 && dot(tn, n) / l > 0.99 {
            count += 1;
            for v in p {
                let err = (dot(n, v) + d).abs();
                assert!(err < 1e-5, "{label}: vertex {v:?} off plane by {err}");
            }
        }
    }
    count
}

#[test]
fn seq_and_par_collapse_loops_produce_bit_identical_meshes() {
    let m = subdivided_cylinder(10.0, 20.0, 24, 6, 8, |it| if it % 2 == 0 { 0.02 } else { -0.01 });
    let field = |pts: &[V3]| -> Vec<f64> {
        pts.iter()
            .map(|&[x, y, z]| {
                let r = (x * x + y * y).sqrt() - 10.0;
                r.max(-z).max(z - 20.0)
            })
            .collect()
    };
    let run_with = |grain: usize| {
        let mut s = State::new(&m.verts, m.verts.clone(), m.tris.clone());
        s.snap_planar_rims(0.05, Some(&field));
        s.init_quadrics();
        s.grain = grain;
        s.run(0.05, Some(&field));
        s.finish()
    };
    let seq = run_with(usize::MAX);
    let par = run_with(4);
    assert_eq!(seq.mesh.tris, par.mesh.tris);
    assert_eq!(seq.mesh.verts.len(), par.mesh.verts.len());
    for (a, b) in seq.mesh.verts.iter().zip(&par.mesh.verts) {
        assert_eq!(a.map(f64::to_bits), b.map(f64::to_bits));
    }
    assert_eq!(seq.moved.iter().map(|x| x.to_bits()).collect::<Vec<_>>(), par.moved.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
}
