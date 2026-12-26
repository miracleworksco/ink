use super::*;

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to sweeps or volume integrals")]
fn pipe_has_the_right_volume() {
    let v = volume("(body b (shape (pipe (vec (vec 0 0 0) (vec 0 0 50)) 10 2)))", 0.25);
    let exact = PI * (100.0 - 64.0) * 50.0;
    assert!((v - exact).abs() / exact < 5e-3, "{v} vs {exact}");
    // Pappus's theorem: annulus area * quarter-circle arc length (r = 40).
    let v = volume(
        "(def arc (map (lambda (a) (vec (* 40 (cos a)) (* 40 (sin a)) 0)) (linspace 0 (/ pi 2) 21)))
         (body b (shape (pipe arc 10 2)))",
        0.3,
    );
    let exact = PI * 36.0 * (2.0 * PI * 40.0 / 4.0);
    assert!((v - exact).abs() / exact < 1e-2, "{v} vs {exact}");
}

#[test]
fn sweep_is_mitred_outside_a_joint() {
    let (_d, t) = field("(def s (sweep (rect-2d 2 2) (vec (vec 0 0 0) (vec 10 0 0) (vec 10 10 0)) (vec 0 0 1)))", "s");
    for p in [[10.5, -1.2, 0.0], [11.2, -0.5, 0.0]] {
        assert!((eval_point(&t, &CTX, p) - 0.2).abs() < 1e-6, "{p:?}: {}", eval_point(&t, &CTX, p));
    }
    assert!((eval_point(&t, &CTX, [10.95, -0.95, 0.0]) + 0.05).abs() < 1e-6);
}

#[test]
fn a_loop_is_mitred_where_it_closes() {
    let sq = "(param s 20) (def sq (closed (vec (vec 0 0 0) (vec 20 0 0) (vec 20 20 0) (vec 0 20 0))))
              (def sq2 (vec (vec 0 0 0) (vec 20 0 0) (vec 20 20 0) (vec 0 20 0) (vec (- s 20) 0 0)))";
    for body in ["(sweep (circle-2d 2) sq (vec 0 0 1))", "(sweep (rect-2d 2 3) sq (vec 0 0 1))", "(pipe sq 2 0.5)", "(sweep (circle-2d 2) sq2 (vec 0 0 1))"] {
        let (d, t) = field(&format!("{sq} (def f {body})"), "f");
        let ctx = d.ctx(&[], 0.0).unwrap();
        for p in [[-1.0, -1.0, 0.3], [-0.5, -1.0, 0.0], [-1.0, -0.5, 0.0], [-1.2, 0.5, 1.0], [0.5, -1.2, -1.0], [0.9, 0.7, 0.2]] {
            let (seam, corner) = (eval_point(&t, &ctx, p), eval_point(&t, &ctx, [20.0 - p[0], p[1], p[2]]));
            assert!((seam - corner).abs() < 1e-9, "{body} at {p:?}: {seam} where it closes, {corner} at the next corner");
        }
        if body.starts_with("(sweep (circle") {
            let v = eval_point(&t, &ctx, [-1.0, -1.0, 0.0]);
            assert!((v - (2f64.sqrt() - 2.0)).abs() < 5e-3, "{body}: {v}");
        }
    }
}

#[test]
fn a_nonplanar_loop_s_sweep_is_continuous() {
    let corners = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 10.0], [0.0, 20.0, 20.0], [-5.0, 10.0, 5.0]];
    let pts: Vec<String> = corners.iter().map(|p| format!("(vec {} {} {})", p[0], p[1], p[2])).collect();
    let (_d, t) = field(&format!("(def f (sweep (rect-2d 1 4) (closed (vec {})) (vec 0 0 1)))", pts.join(" ")), "f");
    let f = |p: [f64; 3]| eval_point(&t, &CTX, p);
    let (a, b) = ([-0.8159, -1.976, 1.137], [-0.8161, -1.976, 1.137]);
    assert!((f(a) - f(b)).abs() < 2e-4, "across the closing seam: {} and {}", f(a), f(b));
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut r = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    for c in corners {
        for _ in 0..4000 {
            let p = [c[0] + 3.0 * r(), c[1] + 3.0 * r(), c[2] + 3.0 * r()];
            let d = [r(), r(), r()];
            let k = 2e-4 / (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let q = [p[0] + k * d[0], p[1] + k * d[1], p[2] + k * d[2]];
            assert!((f(p) - f(q)).abs() <= 1.1 * 2e-4, "near {c:?}: {} at {p:?}, {} at {q:?}", f(p), f(q));
        }
    }
}

#[test]
fn sweep_of_a_circle_matches_a_tube() {
    let src = "(def path (map (lambda (a) (vec (* 60 (cos a)) (* 60 (sin a)) (* 5 a))) (linspace 0 1.2 41)))
               (def swept (sweep (circle-2d 6) path (vec 0 0 1)))
               (def rod (tube path 6))";
    let (_d, ts) = field(src, "swept");
    let (_d2, tt) = field(src, "rod");
    let mut r = Lcg(3);
    let mut worst = 0.0f64;
    for _ in 0..400 {
        let a = r.range(0.2, 1.0);
        let c = [60.0 * a.cos(), 60.0 * a.sin(), 5.0 * a];
        let p = [c[0] + r.range(-8.0, 8.0), c[1] + r.range(-8.0, 8.0), c[2] + r.range(-8.0, 8.0)];
        let (s, t) = (eval_point(&ts, &CTX, p), eval_point(&tt, &CTX, p));
        if t.abs() < 3.0 {
            worst = worst.max((s - t).abs());
        }
    }
    assert!(worst < 0.1, "sweep deviates from tube by {worst}");
}

#[test]
fn swept_paths_that_overlap_themselves_are_reported() {
    let failures = |src: &str, params: &[(String, ink::lang::Given)]| {
        let d = ink::load_str_with(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT), params).unwrap_or_else(|e| panic!("{e:?}"));
        let ctx = d.ctx(params, 0.0).unwrap();
        let v = ink::view::ModelView::new(d, ctx);
        v.doc.check_failures(&v.ctx, v.accuracy(), &[])
    };
    let none = Vec::<String>::new();
    let l = "(param k 2) (body hose (shape (tube (vec (vec 0 0 0) (vec 10 0 0) (vec 10 10 k) (vec 5 10 k) (vec 5 -5 k)) 0.9)))";
    assert_eq!(failures(l, &[]), none);
    let w = failures(l, &[("k".into(), 1.0.into())]);
    assert!(w.len() == 1 && w[0].contains("runs through itself") && w[0].contains("(5, 0, 0) and (5, 0, 1)") && w[0].contains("k = 1"), "{w:?}");
    let w = failures("(body pin (shape (sweep (circle-2d 1.5) (vec (vec 0 0 0) (vec 20 0 0) (vec 20 2 0) (vec 0 2 0)) (vec 0 0 1))))", &[]);
    assert!(w.iter().any(|w| w.contains("turns too sharply")), "{w:?}");
    assert_eq!(failures("(body jog (shape (tube (vec (vec 0 0 0) (vec 10 0 0) (vec 10 2 0) (vec 20 2 0)) 3)))", &[]), none);
    let spring = |how: &str, pitch: f64| format!("(body s (shape {}))", how.replace("PTS", &format!("(helix-points 10 {pitch} 4 192)")));
    assert_eq!(failures(&spring("(tube PTS 1)", 2.0), &[]), none);
    assert!(failures(&spring("(tube PTS 1)", 1.9), &[])[0].contains("runs through itself"));
    assert_eq!(failures(&spring("(sweep (circle-2d 1) PTS (vec 0 0 1))", 2.05), &[]), none);
    let ring = |w: f64| format!("(body ring (shape (tube (closed (vec (vec 0 0 0) (vec 20 0 0) (vec 20 {w} 0) (vec 0 {w} 0))) 1)))");
    assert_eq!(failures(&ring(20.0), &[]), none);
    assert!(failures(&ring(1.0), &[]).iter().any(|w| w.contains("runs through itself")));
    let w = failures("(def u (vec (vec 0 0 0) (vec 10 0 0) (vec 10 1.5 0) (vec 0 1.5 0))) (body hose (shape (subtract (tube u 1) (tube u 0.9))))", &[]);
    assert!(w.len() == 2 && w.iter().all(|w| w.contains("reaches 1 mm")), "{w:?}");
}

#[test]
fn a_loop_is_a_loop_to_the_sweep_and_its_check() {
    use ink::lang::check::{LOOP_GAP, path_thickness};
    let square = |gap: f64| vec![[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0], [0.0, 0.0, gap]];
    let bend_at = |gap: f64| path_thickness(&square(gap), 15.0).0.unwrap().at[0];
    for gap in [0.5 * LOOP_GAP, 2.0 * LOOP_GAP] {
        let src = format!("(import \"std\") (def c (path-closes (vec (vec 0 0 0) (vec 20 0 0) (vec 20 20 0) (vec 0 20 0) (vec 0 0 {gap}))))");
        let d = ink::load_str(&src, "test", Path::new(ROOT)).unwrap();
        let closes =
            d.g.as_const(match d.def("c") {
                Some(Value::Field(f, _)) => *f,
                _ => panic!(),
            })
            .unwrap()
                < 0.0;
        assert_eq!(closes, bend_at(gap) == bend_at(0.0), "gap {gap}: std says loop {closes}");
    }
}

#[test]
fn profile_reach_is_the_farthest_point() {
    for (profile, reach) in [("(circle-2d 1)", 1.0), ("(rect-2d 4 0.5)", 2.0f64.hypot(0.25)), ("(move (circle-2d 1) 3 0 0)", 4.0), ("(circle-2d (+ 1.5 (* 0.5 z)))", 2.0)] {
        let d = ink::load_str(&format!("(import \"std\") (def r (profile-reach {profile}))"), "test", Path::new(ROOT)).unwrap();
        let r =
            d.g.as_const(match d.def("r") {
                Some(Value::Field(f, _)) => *f,
                _ => panic!(),
            })
            .unwrap();
        assert!(r >= reach && r <= reach * 1.003, "{profile}: {r}, not {reach}");
    }
}

fn convex_dist(p: [f64; 2], c: &[[f64; 2]]) -> f64 {
    let n = c.len();
    let d = (0..n).map(|i| seg_dist([p[0], p[1], 0.0], [c[i][0], c[i][1], 0.0], [c[(i + 1) % n][0], c[(i + 1) % n][1], 0.0])).fold(f64::INFINITY, f64::min);
    let side = |i: usize| {
        let (a, b) = (c[i], c[(i + 1) % n]);
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    if (0..n).all(|i| side(i) >= 0.0) { -d } else { d }
}

#[test]
fn std_primitives_are_exact_distances() {
    let mut r = Lcg(7);
    let near = |a: f64, b: f64, at: &dyn std::fmt::Debug| assert!((a - b).abs() < 1e-9, "{at:?}: {a} vs {b}");
    let box_dist = |q: [f64; 3]| q.iter().map(|v| v.max(0.0).powi(2)).sum::<f64>().sqrt() + q.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(0.0);
    let (_d, ring) = field("(def f (extrude-z (ring-2d 3 5) -2 4))", "f");
    let (_d, hex) = field("(def f (hexagon-2d 10))", "f");
    let rh = 10.0 / 3f64.sqrt();
    let hexagon: Vec<[f64; 2]> = (0..6)
        .map(|k| {
            let a = PI / 2.0 + PI / 3.0 * k as f64;
            [rh * a.cos(), rh * a.sin()]
        })
        .collect();
    let cones: Vec<(Tape, [f64; 4])> = [[6.0, 2.0, -3.0, 5.0], [2.0, 7.0, 0.0, 4.0], [5.0, 0.0, 1.0, 9.0], [0.0, 4.0, -2.0, 2.0], [3.0, 3.0, 0.0, 10.0]]
        .into_iter()
        .map(|[r0, r1, z0, z1]| (field(&format!("(def f (cone-z {r0} {r1} {z0} {z1}))"), "f").1, [r0, r1, z0, z1]))
        .collect();
    let (_d, corners) = field("(def f (emax (slab-x -1 3) (slab-y 2 5) (slab-z -4 0)))", "f");
    let (_d, along_x) = field("(def f (extrude-x (rect-2d 4 2) 1 6))", "f");
    for _ in 0..4000 {
        let p = [r.range(-12.0, 12.0), r.range(-12.0, 12.0), r.range(-8.0, 14.0)];
        let rad = p[0].hypot(p[1]);
        let (ring_2d, dz) = ((rad - 4.0).abs() - 1.0, (p[2] - 1.0).abs() - 3.0);
        let want = if ring_2d > 0.0 && dz > 0.0 { ring_2d.hypot(dz) } else { ring_2d.max(dz) };
        near(eval_point(&ring, &CTX, p), want, &p);
        near(eval_point(&hex, &CTX, p), convex_dist([p[0], p[1]], &hexagon), &p);
        for (t, [r0, r1, z0, z1]) in &cones {
            let profile = [[-r0, *z0], [*r0, *z0], [*r1, *z1], [-r1, *z1]];
            near(eval_point(t, &CTX, p), convex_dist([rad, p[2]], &profile), &(p, r0, r1));
        }
        near(eval_point(&corners, &CTX, p), box_dist([(p[0] - 1.0).abs() - 2.0, (p[1] - 3.5).abs() - 1.5, (p[2] + 2.0).abs() - 2.0]), &p);
        near(eval_point(&along_x, &CTX, p), box_dist([(p[0] - 3.5).abs() - 2.5, p[1].abs() - 2.0, p[2].abs() - 1.0]), &p);
    }
    let (_d, row) = field("(def f (repeat-linear (cylinder-z 1 2) 5 3 1 0))", "f");
    let (_d, copies) = field("(def f (pattern-linear (cylinder-z 1 2) 5 3 1 0))", "f");
    for _ in 0..2000 {
        let p = [r.range(-6.0, 20.0), r.range(-6.0, 9.0), r.range(-3.0, 3.0)];
        near(eval_point(&row, &CTX, p), eval_point(&copies, &CTX, p), &p);
    }
}

#[test]
fn patterns_make_copies() {
    let v1 = volume("(body b (shape (move (sphere 3) 20 0 0)))", 0.2);
    let v6 = volume("(body b (shape (pattern-polar (move (sphere 3) 20 0 0) 6)))", 0.2);
    assert!((v6 / v1 - 6.0).abs() < 0.02, "{}", v6 / v1);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to sweeps or volume integrals")]
fn swept_rectangle_has_area_times_length() {
    // Helix (r = 30, pitch = 20, 1 turn): section centroid on path & curvature below self-intersection => V = A * L.
    let v = volume(
        "(def path (helix-points 30 20 1 45))
         (body b (shape (sweep (rect-2d 6 3) path (vec 0 0 1))))",
        0.4,
    );
    let len = (2.0 * PI * 30.0f64).hypot(20.0);
    let exact = 18.0 * len;
    assert!((v - exact).abs() / exact < 1e-2, "{v} vs {exact}");
}

#[test]
fn provenance_names_the_construction_under_a_point() {
    let d = ink::load_str(
        "(import \"std\")
         (def left (sphere 10))
         (def right (move (box 10 10 10) 15 0 0))
         (def both (min left (tag hole-free right)))",
        "t",
        Path::new(ROOT),
    )
    .unwrap();
    let Value::Field(f, _) = d.def("both").unwrap().clone() else { panic!() };
    let t = Tape::new(&d.g, f);
    let names = |p: [f64; 3]| -> Vec<String> { ink::eval::provenance(&t, &CTX, p).iter().map(|&i| d.g.tag_names[i as usize].clone()).collect() };
    assert_eq!(names([-10.0, 0.0, 0.0]), vec!["both", "left"]);
    assert_eq!(names([20.0, 0.0, 0.0]), vec!["both", "hole-free", "right"]);
}

#[test]
fn fillet_union_rounds_the_inside_edge() {
    let (_d, t) = field("(def f (fillet-union (- z) (- x) 2 90))", "f");
    for a in [0.2f64, 0.7, 1.2] {
        let p = [-2.0 + 2.0 * a.cos(), 0.0, -2.0 + 2.0 * a.sin()];
        assert!(eval_point(&t, &CTX, p).abs() < 1e-9, "not on the fillet at {p:?}");
    }
    assert!((eval_point(&t, &CTX, [-5.0, 0.0, -3.0]) - 3.0).abs() < 1e-9);
    assert!(eval_point(&t, &CTX, [5.0, 0.0, 1.0]) < 0.0);
}

#[test]
fn a_fillet_warped_to_a_point_is_a_value() {
    use ink::claims::{ClaimOptions, Status::*, run_asserts};
    let f = "(def f (fillet-union (- z) (- x) 2 90))";
    let (_d, t) = field(f, "f");
    let at = [-1.0, 0.0, -1.0];
    let v = eval_point(&t, &CTX, at);
    assert!((v - (2.0 - 2f64.sqrt())).abs() < 1e-9, "{v}");
    let claims = |src: &str| {
        let mut view = view(&format!("(import \"std\")\n{f}\n{src}"));
        let got = run_asserts(&mut view, None, false, ClaimOptions::default()).unwrap().asserts;
        got.iter().map(|a| (a.name.clone(), a.check.status)).collect::<Vec<_>>()
    };
    let src = format!(
        "(require below (value (warp f -1 0 -1) < {hi}))
         (require above (value (warp f -1 0 -1) > {lo}))
         (require false-below (value (warp f -1 0 -1) < {lo}))
         (require moving (value (warp f (+ -1 (/ t 1s)) 0 -1) < 1.5))",
        hi = v + 1e-6,
        lo = v - 1e-6
    );
    let n = |s: &str| s.to_string();
    assert_eq!(claims(&src), vec![(n("below"), Holds), (n("above"), Holds), (n("false-below"), Fails), (n("moving"), Holds)]);
    for moved in ["(+ x 1) y z", "(* 2 x) y z", "(- 0 z) y x", "-1 0 (+ z -1)"] {
        let src = format!("{f}\n(require r (value (warp f {moved}) < 1))");
        let e = ink::load_str(&format!("(import \"std\")\n{src}"), "claims", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{moved} loaded"));
        assert!(format!("{e:?}").contains("not fields of x y z"), "{moved}: {e:?}");
    }
}

fn wedge_distance(p: [f64; 2], na: [f64; 2], nb: [f64; 2], k: f64) -> f64 {
    let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
    let (ga, gb) = (dot(na, p) - k, dot(nb, p) - k);
    if ga >= 0.0 && gb >= 0.0 {
        return -ga.min(gb);
    }
    let det = na[0] * nb[1] - na[1] * nb[0];
    let q = [k * (nb[1] - na[1]) / det, k * (na[0] - nb[0]) / det];
    let mut d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
    for (n, g, m) in [(na, ga, nb), (nb, gb, na)] {
        let foot = [p[0] - g * n[0], p[1] - g * n[1]];
        if g < 0.0 && dot(m, foot) - k >= 0.0 {
            d = d.min(-g);
        }
    }
    d
}

#[test]
fn fillets_roll_a_ball_at_the_stated_angle() {
    let r = 1.5;
    let mut rng = Lcg(5);
    for angle in [20.0f64, 45.0, 60.0, 90.0, 120.0, 150.0, 170.0] {
        let phi = (180.0 - angle).to_radians();
        let (na, nb) = ([0.0, 1.0], [phi.sin(), phi.cos()]);
        let src = format!(
            "(def b (+ (* {} x) (* {} z)))
             (def u (fillet-union z b {r} {angle}))
             (def i (fillet-intersect z b {r} {angle}))",
            nb[0], nb[1]
        );
        let (_d, tu) = field(&src, "u");
        let (_d, ti) = field(&src, "i");
        for _ in 0..400 {
            let p = [rng.range(-8.0, 8.0), rng.range(-3.0, 3.0), rng.range(-8.0, 8.0)];
            let q = [p[0], p[2]];
            let want_u = r - wedge_distance(q, na, nb, r);
            let want_i = wedge_distance([-q[0], -q[1]], na, nb, r) - r;
            let (got_u, got_i) = (eval_point(&tu, &CTX, p), eval_point(&ti, &CTX, p));
            assert!((got_u - want_u).abs() < 1e-9, "union at {angle}: {got_u} vs {want_u} at {p:?}");
            assert!((got_i - want_i).abs() < 1e-9, "intersect at {angle}: {got_i} vs {want_i} at {p:?}");
        }
        let bis = [na[0] + nb[0], na[1] + nb[1]];
        let len = (bis[0] * bis[0] + bis[1] * bis[1]).sqrt();
        let c = r / (angle.to_radians() * 0.5).sin();
        let centre = [bis[0] / len * c, bis[1] / len * c];
        for d in [0.02, -0.02] {
            let at = [centre[0] - bis[0] / len * (r + d), centre[1] - bis[1] / len * (r + d)];
            let bx = [at[0], 0.0, at[1]].map(|v| ink::interval::I::new(v - 0.002, v + 0.002));
            let bound = ink::eval::eval_interval(&tu, &CTX, bx, None);
            assert!(if d < 0.0 { bound.lo > 0.0 } else { bound.hi < 0.0 }, "{angle}: {bound:?} at {at:?}");
            for _ in 0..20 {
                let p = bx.map(|i| rng.range(i.lo, i.hi));
                let v = eval_point(&tu, &CTX, p);
                assert!(bound.lo <= v && v <= bound.hi, "{angle}: {v} outside {bound:?}");
            }
        }
    }
    for (boss, angle) in [("(move (cylinder-z 5 60) 0 0 10)", 90.0f64), ("(* (cos (deg->rad 20)) (- (len2 x y) (- 5 (* z (tan (deg->rad 20))))))", 110.0)] {
        let (_d, t) = field(&format!("(def f (fillet-union z {boss} 2 {angle}))"), "f");
        let phi = (180.0 - angle).to_radians();
        let (na, nb) = ([0.0, 1.0], [phi.sin(), phi.cos()]);
        for _ in 0..400 {
            let (rho, th, z) = (rng.range(3.0, 12.0), rng.range(0.0, 6.3), rng.range(-3.0, 6.0));
            let want = 2.0 - wedge_distance([rho - 5.0, z], na, nb, 2.0);
            let got = eval_point(&t, &CTX, [rho * th.cos(), rho * th.sin(), z]);
            assert!((got - want).abs() < 1e-9, "{boss}: {got} vs {want} at rho {rho} z {z}");
        }
    }
    let src = "(def a (move (box 20 20 4) 0 0 2))
               (def b (min (move (cylinder-z 3 20) 4 0 10) (move (box 2 15 12) -5 0 8)))
               (def c (max (circle-2d 8) (- (abs z) 5)))
               (def new-u (fillet-union a b 1.5 90))
               (def old-u (select (neg (min (- 1.5 a) (- 1.5 b)))
                 (- (max 1.5 (min a b)) (len2 (max (- 1.5 a) 0) (max (- 1.5 b) 0))) (min a b)))
               (def new-i (fillet-intersect c (- z 3) 1.2 90))
               (def old-i (select (neg (min (+ 1.2 c) (+ 1.2 (- z 3))))
                 (+ (min -1.2 (max c (- z 3))) (len2 (max (+ 1.2 c) 0) (max (+ 1.2 (- z 3)) 0))) (max c (- z 3))))";
    let src = format!("{src} (def sharp-u (min a b)) (def sharp-i (max c (- z 3)))");
    let mut beads = 0;
    for (new, old, sharp) in [("new-u", "old-u", "sharp-u"), ("new-i", "old-i", "sharp-i")] {
        let [tn, to, ts] = [new, old, sharp].map(|n| field(&src, n).1);
        for _ in 0..2000 {
            let p = [rng.range(-12.0, 12.0), rng.range(-12.0, 12.0), rng.range(-4.0, 16.0)];
            let (vn, vo) = (eval_point(&tn, &CTX, p), eval_point(&to, &CTX, p));
            if vn != vo {
                assert_eq!(vn, eval_point(&ts, &CTX, p), "{new} at {p:?}: {vn} vs {vo}");
                beads += 1;
            }
            let bx = p.map(|v| ink::interval::I::new(v - 0.3, v + 0.3));
            let [bn, bo, bs] = [&tn, &to, &ts].map(|t| ink::eval::eval_interval(t, &CTX, bx, None));
            assert!(bn.lo >= bo.lo.min(bs.lo) && bn.hi <= bo.hi.max(bs.hi), "{new}: {bn:?} looser than {bo:?} and {bs:?} over {bx:?}");
        }
    }
    assert!(beads > 0, "no bead removed");
}

#[test]
fn fillets_and_chamfers_add_nothing_where_the_faces_are_not_a_corner() {
    let src = "(def base (move (box 90 20 5) 0 0 2.5))
               (def lug (move (box 24 6 29) 0 0 15.5))
               (def f (fillet-union lug base 5 90))
               (def ch (chamfer-union lug base 5))
               (def fi (fillet-intersect (neg lug) (neg base) 5 90))
               (def ci (chamfer-intersect (neg lug) (neg base) 5))";
    let [tf, tc, tfi, tci] = ["f", "ch", "fi", "ci"].map(|n| field(src, n).1);
    let mut rng = Lcg(11);
    for _ in 0..20000 {
        let p = if rng.range(0.0, 1.0) < 0.5 {
            [rng.range(-30.0, 30.0), rng.range(-12.0, 12.0), rng.range(-4.0, -0.0001)]
        } else {
            [rng.range(-17.0, 17.0), rng.range(-8.0, 8.0), rng.range(-0.1, -0.0001)]
        };
        for (t, what) in [(&tf, "fillet"), (&tc, "chamfer")] {
            assert!(eval_point(t, &CTX, p) > 0.0, "{what} adds material under the base at {p:?}");
        }
        for (t, what) in [(&tfi, "fillet-intersect"), (&tci, "chamfer-intersect")] {
            assert!(eval_point(t, &CTX, p) < 0.0, "{what} at {p:?}");
        }
    }
    let (r, na, nb) = (5.0, [1.0, 0.0], [0.0, 1.0]);
    for _ in 0..400 {
        let (x, y, z) = (rng.range(-10.0, 10.0), rng.range(3.0, 9.0), rng.range(5.0, 9.0));
        let want = r - wedge_distance([y - 3.0, z - 5.0], na, nb, r);
        let got = eval_point(&tf, &CTX, [x, y, z]);
        assert!((got - want).abs() < 1e-9, "fillet {got} vs {want} at {:?}", [x, y, z]);
    }
    let got = eval_point(&tc, &CTX, [0.0, 5.5, 7.5]);
    assert!(got.abs() < 1e-9, "chamfer {got} on its plane");
}

#[test]
fn fillets_add_nothing_off_a_coplanar_seam() {
    let src = "(def a (move (box 80 60 12) 40 0 -6))
               (def b (move (box 12 60 70) 6 0 -35))
               (def f (fillet-union a b 5 90))
               (def ch (chamfer-union a b 5))";
    let [tf, tc] = ["f", "ch"].map(|n| field(src, n).1);
    let mut rng = Lcg(17);
    for _ in 0..4000 {
        let y = rng.range(30.0, 31.5) * if rng.range(0.0, 1.0) < 0.5 { 1.0 } else { -1.0 };
        let p = if rng.range(0.0, 1.0) < 0.5 { [rng.range(-1.5, 0.0), y, rng.range(-12.0, 0.0)] } else { [rng.range(0.0, 12.0), y, rng.range(0.0, 1.5)] };
        for (t, what) in [(&tf, "fillet"), (&tc, "chamfer")] {
            assert!(eval_point(t, &CTX, p) > 0.0, "{what} adds material off a seam at {p:?}");
        }
    }
    for p in [[13.0, 0.0, 0.01], [13.0, 0.0, 0.5], [14.0, 0.0, 0.5], [15.0, 0.0, 0.1], [-0.5, 0.0, -14.0], [-0.01, 0.0, -13.0]] {
        for (t, what) in [(&tf, "fillet"), (&tc, "chamfer")] {
            assert!(eval_point(t, &CTX, p) > 0.0, "{what} adds bulge on L-bracket outer face at {p:?}");
        }
    }
}

#[test]
fn nested_fillets_do_not_multiply_tape_instructions() {
    let base = "(def b0 (box 20 20 20))
                (def b1 (move (box 20 20 20) 15 0 0))
                (def b2 (move (box 20 20 20) 0 15 0))
                (def b3 (move (box 20 20 20) 0 0 15))
                (def b4 (move (box 20 20 20) -15 0 0))";
    let plain = format!("{base} (def f (min b0 b1 b2 b3 b4))");
    let nested = format!(
        "{base}
         (def f1 (fillet-union b0 b1 2 90))
         (def f2 (fillet-union f1 b2 2 90))
         (def f3 (fillet-union f2 b3 2 90))
         (def f  (fillet-union f3 b4 2 90))"
    );
    let (_d0, tp) = field(&plain, "f");
    let (_d1, tn) = field(&nested, "f");
    assert!(tn.len() < tp.len() + 250, "nested fillet tape bloated: {} vs plain {}", tn.len(), tp.len());
}

#[test]
fn warped_and_scaled_fillets_keep_exact_corner_test() {
    let src = "(def base (move (box 90 20 5) 0 0 2.5))
               (def lug (move (box 24 6 29) 0 0 15.5))
               (def f0 (fillet-union lug base 5 90))
               (def f-rot (rotate-z (move f0 10 -5 3) 37))
               (def f-scl (scale f0 2.5))
               (def f-neg (scale f0 -1.5))";
    let [t0, trot, tscl, tneg] = ["f0", "f-rot", "f-scl", "f-neg"].map(|n| field(src, n).1);
    let mut rng = Lcg(23);
    let ang = 37.0f64.to_radians();
    let (s, c) = (ang.sin(), ang.cos());
    for _ in 0..500 {
        let p = [rng.range(-18.0, 18.0), rng.range(-9.0, 9.0), rng.range(-3.0, 10.0)];
        let v0 = eval_point(&t0, &CTX, p);
        let pm = [p[0] + 10.0, p[1] - 5.0, p[2] + 3.0];
        let pr = [c * pm[0] - s * pm[1], s * pm[0] + c * pm[1], pm[2]];
        assert!((eval_point(&trot, &CTX, pr) - v0).abs() < 1e-9, "rot-move mismatch at {p:?}");
        assert!((eval_point(&tscl, &CTX, p.map(|v| v * 2.5)) - 2.5 * v0).abs() < 1e-9, "scale mismatch at {p:?}");
        assert!((eval_point(&tneg, &CTX, p.map(|v| v * -1.5)) - 1.5 * v0).abs() < 1e-9, "neg-scale mismatch at {p:?}");
    }
}

#[test]
fn polar_repeated_and_ranged_fillets_bound_over_seams() {
    let src = "(def lug (move (box 8 4 10) 12 0 5))
               (def hub (cylinder-z 10 10))
               (def f (repeat-polar (fillet-union hub lug 2 90) 6))
               (def m (rotate-z f (* t 30)))";
    let (_d, tf) = field(src, "f");
    let (_d, tm) = field(src, "m");
    let bx = [ink::interval::I::new(8.0, 14.0), ink::interval::I::new(-2.0, 2.0), ink::interval::I::new(-2.0, 4.0)];
    let g = ink::eval::eval_interval_grad(&tf, &CTX, bx);
    let mid = eval_point(&tf, &CTX, bx.map(|i| i.mid()));
    assert!(g.v.lo <= mid && mid <= g.v.hi, "grad bound {:?} missed {mid}", g.v);
    let mut ctx_t = CTX.clone();
    ctx_t.t = 0.5;
    ctx_t.t_span = Some((0.0, 1.0));
    let v = ink::eval::eval_interval(&tm, &ctx_t, bx, None);
    let mut pt_ctx = CTX.clone();
    pt_ctx.t = 0.5;
    let mp = eval_point(&tm, &pt_ctx, bx.map(|i| i.mid()));
    assert!(v.lo <= mp && mp <= v.hi, "scoped bound {v:?} missed {mp}");
}

#[test]
fn shapes_placed_on_a_path_frame() {
    let src = "(def path (vec (vec 0 0 0) (vec 0 10 0) (vec 0 20 0)))
               (def f (place (box 2 2 4) (nth (path-frames path (vec 0 0 1)) 1)))";
    let (_d, t) = field(src, "f");
    assert!(eval_point(&t, &CTX, [0.0, 10.0, 0.0]) < -0.9);
    assert!(eval_point(&t, &CTX, [0.0, 11.9, 0.0]) < 0.0 && eval_point(&t, &CTX, [0.0, 12.1, 0.0]) > 0.0, "local z should run along +y");
}
