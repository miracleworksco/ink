use super::*;

mod closest;
mod sample;

fn coin_of(n: usize) -> Vec<[V3; 3]> {
    let rim = |k: usize, z: f64| -> V3 {
        let a = 2.0 * std::f64::consts::PI * (k % n) as f64 / n as f64;
        [10.0 * a.cos(), 10.0 * a.sin(), z]
    };
    let mut t = Vec::new();
    for k in 0..n {
        t.push([[0.0, 0.0, 1.0], rim(k, 1.0), rim(k + 1, 1.0)]);
        t.push([[0.0, 0.0, 0.0], rim(k + 1, 0.0), rim(k, 0.0)]);
        t.push([rim(k, 0.0), rim(k + 1, 0.0), rim(k + 1, 1.0)]);
        t.push([rim(k, 0.0), rim(k + 1, 1.0), rim(k, 1.0)]);
    }
    t
}

fn coin() -> Vec<[V3; 3]> {
    coin_of(720)
}

/// A turn about z then x that leaves a coin's faces off every axis.
fn coin_turn(p: V3) -> V3 {
    let (ca, sa) = (0.73_f64.cos(), 0.73_f64.sin());
    let (cb, sb) = (1.11_f64.cos(), 1.11_f64.sin());
    let [x, y, z] = [p[0] * ca - p[1] * sa, p[0] * sa + p[1] * ca, p[2]];
    [x, y * cb - z * sb, y * sb + z * cb]
}

/// The tetrahedron (or sliver) on a, b, c, d, wound as every test here winds it.
fn tet(a: V3, b: V3, c: V3, d: V3) -> [[V3; 3]; 4] {
    [[a, b, c], [a, d, b], [a, c, d], [b, d, c]]
}

/// A 64-bit LCG from `s`: its next state, a call.
fn lcg(mut s: u64) -> impl FnMut() -> u64 {
    move || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        s
    }
}

/// `sample`'s point `n` (x fastest): its indices and position.
fn grid_point(n: usize, origin: V3, h: f64, dims: [usize; 3]) -> ([usize; 3], V3) {
    let [i, j, k] = [n % dims[0], n / dims[0] % dims[1], n / (dims[0] * dims[1])];
    ([i, j, k], [origin[0] + h * i as f64, origin[1] + h * j as f64, origin[2] + h * k as f64])
}

/// Asserts each sampled value is, to the bit, `signed` at its point, and with
/// `brute` its magnitude also a scan of every triangle's distance.
fn assert_signed(md: &MeshDistance, vals: &[f64], origin: V3, h: f64, dims: [usize; 3], brute: bool, label: &str) {
    for (n, &v) in vals.iter().enumerate() {
        let (ijk, p) = grid_point(n, origin, h, dims);
        if brute {
            assert_eq!(v.abs().to_bits(), brute_d(md, p).to_bits(), "{label} abs mismatch at {ijk:?} {p:?}");
        }
        let s = md.signed(p);
        assert_eq!(v.to_bits(), s.to_bits(), "{label} signed mismatch at {ijk:?} {p:?}: sample {v}, signed {s}");
    }
}

fn brute_d(md: &MeshDistance, p: V3) -> f64 {
    md.tris
        .iter()
        .map(|t| {
            let v = t.map(|i| md.verts[i as usize]);
            let q = closest_on_triangle(p, v[0], v[1], v[2]).0;
            dot(sub(p, q), sub(p, q))
        })
        .fold(f64::INFINITY, f64::min)
        .sqrt()
}

fn hollow_cup(r_out: f64, wall: f64, height: f64, n: usize) -> Vec<[V3; 3]> {
    let r_in = r_out - wall;
    let ring = |r: f64, z: f64, i: usize| -> V3 {
        let a = 2.0 * std::f64::consts::PI * (i % n) as f64 / n as f64;
        [r * a.cos(), r * a.sin(), z]
    };
    let mut tris = Vec::new();
    let quad = |tris: &mut Vec<[V3; 3]>, a: V3, b: V3, c: V3, d: V3| {
        tris.push([a, b, c]);
        tris.push([a, c, d]);
    };
    for i in 0..n {
        let j = (i + 1) % n;
        quad(&mut tris, ring(r_out, 0.0, i), ring(r_out, 0.0, j), ring(r_out, height, j), ring(r_out, height, i));
        quad(&mut tris, ring(r_in, wall, i), ring(r_in, height, i), ring(r_in, height, j), ring(r_in, wall, j));
        quad(&mut tris, ring(r_in, height, i), ring(r_out, height, i), ring(r_out, height, j), ring(r_in, height, j));
        tris.push([[0.0, 0.0, 0.0], ring(r_out, 0.0, j), ring(r_out, 0.0, i)]);
        tris.push([[0.0, 0.0, wall], ring(r_in, wall, i), ring(r_in, wall, j)]);
    }
    tris
}

fn unscaled_tri_box_d(md: &MeshDistance, t: u32, p: V3, slack: f64) -> f64 {
    let axes = md.tri_axes(t);
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for c in md.corners(t) {
        for a in 0..3 {
            let x = dot(axes[a], c);
            lo[a] = lo[a].min(x);
            hi[a] = hi[a].max(x);
        }
    }
    let mut d2 = 0.0;
    for a in 0..3 {
        let x = dot(axes[a], p);
        let e = (lo[a] - slack - x).max(x - (hi[a] + slack)).max(0.0);
        d2 += e * e;
    }
    d2.sqrt()
}

#[test]
fn block_reach_uses_the_farthest_corner_from_the_hit() {
    let md = MeshDistance::new(&[[[-8.0, -8.0, 0.0], [8.0, -8.0, 0.0], [0.0, 8.0, 0.0]]]);
    let b = Block::of([-1.0, -1.0, 3.0], [1.0, 1.0, 5.0]);
    let centre = md.closest_seeded(b.c, 0);
    let reach = md.block_reach(&b, centre);
    assert!(reach >= 27.0f64.sqrt(), "reach misses the farthest corner: {reach}");
    assert!(reach < 5.5, "reach is still as wide as the centre distance plus the half-diagonal: {reach}");
}

#[test]
fn a_blocks_candidates_keep_the_nearest_thin_triangle() {
    let a = [-2.8977450831680853, -3.149304231523823, 4.1636086179063545];
    let b = [-7.726046376475313, -4.309005578162985, -5.142638580228725];
    let c = [-7.378670127498295, -4.225570277481827, -4.4730936361585885];
    let d = [-7.378670229554812, -4.225570145124801, -4.473093193836915];
    let md = MeshDistance::new(&tet(a, b, c, d));
    assert_eq!(md.odd_edges(), 0);
    let (origin, h, dims) = ([-7.2046590605025855, -4.183785961964447, -4.137683642101432], 9.999999999999999e-6, [4, 4, 4]);
    assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, false, "");
}

#[test]
fn a_grid_near_slivers_measures_few_triangles_a_point() {
    let md = MeshDistance::new(&coin());
    assert!(md.closed);
    let (origin, h, dims) = ([2.0191, 2.0137, -0.3191], 0.05, [24, 24, 32]);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let (values, measured) = pool.install(|| {
        MEASURED.with(|m| m.set(0));
        let (v, unclear) = md.sample(origin, h, dims);
        assert_eq!(unclear, 0);
        (v, MEASURED.with(|m| m.get()))
    });
    assert_signed(&md, &values, origin, h, dims, false, "");
    let points = values.len();
    assert!(measured < 8 * points, "{measured} triangles measured for {points} points");
}

#[test]
fn a_block_near_too_many_triangles_reads_as_signed() {
    let md = MeshDistance::new(&coin_of(2400));
    let (origin, h, dims) = ([-0.4019, -0.3987, 0.1013], 0.05, [16, 16, 16]);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let (values, unclear, asked) = pool.install(|| {
        ASKED.with(|m| m.set(0));
        let (v, unclear) = md.sample(origin, h, dims);
        (v, unclear, ASKED.with(|m| m.get()))
    });
    assert!(asked > 0, "no point asked the tree");
    assert_eq!(unclear, 0);
    assert_signed(&md, &values, origin, h, dims, false, "");
}

#[test]
fn a_grid_with_overflowing_f32_bounds_reads_as_signed() {
    let scale = 1e19;
    let far = [[-2.0, -2.0, 3.0], [8.0, -2.0, 3.0], [3.0, 4.0, 3.0]];
    let filler = [[-2.0, -2.0, 5.0], [8.0, -2.0, 5.0], [3.0, 4.0, 5.0]];
    for half_width in [0.25, 0.125] {
        let near = [[6.0 - half_width, -0.125, 1.0], [6.0 + half_width, -0.125, 1.0], [6.0, 0.125, 1.0]];
        let tris: Vec<_> = [far, far, near, near].into_iter().chain(std::iter::repeat_n(filler, 4096)).map(|t| t.map(|p| p.map(|x| x * scale))).collect();
        let md = MeshDistance::new(&tris);
        assert!(md.closed);
        let (samples, unclear) = md.sample([0.0; 3], 2.0 * scale, [4, 1, 1]);
        assert_eq!(unclear, 0);
        let exact = md.signed([6.0 * scale, 0.0, 0.0]);
        assert_eq!(exact, scale);
        assert_eq!(samples[3], exact, "final sample disagrees with the BVH at half-width {half_width}");
    }
}

#[test]
fn a_blocks_reach_keeps_a_tied_triangle_on_a_tiny_grid() {
    let tet = |apex: V3, sign: f64| -> [[V3; 3]; 4] {
        let b = [apex[0] + sign * 1.0, apex[1] + sign * 0.2, apex[2] + sign * 0.2];
        let c = [apex[0] + sign * 0.2, apex[1] + sign * 1.0, apex[2] + sign * 0.2];
        let d = [apex[0] + sign * 0.2, apex[1] + sign * 0.2, apex[2] + sign * 1.0];
        if sign < 0.0 { [[apex, b, c], [apex, c, d], [apex, d, b], [b, d, c]] } else { [[apex, c, b], [apex, d, c], [apex, b, d], [b, c, d]] }
    };
    let mut tris = Vec::new();
    tris.extend_from_slice(&tet([1.5658009414360923, -2.827669168683515, -2.0668825626934093], -1.0));
    tris.extend_from_slice(&tet([3.6435262642795645, -0.7499438458400433, 0.010842760150062785], 1.0));
    let md = MeshDistance::new(&tris);
    let (origin, h, dims) = ([2.604663576492978, -1.7888065336266292, -1.0280199276365236], 8.788283415904935e-9, [4, 4, 4]);
    assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, false, "");
}

#[test]
fn a_rotated_coins_closest_matches_a_linear_scan() {
    let tris: Vec<[V3; 3]> = coin_of(120).into_iter().map(|t| t.map(coin_turn)).collect();
    let md = MeshDistance::new(&tris);
    for k in 0..64 {
        let a = 2.0 * std::f64::consts::PI * (k as f64 + 0.37) / 64.0;
        let p = coin_turn([6.3 * a.cos(), 6.3 * a.sin(), if k % 2 == 0 { 1.21 } else { -0.35 }]);
        let got = md.closest(p).0;
        let brute = tris
            .iter()
            .map(|v| {
                let q = closest_on_triangle(p, v[0], v[1], v[2]).0;
                dot(sub(p, q), sub(p, q))
            })
            .fold(f64::INFINITY, f64::min);
        assert_eq!(got.to_bits(), brute.to_bits(), "at {p:?}: tree {got}, brute {brute}");
    }
}

#[test]
fn a_search_beside_slanted_slivers_measures_few_triangles() {
    let md = MeshDistance::new(&coin());
    let points: Vec<V3> = (0..64)
        .map(|k| {
            let a = 2.0 * std::f64::consts::PI * (k as f64 + 0.37) / 64.0;
            [6.3 * a.cos(), 6.3 * a.sin(), 1.21]
        })
        .collect();
    MEASURED.with(|m| m.set(0));
    for p in &points {
        assert!((md.closest(*p).0.sqrt() - 0.21).abs() < 1e-9);
    }
    let measured = MEASURED.with(|m| m.get());
    assert!(measured < 60 * points.len(), "{measured} triangles measured for {} points", points.len());
}

#[test]
fn a_triangles_turned_box_is_no_farther_than_it() {
    let mut next = lcg(7);
    let mut rnd = move || (next() >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
    let mut tris = Vec::new();
    for k in 0..600 {
        let a: V3 = std::array::from_fn(|_| 40.0 * rnd());
        let (e, f): (V3, V3) = (std::array::from_fn(|_| rnd()), std::array::from_fn(|_| rnd()));
        let (along, across) = [(0.3, 1.0), (1.0, 1e-3), (1e-6, 1e-7)][k % 3];
        let b = std::array::from_fn(|x| a[x] + 20.0 * e[x]);
        let c = std::array::from_fn(|x| a[x] + 20.0 * along * e[x] + across * f[x]);
        tris.push([a, b, c]);
    }
    let md = MeshDistance::new(&tris);
    let boxes = md.turned_boxes();
    let slack = md.slack();
    for (k, &t) in md.order.iter().enumerate() {
        let v = md.tris[t as usize].map(|i| md.verts[i as usize]);
        for _ in 0..40 {
            let p: V3 = std::array::from_fn(|x| v[0][x] + 30.0 * rnd());
            let q = closest_on_triangle(p, v[0], v[1], v[2]).0;
            let d = norm(sub(p, q));
            let exact_box = unscaled_tri_box_d(&md, t, p, slack);
            let boxed = tri_box_d2(&boxes[k], p, [0.0; 3]).1.sqrt();
            let allow = 1e-12 * (1.0 + p.iter().fold(0.0f64, |m, x| m.max(x.abs()))).max(slack);
            assert!(exact_box <= d + allow, "triangle {v:?}, at {p:?}: exact box {exact_box}, triangle {d}");
            assert!(boxed <= d + allow, "triangle {v:?}, at {p:?}: box {boxed}, triangle {d}");
        }
    }
}

#[test]
fn a_collinear_triangles_turned_box_does_not_overstate_distance() {
    let a = [0.0, 0.0, 0.0];
    let b = [-1.4106750339264432e-7, 3.9357405707513915e-8, 9.999999999999998];
    let c = b.map(|x| 7.0 * x);
    let p = [-13.362115160553245, 1.6076857713522974, -11.63492542356469];
    let exact = norm(sub(p, closest_on_triangle(p, a, b, c).0));

    let dir = sub(a, p);
    let dir_n = norm(dir);
    let u = dir.map(|x| x / dir_n);
    let cube_tris = |corner: V3| -> Vec<[V3; 3]> {
        let other: V3 = std::array::from_fn(|i| corner[i] + u[i].signum());
        let [x0, y0, z0] = std::array::from_fn(|i| corner[i].min(other[i]));
        let [x1, y1, z1] = std::array::from_fn(|i| corner[i].max(other[i]));
        let pts = [[x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]];
        let faces = [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [2, 3, 7], [2, 7, 6], [1, 2, 6], [1, 6, 5], [0, 4, 7], [0, 7, 3]];
        faces.iter().map(|&[i, j, k]| [pts[i], pts[j], pts[k]]).collect()
    };
    for gap in [2e-8, 5e-8, 1e-7] {
        let corner = std::array::from_fn(|i| p[i] + (exact + gap) * u[i]);
        let mut tris = vec![[a, b, c], [a, c, b]];
        tris.extend(cube_tris(corner));
        let md = MeshDistance::new(&tris);
        let boxes = md.turned_boxes();
        let slack = md.slack();
        let allow = 1e-12 * (1.0 + p.iter().fold(0.0f64, |m, x| m.max(x.abs())));
        for (k, &t) in md.order.iter().enumerate() {
            if t < 2 {
                let exact_box = unscaled_tri_box_d(&md, t, p, slack);
                let boxed = tri_box_d2(&boxes[k], p, [0.0; 3]).1.sqrt();
                assert!(exact_box <= exact + allow, "collinear exact box {exact_box} > exact {exact} + {allow}");
                assert!(boxed <= exact + allow, "collinear box {boxed} > exact {exact} + {allow}");
            }
        }
        for seed in 0..tris.len() as u32 {
            let got = md.closest_seeded(p, seed).0.sqrt();
            assert_eq!(got.to_bits(), exact.to_bits(), "seed {seed}, gap {gap:e}: got {got}, exact {exact}");
        }
        for h in [0.5, 2.0, 5.0] {
            for dims in [[1, 1, 1], [2, 2, 2], [3, 5, 7]] {
                let (grid, _) = md.sample(p, h, dims);
                assert_eq!(grid[0].abs().to_bits(), exact.to_bits(), "sample h={h} dims={dims:?} gap={gap:e}: got {}, exact {exact}", grid[0]);
            }
        }
    }
}

#[test]
fn a_grid_reads_as_a_scan_of_every_triangle() {
    let tris: Vec<[V3; 3]> = coin_of(2400).into_iter().map(|t| t.map(coin_turn)).collect();
    let md = MeshDistance::new(&tris);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let (origin, h, dims) = ([-1.0137, -0.9871, -1.4113], 0.4, [32, 8, 9]);
    let (values, asked) = pool.install(|| {
        ASKED.with(|m| m.set(0));
        let (v, _) = md.sample(origin, h, dims);
        (v, ASKED.with(|m| m.get()))
    });
    assert!(asked > 0, "no block was near too many triangles");
    // Each point checked against all 9,600 triangles: side by side, as the points are independent.
    use rayon::prelude::*;
    values.par_iter().enumerate().for_each(|(n, v)| {
        let p = grid_point(n, origin, h, dims).1;
        let d = brute_d(&md, p);
        assert_eq!(v.abs().to_bits(), d.to_bits(), "at {p:?}: {v}, every triangle {d}");
        assert_eq!(v.to_bits(), md.signed(p).to_bits(), "at {p:?}");
    });
}

#[test]
fn distance_in_rayon_does_not_deadlock_on_large_mesh() {
    use rayon::prelude::*;
    use std::sync::mpsc;
    use std::time::Duration;

    // 92x92 grid = 16,928 triangles (>= 16,384) with a balanced BVH (fast closest_within)
    // so Rayon workers reach `pseudo_normals()` while sibling `par_iter` tasks are still stealable.
    let n = 92usize;
    let mut tris = Vec::with_capacity(2 * n * n);
    for iy in 0..n {
        for ix in 0..n {
            let (x0, y0) = (ix as f64, iy as f64);
            let (x1, y1) = (x0 + 1.0, y0 + 1.0);
            let a = [x0, y0, 0.0];
            let b = [x1, y0, 0.0];
            let c = [x1, y1, 0.0];
            let d = [x0, y1, 0.0];
            tris.push([a, b, c]);
            tris.push([a, c, d]);
        }
    }
    assert!(tris.len() >= 16_384);
    let pts: Vec<V3> = (0..512).map(|i| [((i % 32) as f64) * 2.5 + 0.3, ((i / 32) as f64) * 5.0 + 0.3, 1.5]).collect();
    let expected: Vec<f64> = {
        let md = MeshDistance::new(&tris);
        pts.iter().map(|&p| md.distance(p)).collect()
    };
    let pts_par = pts.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(16).build().unwrap();
        let mut last = Vec::new();
        for _ in 0..4 {
            let md = MeshDistance::new(&tris);
            last = pool.install(|| {
                let (_, res) = rayon::join(|| md.distance(pts_par[0]), || pts_par.par_iter().map(|&p| md.distance(p)).collect::<Vec<f64>>());
                res
            });
        }
        _ = tx.send(last);
    });
    let got = rx.recv_timeout(Duration::from_secs(60)).expect("MeshDistance::distance deadlocked inside 16-thread Rayon par_iter");
    assert_eq!(got.len(), expected.len());
    for (p, (g, e)) in pts.iter().zip(got.iter().zip(&expected)) {
        assert_eq!(g.to_bits(), e.to_bits(), "at {p:?}: par {g} != seq {e}");
    }
}
