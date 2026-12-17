//! Extreme and mixed field scales, degenerate gradients and many outer sets.

use super::*;

#[test]
fn unit_plane_handles_extreme_scales_and_degenerate_gradients() {
    let base = [-0.25, 0.3, -0.4, 0.5];
    let (want_n, want_d) = unit_plane(&base).expect("unit scale plane");
    assert!(want_d > 0.0, "negative field value gives positive signed offset along normal");
    let (_, neg_d) = unit_plane(&[0.25, 0.3, -0.4, 0.5]).expect("outside plane");
    assert!((neg_d + want_d).abs() < 1e-15);
    let (_, zero_d) = unit_plane(&[0.0, 0.3, -0.4, 0.5]).expect("zero plane");
    assert_eq!(zero_d, 0.0);

    let want_c = occupied_centroid(&base, 0.25);
    for scale in [1e90, 1e-90, 1e160, 1e-160, 1e300, 1e-300] {
        let scaled = base.map(|v| v * scale);
        let (n, d) = unit_plane(&scaled).unwrap_or_else(|| panic!("scale {scale:e} failed"));
        assert!(n.iter().all(|v| v.is_finite()) && d.is_finite(), "scale {scale:e}: non-finite");
        assert!(v3::norm(v3::sub(n, want_n)) < 1e-14, "scale {scale:e}: {n:?} vs {want_n:?}");
        assert!((d - want_d).abs() < 1e-14, "scale {scale:e}: {d} vs {want_d}");
        let c = occupied_centroid(&scaled, 0.25);
        assert!(c.iter().all(|v| v.is_finite()) && v3::norm(v3::sub(c, want_c)) < 1e-14, "scale {scale:e}: centroid {c:?} vs {want_c:?}");
        if (1e-290..=1e290).contains(&scale) {
            let s = slope(&scaled);
            assert!(s.is_finite() && (s / scale - slope(&base)).abs() < 1e-14, "scale {scale:e}: slope {s:e}");
        }
    }

    for bad in [
        [0.0, 0.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0, 0.0],
        [f64::NAN, 1.0, 0.0, 0.0],
        [f64::INFINITY, 1.0, 0.0, 0.0],
        [0.1, f64::NAN, 1.0, 0.0],
        [0.1, f64::INFINITY, 1.0, 0.0],
        [1e200, 1e-200, 0.0, 0.0],
    ] {
        assert!(unit_plane(&bad).is_none(), "expected None for {bad:?}");
    }

    let (hn, hd) = unit_plane(&[1.5e308, 0.5, 0.5, 0.5]).expect("finite offset without v/m overflow");
    let want_hd = -1.5e308 / 0.75f64.sqrt();
    assert!(hn.iter().all(|v| v.is_finite()) && hd.is_finite());
    assert!(((hd - want_hd) / want_hd).abs() < 1e-14, "got {hd:e} vs {want_hd:e}");
    let (_, pos_hd) = unit_plane(&[-1.5e308, 0.5, 0.5, 0.5]).expect("finite positive offset");
    assert!(((pos_hd + want_hd) / want_hd).abs() < 1e-14, "got {pos_hd:e} vs {:e}", -want_hd);
}

#[test]
fn tangent_near_keeps_geometric_plane_at_overflowing_and_subnormal_slopes() {
    let ctx = Ctx::new(0.0, Vec::new());

    let mut f = Field::new();
    let xpy = f.g.add(f.x[0], f.x[1]);
    let k = f.g.constant(1.3e308);
    let root = f.g.mul(k, xpy);
    let tape = Tape::new(&f.g, root);
    let (share, g, near) = tangent_near(&tape, &ctx, &[[0.0, 0.0, 0.0]], 1.0);
    assert_eq!(near, vec![0]);
    assert!((share[0].0 - 0.5).abs() < 1e-12, "occupancy: {:?}", share[0]);
    assert!(share[0].1.iter().all(|v| v.is_finite()), "centroid: {:?}", share[0]);
    let (n, d) = unit_plane(&g[0]).expect("1.3e308 * (x + y) must keep valid plane");
    let inv_r2 = std::f64::consts::FRAC_1_SQRT_2;
    assert!(v3::norm(v3::sub(n, [inv_r2, inv_r2, 0.0])) < 1e-14, "normal: {n:?}");
    assert!(d.abs() < 1e-14, "offset: {d}");

    let build_plane = |scale: f64| {
        let mut f = Field::new();
        let c = f.g.constant(0.1);
        let xm = f.g.sub(f.x[0], c);
        let k = f.g.constant(scale);
        let root = f.g.mul(k, xm);
        Tape::new(&f.g, root)
    };
    let base = build_plane(1.0);
    let sub = build_plane(1e-315);
    let pts = [[0.0, 0.0, 0.0], [0.09, 0.0, 0.0]];
    let (base_share, base_g, base_near) = tangent_near(&base, &ctx, &pts, 1.0);
    let (sub_share, sub_g, sub_near) = tangent_near(&sub, &ctx, &pts, 1.0);
    assert_eq!(sub_near, base_near);
    assert_eq!(sub_near, vec![0, 1]);
    for i in 0..pts.len() {
        let (bn, bd) = unit_plane(&base_g[i]).unwrap();
        let (sn, sd) = unit_plane(&sub_g[i]).expect("subnormal plane must survive");
        assert!(v3::norm(v3::sub(sn, bn)) < 1e-14, "sample {i}: {sn:?} vs {bn:?}");
        assert!((sd - bd).abs() < 1e-6, "sample {i}: offset {sd} vs {bd}");
        assert!((sub_share[i].0 - base_share[i].0).abs() < 1e-5, "sample {i}: occ {} vs {}", sub_share[i].0, base_share[i].0);
    }
}

#[test]
fn glued_gap_detects_real_gap_at_1e308_scale() {
    let ctx = Ctx::new(0.0, Vec::new());
    let build = |scale: f64| {
        let mut f = Field::new();
        let xpy = f.g.add(f.x[0], f.x[1]);
        let r2 = f.g.constant(std::f64::consts::FRAC_1_SQRT_2);
        let u = f.g.mul(r2, xpy);
        let neg_u = f.g.neg(u);
        let (l1, l2) = (f.less(u, -0.04), f.less(neg_u, 10.0));
        let left = f.g.max(l1, l2);
        let (r1, r2) = (f.less(neg_u, -0.04), f.less(u, 10.0));
        let right = f.g.max(r1, r2);
        let raw = f.g.min(left, right);
        let k = f.g.constant(scale);
        let root = f.g.mul(k, raw);
        Arc::new(Tape::new(&f.g, root))
    };
    let h = 4.0;
    let s = h / K as f64;
    let ctr = [0.0, 0.0, 0.0];
    let pts: Vec<V3> = (0..64).map(|k| [((k % 4) as f64 - 1.5) * s, (((k / 4) % 4) as f64 - 1.5) * s, ((k / 16) as f64 - 1.5) * s]).collect();
    let base = build(1.0);
    let base_occ = occupied_parts(&base, &ctx, &pts, h);
    let mask_of = |occ: &[(f64, V3, Cov)]| occ.iter().enumerate().fold(0u64, |m, (i, &(o, _, _))| if o > 0.0 && o < 1.0 { m | 1 << i } else { m });
    let base_gap = glued_gap(&base, &base, None, &ctx, &pts, mask_of(&base_occ), h, ctr).expect("unit-scale gap must be detected");

    let huge = build(1.5e308);
    let huge_occ = occupied_parts(&huge, &ctx, &pts, h);
    let sample_pt = pts.iter().zip(&huge_occ).find(|(_, o)| o.0 > 0.0 && o.0 < 1.0).map(|(p, _)| *p).expect("expected partial sample");
    let raw_g = crate::eval::eval_grads(&huge, &ctx, &[sample_pt])[0];
    assert!((s * (raw_g[1].abs() + raw_g[2].abs() + raw_g[3].abs())).is_infinite(), "expected raw width overflow for {raw_g:?}");
    let huge_gap = glued_gap(&huge, &huge, None, &ctx, &pts, mask_of(&huge_occ), h, ctr).expect("1.5e308-scale gap must not be skipped");
    assert!((huge_gap.0 - base_gap.0).abs() < 1e-6, "gap width {} vs {}", huge_gap.0, base_gap.0);
    assert!(v3::norm(v3::sub(huge_gap.1, base_gap.1)) < 1e-6, "gap mid {:?} vs {:?}", huge_gap.1, base_gap.1);
}

#[test]
fn extreme_field_scaling_matches_unit_scale_occupancy_and_tangents() {
    let ctx = Ctx::new(0.0, Vec::new());
    let h = 0.5;
    let s = h / K as f64;
    let pts: Vec<V3> = (0..64).map(|i| [1.0 + (i % 4) as f64 * s + 0.5 * s, 0.5 + ((i / 4) % 4) as f64 * s + 0.5 * s, 0.25 + (i / 16) as f64 * s + 0.5 * s]).collect();

    let build_box = |scale: f64| {
        let mut f = Field::new();
        let at = frame([0.3, -0.5, 0.81]);
        let faces: Vec<NodeId> = (0..3)
            .map(|k| {
                let d = f.along(at[k], [0.8, 0.6, 0.4]);
                f.within(d, [0.9, 0.7, 0.6][k])
            })
            .collect();
        let raw = f.all(&faces);
        let k = f.g.constant(scale);
        let root = f.g.mul(k, raw);
        Tape::new(&f.g, root)
    };
    let build_ball = |scale: f64| {
        let mut f = Field::new();
        let d: Vec<NodeId> = (0..3).map(|k| f.less(f.x[k], [0.7, 0.6, 0.35][k])).collect();
        let r = f.length(&d);
        let raw = f.less(r, 0.85);
        let k = f.g.constant(scale);
        let root = f.g.mul(k, raw);
        Tape::new(&f.g, root)
    };

    for (name, build) in [("turned box", build_box as fn(f64) -> Tape), ("ball", build_ball as fn(f64) -> Tape)] {
        let base_tape = build(1.0);
        let (base_parts, base_g) = occupied_parts_with_tangents(&base_tape, &ctx, &pts, h);
        assert_eq!(base_parts, occupied_parts(&base_tape, &ctx, &pts, h));
        assert_eq!(base_g, tangent_offsets(&base_tape, &ctx, &pts, h).1);
        assert!(base_parts.iter().any(|p| p.0 > 0.0 && p.0 < 1.0), "{name}: expected partial samples");

        for scale in [1e90, 1e-90, 1e160, 1e-160] {
            let tape = build(scale);
            let (parts, gs) = occupied_parts_with_tangents(&tape, &ctx, &pts, h);
            for (i, ((got, want), (g, wg))) in parts.iter().zip(&base_parts).zip(gs.iter().zip(&base_g)).enumerate() {
                assert!(got.0.is_finite() && got.1.iter().all(|v| v.is_finite()) && got.2.iter().all(|v| v.is_finite()), "{name} scale {scale:e} sample {i}: non-finite {got:?}");
                assert!(
                    (got.0 - want.0).abs() < 1e-11 && v3::norm(v3::sub(got.1, want.1)) < 1e-11 && (0..6).all(|k| (got.2[k] - want.2[k]).abs() < 1e-11),
                    "{name} scale {scale:e} sample {i}: {got:?} vs {want:?}"
                );
                if let Some((wn, wd)) = unit_plane(wg) {
                    let (gn, gd) = unit_plane(g).unwrap_or_else(|| panic!("{name} scale {scale:e} sample {i}: lost tangent plane"));
                    assert!(v3::norm(v3::sub(gn, wn)) < 1e-11 && (gd - wd).abs() < 1e-11, "{name} scale {scale:e} sample {i}: plane ({gn:?}, {gd}) vs ({wn:?}, {wd})");
                }
            }
        }
    }
}

#[test]
fn mixed_scale_branches_match_unit_scale_occupancy_and_region_faces() {
    let ctx = Ctx::new(0.0, Vec::new());
    let h = 1.0;
    let pts = [[0.0, 0.0, 0.0], [0.01, -0.01, 0.0], [-0.01, 0.01, 0.0], [-0.01, -0.01, 0.0], [0.01, 0.01, 0.0], [0.06249975, 0.09, 0.0], [-0.06250025, -0.09, 0.0]];

    let build_pair = |sx: f64, sy: f64, is_min: bool| -> Tape {
        let mut f = Field::new();
        let kx = f.g.constant(sx);
        let ky = f.g.constant(sy);
        let bx = f.g.mul(kx, f.x[0]);
        let by = f.g.mul(ky, f.x[1]);
        let root = if is_min { f.g.min(bx, by) } else { f.g.max(bx, by) };
        Tape::new(&f.g, root)
    };

    for (label, is_min) in [("max", false), ("min", true)] {
        let base = build_pair(1.0, 1.0, is_min);
        let mixed = build_pair(1e308, 1e-100, is_min);
        let (base_parts, _) = occupied_parts_with_tangents(&base, &ctx, &pts, h);
        let (mixed_parts, _) = occupied_parts_with_tangents(&mixed, &ctx, &pts, h);
        assert!(base_parts[0].0 > 0.2, "{label}: expected positive occupancy at origin, got {}", base_parts[0].0);
        for (i, (got, want)) in mixed_parts.iter().zip(&base_parts).enumerate() {
            assert!(
                (got.0 - want.0).abs() < 1e-11 && v3::norm(v3::sub(got.1, want.1)) < 1e-11 && (0..6).all(|k| (got.2[k] - want.2[k]).abs() < 1e-11),
                "{label} occupied_parts sample {i}: {got:?} vs {want:?}"
            );
        }

        let (base_share, base_faces) = region_faces(&base, &ctx, &pts, h, true, false);
        let (mixed_share, mixed_faces) = region_faces(&mixed, &ctx, &pts, h, true, false);
        for i in 0..pts.len() {
            assert!(
                (mixed_share[i].0 - base_share[i].0).abs() < 1e-11 && v3::norm(v3::sub(mixed_share[i].1, base_share[i].1)) < 1e-11,
                "{label} region_faces sample {i}: {:?} vs {:?}",
                mixed_share[i],
                base_share[i]
            );
            assert_eq!(mixed_faces[i].planes.len(), base_faces[i].planes.len(), "{label} sample {i}: plane count");
            assert_eq!(mixed_faces[i].any, base_faces[i].any, "{label} sample {i}: any flag");
            assert!(mixed_faces[i].planes.iter().all(|p| unit_plane(p).is_some()), "{label} sample {i}: zeroed plane {:?}", mixed_faces[i].planes);
        }
    }
}

#[test]
fn sets_part_handles_more_than_32_outer_sets_without_shift_overflow() {
    let s = 1.0;
    let mut sets: Vec<(Vec<[f64; 4]>, bool)> = Vec::new();
    for k in 0..33 {
        let cut = 0.2 + 0.002 * k as f64;
        sets.push((vec![[cut, -1.0, 0.0, 0.0], [cut, 0.0, -1.0, 0.0]], false));
    }
    let (v, c, cov) = sets_part(Some(&[0.0, 0.0, 0.0, 1.0]), &sets, s);
    assert!(v.is_finite() && c.iter().all(|x| x.is_finite()) && cov.iter().all(|x| x.is_finite()));
    assert!(v < 0.49 && (v - 0.46875).abs() < 1e-12, "expected 8^3 grid share 0.46875 (< 0.49, not unclipped 0.5), got {v}");

    let single_sets: Vec<(Vec<[f64; 4]>, bool)> = (0..33).map(|k| (vec![[0.1 + 0.001 * k as f64, -1.0, 0.0, 0.0]], false)).collect();
    let (sv, _, _) = sets_part(None, &single_sets, s);
    assert!((sv - 0.6).abs() < 1e-12, "expected exact 0.6 share, got {sv}");
}

#[test]
fn a_cancelled_affine_value_does_not_fill_its_cell() {
    // (big + (x - 2)) - big + 1/8 with big = +-2^54 is x - 15/8, air on [2, 3]: the gradient is
    // exactly x's, but every point rounds x - 2 away and reads 1/8 (37.5% filled along x).
    for big in [2f64.powi(54), -(2f64.powi(54))] {
        let mut f = Field::new();
        let big = f.g.constant(big);
        let x = f.less(f.x[0], 2.0);
        let sum = f.g.add(big, x);
        let back = f.g.sub(sum, big);
        let eighth = f.g.constant(0.125);
        let root = f.g.add(back, eighth);
        let fill = occupied_parts(&Tape::new(&f.g, root), &Ctx::new(0.0, Vec::new()), &[[2.5, 0.5, 0.5]], K as f64)[0].0;
        assert_eq!(fill, 0.0, "x - 15/8 is air on [2, 3]");
    }
}
