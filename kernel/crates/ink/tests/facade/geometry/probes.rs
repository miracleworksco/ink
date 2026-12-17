use super::*;

#[test]
fn std_blends_are_constructions_of_their_own() {
    let src = "(def can-shell (max (tag can-wall (circle-2d 6)) (tag can-flats (- (abs y) 5))))
               (def can (fillet-intersect can-shell (- (abs z) 10) 1.5 90))
               (def ch (chamfer-union (- z) (- x) 2))
               (def sm (smooth-union (- z) (- x) 2))
               (def balls (smooth-union (tag ball (sphere 1)) (tag other (move (sphere 1) 10 0 0)) 1))";
    let (d, t) = field(src, "can");
    let names = |t: &Tape, p: [f64; 3]| -> Vec<String> { ink::eval::provenance(t, &CTX, p).iter().map(|&i| d.g.tag_names[i as usize].clone()).collect() };
    assert!(names(&t, [6.0, 0.0, 0.0]).contains(&"can-wall".to_string()));
    let (s, c) = 45f64.to_radians().sin_cos();
    let p = [4.5 + 1.5 * c, 0.0, 8.5 + 1.5 * s];
    assert!(eval_point(&t, &CTX, p).abs() < 1e-9);
    let n = names(&t, p);
    assert!(n.contains(&"fillet".to_string()) && !n.contains(&"can-wall".to_string()), "{n:?}");
    for (def, name, p) in [("ch", "chamfer", [-1.0, 0.0, -1.0]), ("sm", "blend", [-0.5, 0.0, -0.5])] {
        let (_d, t) = field(src, def);
        assert!(eval_point(&t, &CTX, p).abs() < 1e-12, "{def}");
        assert!(names(&t, p).contains(&name.to_string()), "{def}: {:?}", names(&t, p));
    }
    let (_d, t) = field(src, "balls");
    for (p, ball) in [([-1.0, 0.0, 0.0], "ball"), ([0.0, 1.0, 0.0], "ball"), ([11.0, 0.0, 0.0], "other")] {
        let n = names(&t, p);
        assert!(!n.contains(&"blend".to_string()) && n.contains(&ball.to_string()), "{p:?}: {n:?}");
    }
}

#[test]
fn a_name_tied_with_what_it_names_forms_the_face() {
    let src = "(def head (max (tag countersink (- (len2 x y) (+ 3 z))) (tag head-top z) (slab-z -2 0)))\n\
               (def top (max (tag top-face z) z))";
    let (d, t) = field(src, "head");
    let named = |n: Vec<u32>| n.iter().map(|&i| d.g.tag_names[i as usize].clone()).collect::<Vec<_>>();
    for p in [[0.5, 0.0, 0.0], [-1.0, 1.0, 0.0]] {
        assert!(eval_point(&t, &CTX, p).abs() < 1e-12);
        let decided = named(ink::eval::decided_names(&t, &CTX, p, 0.01));
        assert!(decided.contains(&"head-top".to_string()), "{p:?}: {decided:?}");
    }
    let (d2, t2) = field(src, "top");
    let shown: Vec<String> = ink::eval::provenance(&t2, &CTX, [0.3, 0.0, 0.0]).iter().map(|&i| d2.g.tag_names[i as usize].clone()).collect();
    assert!(shown.contains(&"top-face".to_string()), "{shown:?}");
}

#[test]
fn degenerate_forms_are_errors_not_panics() {
    let claims = ["empty", "disjoint", "subset", "within", "clearance", "range", "volume", "min-thickness", "cavities", "value", "overlaps", "integral", "mean", "metric"];
    let mut srcs: Vec<String> = ["()", "(())", "(require)", "(require ())", "(require x)", "(require x ())", "(require x (()))"].map(String::from).into();
    for h in ink::lang::CORE_FORMS {
        srcs.extend([format!("({h})"), format!("({h} ())"), format!("({h} () ())"), format!("({h} x ())"), format!("({h} x (()))")]);
    }
    for h in claims {
        srcs.extend([format!("(require x ({h}))"), format!("(require x ({h} ()))"), format!("(require x ({h} () () () () ()))")]);
    }
    for s in &srcs {
        let src = format!("(import \"std\") (body b (shape (sphere 1))) {s}");
        let loaded = std::panic::catch_unwind(|| ink::load_str(&src, "t", Path::new(ROOT)).is_err());
        assert_eq!(loaded.ok(), Some(true), "{s}: expected a load error");
    }
}

#[test]
fn a_circulating_belts_wraps_are_undecided_only_in_their_tooth_band() {
    use ink::interval::I;
    let span = Ctx { t_span: Some((0.0, 10.0)), ..CTX.clone() };
    for (radius, h) in [(6.0, 0.1), (14.0, 0.2)] {
        let src = format!("(import \"tests/fixtures/belt.ink\" as b)\n(def belt (b.belt {radius} 60 (* 1000 (/ t 1s))))");
        let (_d, t) = field(&src, "belt");
        let (root, land, back) = (radius - 1.25, radius, radius + 0.6);
        for deg in (100..=260).step_by(10) {
            let (s, c) = (deg as f64).to_radians().sin_cos();
            for (r, outside) in [(root - 1.0, true), (0.5 * (land + back), false)] {
                let b = [r * c, r * s, 0.0].map(|v| I::new(v - 0.5 * h, v + 0.5 * h));
                let v = ink::eval::eval_interval(&t, &span, b, None);
                assert!(if outside { v.lo > 0.0 } else { v.hi < 0.0 }, "{src}: the cell at r {r}, {deg} degrees: {v:?}");
            }
        }
    }
}

#[test]
fn a_tolerance_is_a_length_whatever_the_fields_scale() {
    use ink::claims::Status;
    let mut src = String::from("(def a (box 10 10 10))\n");
    for (name, gap) in [("shallow", 9.97), ("shallow-thick", 9.92), ("deep", 9.8)] {
        for (s, k) in [("1", 1.0), ("big", 1000.0), ("small", 0.001)] {
            src += &format!("(require {name}-{s} (disjoint (* {k} a) (move (box 10 10 10) {gap} 0 0)))\n");
        }
    }
    for (name, c) in run_claims(&src) {
        let want = if name.starts_with("shallow") { Status::Holds } else { Status::Fails };
        assert!(c.status == want && c.accuracy == Some(0.05), "{name}: {c:?}");
        if let ink::claims::Evidence::Empty(ink::ranged::Proof { verdict: ink::query::Verdict::Disproven { witness, .. }, .. }) = c.evidence {
            assert!((4.85..=4.95).contains(&witness[0]), "{name}: {witness:?}");
        }
    }
}

#[test]
fn touching_parts_are_seated_and_not_clashing() {
    use ink::claims::Status;
    let mut src = String::from("(def a (box 10 10 10))\n");
    for (name, x) in [("flush", 10.0), ("into", 9.97), ("near", 10.03), ("floats", 10.2), ("clashes", 9.8)] {
        src += &format!("(require {name} (touches a (move (box 10 10 10) {x} 0 0)))\n");
    }
    let got: Vec<(String, Status)> = run_claims(&src).into_iter().map(|(n, c)| (n, c.status)).collect();
    let want = [("flush", Status::Holds), ("into", Status::Holds), ("near", Status::Holds), ("floats", Status::Fails), ("clashes", Status::Fails)];
    assert_eq!(got, want.map(|(n, s)| (n.to_string(), s)).to_vec());
}

#[test]
fn touching_over_params_fails_only_apart_at_every_value() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let src = "(import \"std\")
(param near 0.01 (tol 0 0.02))
(param far 0.01 (tol 0 1))
(param off 1 (tol 0 1))
(def a (box 1 1 1))
(require seated (touches a (move (box 1 1 1) (+ 1 near) 0 0)))
(require floats (touches a (move (box 1 1 1) (+ 1 far) 0 0)))
(require apart (touches a (move (box 1 1 1) (+ 1 off) 0 0)))";
    let mut v = view(src);
    let spans = v.declared_spans().unwrap();
    v.set_param_spans(&spans).unwrap();
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let got: Vec<Status> = r.asserts.iter().map(|a| a.check.status).collect();
    assert_eq!(got, [Status::Unknown, Status::Unknown, Status::Fails], "{r:?}");
}

#[test]
fn a_probe_is_a_point_decided_exactly() {
    use ink::claims::Status;
    let c = run_claims(
        "(def a (box 10 10 10))
         (require in (subset (probe 4.999 0 0) a))
         (require out (disjoint a (probe 5.001 0 0)))
         (require not-in (subset (probe 5.001 0 0) a))
         (require not-out (disjoint (probe 4.999 0 0) a))",
    );
    let got: Vec<Status> = c.iter().map(|(_, c)| c.status).collect();
    assert_eq!(got, [Status::Holds, Status::Holds, Status::Fails, Status::Fails]);
    assert!(c.iter().all(|(_, c)| c.accuracy == Some(0.0)), "{c:?}");
}

#[test]
fn a_probe_moves_as_a_point() {
    use ink::claims::Status;
    let c = run_claims(
        "(def at-1 (move (sphere 0.01) 0 1 0))
         (require turned (subset (place (probe 1 0 0) (at (rot-z 90))) at-1))
         (require moved (subset (place (probe 1 2 3) (at (move -1 -1 -3))) at-1))
         (require placed (subset (place (probe 1 0 0) (at (rot-z 90) (move -5 0 0))) (move (sphere 0.01) -5 1 0)))
         (require in-axes-of-vecs (subset (place (probe 1 2 3) (axes (origin (vec 5 0 0)) (x 0 1 0) (z (vec 0 0 1)))) (move (sphere 0.01) 3 1 3)))",
    );
    assert!(c.len() == 4 && c.iter().all(|(_, c)| c.status == Status::Holds), "{c:?}");
    for bad in ["(subset (min (probe 0 0 0) (probe 1 0 0)) (sphere 2))", "(subset (probe x 0 0) (sphere 2))"] {
        let e = ink::load_str(&format!("(import \"std\") (require c {bad})"), "t", Path::new(ROOT)).err().expect(bad);
        assert!(e.message.contains("point"), "{bad}: {e:?}");
    }
}

#[test]
fn a_warp_does_not_move_a_point() {
    let loaded: Vec<&str> = [
        "(require c (subset (move (probe 1 2 3) -1 -1 -3) (sphere 2)))",
        "(require c (subset (rotate-z (probe 1 0 0) 90) (sphere 2)))",
        "(require floor (subset (warp (probe 2.5 0 0) (+ x (floor x)) y z) (sphere 2)))",
        "(def p (warp (warp (probe 1 0 0) (* (+ 1 (square (/ t 1s))) x) y z) x y z x))
         (require false-location (subset p (move (sphere 0.05) 1 0 0)))",
        "(def u (+ (* 453597 x) (* 688211 y) (* 450010 z)))
         (def v (+ (* 835775 x) (* 357072 y) (* 271732 z)))
         (def p (warp (probe 0 0 1) u v (+ u v)))
         (require impossible (subset p (sphere 1e12)))",
        "(param s 1e200)
         (def p (warp (probe s s s) (* s x) (* s y) (* s z)))
         (require wrong-origin (subset p (sphere 0.1)))",
        "(t-span 0 1s)
         (def p (warp (probe 0 0 0) (* (/ t 1s) x) y z))
         (require no-preimage-at-zero (subset p (sphere 0.1)))",
    ]
    .into_iter()
    .filter(|src| ink::load_str(&format!("(import \"std\") {src}"), "t", Path::new(ROOT)).map_err(|e| assert!(e.message.contains("point"), "{src}: {e:?}")).is_ok())
    .collect();
    assert!(loaded.is_empty(), "a point moved by a warp: {loaded:#?}");
}

#[test]
fn a_point_far_out_is_never_both_inside_and_outside() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let src = "(param u 1e16)
         (def f (- (+ x 1) (+ u 2)))
         (require outside (disjoint (probe u 0 0) f))
         (require inside (subset (probe u 0 0) f))
         (def far (place (probe 1e308 0 0) (at (move 1e308 0 0))))
         (require overflowed-outside (disjoint (sphere 1) far))
         (require overflowed-inside (subset far (neg (sphere 1))))";
    let c = run_claims(src);
    assert!(c.len() == 4 && c.iter().all(|(_, c)| c.status == Status::Unknown), "{c:?}");
    let mut v = ranged_view(
        "(param s 0)
         (def far (place (probe 1e308 s 0) (at (move 1e308 0 0))))
         (require overflowed-outside (disjoint (sphere 1) far))
         (require overflowed-inside (subset far (neg (sphere 1))))",
        &[("s", 0.0, 1.0)],
    );
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert!(r.asserts.len() == 2 && r.asserts.iter().all(|a| a.check.status == Status::Unknown), "{:?}", r.asserts.iter().map(|a| &a.check).collect::<Vec<_>>());
}

#[test]
fn a_probe_on_a_thread_root_is_decided() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let f = Path::new(ROOT).join("tests/fixtures/thread-root.ink");
    let mut v = ink::view::ModelView::load_in(ink::registry(), &f, &[], 0.0).unwrap();
    for name in ["thread-minor-metal", "din-root"] {
        let r = run_asserts(&mut v, Some(name), false, ClaimOptions::default()).unwrap();
        let c = &r.asserts[0].check;
        let Evidence::Point { bounds, .. } = c.evidence else { panic!("{c:?}") };
        assert!(c.status == Status::Holds && bounds.1 < 0.0, "{name}: {c:?}");
    }
}

#[test]
fn a_probe_on_a_gear_tooth_centre_line_is_decided() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let src = "(import \"std\")
               (def g (max (involute-gear-2d 15 1 20 0.03) (neg z) (- z 10)))
               (require root (subset (probe 6.25 0 5) g))
               (require turned (subset (place (probe 6.25 0 -0.06) (at (rot-x 180))) g))
               (require tooth-1 (subset (place (probe 6.25 0 5) (at (rot-z 24))) g))";
    let mut v = view(src);
    for a in run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts {
        let c = &a.check;
        let Evidence::Point { bounds, .. } = c.evidence else { panic!("{c:?}") };
        assert!(c.status == Status::Holds && bounds.1 < 0.0, "{}: {c:?}", a.name);
    }
}

#[test]
fn an_overlap_thinner_than_twice_the_accuracy_says_so() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let src = "(import \"std\")\n(body f (shape (box 10 10 10)))\n\
               (require probe (overlaps (shape-of f) (box 0.02 0.02 0.05)))\n\
               (require fit (overlaps (shape-of f) (move (box 2 2 2) 5.98 0 0)))\n\
               (require probe-fine (overlaps (shape-of f) (box 0.02 0.02 0.05)) (accuracy 0.005))\n\
               (require fit-fine (overlaps (shape-of f) (move (box 2 2 2) 5.98 0 0)) (accuracy 0.005))\n\
               (require deep (overlaps (shape-of f) (move (box 2 2 2) 4.5 0 0)))\n";
    let mut v = view(src);
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let thin = |i: usize| match &r.asserts[i].check.evidence {
        Evidence::Overlaps(_, t) => *t,
        e => panic!("{e:?}"),
    };
    let c = &r.asserts[0].check;
    assert!(c.status == Status::Unknown && thin(0).is_some_and(|s| (0.02..0.1).contains(&s)), "{c:?}");
    assert_eq!(r.asserts[1].check.status, Status::Unknown);
    for i in [2, 3, 4] {
        let c = &r.asserts[i].check;
        assert!(c.status == Status::Holds && thin(i).is_none(), "{}: {c:?}", r.asserts[i].name);
    }
}

#[test]
fn a_belts_teeth_have_bounded_slope_across_several() {
    use ink::interval::I;
    let src = "(def gt2 gt2-2mm)
(def closed (sync-belt gt2 20 36 60 6 0))
(def route (belt-route gt2 (vec (+ -6.366 (* 0.4 (- (/ t 1s) 0.5))) -30) (vec (vec 0 0 6.366 1 1)) (vec 6.366 -30) 6 0.37))";
    let d = doc(src);
    let mut r = Lcg(5);
    for (name, lo, hi, centres, span) in [
        ("closed", [-8.0, -13.0, -3.2], [72.0, 13.0, 3.2], vec![[0.0, 0.0], [60.0, 0.0]], None),
        ("route", [-9.0, -31.0, -3.2], [9.0, 9.0, 3.2], vec![[0.0, 0.0]], Some((0.45, 0.55))),
    ] {
        let Value::Field(f, _) = d.def(name).unwrap().clone() else { panic!("{name}") };
        let t = Tape::new(&d.g, f);
        let mut ctx = Ctx::new(0.5, Vec::new());
        ctx.t_span = span;
        let moments: &[f64] = if span.is_some() { &[0.45, 0.48, 0.5, 0.52, 0.55] } else { &[0.5] };
        let (mut boxes, mut steepest) = (0, 0.0f64);
        let n = [0, 1, 2].map(|k| ((hi[k] - lo[k]) / 2.0f64).ceil() as usize);
        for i in 0..n[0] * n[1] * n[2] {
            let c = [i % n[0], i / n[0] % n[1], i / n[0] / n[1]];
            let b: [I; 3] = std::array::from_fn(|k| I::new(lo[k] + 2.0 * c[k] as f64, lo[k] + 2.0 * (c[k] + 1) as f64));
            let v = ink::eval::eval_interval(&t, &ctx, b, None);
            if v.lo > 0.0 || v.hi < 0.0 || centres.iter().any(|w| b[0].contains(w[0]) && b[1].contains(w[1])) {
                continue;
            }
            boxes += 1;
            let l = ink::interval::lipschitz(&ink::eval::eval_interval_grad(&t, &ctx, b));
            assert!(l.is_finite(), "{name}: no slope bound in {b:?}");
            let pts: Vec<[f64; 3]> = (0..16).map(|_| b.map(|x| r.range(x.lo, x.hi))).collect();
            for &m in moments {
                let at = ink::eval::eval_grads(&t, &Ctx::new(m, Vec::new()), &pts);
                for i in 0..pts.len() {
                    steepest = steepest.max((1..4).map(|k| at[i][k] * at[i][k]).sum::<f64>().sqrt());
                    for j in i + 1..pts.len() {
                        let dist = (0..3).map(|k| (pts[i][k] - pts[j][k]).powi(2)).sum::<f64>().sqrt();
                        let df = (at[i][0] - at[j][0]).abs();
                        assert!(df <= l * dist * (1.0 + 1e-9) + 1e-12, "{name} at t = {m}: {df} apart over {dist} with slope {l} in {b:?}");
                    }
                }
            }
        }
        assert!(boxes > 100 && steepest > 1.0, "{name}: {boxes} boxes, steepest {steepest}");
    }
}
