//! Extreme field scales and rounding at tile boundaries.

use super::*;

#[test]
fn extreme_field_scaling_matches_unit_scale_planes_and_sliver_walk() {
    use crate::occupancy::occupied_parts;
    use ink_core::graph::{Graph, NodeId, UnOp, Var};

    let ctx = Ctx::new(0.0, Vec::new());
    let h = 0.5;
    let s = h / 4.0;

    let build_tilted_box = |scale: f64| -> Arc<Tape> {
        let mut g = Graph::new();
        let xyz = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let a = 23f64.to_radians();
        let (c, sn) = (a.cos(), a.sin());
        let along = |g: &mut Graph, n: V3, ctr: V3| -> NodeId {
            let mut sum = g.constant(-v3::dot(n, ctr));
            for k in (0..3).filter(|&k| n[k] != 0.0) {
                let w = g.constant(n[k]);
                let t = g.mul(w, xyz[k]);
                sum = g.add(sum, t);
            }
            sum
        };
        let ctr = [0.63, 0.41, 0.52];
        let axes = [[c, sn, 0.0], [-sn, c, 0.0], [0.0, 0.0, 1.0]];
        let half = [0.85, 0.72, 0.68];
        let faces: Vec<NodeId> = (0..3)
            .map(|k| {
                let d = along(&mut g, axes[k], ctr);
                let ad = g.un(UnOp::Abs, d);
                let hk = g.constant(half[k]);
                g.sub(ad, hk)
            })
            .collect();
        let m01 = g.max(faces[0], faces[1]);
        let raw = g.max(m01, faces[2]);
        let ks = g.constant(scale);
        let root = g.mul(ks, raw);
        Arc::new(Tape::new(&g, root))
    };

    let run = |scale: f64| -> (Vec<Option<[f64; 4]>>, Vec<Option<(Vec<[f64; 4]>, bool, f64, bool)>>, Vec<V3>) {
        let shape = build_tilted_box(scale);
        let mut masks = HashMap::<[i64; 3], u64>::new();
        for iz in -1..=3 {
            for iy in -1..=3 {
                for ix in -1..=3 {
                    let pts: Vec<V3> = (0..64)
                        .map(|k| {
                            let lo = [ix as f64 * h, iy as f64 * h, iz as f64 * h];
                            [lo[0] + ((k % 4) as f64 + 0.5) * s, lo[1] + (((k / 4) % 4) as f64 + 0.5) * s, lo[2] + ((k / 16) as f64 + 0.5) * s]
                        })
                        .collect();
                    let occ = occupied_parts(&shape, &ctx, &pts, h);
                    let m = occ.iter().enumerate().filter(|(_, o)| o.0 > 0.0).fold(0u64, |m, (k, _)| m | 1u64 << k);
                    if m != 0 {
                        masks.insert([ix, iy, iz], m);
                    }
                }
            }
        }
        let cell_fn = |i: [i64; 3]| masks.get(&i).copied().unwrap_or(0);
        let lat = Lattice { o: [0.0; 3], s, cell: &cell_fn, shape: &shape, local: None, planes: Planes::new() };

        let sample_keys: Vec<[i64; 3]> = (-2..12).step_by(2).flat_map(|z| (-2..12).step_by(2).flat_map(move |y| (-2..12).step_by(2).map(move |x| [x, y, z]))).collect();
        let mut planes = Vec::new();
        let mut regions = Vec::new();
        let mut near_count = 0usize;
        for &k in &sample_keys {
            let t = plane_at(&lat, &ctx, k);
            if let Some(t) = t {
                if t.near {
                    near_count += 1;
                }
                let r = region_at(&lat, &ctx, k, t);
                let p = lat.centre(k);
                let (fresh_share, fresh_faces) = crate::occupancy::region_faces(lat.shape, &ctx, &[p], 4.0 * lat.s, true, true);
                let near_slice: &[usize] = if t.near { &[0] } else { &[] };
                let (cached_share, cached_faces, _) = region_faces_from_tangent(lat.shape, &ctx, &[p], 4.0 * lat.s / K as f64, vec![t.share], &[t.g], near_slice, true, true);
                assert!((cached_share[0].0 - fresh_share[0].0).abs() < 1e-12, "scale {scale:e} sample {k:?}: cached vs fresh share");
                assert_eq!(cached_faces[0].planes.len(), fresh_faces[0].planes.len(), "scale {scale:e} sample {k:?}: cached vs fresh plane count");
                assert_eq!(cached_faces[0].any, fresh_faces[0].any, "scale {scale:e} sample {k:?}: cached vs fresh any");
                planes.push(Some(t.plane));
                regions.push(Some((r.planes, r.trusted, r.band, r.whole)));
            } else {
                planes.push(None);
                regions.push(None);
            }
        }
        assert!(near_count > 0, "scale {scale:e}: expected at least one near==true sample");

        let mut found = Vec::new();
        for iz in 0..=2 {
            for iy in 0..=2 {
                for ix in 0..=2 {
                    let ctr = [(ix as f64 + 0.5) * h, (iy as f64 + 0.5) * h, (iz as f64 + 0.5) * h];
                    let missed = missed_in_cell(&shape, &ctx, [ix, iy, iz], ctr, EVERYWHERE, h, &lat, false);
                    found.extend(missed.found);
                }
            }
        }
        (planes, regions, found)
    };

    let (base_planes, base_regions, base_found) = run(1.0);
    assert!(base_found.is_empty(), "unit-scale tilted box should have no missed material: {base_found:?}");
    assert!(base_planes.iter().any(Option::is_some));

    for scale in [1e90, 1e-90, 1e160, 1e-160] {
        let (planes, regions, found) = run(scale);
        assert!(found.is_empty(), "scale {scale:e}: false missed-material warnings {found:?}");
        for (i, (got, want)) in planes.iter().zip(&base_planes).enumerate() {
            match (got, want) {
                (Some(g), Some(w)) => {
                    assert!(g.iter().all(|v| v.is_finite()), "scale {scale:e} sample {i}: non-finite plane {g:?}");
                    assert!((0..4).all(|a| (g[a] - w[a]).abs() < 1e-11), "scale {scale:e} sample {i}: plane {g:?} vs {w:?}");
                }
                (None, None) => {}
                _ => panic!("scale {scale:e} sample {i}: plane presence {got:?} vs {want:?}"),
            }
        }
        for (i, (got, want)) in regions.iter().zip(&base_regions).enumerate() {
            match (got, want) {
                (Some((gp, gt, gb, gw)), Some((wp, wt, wb, ww))) => {
                    assert_eq!(gp.len(), wp.len(), "scale {scale:e} sample {i}: plane count");
                    assert_eq!((gt, gw), (wt, ww), "scale {scale:e} sample {i}: trusted/whole");
                    assert!((gb - wb).abs() < 1e-11, "scale {scale:e} sample {i}: band {gb} vs {wb}");
                    for (a, b) in gp.iter().zip(wp) {
                        assert!(a.iter().all(|v| v.is_finite()) && (0..4).all(|k| (a[k] - b[k]).abs() < 1e-11), "scale {scale:e} sample {i}: {a:?} vs {b:?}");
                    }
                }
                (None, None) => {}
                _ => panic!("scale {scale:e} sample {i}: region presence mismatch"),
            }
        }
    }
}

#[test]
fn plane_at_survives_overflowing_and_subnormal_tangent_scales() {
    use ink_core::graph::{Graph, Var};

    let ctx = Ctx::new(0.0, Vec::new());
    let s = 0.25;
    let cell_fn = |_: [i64; 3]| u64::MAX;

    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let xpy = g.add(x, y);
    let k_huge = g.constant(1.3e308);
    let root_huge = g.mul(k_huge, xpy);
    let shape_huge = Arc::new(Tape::new(&g, root_huge));
    let lat_huge = Lattice { o: [-0.5 * s; 3], s, cell: &cell_fn, shape: &shape_huge, local: None, planes: Planes::new() };
    let t_huge = plane_at(&lat_huge, &ctx, [0, 0, 0]).expect("1.3e308 * (x + y) must not be dropped");
    assert!(t_huge.near, "origin lies on the zero plane");
    let inv_r2 = std::f64::consts::FRAC_1_SQRT_2;
    assert!(
        (t_huge.plane[0] - inv_r2).abs() < 1e-14 && (t_huge.plane[1] - inv_r2).abs() < 1e-14 && t_huge.plane[2].abs() < 1e-14 && t_huge.plane[3].abs() < 1e-14,
        "{:?}",
        t_huge.plane
    );
    let r_huge = region_at(&lat_huge, &ctx, [0, 0, 0], t_huge);
    assert!(r_huge.trusted && r_huge.planes.len() == 1 && r_huge.planes[0].iter().all(|v| v.is_finite()));

    let mut g2 = Graph::new();
    let x = g2.var(Var::X);
    let c = g2.constant(0.1);
    let xm = g2.sub(x, c);
    let k_sub = g2.constant(1e-315);
    let root_sub = g2.mul(k_sub, xm);
    let shape_sub = Arc::new(Tape::new(&g2, root_sub));
    let lat_sub = Lattice { o: [-0.5 * s; 3], s, cell: &cell_fn, shape: &shape_sub, local: None, planes: Planes::new() };
    let t_sub = plane_at(&lat_sub, &ctx, [0, 0, 0]).expect("subnormal plane must not be dropped");
    assert!(t_sub.near, "x = 0.1 is within s = 0.25 of origin");
    assert!((t_sub.plane[0] - 1.0).abs() < 1e-14 && t_sub.plane[1].abs() < 1e-14 && t_sub.plane[2].abs() < 1e-14, "{:?}", t_sub.plane);
    assert!((t_sub.plane[3] - 0.1).abs() < 1e-6, "plane offset {:?}", t_sub.plane);
    let r_sub = region_at(&lat_sub, &ctx, [0, 0, 0], t_sub);
    assert!(r_sub.trusted && r_sub.planes.len() == 1 && r_sub.planes[0].iter().all(|v| v.is_finite()));
}
#[test]
fn rounding_two_exits_inside_one_tile_are_two_exits() {
    use ink_core::graph::{Graph, UnOp, Var};
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|a| g.var(a));
    let (slope, radius, start) = (g.constant(1.0 / 16.0), g.constant(0.001), g.constant(-0.25));
    let tilt = g.mul(x, slope);
    let dy = g.sub(y, tilt);
    let (a, b, h) = (g.un(UnOp::Abs, y), g.un(UnOp::Abs, dy), g.un(UnOp::Abs, z));
    let paths = g.min(a, b);
    let distance = g.max(paths, h);
    let tubes = g.sub(distance, radius);
    let back = g.sub(start, x);
    let root = g.max(tubes, back);
    let tape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, vec![]);
    let f = Follow::new(&tape, &ctx, 1.0);
    assert!(!f.enclosed(&tape, [0.0; 3], 1.0, Some([2.0, 0.0, 0.0])));
}
