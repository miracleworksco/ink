use super::*;

#[test]
fn polyline_distance_is_exact() {
    let pts = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 5.0, 3.0], [2.0, 8.0, -4.0]];
    let (_d, t) = field("(def f (polyline-distance (vec (vec 0 0 0) (vec 10 0 0) (vec 10 5 3) (vec 2 8 -4))))", "f");
    let mut r = Lcg(1);
    for _ in 0..500 {
        let p = [r.range(-5.0, 15.0), r.range(-5.0, 12.0), r.range(-8.0, 8.0)];
        let want = pts.windows(2).map(|w| seg_dist(p, w[0], w[1])).fold(f64::INFINITY, f64::min);
        assert!((eval_point(&t, &CTX, p) - want).abs() < 1e-9);
    }
}

#[test]
fn polygon_is_a_signed_distance_bound_and_polygon_distance_exact_outside() {
    let pts = "(vec (vec 0 0) (vec 10 0) (vec 10 4) (vec 4 4) (vec 4 10) (vec 0 10))";
    let (_d, t) = field(&format!("(def f (polygon {pts}))"), "f");
    let (_e, te) = field(&format!("(def f (polygon-distance {pts}))"), "f");
    let inside = |x: f64, y: f64| (0.0..=10.0).contains(&x) && (0.0..=4.0).contains(&y) || (0.0..=4.0).contains(&x) && (0.0..=10.0).contains(&y);
    let verts = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [4.0, 4.0], [4.0, 10.0], [0.0, 10.0]];
    let mut r = Lcg(2);
    for _ in 0..2000 {
        let (x, y) = (r.range(-3.0, 13.0), r.range(-3.0, 13.0));
        let d = (0..6)
            .map(|i| {
                let (a, b) = (verts[i], verts[(i + 1) % 6]);
                seg_dist([x, y, 0.0], [a[0], a[1], 0.0], [b[0], b[1], 0.0])
            })
            .fold(f64::INFINITY, f64::min);
        let want = if inside(x, y) { -d } else { d };
        let got = eval_point(&t, &CTX, [x, y, 7.0]);
        assert!(got.abs() <= d + 1e-9 && (got < 0.0) == (want < 0.0) || d < 1e-9, "at ({x}, {y}): {got} vs {want}");
        let exact = eval_point(&te, &CTX, [x, y, 7.0]);
        assert!((exact < 0.0) == (want < 0.0) || d < 1e-9, "at ({x}, {y}): {exact} vs {want}");
        if want > 0.0 {
            assert!((exact - want).abs() < 1e-9, "outside at ({x}, {y}): {exact} vs {want}");
        }
    }
    let (_d, t2) = field("(def f (polygon (vec (vec 0 10) (vec 4 10) (vec 4 4) (vec 10 4) (vec 10 0) (vec 0 0))))", "f");
    assert!((eval_point(&t2, &CTX, [2.0, 8.0, 0.0]) + 2.0).abs() < 1e-9);
}

#[test]
fn std_promised_slopes_hold_for_their_floats() {
    let mut fields: Vec<(String, f64)> = Vec::new();
    for n in 3..=9 {
        let big = 1.0 + 10f64.powi(n);
        fields.push((format!("(cone-z 1 {big} 0 1)"), 2.0));
        fields.push((format!("(cone-z {big} 1 0 1)"), 2.0));
        fields.push((format!("(cone-z 0 1 0 {big})"), 2.0));
    }
    for f in ["(cone-z 0 1 0 1)", "(cone-z 3 1 -2 5)", "(cone-z 2 2 0 1)", "(extrude-z (hexagon-2d 7) -1 1)", "(gyroid 10)", "(extrude-z (gt-pulley-teeth-2d 20 2 0) -1 1)"] {
        fields.push((f.to_string(), 8.0));
    }
    let mut r = Lcg(5);
    for (f, size) in &fields {
        let (_d, t) = field(&format!("(def f {f})"), "f");
        let mut pts: Vec<[f64; 3]> = (0..3000).map(|_| [r.range(-size, *size), r.range(-size, *size), r.range(-0.5 * size, 1.5 * size)]).collect();
        pts.extend((0..1000).map(|_| [r.range(-0.1, 0.1), r.range(-0.1, 0.1), r.range(-0.5, 1.5)]));
        pts.push([0.0, 0.0, 0.46]);
        for (p, g) in pts.iter().zip(ink::eval::eval_grads(&t, &CTX, &pts)) {
            let slope = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
            assert!(slope <= 1.0 + 1e-9, "{f} at {p:?}: slope {slope}");
        }
    }
}

#[test]
fn the_flat_cap_of_a_cone_has_a_vertical_normal_even_near_a_rounded_tie() {
    // The side projection is just positive. Its hypotenuse with the cap
    // distance rounds to the cap distance even though the axes are not perpendicular.
    for (r0, r1, h, r, d) in [(2, 10, 6, 1.3333333456666667, 0.5), (1, 1001, 1, 0.5117187572265625, 0.00048828125), (1, 5, 1, 0.5000000076277008, 0.125)] {
        for (lo, hi, z, nz) in [(r0, r1, -d, -1.0), (r1, r0, f64::from(h) + d, 1.0)] {
            let (_, t) = field(&format!("(def f (cone-z {lo} {hi} 0 {h}))"), "f");
            let [value, dx, dy, dz] = ink::eval::eval_grads(&t, &CTX, &[[r, 0.0, z]])[0];
            assert_eq!([value, dx, dy, dz], [d, 0.0, 0.0, nz]);
        }
    }
}

#[test]
fn the_small_rim_cannot_tilt_the_side_normal() {
    // A redundant corner bound can tie the side both outside and inside.
    for (r1, r, z) in [(2, 2.309818289131431, 0.16731563930524593), (40, 1.1896099542703913, 0.09235970573088588)] {
        let (_, t) = field(&format!("(def f (cone-z 1 {r1} 0 1))"), "f");
        let [_, dx, dy, dz] = ink::eval::eval_grads(&t, &CTX, &[[r, 0.0, z]])[0];
        let slope = f64::from(r1 - 1);
        let scale = slope.hypot(1.0);
        assert!((dx - 1.0 / scale).abs() < 1e-13 && dy == 0.0 && (dz + slope / scale).abs() < 1e-13, "{r1}: {dx} {dy} {dz}");
    }
}

#[test]
fn a_param_sized_cone_keeps_its_promise() {
    use ink::interval::{I, lipschitz};
    for src in ["(param h 5) (def f (cone-z 3 1 0 h))", "(def h 5) (def f (cone-z 3 1 0 h))", "(def f (cone-z 3 1 0 (ranged 4 6 5)))"] {
        let (d, t) = field(src, "f");
        let ctx = d.ctx(&[], 0.0).unwrap();
        let g = ink::eval::eval_interval_grad(&t, &ctx, [I::new(1.9, 2.1), I::new(-0.1, 0.1), I::new(2.4, 2.6)]);
        assert!(lipschitz(&g) <= 1.0 + 1e-9, "{src}: slope bound {}", lipschitz(&g));
    }
}

#[test]
fn norm2_up_rounds_up_at_every_scale() {
    let units = |x: f64| -> u128 {
        let (bits, x) = (x.to_bits(), x.abs());
        assert!(x < 1e-305);
        let (e, m) = ((bits >> 52) & 0x7ff, (bits & ((1 << 52) - 1)) as u128);
        if e == 0 { m } else { (m | 1 << 52) << (e - 1) }
    };
    let mut r = Lcg(11);
    let mut cases: Vec<(f64, f64)> = vec![(5e-324, 5e-324), (1e-320, 1e-320), (1e-310, 1e-310), (5e-324, 0.0), (3e-323, 4e-323), (2.2e-308, 2.2e-308), (9e-306, 3e-306)];
    for _ in 0..300 {
        let scale = 10f64.powf(r.range(-323.0, -306.0));
        cases.push((scale * r.range(0.0, 1.0), scale * r.range(0.0, 1.0)));
    }
    for (a, b) in cases {
        let (_d, t) = field(&format!("(def f (norm2-up {a:e} {:e}))", -b), "f");
        let n = eval_point(&t, &CTX, [0.0; 3]);
        let (ua, ub, un) = (units(a), units(b), units(n));
        assert!(un * un >= ua * ua + ub * ub, "norm2-up {a:e} {b:e} = {n:e}, below the real length");
        assert!(n <= a.hypot(b) * (1.0 + 1e-14) + 4.0 * 5e-324, "norm2-up {a:e} {b:e} = {n:e}");
    }
}

#[test]
fn htd_teeth_meet_exactly_at_their_lands() {
    let (_d, t) = field("(def f (htd-pulley-teeth-at-tip-2d 30 5 23 0))", "f");
    let mut r = Lcg(13);
    let mut radii: Vec<f64> = (0..400).map(|_| r.range(20.0, 23.5)).collect();
    radii.push(22.126);
    for rad in radii {
        let (fp, fq) = (eval_point(&t, &CTX, [rad, 1e-20, 0.0]), eval_point(&t, &CTX, [rad, -1e-20, 0.0]));
        assert!((fp - fq).abs() <= 1e-19, "at r {rad}: {fp} vs {fq}");
    }
}

#[test]
fn profile_reach_holds_over_the_motion_or_is_refused() {
    let load = |src: &str| ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT)).map(|_| ());
    for src in ["(def r (profile-reach (circle-2d (+ 1 (* 9 (/ t 1s))))))", "(def s (sweep (circle-2d (+ 1 (* 9 (/ t 1s)))) (vec (vec 0 0 0) (vec 0 0 20)) (vec 1 0 0)))"] {
        let e = load(src).unwrap_err();
        let e = format!("{e:?}");
        assert!(e.contains("profile-reach of a profile that reads t"), "{src}: {e}");
    }
    load("(def s (sweep (circle-2d 10) (vec (vec 0 0 0) (vec 0 0 20)) (vec 1 0 0)))").unwrap();
    let d = ink::load_str("(import \"std\")\n(t-span 0 1s)\n(def r (profile-reach (circle-2d (+ 1 (* 9 (/ t 1s))))))", "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let Some(ink::lang::Value::Field(r, _)) = d.def("r") else { panic!("no r") };
    let r = d.g.as_const(*r).unwrap();
    assert!((10.0..10.1).contains(&r), "{r}");
}

#[test]
fn bounds_holds_over_the_span_and_the_bands_it_reads() {
    let load = |src: &str| ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT));
    let x = |d: &ink::lang::Doc, n: &str| match d.def(n) {
        Some(ink::lang::Value::Field(f, _)) => d.g.as_const(*f).unwrap(),
        v => panic!("{n}: {v:?}"),
    };
    let ends = "(def lx (nth (nth b 0) 0)) (def hx (nth (nth b 1) 0))";
    let d = load(&format!("(t-span 0 1s)\n(def b (bounds (move (sphere 1) (* 10 (/ t 1s)) 0 0)))\n{ends}")).unwrap_or_else(|e| panic!("{e:?}"));
    let (lx, hx) = (x(&d, "lx"), x(&d, "hx"));
    assert!((-1.2..=-1.0).contains(&lx) && (11.0..11.2).contains(&hx), "{lx} {hx}");
    let mut v = default_view(d);
    v.set_moment(0.5).unwrap();
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let e = v.set_moment(2.0).unwrap_err();
    assert!(e.message.contains("t = 2") && e.message.contains("test:3 (def b ...)"), "{e:?}");
    let e = v.set_motion(Some((0.0, 3.0))).unwrap_err();
    assert!(e.message.contains("test:3 (def b ...)"), "{e:?}");
    let e = v.doc.ctx(&[], 2.0).unwrap_err();
    assert!(e.contains("t = 2"), "{e}");
    let e = format!("{:?}", load("(def b (bounds (move (sphere 1) (* 10 (/ t 1s)) 0 0)))").err().unwrap());
    assert!(e.contains("bounds of a field that reads t") && e.contains("t-span"), "{e}");
    load("(def b (bounds (move (sphere 1) 10 0 0)))").unwrap();

    let src = format!("(param px 0 (tol -1 1))\n(def b (bounds (move (sphere 1) px 0 0)))\n{ends}");
    let v = toleranced(&src).unwrap_or_else(|e| panic!("{e:?}"));
    let (lx, hx) = (x(&v.doc, "lx"), x(&v.doc, "hx"));
    assert!((-2.2..=-2.0).contains(&lx) && (2.0..2.2).contains(&hx), "{lx} {hx}");
    let px = v.doc.param_index("px").unwrap();
    v.scope_spans(&[(px, (0.0, 0.0))]).unwrap();
    let e = v.scope_spans(&[(px, (-3.0, 3.0))]).unwrap_err();
    assert!(e.message.contains("'px'") && e.message.contains("test:3 (def b ...)"), "{e:?}");
}

#[test]
fn a_load_time_reach_covers_every_value_a_run_uses() {
    let d = ink::load_str("(import \"std\")\n(param r 10 (tol -9 -8))\n(def s (sweep (circle-2d r) (vec (vec 0 0 0) (vec 0 0 20)) (vec 1 0 0)))", "test", Path::new(ROOT))
        .unwrap_or_else(|e| panic!("{e:?}"));
    let Some(Value::Field(s, _)) = d.def("s") else { panic!("no s") };
    let ctx = d.ctx(&[], 0.0).unwrap();
    assert!(eval_point(&Tape::new(&d.g, *s), &ctx, [5.0, 0.0, 15.0]) < 0.0, "inside at r = 10");
    let e = d.ctx(&[("r".to_string(), 20.0.into())], 0.0).unwrap_err();
    assert!(e.contains("'r'") && e.contains("test:3 (def s ...)"), "{e}");
}

#[test]
fn a_load_time_reach_holds_over_its_own_files_motion() {
    let dir = crate::common::Scratch::new("reach-span");
    std::fs::write(dir.join("child.ink"), "(import \"std\")\n(t-span 0 2s)\n(def s (sweep (circle-2d (+ 1 (/ t 1s))) (vec (vec 0 0 0) (vec 0 0 20)) (vec 1 0 0)))").unwrap();
    for parent in ["(import \"child.ink\" as c)", "(t-span 0 1s)\n(import \"child.ink\" as c)"] {
        let d = ink::load_str(parent, "parent", &dir).unwrap_or_else(|e| panic!("{parent}: {e:?}"));
        d.covers_t(1.5, None).unwrap_or_else(|e| panic!("{parent}: {e:?}"));
        assert!(d.covers_t(2.5, None).is_err(), "{parent}");
    }
}

#[test]
fn a_load_time_reach_holds_over_the_motion_of_what_its_file_imports() {
    let dir = crate::common::Scratch::new("reach-imported-span");
    std::fs::write(dir.join("early.ink"), "(t-span -1s 1s)").unwrap();
    std::fs::write(dir.join("late.ink"), "(t-span 0 9s)").unwrap();
    let reach = "(def s (sweep (circle-2d (+ 2 (/ t 1s))) (vec (vec 0 0 0) (vec 0 0 20)) (vec 1 0 0)))";
    std::fs::write(dir.join("middle.ink"), format!("(import \"std\")\n(import \"early.ink\" as e)\n(t-span 0 2s)\n{reach}")).unwrap();
    std::fs::write(dir.join("plain.ink"), format!("(import \"std\")\n(import \"through.ink\")\n{reach}")).unwrap();
    std::fs::write(dir.join("through.ink"), "(import \"early.ink\")").unwrap();
    for (parent, last) in [
        (format!("(import \"std\")\n(import \"early.ink\" as e)\n(t-span 0 4s)\n{reach}"), 4.0),
        // Its own file states no motion.
        (format!("(import \"std\")\n(import \"early.ink\" as e)\n{reach}"), 1.0),
        ("(import \"middle.ink\" as m)".into(), 2.0),
        // What another file imported first is no import of this one.
        ("(import \"late.ink\" as l)\n(import \"middle.ink\" as m)".into(), 2.0),
        // One the design has read already is still an import of the file that imports it after.
        ("(import \"early.ink\")\n(import \"plain.ink\")".into(), 1.0),
        ("(import \"through.ink\")\n(import \"plain.ink\")".into(), 1.0),
    ] {
        let d = ink::load_str(&parent, "parent", &dir).unwrap_or_else(|e| panic!("{parent}: {e:?}"));
        d.covers_t(0.0, Some((-1.0, last))).unwrap_or_else(|e| panic!("{parent}: {e:?}"));
        assert!(d.covers_t(last + 0.5, None).is_err(), "{parent}");
    }
}

#[test]
fn polygon_distance_refuses_curved_corners() {
    let load = |pts: &str| ink::load_str(&format!("(import \"std\")\n(def f (polygon-distance {pts}))"), "test", Path::new(ROOT)).map(|_| ());
    for pts in [
        "(vec (vec 0 0 0 2) (vec 10 0 0 2) (vec 10 10 0 2) (vec 0 10 0 2))",
        "(vec (vec 0 0) (vec 10 0 0.5) (vec 10 10) (vec 0 10))",
        "(vec (vec 0 0) (vec 10 0) (vec 10 10 0 1) (vec 0 10))",
    ] {
        let e = load(pts).unwrap_err();
        let e = format!("{e:?}");
        assert!(e.contains("polygon-distance takes corners"), "{pts}: {e}");
    }
    load("(vec (vec 0 0 0 0) (vec 10 0) (vec 10 10 0) (vec 0 10))").unwrap();
}

#[test]
fn polygon_sign_holds_on_vertex_rows() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let slot = "(polygon (vec (vec -3 11) (vec 3 11) (vec 3 8) (vec 6 8) (vec 6 7) (vec 3 4) (vec -3 4) (vec -6 7) (vec -6 8) (vec -3 8)))";
    let (_d, t) = field(&format!("(def f {slot})"), "f");
    for (p, want) in [([0.0, 7.0, 0.0], -3.0), ([0.0, 8.0, 0.0], -3.0), ([-4.0, 7.0, 0.0], -1.0), ([8.0, 7.0, 0.0], 2.0), ([0.0, 4.0, 0.0], 0.0)] {
        let got = eval_point(&t, &CTX, p);
        assert!((got - want).abs() < 1e-9, "at {p:?}: {got} vs {want}");
    }
    let (_d, probe) = field(&format!("(def outside-part (max (box 1 0.5 1) (neg (move {slot} 0 -7 0))))"), "outside-part");
    assert!(matches!(empty_at(&Arc::new(probe), &CTX, [-0.6, -0.3, -0.6], [0.6, 0.3, 0.6], Some(0.02)).0, Verdict::Proven));
}

#[test]
fn polygon_prunes_to_nearby_edges() {
    use ink::eval::eval_interval;
    use ink::interval::I;
    let (_d, t) = field("(def f (polygon (regular-polygon-points 40 10)))", "f");
    let b = [I::new(9.6, 10.1), I::new(-0.3, 0.3), I::new(-1.0, 1.0)];
    let mut ch = vec![ink::tape::BOTH; t.len()];
    eval_interval(&t, &CTX, b, Some(&mut ch));
    let near = t.simplify(&ch);
    assert!(near.len() * 5 < t.len(), "{} of {} instructions near one edge", near.len(), t.len());
    let mut r = Lcg(3);
    for _ in 0..200 {
        let p = [r.range(9.6, 10.1), r.range(-0.3, 0.3), 0.0];
        assert!((eval_point(&near, &CTX, p) - eval_point(&t, &CTX, p)).abs() < 1e-12);
    }
}

#[test]
fn param_expressions_bound_as_points() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let src = "(param a 0.431)\n(def ang (* (/ 180 pi) (atan2 (- a 0.431) -1)))\n\
               (def f (max (rotate-z (move (box 1 0.4 1) 3 0 0) ang) (move (box 2 2 2) 3 0 0)))";
    let (d, t) = field(src, "f");
    let ctx = d.ctx(&[], 0.0).unwrap();
    assert!(matches!(empty_at(&Arc::new(t), &ctx, [1.5, -1.5, -1.5], [4.5, 1.5, 1.5], Some(0.02)).0, Verdict::Proven));
}

#[test]
fn atan2_near_its_axis_proves_no_false_bound() {
    use ink::claims::{ClaimOptions, Status::*, run_asserts};
    let src = "(param p 0 (tol -1 1))
               (require false-near-axis (value (atan2 1e-10 p) > 1.00000004e-10))
               (require false-milliscale (value (atan2 0.002 p) > 0.00199999733333975))
               (require positive (value (atan2 1e-10 p) > 0))
               (require milliscale (value (atan2 0.002 p) > 0.0019999973))";
    let mut v = view(src);
    let spans = v.declared_spans().unwrap();
    v.set_param_spans(&spans).unwrap();
    let got = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts;
    let got: Vec<(&str, ink::claims::Status)> = got.iter().map(|a| (a.name.as_str(), a.check.status)).collect();
    assert_eq!(got, vec![("false-near-axis", Fails), ("false-milliscale", Unknown), ("positive", Holds), ("milliscale", Holds)]);
}

#[test]
fn a_ranged_variable_is_ranged_by_every_claim_entry_point() {
    use ink::claims::{ClaimOptions, Status::*, check, run_asserts};
    let safe = "(def u (ranged 0 1)) (require safe (value u < 0.5))";
    for narrowed in [false, true] {
        let mut v = view(safe);
        if narrowed {
            v.set_param_spans(&[(0, (0.0, 0.25))]).unwrap();
        }
        let claim = v.doc.asserts[0].claim.clone();
        let c = check(&mut v, claim, None, ClaimOptions::default()).unwrap();
        assert!(c.status == Fails && c.ranged == vec![(0, (0.0, 1.0))], "{c:?}");
    }
    let mut v = view(safe);
    let a = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts.remove(0);
    assert!(a.check.status == Fails && a.check.ranged == vec![(0, (0.0, 1.0))], "{:?}", a.check);
    let mut v = view("(import \"std\") (def u (ranged 1 3 3)) (require v (volume (sphere 1) < (* 2 u)))");
    let e = run_asserts(&mut v, None, false, ClaimOptions::default()).map(|r| r.asserts[0].check.status);
    assert!(e.as_ref().is_err_and(|e| e.message.contains("its bound reads ranged param(s) u")), "{e:?}");
}

#[test]
fn a_turn_on_atan2s_cut_is_bounded_at_a_moment() {
    use ink::claims::{ClaimOptions, Status::*, run_asserts};
    let src = "(def y0 (+ 5 (sin (* 360deg/s t))))
               (body cube (shape (- (max (abs x) (abs y) (abs z)) 1)))
               (assembly root (instance c cube (at (rot-z (* (/ 180 pi) (atan2 (/ 0 y0) -1)))))
                              (instance n cube (at (move 2 0 0))))
               (require apart (disjoint (shape-of root/c) (shape-of root/n)))";
    let mut v = view(src);
    let it = v.doc.items("root/c").unwrap().remove(0);
    let (lo, hi, _) = v.item_bounds(&it).unwrap();
    assert!((0..3).all(|k| lo[k] > -1.2 && hi[k] < 1.2), "{lo:?}..{hi:?}");
    let got = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts;
    assert_eq!(got[0].check.status, Holds);
}

#[test]
fn spline_interpolates_its_points() {
    let d = ink::load_str("(import \"std\") (def s (spline-points (vec (vec 0 0 0) (vec 10 5 0) (vec 20 0 5) (vec 30 5 5)) 8))", "t", Path::new(ROOT)).unwrap();
    let Value::Vec(pts) = d.def("s").unwrap().clone() else { panic!() };
    assert_eq!(pts.len(), 3 * 8 + 1);
    let get = |v: &Value| -> Vec<f64> {
        let Value::Vec(c) = v else { panic!() };
        c.iter().map(|x| if let Value::Field(n, _) = x { d.g.as_const(*n).unwrap() } else { panic!() }).collect()
    };
    assert_eq!(get(&pts[8]), vec![10.0, 5.0, 0.0]);
    assert_eq!(get(&pts[16]), vec![20.0, 0.0, 5.0]);
    assert_eq!(get(&pts[24]), vec![30.0, 5.0, 5.0]);
}
