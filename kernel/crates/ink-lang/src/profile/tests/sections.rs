use super::*;

#[test]
fn collinear_arc_chords_keep_their_bumps() {
    let b = QUARTER;
    let pts = [
        [-22.75, -13.75, b],
        [-20.25, -16.25, -b],
        [-16.25, -20.25, b],
        [-13.75, -22.75, 0.0],
        [13.75, -22.75, b],
        [16.25, -20.25, -b],
        [20.25, -16.25, b],
        [22.75, -13.75, 0.0],
        [22.75, 13.75, b],
        [20.25, 16.25, -b],
        [16.25, 20.25, b],
        [13.75, 22.75, 0.0],
        [-13.75, 22.75, b],
        [-16.25, 20.25, -b],
        [-20.25, 16.25, b],
        [-22.75, 13.75, 0.0],
    ];
    let t = polygon(&pts).unwrap();
    let v = ev(&t, -22.017766952966, -15.517766952966);
    assert!(v.abs() <= 100.0 * allowance(&pts), "on the convex r2.5 arc: {v}");
    let v = ev(&t, -21.95, -15.45);
    assert!(v < 0.0, "inside the convex r2.5 arc: {v}");
    signs(|x, y| ev(&t, x, y), &pts, "collinear tangent arcs");
    for bs in [[-0.2, -0.2], [0.2, 0.2], [0.2, 0.0], [0.0, 0.2], [0.2, -0.2]] {
        let pts = [[0.0, 0.0, bs[0]], [4.0, 0.0, bs[1]], [8.0, 0.0, 0.0], [8.0, 6.0, 0.0], [0.0, 6.0, 0.0]];
        let t = polygon(&pts).unwrap();
        signs(|x, y| ev(&t, x, y), &pts, &format!("collinear chords {bs:?}"));
    }
}

#[test]
fn a_circular_wave_strip_keeps_its_trough() {
    let pts = [
        [-9.525, 6.2055375, -0.160222927551],
        [-7.14375, 5.422370833, 0.328888888889],
        [-2.38125, 5.422370833, -0.328888888889],
        [2.38125, 5.422370833, 0.328888888889],
        [7.14375, 5.422370833, -0.160222927551],
        [9.525, 6.2055375, 0.0],
        [9.525, 6.5357375, 0.160222927551],
        [6.947752424, 5.688109408, -0.328888888889],
        [2.577247576, 5.688109408, 0.328888888889],
        [-2.577247576, 5.688109408, -0.328888888889],
        [-6.947752424, 5.688109408, 0.160222927551],
        [-9.525, 6.5357375, 0.0],
    ];
    let t = polygon(&pts).unwrap();
    let v = ev(&t, -4.7625, 4.8);
    assert!(v < 0.0, "inside the wave strip's trough: {v}");
    signs(|x, y| ev(&t, x, y), &pts, "wave strip");
}

#[test]
fn random_tangent_arc_and_line_strips_have_the_winding_sign() {
    let mut rng = Rng(0xa703_6824_771e_903d);
    for case in 0..32 {
        let angle = rng.range(0.15, 0.7);
        let thickness = rng.range(0.1, 0.6);
        let count = 2 + (rng.f() * 5.0) as usize;
        let (mut p, mut heading) = ([0.0, 0.0], 0.0f64);
        let (mut lower, mut upper) = (Vec::new(), Vec::new());
        let mut edge = |turn: f64, size: f64| {
            let b = (turn / 4.0).tan();
            lower.push([p[0], p[1], b]);
            upper.push([p[0] - thickness * heading.sin(), p[1] + thickness * heading.cos(), b]);
            if turn == 0.0 {
                p = add(p, mul([heading.cos(), heading.sin()], size));
            } else {
                let c = add(p, mul([-heading.sin(), heading.cos()], size * turn.signum()));
                heading += turn;
                p = sub(c, mul([-heading.sin(), heading.cos()], size * turn.signum()));
            }
        };
        edge(0.0, rng.range(0.5, 3.0));
        edge(-angle, rng.range(2.0, 8.0));
        for k in 0..count {
            if case % 3 == 0 {
                edge(0.0, rng.range(0.2, 2.0));
            }
            edge(if k % 2 == 0 { 2.0 * angle } else { -2.0 * angle }, rng.range(2.0, 8.0));
        }
        edge(if count.is_multiple_of(2) { angle } else { -angle }, rng.range(2.0, 8.0));
        edge(0.0, rng.range(0.5, 3.0));
        edge(0.0, 0.0);
        let mut pts = lower;
        for k in (0..upper.len()).rev() {
            pts.push([upper[k][0], upper[k][1], if k == 0 { 0.0 } else { -upper[k - 1][2] }]);
        }
        if case % 2 == 0 {
            let n = pts.len();
            pts = (0..n).map(|k| [pts[n - 1 - k][0], pts[n - 1 - k][1], -pts[(2 * n - 2 - k) % n][2]]).collect();
        }
        let a = rng.range(0.0, std::f64::consts::TAU);
        let shift = [rng.range(-10.0, 10.0), rng.range(-10.0, 10.0)];
        for p in &mut pts {
            let q = add([a.cos() * p[0] - a.sin() * p[1], a.sin() * p[0] + a.cos() * p[1]], shift);
            (p[0], p[1]) = (q[0], q[1]);
        }
        let t = polygon(&pts).unwrap_or_else(|e| panic!("tangent strip {case}: {e}: {pts:?}"));
        signs(|x, y| ev(&t, x, y), &pts, &format!("tangent strip {case}"));
    }
}

#[test]
fn polygons_and_arcs() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let q = (std::f64::consts::PI / 8.0).tan();
    let rr = [[4.0, -6.0, q], [6.0, -4.0, 0.0], [6.0, 4.0, q], [4.0, 6.0, 0.0], [-4.0, 6.0, q], [-6.0, 4.0, 0.0], [-6.0, -4.0, q], [-4.0, -6.0, 0.0]];
    let slot = [[-8.0, -2.0, 0.0], [8.0, -2.0, 1.0], [8.0, 2.0, 0.0], [-8.0, 2.0, 1.0]];
    for (p, name) in [(&rr[..], "rounded rectangle"), (&slot[..], "slot")] {
        check(p, &mut rng, name);
    }
    let mut tried = 0;
    while tried < 150 {
        let n = 3 + (rng.f() * 24.0) as usize;
        let cw = rng.f() < 0.5;
        let (r0, bulge) = if tried % 3 == 0 { (10.0, 0.0) } else { (rng.range(3.0, 9.0), rng.range(0.0, 0.4)) };
        let pts = star(&mut rng, n, r0, 12.0, bulge, cw);
        if !simple(&pts) {
            continue;
        }
        tried += 1;
        check(&pts, &mut rng, "star");
    }
}

#[test]
fn tangent_arcs_leave_no_crease() {
    let mut rng = Rng(7);
    let t = polygon(&LOBES).unwrap();
    for (x, y) in [(154.7818, 306.9589), (153.7563, 304.1839)] {
        let (f, d) = (ev(&t, x, y), exact(&LOBES, x, y));
        assert!(f.abs() > 1e-4 && (f < 0.0) == (d < 0.0), "0409 at ({x}, {y}): {f} against {d}");
    }
    check(&LOBES, &mut rng, "0409's outer loop");
    let (t, _, tr) = build(&LOBES, allowance(&LOBES)).unwrap();
    fn terms(t: &T) -> usize {
        match t {
            T::Lin(..) | T::Disc(..) | T::Round { .. } => 1,
            T::Max(v) | T::Min(v) => v.iter().map(terms).sum(),
            T::Neg(a) => terms(a),
        }
    }
    let pieces = tr.pieces;
    assert!(pieces <= 7 && terms(&t) <= 114, "0409's outer loop: {pieces} pieces, {} terms", terms(&t));
    check(&EARS, &mut rng, "ears");
    check(&BENDS, &mut rng, "S bends");
    for sec in rounded_stars(&mut rng, 40) {
        check(&sec, &mut rng, "rounded star");
    }
}

const HUBS: [&[[f64; 3]]; 3] = [
    &[
        [0.0, 0.0, 0.0],
        [50.057767, -36.288534, 0.0],
        [61.056055, -9.736318, 0.0],
        [63.617511, -9.401372, 0.0],
        [71.567189, -12.694236, -0.020852],
        [71.864856, -12.832024, 0.507218],
        [72.047687, -12.740877, 0.087739],
        [72.0477, 12.740801, 0.506242],
        [71.864851, 12.832055, -0.020942],
        [71.567189, 12.694236, 0.0],
        [63.617511, 9.401372, 0.0],
        [61.056055, 9.736318, 0.0],
        [50.057767, 36.288534, 0.0],
        [51.632147, 38.3366, 0.0],
        [59.581825, 41.629464, -0.020852],
        [59.889738, 41.742516, 0.507218],
        [59.954568, 41.936247, 0.087739],
        [41.93631, 59.954524, 0.0],
    ],
    &[
        [-10.1487, 14.3474, 0.0],
        [-19.9321, 31.3669, 0.26694],
        [-21.2992, 32.163, -0.67498],
        [-24.5013, 40.2358, 0.0],
        [-24.5755, 40.3649, 0.43156],
        [-26.822, 40.9011, 0.07137],
        [-37.2391, 31.7108, 0.29185],
        [-37.4985, 30.0769, 0.29134],
        [-36.1675, 29.1004, -0.43797],
        [-29.0969, 19.9684, 0.31266],
        [-28.328, 18.3318, 0.0],
        [-14.3091, 10.2027, 0.36167],
        [-12.3078, 10.5431, -0.0395],
        [-10.4966, 12.3474, 0.36167],
    ],
    &[
        [-36.1872, 29.0904, -0.43913],
        [-29.1103, 19.9586, 0.31308],
        [-28.3419, 18.3197, 0.0],
        [-14.3053, 10.1803, 0.3619],
        [-12.3031, 10.5217, -0.03991],
        [-10.4753, 12.3427, 0.3619],
        [-10.1263, 14.3435, 0.0],
        [-19.9187, 31.3784, 0.26751],
        [-21.2891, 32.1746, -0.67647],
        [-24.4867, 40.2337, 0.0],
        [-24.5716, 40.3813, 0.43148],
        [-26.8177, 40.9178, 0.07155],
        [-37.2631, 31.7006, 0.29214],
        [-37.5211, 30.0652, 0.29163],
    ],
];

#[test]
fn rounded_data_is_read_exactly() {
    let mut rng = Rng(21);
    for (k, sec) in HUBS.iter().enumerate() {
        let t = polygon(sec).unwrap_or_else(|e| panic!("hub {k}: {e}"));
        check(sec, &mut rng, "hub");
        signs(|x, y| ev(&t, x, y), sec, "hub");
    }
    let stars = rounded_stars(&mut rng, 150);
    for (k, sec) in stars.iter().enumerate() {
        let r = decimals(sec, [1e2, 1e4, 1e6][k % 3]);
        if !simple(&r) {
            continue;
        }
        let t = polygon(&r).unwrap_or_else(|e| panic!("rounded star: {e}: {r:?}"));
        check(&r, &mut rng, "rounded star");
        signs(|x, y| ev(&t, x, y), &r, "rounded star");
    }
    let repeated = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 0.0, 0.4], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]];
    check(&repeated, &mut rng, "a repeated point");
}

#[test]
fn edges_in_an_arcs_segment_are_kept_out() {
    let mut rng = Rng(9);
    let q = (std::f64::consts::PI / 8.0).tan();
    let mut profiles = vec![vec![[20.0, 0.0, q], [0.0, 20.0, 0.0], [12.0, 12.0, 0.0]]];
    for g in [1.0, 1e-2, 1e-4] {
        let mut band = vec![[20.0, 0.0, q], [0.0, 20.0, 0.0]];
        band.extend((0..=8).map(|k| {
            let a = std::f64::consts::FRAC_PI_2 * (8 - k) as f64 / 8.0;
            [(20.0 - g) * a.cos(), (20.0 - g) * a.sin(), 0.0]
        }));
        profiles.push(band);
    }
    for p in &profiles {
        let t = polygon(p).unwrap_or_else(|e| panic!("{e}: {p:?}"));
        check(p, &mut rng, "arc closed in on");
        signs(|x, y| ev(&t, x, y), p, "arc closed in on");
    }
}

#[test]
fn a_polygon_across_any_magnitudes_is_built() {
    let src = "(def f (polygon (vec (vec 0 0) (vec 1e-100 0) (vec 2e-100 1e-100) (vec 1e70 1e70) (vec 0 1e70))))";
    assert!(interval_at(src, [1e60, 1e69]).hi < 0.0 && interval_at(src, [1e69, 1e60]).lo > 0.0);
}

#[test]
fn a_polygon_that_crosses_itself_is_refused_where_it_does() {
    let pts = [[5.04004, -1.33967668, 0.132669958832], [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, -5.0, 0.0], [5.04004, -5.0, 0.0]];
    let e = polygon(&pts).expect_err("refused");
    assert!(e.contains("crosses itself at (0.08"), "{e}");
    let cusp = [[-8.045452, 2.4257, 0.0], [-5.619752, 2.4257, 0.414214], [-8.045452, 0.0, 0.0]];
    if let Err(e) = polygon(&cusp) {
        panic!("a rounded cusp: {e}");
    }
    let q = -(std::f64::consts::PI / 8.0).tan();
    for (pts, what) in [
        (vec![[1.0, 1.0, q], [0.0, 0.0, 0.0], [2.0, 1.0, 0.0], [1e6, 1.0, 0.0], [1e6, 100.0, 0.0], [1.0, 100.0, 0.0]], "sag 0.1056"),
        (
            vec![[1.0, 1.0, q], [0.0, 0.0, 0.0], [1.9758289399641862, 1.6900000000000002, 0.0], [2112500.0, 1.6900000000000002, 0.0], [2112500.0, 100.0, 0.0], [1.0, 100.0, 0.0]],
            "sag 0.2401",
        ),
    ] {
        let e = polygon(&pts).expect_err(what);
        assert!(e.contains("crosses itself"), "{what}: {e}");
    }
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut tried = 0;
    while tried < 300 {
        let n = 3 + (rng.f() * 12.0) as usize;
        let (r0, bulge, cw) = (rng.range(1.0, 9.0), rng.range(0.2, 1.5), rng.f() < 0.5);
        let pts = star(&mut rng, n, r0, 12.0, bulge, cw);
        if simple(&pts) {
            continue;
        }
        tried += 1;
        if let Ok(t) = polygon(&pts) {
            panic!("accepted a crossing polygon: {pts:?}: {:?}", ev(&t, 0.0, 0.0));
        }
    }
    // Vertices built with bare degrees passed to cos/sin (radians) cross themselves and get the radian hint.
    let deg_mistake: Vec<[f64; 3]> = (0..12)
        .map(|i| {
            let a = (i * 30) as f64;
            [10.0 * a.cos(), 10.0 * a.sin(), 0.0]
        })
        .collect();
    let e = polygon(&deg_mistake).expect_err("bare degrees in cos/sin self-intersect");
    assert!(e.contains("crosses itself") && e.contains("radians") && e.contains("deg->rad"), "{e}");
}
