//! `sample` read against `signed`, `crossings`, and a scan of every triangle, at every scale and thread count.

use super::*;

#[test]
fn sample_matches_brute_force_and_signed_on_diverse_meshes() {
    let check = |label: &str, tris: &[[V3; 3]], origin: V3, h: f64, dims: [usize; 3], expect_unclear: bool| {
        let md = MeshDistance::new(tris);
        assert!(md.closed, "{label}: expected closed mesh");
        assert_crossings(&md, origin, h, dims, label);
        let (vals, unclear) = md.sample(origin, h, dims);
        if expect_unclear {
            assert!(unclear > 0, "{label}: expected vertex/edge grazing lines to be flagged unclear");
        }
        assert_signed(&md, &vals, origin, h, dims, true, label);
    };

    let cup = hollow_cup(4.0, 0.25, 6.0, 32);
    check("thin-cup", &cup, [-4.41, -4.37, -0.43], 0.9, [11, 11, 9], false);

    let (ca, sa) = (0.83_f64.cos(), 0.83_f64.sin());
    let (cb, sb) = (1.27_f64.cos(), 1.27_f64.sin());
    let shift = [12_345.6, -98_765.4, 54_321.0];
    let xform = |p: V3| -> V3 {
        let [x, y, z] = [p[0] * ca - p[1] * sa, p[0] * sa + p[1] * ca, p[2]];
        [x + shift[0], y * cb - z * sb + shift[1], y * sb + z * cb + shift[2]]
    };
    let far_cup: Vec<[V3; 3]> = cup.iter().map(|t| t.map(xform)).collect();
    check("far-rotated-cup", &far_cup, [shift[0] - 5.1, shift[1] - 6.3, shift[2] - 4.7], 1.3, [9, 10, 9], false);

    let tall = hollow_cup(5.0, 1.0, 40.0, 96);
    check("tall-slivers", &tall, [-5.31, -5.29, -1.17], 1.6, [9, 9, 10], false);

    check("vertex-edge-rays", &cup, [-5.0, -4.0, 0.0], 1.0, [11, 9, 7], true);
}

#[test]
fn sample_is_bit_identical_between_one_and_four_threads() {
    let (ca, sa) = (0.61_f64.cos(), 0.61_f64.sin());
    let (cb, sb) = (0.97_f64.cos(), 0.97_f64.sin());
    let rot = |p: V3| -> V3 {
        let [x, y, z] = [p[0] * ca - p[1] * sa, p[0] * sa + p[1] * ca, p[2]];
        [x + 42.3, y * cb - z * sb - 17.8, y * sb + z * cb + 9.4]
    };
    let tris: Vec<[V3; 3]> = hollow_cup(6.0, 0.5, 10.0, 64).into_iter().map(|t| t.map(rot)).collect();
    let md = MeshDistance::new(&tris);
    let (lo, hi) = md.bounds();
    let h = 0.75;
    let origin = std::array::from_fn(|a| lo[a] - h - 0.13);
    let dims = std::array::from_fn(|a| ((hi[a] + h - origin[a]) / h).ceil() as usize + 1);

    let p1 = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let p4 = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    let (v1, u1) = p1.install(|| md.sample(origin, h, dims));
    let (v4, u4) = p4.install(|| md.sample(origin, h, dims));
    assert_eq!(u1, u4);
    assert_eq!(v1.len(), v4.len());
    for (i, (&a, &b)) in v1.iter().zip(v4.iter()).enumerate() {
        assert_eq!(a.to_bits(), b.to_bits(), "thread mismatch at {i}: 1T={a}, 4T={b}");
    }
}

#[test]
fn sample_handles_randomized_tilts_scales_and_offsets_to_the_bit() {
    let base = hollow_cup(3.0, 0.4, 5.0, 16);
    let mut next = lcg(0x9e37_79b9_7f4a_7c15);
    let mut rnd = move || (next() >> 11) as f64 / (1u64 << 53) as f64;
    let shapes = [[1, 1, 1], [3, 5, 7], [9, 3, 5], [5, 9, 9]];
    let scales = [1e-4, 1e-2, 1.0, 1e2, 1e4];
    for case in 0..20 {
        let a = rnd() * std::f64::consts::TAU;
        let b = rnd() * std::f64::consts::TAU;
        let g = rnd() * std::f64::consts::TAU;
        let (sa, ca) = a.sin_cos();
        let (sb, cb) = b.sin_cos();
        let (sg, cg) = g.sin_cos();
        let sc = scales[case % scales.len()];
        let off = std::array::from_fn::<f64, 3, _>(|_| (rnd() - 0.5) * 1e3 * sc);
        let xform = |p: V3| -> V3 {
            let [x, y, z] = [p[0] * sc, p[1] * sc, p[2] * sc];
            let [x, y, z] = [x * ca - y * sa, x * sa + y * ca, z];
            let [x, y, z] = [x, y * cb - z * sb, y * sb + z * cb];
            let [x, y, z] = [x * cg + z * sg, y, -x * sg + z * cg];
            [x + off[0], y + off[1], z + off[2]]
        };
        let tris: Vec<[V3; 3]> = base.iter().map(|t| t.map(xform)).collect();
        let md = MeshDistance::new(&tris);
        let (lo, hi) = md.bounds();
        let dims = shapes[case % shapes.len()];
        let span = (0..3).fold(0.0f64, |m, k| m.max(hi[k] - lo[k]));
        let h = span / 6.0;
        let origin = std::array::from_fn(|k| lo[k] - 0.5 * h + 0.23 * rnd() * h);
        assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, true, &format!("case {case}"));
    }
}

#[test]
fn sample_and_signed_agree_on_ulp_grazing_lattice_tets() {
    let a = [0.30000000000000004, 0.2, -0.1];
    let b = [0.1, 0.2, 0.30000000000000004];
    let c = [0.30000000000000004, 0.30000000000000004, -0.2];
    let d = [-0.2, 0.2, -0.1];
    let md = MeshDistance::new(&tet(a, b, c, d));
    let (origin, h, dims) = ([-0.363, -0.39999999999999974, -0.4000000000000003], 0.1, [10, 9, 9]);
    assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, false, "reproducer");

    let big = [[0.0, -1e10, -1e10], [0.0, 1e10, 1e10], [1.0, 1e10, -1e10], [-1.0, -1e10, 1e10]];
    let big_md = MeshDistance::new(&tet(big[0], big[1], big[2], big[3]));
    let (bo, bh, bdims) = ([-2.0, -5e-5, -5e-5], 1e-5, [5, 11, 11]);
    assert_signed(&big_md, &big_md.sample(bo, bh, bdims).0, bo, bh, bdims, false, "large-span");

    let mut next_u64 = lcg(0x517c_c1b7_2722_0a95);
    let shift_ulps = |mut x: f64, k: i32| {
        for _ in 0..k.abs() {
            x = if k > 0 { x.next_up() } else { x.next_down() };
        }
        x
    };
    for case in 0..1000 {
        let mut v = [[0.0; 3]; 4];
        for vert in &mut v {
            for coord in vert {
                *coord = ((next_u64() % 7) as i32 - 3) as f64 * 0.1;
            }
        }
        let tris = if case % 2 == 0 { tet(v[0], v[1], v[2], v[3]) } else { [[v[0], v[2], v[1]], [v[0], v[1], v[3]], [v[0], v[3], v[2]], [v[1], v[2], v[3]]] };
        let md = MeshDistance::new(&tris);
        if md.tris.is_empty() {
            continue;
        }
        let dy = (next_u64() % 5) as i32 - 2;
        let dz = (next_u64() % 5) as i32 - 2;
        let origin = [-0.363, shift_ulps(-0.4, dy), shift_ulps(-0.4, dz)];
        let (h, dims) = (0.1, [4, 9, 9]);
        assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, false, &format!("case {case}"));
    }
}

#[test]
fn subnormal_needle_tets_give_no_nan() {
    let mut next = lcg(0x2545_f491_4f6c_dd1d);
    let mut lattice = move || ((next() >> 33) % 7) as f64 * 0.1 - 0.3;
    let (a, b, c) = ([0.0, 0.2, -0.3], [5e-324, 0.2, -0.3], [0.1, 0.1, 0.2]);
    let p = [-0.2, -0.1, -0.1];
    let q = closest_on_triangle(p, a, b, c).0;
    assert!(q.iter().all(|x| x.is_finite()), "{q:?}");
    let (origin, h, dims) = ([-0.363, -0.4, -0.4], 0.1, [9, 9, 9]);
    let mut checked = 0;
    for case in 0..200 {
        let mut v: [V3; 4] = std::array::from_fn(|_| std::array::from_fn(|_| lattice()));
        let ax = case % 3;
        v[0][ax] = 0.0;
        v[1] = v[0];
        v[1][ax] = if case % 2 == 0 { 5e-324 } else { -5e-324 };
        let md = MeshDistance::new(&tet(v[0], v[1], v[2], v[3]));
        if md.triangles() < 4 {
            continue;
        }
        checked += 1;
        let (vals, _) = md.sample(origin, h, dims);
        for (n, &val) in vals.iter().enumerate() {
            let p = grid_point(n, origin, h, dims).1;
            let (signed, distance) = (md.signed(p), md.distance(p));
            assert!(!val.is_nan() && !signed.is_nan() && !distance.is_nan(), "case {case} at {p:?}: sample {val}, signed {signed}, distance {distance}");
            assert_eq!(val.to_bits(), signed.to_bits(), "case {case} at {p:?}");
            assert_eq!(val.abs().to_bits(), distance.abs().to_bits(), "case {case} at {p:?}");
            assert_eq!(val.abs().to_bits(), brute_d(&md, p).to_bits(), "case {case} at {p:?}");
        }
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn sample_of_an_empty_grid_is_empty() {
    let md = MeshDistance::new(&coin_of(8));
    for dims in [[0, 4, 4], [4, 0, 4], [4, 4, 0], [0, 0, 0], [usize::MAX, usize::MAX, 0]] {
        assert_eq!(md.sample([-11.0; 3], 1.0, dims), (Vec::new(), 0), "{dims:?}");
    }
}

#[test]
#[should_panic(expected = "more grid points than a usize counts")]
fn sample_of_too_many_points_panics() {
    MeshDistance::new(&coin_of(8)).sample([0.0; 3], 1.0, [usize::MAX / 2 + 1, 1, 2]);
}

#[test]
#[should_panic(expected = "is negative or not finite")]
fn sample_with_a_negative_step_panics() {
    MeshDistance::new(&coin_of(8)).sample([0.0; 3], -1.0, [2, 2, 2]);
}

#[test]
#[should_panic(expected = "is negative or not finite")]
fn sample_with_an_infinite_step_panics() {
    MeshDistance::new(&coin_of(8)).sample([0.0; 3], f64::INFINITY, [2, 2, 2]);
}

#[test]
#[should_panic(expected = "sample: origin")]
fn sample_from_a_nan_origin_panics() {
    MeshDistance::new(&coin_of(8)).sample([f64::NAN, 0.0, 0.0], 1.0, [2, 2, 2]);
}

#[test]
fn distance_and_signed_work_beyond_f32_max() {
    let tet_at = |o: V3, scale: f64| -> [[V3; 3]; 4] {
        let a = o;
        let b = [o[0] + scale, o[1], o[2]];
        let c = [o[0], o[1] + scale, o[2]];
        let d = [o[0], o[1], o[2] + scale];
        [[a, c, b], [a, b, d], [a, d, c], [b, c, d]]
    };
    let unit = tet_at([0.0, 0.0, 0.0], 1.0);
    let probes = [[0.3, 0.3, -2.0], [0.1, 0.1, 0.1], [0.5, 0.5, 0.5], [-1.0, 0.2, 0.3]];
    for &(offset, scale) in &[(3e38, 1e37), (1e39, 1e38), (-1e39, 1e38)] {
        let mut both = unit.to_vec();
        both.extend_from_slice(&tet_at([offset, offset, offset], scale));
        let md_both = MeshDistance::new(&both);
        let md_unit = MeshDistance::new(&unit);
        for &p in &probes {
            let d_got = md_both.distance(p);
            let d_want = md_unit.distance(p);
            assert!(d_got.is_finite(), "offset {offset:e}: distance({p:?}) = {d_got}");
            assert_eq!(d_got.to_bits(), d_want.to_bits(), "offset {offset:e}: distance({p:?}) mismatch");
            let s_got = md_both.signed(p);
            let s_want = md_unit.signed(p);
            assert!(s_got.is_finite(), "offset {offset:e}: signed({p:?}) = {s_got}");
            assert_eq!(s_got.to_bits(), s_want.to_bits(), "offset {offset:e}: signed({p:?}) mismatch");
        }
        let far = tet_at([offset, offset, offset], scale);
        let md_far = MeshDistance::new(&far);
        for &p in &[[0.3, 0.3, -2.0], [offset + 0.1 * scale, offset + 0.1 * scale, offset + 0.1 * scale], [offset - 0.5 * scale, offset, offset]] {
            let d_got = md_far.distance(p);
            let s_got = md_far.signed(p);
            let want_abs = brute_d(&md_far, p);
            assert!(d_got.is_finite(), "single offset {offset:e}: distance({p:?}) = {d_got}");
            assert!(s_got.is_finite(), "single offset {offset:e}: signed({p:?}) = {s_got}");
            assert_eq!(d_got.abs().to_bits(), want_abs.to_bits(), "single offset {offset:e}: distance abs at {p:?}");
            assert_eq!(s_got.abs().to_bits(), want_abs.to_bits(), "single offset {offset:e}: signed abs at {p:?}");
        }
    }
}

#[test]
fn grid_crossings_matches_crossings_beyond_2_pow_52_over_h() {
    let base = 4.5e15;
    let a = [base, base + 0.5, base + 0.5];
    let b = [base + 4.0, base + 1.5, base + 0.5];
    let c = [base + 0.5, base + 2.0, base + 2.0];
    let d = [base + 1.0, base + 0.5, base + 2.5];
    let md = MeshDistance::new(&[[a, c, b], [a, b, d], [a, d, c], [b, c, d]]);
    assert!(md.closed);
    let origin = [base - 1.0, base, base];
    let h = 0.1;
    let dims = [4, 32, 32];
    assert_crossings(&md, origin, h, dims, "");
    assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, false, "");
}

#[test]
fn witness_cancellation_does_not_prune_nearer_triangle() {
    let witness = [
        [-1_688_849_860_263_935.0, -562_949_953_421_312.0, -1_099_511_627_776.0],
        [1_688_849_860_263_937.0, 562_949_953_421_312.0, -1_099_511_627_776.0],
        [1.0, 0.0, 1_099_511_627_776.0],
    ];
    let x = 1025.0 / 8192.0;
    let y = -1025.0 / 4096.0;
    let e = 2.0_f64.powi(-20);
    let near = [[x, y - e, -e], [x, y + e, -e], [x, y, e]];
    let far = [[2.0, y - e, -e], [2.0, y + e, -e], [2.0, y, e]];
    let tris = [witness, witness, near, near, near, near, far, far];
    let md = MeshDistance::new(&tris);
    let h = 2.0_f64.powi(-13);
    let origin = [-3.5 * h; 3];
    let dims = [8, 8, 8];
    assert_signed(&md, &md.sample(origin, h, dims).0, origin, h, dims, false, "");
}

#[test]
fn indexed_unsigned_and_probe_deviation_match_exact_signed() {
    let tris = hollow_cup(4.0, 0.4, 6.0, 48);
    let md = MeshDistance::new(&tris);
    assert_eq!(md.odd_edges(), 0);
    let md_idx = MeshDistance::from_indexed_unsigned_in_time(md.verts.clone(), &md.tris).unwrap();
    let (origin, h, dims) = ([-4.41, -4.37, -0.43], 0.75, [13, 13, 10]);
    let (want, unclear) = md.sample(origin, h, dims);
    assert_eq!(unclear, 0);
    let inside: Vec<bool> = want.iter().map(|&v| v < 0.0).collect();
    let got = md_idx.sample_signed_by(origin, h, dims, &inside).unwrap();
    assert_eq!(got.len(), want.len());
    for (n, (&g, &w)) in got.iter().zip(&want).enumerate() {
        assert_eq!(g.to_bits(), w.to_bits(), "sample_signed_by mismatch at {n}: {g} vs {w}");
    }
    let probes: Vec<([usize; 3], V3, f64)> = (0..dims[2] - 1)
        .flat_map(|k| {
            (0..dims[1] - 1).flat_map(move |j| {
                (0..dims[0] - 1).map(move |i| {
                    let p = [origin[0] + h * (i as f64 + 0.5), origin[1] + h * (j as f64 + 0.5), origin[2] + h * (k as f64 + 0.5)];
                    ([i, j, k], p, 0.123)
                })
            })
        })
        .collect();
    let (m_got, k_got) = md.probe_max_deviation(&probes).unwrap();
    let m_want = probes.iter().map(|&(_, p, interp)| (interp - md.signed(p)).abs()).fold(0.0f64, f64::max);
    assert_eq!(k_got, probes.len());
    assert_eq!(m_got.to_bits(), m_want.to_bits());
}

#[test]
fn large_mesh_parallel_dedup_matches_odd_edges_and_distance() {
    let tris = coin_of(2400);
    assert!(tris.len() >= 8192);
    let md = MeshDistance::new(&tris);
    assert_eq!(md.odd_edges(), 0);
    let (vals, unclear) = md.sample([-10.31, -10.27, -0.41], 2.5, [10, 10, 4]);
    assert_eq!(unclear, 0);
    assert_signed(&md, &vals, [-10.31, -10.27, -0.41], 2.5, [10, 10, 4], false, "");
}

/// Asserts `grid_crossings` reads, to the bit, as `crossings` on each of its lines.
fn assert_crossings(md: &MeshDistance, origin: V3, h: f64, dims: [usize; 3], label: &str) {
    let lines = md.grid_crossings(origin, h, dims);
    for k in 0..dims[2] {
        for j in 0..dims[1] {
            let y = origin[1] + h * j as f64;
            let z = origin[2] + h * k as f64;
            let got = &lines[j + dims[1] * k];
            let want = md.crossings(y, z);
            assert_eq!(got.is_some(), want.is_some(), "{label} crossings clarity mismatch at ({j}, {k}) y={y} z={z}");
            if let (Some(g), Some(w)) = (got, &want) {
                assert_eq!(g.len(), w.len(), "{label} crossings len mismatch at ({j}, {k})");
                for (a, b) in g.iter().zip(w.iter()) {
                    assert_eq!(a.to_bits(), b.to_bits(), "{label} crossing value mismatch at ({j}, {k})");
                }
            }
        }
    }
}
