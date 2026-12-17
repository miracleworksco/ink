//! `closest_on_triangle` at extreme scales, needles, and slivers.

use super::*;

#[test]
fn sample_is_exact_on_triangles_of_extreme_scale() {
    let (a, b, c, d) = ([0.0, 0.0, 0.0], [-1e308, 1.0, 0.0], [1e308, 2.0, 0.0], [0.0, 0.0, 1.0]);
    let md = MeshDistance::new(&tet(a, b, c, d));
    let p = [-1e308, 3.0, 0.0];
    assert_eq!((md.sample(p, 1.0, [1; 3]).0, md.signed(p)), (vec![2.0], 2.0));
    for s in [1e155, 1e200, 1e300] {
        let md = MeshDistance::new(&[[[0.0; 3], [s, 0.0, 0.0], [0.0, s, 0.0]]]);
        assert_eq!(md.sample([s / 2.0, 0.0, 1.0], 1.0, [1; 3]).0, vec![1.0], "{s}");
    }
    let s = 1.2e77;
    let (q, feat) = closest_on_triangle([4e76, 4e76, 1.0], [0.0; 3], [s, 0.0, 0.0], [0.0, s, 0.0]);
    assert_eq!((q, feat), ([4e76, 4e76, 0.0], 0));
    let md = MeshDistance::new(&[[[0.0; 3], [1e-160, 0.0, 0.0], [0.0, 1.0, 0.0]]]);
    assert_eq!(md.sample([5e-161, 0.25, 0.0], 1.0, [1; 3]).0, vec![0.0]);
    let p = [1e-161, 1e-5, 0.0];
    assert_eq!(closest_on_triangle(p, [0.0; 3], [1e-160, 0.0, 0.0], [0.0, 1.0, 0.0]), (p, 0));
    let tiny = |p| closest_on_triangle(p, [0.0; 3], [1e-200, 0.0, 0.0], [0.0, 1e-200, 0.0]);
    assert_eq!(tiny([5e-201, 5e-201, 0.0]), ([5e-201, 5e-201, 0.0], 5));
    let p = [2.5e-201, 2.5e-201, 0.0];
    let (q, feat) = tiny(p);
    assert!(feat == 0 && norm(sub(p, q)) <= 1e-215, "{q:?} {feat}");
}

#[test]
fn closest_on_triangle_holds_at_every_scale() {
    let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.25], [0.25, 1.0, 0.5]];
    let lattice: Vec<V3> = (0..9 * 9 * 5).map(|n| [(n % 9) as f64 / 4.0 - 0.75, (n / 9 % 9) as f64 / 4.0 - 0.75, (n / 81) as f64 / 4.0 - 0.5]).collect();
    for k in (-1000..=1000).step_by(25) {
        let s = |v: V3| v.map(|x| libm::scalbn(x, k));
        for &p in &lattice {
            let (q1, f1) = closest_on_triangle(p, tri[0], tri[1], tri[2]);
            let (q, f) = closest_on_triangle(s(p), s(tri[0]), s(tri[1]), s(tri[2]));
            let back = q.map(|x| libm::scalbn(x, -k));
            assert!(norm(sub(back, q1)) <= 1e-15, "2^{k} at {p:?}: {back:?} for {q1:?}");
            assert_eq!(f, f1, "2^{k} at {p:?}");
        }
    }
    for j in [10, 100, 160, 300, 511, 600, 1000, 1070] {
        let w = libm::scalbn(1.0, -j);
        let (a, b, c) = ([0.0; 3], [w, 0.0, 0.0], [0.0, 1.0, 0.0]);
        for y in [0.0, 1e-300, 1e-20, 1e-5, 0.25, 0.5, 0.999] {
            for (u, z) in [(0.0, 0.0), (0.5, 0.0), (0.25, 1.0), (0.75, -1e-3), (0.5, 1e-310)] {
                let p = [w * u * (1.0 - y), y, z];
                let (q, _) = closest_on_triangle(p, a, b, c);
                let d = norm(sub(p, q));
                assert!((d - z.abs()).abs() <= 1e-16 * (1.0 + z.abs()), "2^-{j} wide at {p:?}: {d} for {}", z.abs());
            }
        }
    }
}

#[test]
fn closest_on_triangle_is_finite_and_keeps_far_and_tiny_faces() {
    let (a, b, c) = ([-libm::scalbn(1.0, 1022), 0.0, 0.0], [f64::MAX, 0.0, 0.0], [f64::MAX, libm::scalbn(1.0, 1000), 0.0]);
    let (q, _) = closest_on_triangle([f64::MAX, libm::scalbn(1.0, 999), 1.0], a, b, c);
    assert!(q.iter().all(|x| x.is_finite()), "{q:?}");
    let unit = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    for z in [1e100, 1e200, 1e300, -1e300, f64::MAX] {
        assert_eq!(closest_on_triangle([0.25, 0.25, z], unit.0, unit.1, unit.2), ([0.25, 0.25, 0.0], 0), "{z}");
    }
    let (q, feat) = closest_on_triangle([0.25e-200, 0.25e-200, 1e200], [0.0; 3], [1e-200, 0.0, 0.0], [0.0, 1e-200, 0.0]);
    assert!(feat == 0 && (q[0] - 0.25e-200).abs() <= 1e-215 && (q[1] - 0.25e-200).abs() <= 1e-215 && q[2] == 0.0, "{q:?} {feat}");
    let l = libm::scalbn(1.0, -240);
    let p = [l / 4.0, libm::scalbn(1.0, -360), 0.0];
    assert_eq!(closest_on_triangle(p, [0.0; 3], [l, 0.0, 0.0], [0.0, l, 0.0]), (p, 0));
    let md = MeshDistance::new(&[[[0.0; 3], [l, 0.0, 0.0], [0.0, l, 0.0]]]);
    assert_eq!(md.sample(p, 1.0, [1; 3]).0, vec![0.0]);
}

#[test]
fn closest_on_needle_and_segment_far_above_keeps_its_edge() {
    let (l, w, h) = (libm::scalbn(1.0, -121), libm::scalbn(1.0, -140), libm::scalbn(1.0, 40));
    let got = closest_on_triangle([l / 4.0, -w / 4.0, h], [0.0; 3], [0.0, w, 0.0], [l, 0.0, 0.0]);
    assert_eq!(got, ([l / 4.0, 0.0, 0.0], 6));
    let (q, feat) = closest_on_triangle([l / 4.0, -w / 4.0, h], [0.0; 3], [l / 2.0, 0.0, 0.0], [l, 0.0, 0.0]);
    assert!(q == [l / 4.0, 0.0, 0.0] && feat != 1, "{q:?} {feat}");
}

#[test]
fn skinny_triangle_does_not_lose_accuracy_or_prune_competitor() {
    let thin = [[-1.0, -0.8855008898346932, 0.4134221867938217], [1.0, 0.6742798225205078, 0.3181214896921165], [-0.28771685375127753, -0.3299981332074315, 0.3794816466081638]];
    let [x, y, z] = [0.25389606557900735, 0.09240055935941077, 0.35365833266572133];
    let e = 2.0_f64.powi(-26);
    let competitor = [[x, y - e, z - e], [x, y + e, z - e], [x, y, z + e]];
    let md = MeshDistance::new(&[thin, thin, thin, thin, competitor, competitor, competitor, competitor]);
    let origin = [0.2539787674166054, 0.09241803723223174, 0.3634458591915348];
    let h = 2.0_f64.powi(-14);
    let dims = [8, 8, 8];
    assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, false, "");
    // Thin triangle whose height rounds out of dot(ac, ap) must still hit vertex c exactly.
    let (a, b, c) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.5, 3e-9, 0.0]);
    let (q, _) = closest_on_triangle(c, a, b, c);
    assert_eq!(norm(sub(c, q)), 0.0, "got {q:?} for vertex c");
    // Point on or beside edge AB near B must not lose precision to a distant vertex A.
    let far_a = [libm::scalbn(1.0, 54), 0.0, 0.0];
    let (q, feat) = closest_on_triangle([1.0, 0.0, 0.0], far_a, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    assert_eq!((q, feat), ([1.0, 0.0, 0.0], 4));
    let (q, feat) = closest_on_triangle([1.0, -0.01, 0.0], far_a, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    assert_eq!((q, feat), ([1.0, 0.0, 0.0], 4));
}
