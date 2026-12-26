use super::*;

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to redistance or offsets")]
fn redistance_makes_offsets_exact() {
    let skewed = "(def skewed (max (* 3 (- (abs x) 10)) (* 0.5 (- (abs y) 10)) (- (abs z) 10)))";
    let v = volume(&format!("{skewed}\n(body b (shape (- (redistance skewed (res 0.25)) 1)))"), 0.2);
    let want = 8000.0 + 2400.0 + 3.0 * PI * 20.0 + 4.0 / 3.0 * PI;
    assert!((v - want).abs() < 0.002 * want, "{v} vs {want}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to std's threads or volume integrals")]
fn iso_thread_has_the_profile_volume() {
    // ISO 68-1 M6x1 profile: crest flat p/8, root flat p/4, 60 deg flanks.
    let v = volume("(body b (shape (max (thread-iso 6 1) (slab-z 0 10))))", 0.04);
    let (p, depth): (f64, f64) = (1.0, 0.5412659);
    let n = 20000;
    let want: f64 = (0..n)
        .map(|i| {
            let u = (i as f64 + 0.5) / n as f64 * p;
            let w = (u - 0.5 * p).abs();
            let r = 3.0 - depth + depth.min(((0.375 * p - w) * 3f64.sqrt()).max(0.0));
            PI * r * r
        })
        .sum::<f64>()
        * 10.0
        / n as f64;
    assert!((v - want).abs() < 1e-3 * want, "{v} vs {want}");
}

#[test]
fn char_codes_are_code_points() {
    let (_d, t) = field("(def f (+ (len (char-codes \"h°llo\")) (nth (char-codes \"A°\") 1)))", "f");
    assert_eq!(eval_point(&t, &CTX, [0.0; 3]), 5.0 + 176.0);
}

#[test]
fn involute_gear_has_the_right_teeth() {
    let (_, t) = field("(def g (involute-gear-2d 20 2 20 0))", "g");
    let n = 3600;
    let pts: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let a = 2.0 * PI * i as f64 / n as f64;
            [20.0 * a.cos(), 20.0 * a.sin(), 0.0]
        })
        .collect();
    let mut v = vec![0.0; n];
    eval_points(&t, &CTX, &pts, &mut v);
    let inside = v.iter().filter(|x| **x < 0.0).count() as f64 / n as f64;
    assert!((inside - 0.5).abs() < 0.005, "tooth fraction on the pitch circle {inside}");
    let mut w = vec![0.0; 2];
    eval_points(&t, &CTX, &[[22.1, 0.0, 0.0], [0.0, 17.4, 0.0]], &mut w);
    assert!(w[0] > 0.0 && w[1] < 0.0, "{w:?}");
    let (_, t) = field("(def g (involute-gear-2d 6 10 20 0))", "g");
    eval_points(&t, &CTX, &[[37.70576057, 4.08885592, 0.0], [37.705762, 4.0888561, 0.0]], &mut w);
    assert!((w[0] - w[1]).abs() < 1e-5, "{w:?}");
}

#[test]
fn grad_lists_the_derivatives_along_x_y_z() {
    let d = ink::load_str("(import \"std\") (def g (grad (+ (* 2 x) (* 3 y) (* 5 z) (* x y))))", "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let Value::Vec(g) = d.def("g").unwrap().clone() else { panic!("grad is not a vec") };
    let got: Vec<f64> = g
        .iter()
        .map(|v| match v {
            Value::Field(f, _) => eval_point(&Tape::new(&d.g, *f), &CTX, [1.0, 7.0, 0.0]),
            _ => panic!("{v:?}"),
        })
        .collect();
    assert_eq!(got, [9.0, 4.0, 5.0]);
}

#[test]
fn thickness_is_exact_on_exact_walls() {
    use std::sync::Arc;
    let thinnest = |src: &str, lo: f64, hi: f64| {
        let (_d, t) = field(&format!("(def part {src})"), "part");
        ink::feature::thickness(&Arc::new(t), &CTX, [lo; 3], [hi; 3], 64.0).unwrap().expect("a wall")
    };
    let (_, t) = thinnest("(subtract (sphere 10) (sphere 8))", -10.0, 10.0);
    assert!((t - 2.0).abs() < 1e-7, "{t}");
    let (_, t) = thinnest("(box 40 30 3)", -20.0, 20.0);
    assert!((t - 3.0).abs() < 1e-9, "{t}");
    let (at, t) = thinnest("(min (box 40 30 3) (move (box 0.8 20 10) 10 0 6))", -20.0, 20.0);
    assert!((t - 0.8).abs() < 1e-9 && (at[0] - 10.0).abs() <= 0.4 + 1e-9, "{t} at {at:?}");
}

#[test]
fn a_turned_extrusion_is_as_thick_as_its_profile_and_span() {
    use std::sync::Arc;
    let thinnest = |src: &str, r: f64| {
        let (_d, t) = field(&format!("(def part {src})"), "part");
        ink::feature::thickness(&Arc::new(t), &CTX, [-r; 3], [r; 3], 96.0).unwrap().expect("a wall").1
    };
    for (src, wall) in [
        ("(rotate-y (rotate-x (extrude-z (rotate-z (rect-2d 0.8 10) 45) 0 2) 20) 30)", 0.8),
        ("(rotate-y (rotate-x (box 0.8 10 2) 20) 30)", 0.8),
        ("(rotate-z (rotate-x (extrude-z (subtract (circle-2d 2.5) (circle-2d 1.5)) -1.5 1.5) 40) 25)", 1.0),
    ] {
        let t = thinnest(src, 6.0);
        assert!((t - wall).abs() < 1e-9, "{src}: {t}");
    }
}

#[test]
fn a_ray_finds_the_first_crossing_and_ends_when_it_lies_in_a_face() {
    use ink::query::{Side, ray_to};
    use std::sync::Arc;
    let ctx = Ctx::new(0.0, Vec::new());
    let (_d, t) = field("(def two (min (box 10 10 1) (move (box 10 10 1) 0 0 1.001)))", "two");
    let t = Arc::new(t);
    let local = ink::octree::Local::new(&t, &ctx, [-6.0; 3], 0.5);
    let sure = |h: Option<ink::query::RayHit>| h.filter(|h| h.rounding.is_none()).unwrap().t;
    let out = sure(ray_to(&local, [0.3, 0.2, -0.499], [0.0, 0.0, 1.0], (0.0, 10.0), Side::Outside, 1e-4));
    assert!((out - 0.999).abs() < 1e-12, "left at {out}");
    let back = sure(ray_to(&local, [0.3, 0.2, -0.499], [0.0, 0.0, 1.0], (out, 10.0), Side::Inside, 1e-4));
    assert!((back - 1.0).abs() < 1e-12, "entered at {back}");
    let out = sure(ray_to(&local, [0.3, 0.2, -0.499], [0.0, 0.0, 1.0], (back, 10.0), Side::Outside, 1e-4));
    assert!((out - 2.0).abs() < 1e-12, "left at {out}");
    let (_d, t) = field("(def b (rotate-z (box 40 30 3) 30))", "b");
    let t = Arc::new(t);
    let local = ink::octree::Local::new(&t, &ctx, [-30.0; 3], 1.0);
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let (o, dir) = ([20.0 * c + 15.0 * s, 20.0 * s - 15.0 * c, 0.0], [-s, c, 0.0]);
    for side in [Side::Inside, Side::Outside] {
        if let Some(ink::query::RayHit { t: at, .. }) = ray_to(&local, o, dir, (0.0, 30.0), side, 1e-3) {
            let p = [o[0] + at * dir[0], o[1] + at * dir[1], o[2] + at * dir[2]];
            assert!(eval_point(&t, &CTX, p).abs() < 1e-9, "{side:?} at {at}");
        }
    }
    let (_d, t) = field("(def p (extrude-z (subtract (rect-2d 114.3 50.8) (circle-2d 14.2875)) -3.175 3.175))", "p");
    let t = Arc::new(t);
    let (o, dir) = ([-6.5, -4.35, -3.175], [0.944681, -0.327991, 0.0]);
    let seg = |a: f64, b: f64| {
        std::array::from_fn(|k| {
            let (p, q) = (o[k] + a * dir[k], o[k] + b * dir[k]);
            ink::interval::I::new(p.min(q), p.max(q))
        })
    };
    assert!(ink::eval::eval_interval(&t, &CTX, seg(20.0, 30.0), None).lo >= 0.0);
    let local = ink::octree::Local::new(&t, &ctx, [-60.0; 3], 120.0 / 256.0);
    assert_eq!(ray_to(&local, o, dir, (0.0, 70.0), Side::Inside, 7e-8), None);
}

#[test]
fn a_ray_grazing_a_face_into_material_is_a_sure_hit() {
    use ink::query::{Side, ray_to};
    let ctx = Ctx::new(0.0, Vec::new());
    let (_d, t) = field("(def b (box 20 20 20))", "b");
    let t = std::sync::Arc::new(t);
    let local = ink::octree::Local::new(&t, &ctx, [-30.0; 3], 60.0 / 256.0);
    let h = ray_to(&local, [-20.0, -10.00000007871675, 0.0], [1.0, 4.903941923740832e-9, 0.0], (0.0, 520.0), Side::Inside, 5.2e-7);
    assert!(h.is_some_and(|h| h.rounding.is_none() && (h.t - 16.05172961950302).abs() < 1e-6), "{h:?}");
}

#[test]
fn a_ray_ending_just_before_material_finds_none_past_its_end() {
    use ink::query::{Side, ray_to};
    let ctx = Ctx::new(0.0, Vec::new());
    let (_d, t) = field("(def b (max (- (abs x) 10) (- (abs y) 20) (- (abs z) 20) (- (- (* 0.8660254037844387 z) (* 0.49999999999999994 y)) 1.5)))", "b");
    let t = std::sync::Arc::new(t);
    let local = ink::octree::Local::new(&t, &ctx, [-30.0; 3], 60.0 / 256.0);
    let h = ray_to(&local, [-20.0, -9.61378377305627, -3.818468241736015], [1.0, 0.0, -1e-7], (0.0, 16.0), Side::Inside, 1.6e-8);
    assert!(h.is_none_or(|h| h.rounding.is_some()), "a sure hit inside the ray, where material starts after it: {h:?}");
}

#[test]
fn rays_along_a_tilted_face_distinguish_a_miss_from_a_rounding_hit() {
    use ink::query::{RayHit, Side, ray_to};
    let ray = |o: [f64; 3]| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ctx = Ctx::new(0.0, Vec::new());
            let (_d, t) = field("(def b (rotate-x (box 40 30 3) 30))", "b");
            let t = std::sync::Arc::new(t);
            let local = ink::octree::Local::new(&t, &ctx, [-30.0; 3], 60.0 / 256.0);
            tx.send(ray_to(&local, o, [1.0, 0.0, 0.0], (0.0, 60.0), Side::Inside, 6e-8))
        });
        rx.recv_timeout(std::time::Duration::from_secs(60)).expect("still refining after 60 s")
    };
    let near_entry = |h: RayHit| (h.t - 5.0).abs() < 1e-6 && h.rounding.is_none_or(|w| w < 1e-12);
    let outside = ray([-25.0, 2.482050807568877, -0.2990381056766581]);
    assert!(outside.is_none_or(|h| near_entry(h) && h.rounding.is_some()), "{outside:?}");
    let inside = ray([-25.0, 2.482050807568877, -0.299038105676658]);
    assert!(inside.is_some_and(near_entry), "{inside:?}");
    let inset = ray([-25.0, 2.482050757568877, -0.29903801907411776]);
    assert!(matches!(inset, Some(RayHit { t, rounding: None }) if (t - 5.0).abs() < 1e-9), "{inset:?}");
}

#[test]
fn sampling_an_unbounded_field_is_refused_up_front() {
    let e = ink::load_str("(import \"std\")\n(def g (redistance (gyroid 12) (res 0.3)))", "test", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("unbounded") && e.hint.is_some(), "{e:?}");
}

#[test]
fn gradient_bounds_are_sound_and_tight_on_exact_shapes() {
    let src = "(def rbox (rotate-z (rotate-x (box 4 3 2) 30) 20))
(def hexnut (extrude-z (max (- (abs x) 4) (- (abs (+ (* 0.5 x) (* 0.8660254 y))) 4) (- (abs (- (* 0.5 x) (* 0.8660254 y))) 4)) 0 3))
(def cyl (move (cylinder-z 2 5) 0.5 0 0))
(def small (scale (box 4 4 4) 0.5))
(def stretched (warp (box 2 2 2) (* 3 x) y z))
(def rod (thread-iso 10 1.5))";
    let mut r = Lcg(7);
    for (name, tight) in [("rbox", true), ("hexnut", false), ("cyl", true), ("small", true), ("stretched", false), ("rod", false)] {
        let (_d, t) = field(src, name);
        for _ in 0..300 {
            let c = [r.range(-6.0, 6.0), r.range(-6.0, 6.0), r.range(-3.0, 4.0)];
            let w = r.range(0.05, 1.5);
            let bx = c.map(|v| ink::interval::I::new(v - w, v + w));
            let bound = ink::interval::lipschitz(&ink::eval::eval_interval_grad(&t, &CTX, bx));
            let pts: Vec<[f64; 3]> = (0..20).map(|_| c.map(|v| v + r.range(-w, w))).collect();
            for g in ink::eval::eval_grads(&t, &CTX, &pts) {
                let n = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
                assert!(n <= bound * (1.0 + 1e-9), "{name}: |grad| {n} above bound {bound} on {bx:?}");
            }
            if tight {
                assert!(bound < 1.0 + 1e-6, "{name}: bound {bound} on {bx:?}");
            }
        }
    }
}

#[test]
fn derivative_ranges_keep_what_the_formula_loses() {
    use ink::claims::Status::*;
    let got = run_claims(
        "(require repro (range (diff (len2 x y) x) -1.01 1.01 (box 2 2 2)))
         (require steep (range (diff (len2 x y) x) -0.9 1.01 (box 2 2 2)))
         (require segment (range (diff (segment-distance-at here2 (vec -5 0) (vec 5 0)) y) -1.01 1.01 (box 14 4 2)))
         (require seam (range (diff (len2 (- (atan2 y x) pi) z) z) -1.01 1.01 (move (box 2 2 2) -5 0 0)))
         (require false-promise (range (diff (lipschitz 0.5 (* 3 (sin x))) x) -1 1 (box 2 2 2)))
         (require not-the-slope (range (diff (lipschitz 1 (select (neg (square x)) x (* 1000 x))) x) -2 2 (box 2 2 2)))
         (def baked (grid-bake (sphere 3) (res 0.25)))
         (require baked-slope (range (diff baked x) -1.5 1.5 (move (box 1 1 1) 0 0 2)))",
    );
    let got: Vec<(&str, ink::claims::Status, bool)> = got.iter().map(|(n, c)| (n.as_str(), c.status, c.asked.is_none())).collect();
    assert_eq!(
        got,
        vec![
            ("repro", Holds, false),
            ("steep", Fails, false),
            ("segment", Holds, false),
            ("seam", Holds, false),
            ("false-promise", Fails, false),
            ("not-the-slope", Unknown, false),
            ("baked-slope", Holds, true),
        ]
    );
    for src in [
        "(require tie-overflow (range (diff (min (* 1e308 x) (+ (* 1e308 x) y)) x) 0 1.1e308 (box 2 2 2)))",
        "(param p 5e-324) (param q 5e-324)
         (require subnormal-tie (range (diff (* 1e300 (min (* p x) (* q x))) x) 4e-24 6e-24 (box 2 0.1 0.1)))",
    ] {
        let got = run_claims(src);
        assert!(!got.is_empty() && got.iter().all(|(_, c)| c.status == Unknown && matches!(c.evidence, ink::claims::Evidence::Outside(_))), "{src}");
    }
    let marked = |src: &str| field(src, "f").1.ssa.iter().any(|i| matches!(i.op, ink::tape::Op::Deriv(..)));
    assert!(marked("(def f (diff (* x y) x))"));
    assert!(!marked("(def f (warp (diff (* x y) x) (* 0.5 x) y z))"));
}

#[test]
fn derivative_bounds_hold_every_value_the_rules_give() {
    let fields = [
        "(len2 x y)",
        "(- (len3 (- x 0.3) y z) 1)",
        "(segment-distance-at here2 (vec -1 -1) (vec 1 2))",
        "(polyline-distance (vec (vec -2 0 0) (vec 0 0 0) (vec 1 1 1) (vec 1 -1 2)))",
        "(rotate-z (rotate-x (box 2 3 4) 30) 20)",
        "(move (cylinder-z 1 2) 0.5 0 0)",
        "(capsule-z 2 0.5)",
        "(torus-z 2 0.5)",
        "(smooth-union (sphere 1) (move (box 1 1 1) 1 0 0) 0.5)",
        "(max (abs x) (min y (- z)))",
        "(emax (- (abs x) 1) (- (abs y) 1))",
        "(select (- x 0.25) (square y) (* 2 x))",
        "(* (atan2 y x) (+ 1 z))",
        "(/ x (+ 0.5 (square y)))",
        "(sqrt (abs x))",
        "(+ (floor (* 3 x)) (* 0.5 y))",
        "(pow (abs x) 1.5)",
        "(len2 (- (atan2 y x) pi) z)",
    ];
    let extreme: [(&str, [f64; 3], f64, bool); 8] = [
        ("(min (* 1e308 x) (+ (* 1e308 x) y))", [0.0, 0.0, 0.0], 1e308, true),
        ("(min (* 1e308 x) (+ (* 1.5e308 x) y))", [0.0, 0.0, 0.0], 0.5 * 1e308 + 0.5 * 1.5e308, true),
        ("(min (* 1e308 x) (+ (* 1.5e308 x) y))", [0.0, -1.0, 0.0], 1.5e308, true),
        ("(max (* -1e308 x) (- (* -1.5e308 x) y))", [0.0, 0.0, 0.0], 0.5 * -1e308 + 0.5 * -1.5e308, true),
        ("(len2 x y)", [2.7e-162, 0.0, 0.0], 1.0, false),
        ("(len2 x y)", [-2.7e-162, 0.0, 0.0], -1.0, false),
        ("(sqrt (square x))", [2.7e-162, 0.0, 0.0], 1.0, false),
        ("(sqrt (square (* 1e200 x)))", [1.0, 0.0, 0.0], 1e200, false),
    ];
    let src = fields.iter().enumerate().map(|(i, f)| format!("(def f{i} {f}) (def g{i} (grad f{i}))\n")).collect::<String>()
        + &extreme.iter().enumerate().map(|(i, e)| format!("(def e{i} (diff {} x))\n", e.0)).collect::<String>();
    let d = doc(&src);
    let within = |bound: ink::interval::I, v: f64| {
        assert!(!v.is_nan());
        if v.is_finite() {
            let slack = 1e-9 * (1.0 + v.abs());
            bound.lo - slack <= v && v <= bound.hi + slack
        } else {
            bound.contains(v)
        }
    };
    let mut r = Lcg(11);
    for i in 0..fields.len() {
        let Some(Value::Vec(g)) = d.def(&format!("g{i}")) else { panic!() };
        for (axis, gk) in g.iter().enumerate() {
            let Value::Field(gk, _) = gk else { panic!() };
            let t = Tape::new(&d.g, *gk);
            for trial in 0..200 {
                let (c, w) = if trial % 2 == 0 {
                    ([0.0; 3].map(|_| r.range(-0.3, 0.3)), r.range(0.3, 1.5))
                } else {
                    ([r.range(-3.0, 3.0), r.range(-3.0, 3.0), r.range(-3.0, 3.0)], r.range(0.01, 1.0))
                };
                let bx = c.map(|v| ink::interval::I::new(v - w, v + w));
                let bound = ink::eval::eval_interval(&t, &CTX, bx, None);
                let mut pts: Vec<[f64; 3]> = (0..24).map(|_| c.map(|v| v + r.range(-w, w))).collect();
                pts.push(c);
                for k in 0..pts.len() {
                    let mut p = pts[k];
                    for a in 0..3 {
                        if bx[a].lo <= 0.0 && 0.0 <= bx[a].hi && (k + a) % 3 == 0 {
                            p[a] = 0.0;
                        }
                    }
                    pts.push(p);
                }
                for p in pts {
                    let v = eval_point(&t, &CTX, p);
                    assert!(within(bound, v), "{} d/d{}: {v} at {p:?} outside {bound:?} over {bx:?}", fields[i], ["x", "y", "z"][axis]);
                }
            }
        }
    }
    for (i, &(f, p, real, floats)) in extreme.iter().enumerate() {
        let Some(Value::Field(e, _)) = d.def(&format!("e{i}")) else { panic!() };
        let t = Tape::new(&d.g, *e);
        if floats {
            assert_eq!(eval_point(&t, &CTX, p), real, "{f} at {p:?}");
        }
        for w in [0.0, 1e-300, 0.25, 2.0] {
            let bx = p.map(|v| ink::interval::I::new(v - w, v + w));
            let bound = ink::eval::eval_interval(&t, &CTX, bx, None);
            assert!(bound.contains(real), "{f} d/dx: {real} at {p:?} outside {bound:?} over {bx:?}");
        }
    }
}
