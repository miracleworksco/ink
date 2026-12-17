use super::*;

#[test]
fn gradient_bounds_are_sound() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut rng = Lcg(23);
    for src in ZOO {
        let (_d, tape) = tape_of(src);
        for _ in 0..200 {
            let c = [rng.range(-20.0, 20.0), rng.range(-20.0, 20.0), rng.range(-20.0, 20.0)];
            let s = rng.range(0.01, 6.0);
            let b = [I::new(c[0] - s, c[0] + s), I::new(c[1] - s, c[1] + s), I::new(c[2] - s, c[2] + s)];
            let g = eval_interval_grad(&tape, &ctx, b);
            let pts: Vec<[f64; 3]> = (0..64).map(|_| [rng.range(b[0].lo, b[0].hi), rng.range(b[1].lo, b[1].hi), rng.range(b[2].lo, b[2].hi)]).collect();
            for (p, gr) in pts.iter().zip(eval_grads(&tape, &ctx, &pts)) {
                if gr.iter().any(|v| !v.is_finite()) {
                    continue;
                }
                let tol = 1e-9 * (1.0 + gr[0].abs());
                assert!(g.v.lo - tol <= gr[0] && gr[0] <= g.v.hi + tol, "{src}: value at {p:?}");
                for k in 0..3 {
                    let d = gr[k + 1];
                    let t = 1e-9 * (1.0 + d.abs());
                    assert!(g.d[k].lo - t <= d && d <= g.d[k].hi + t, "{src}: d/d{k} = {d} at {p:?} outside [{}, {}]", g.d[k].lo, g.d[k].hi);
                }
            }
        }
    }
}

#[test]
fn undefined_cases_are_reported_with_their_construction() {
    let (d, t) = field("(def f (+ (tag ratio (/ y x)) (tag log (ln (- 1 (square z)))) (sqrt (- 1 (square z)))))", "f");
    let ctx = Ctx::new(0.0, vec![]);
    assert_eq!(eval_point(&t, &ctx, [0.0, 3.0, 0.0]), 1.0);
    assert_eq!(eval_point(&t, &ctx, [0.0, 3.0, 2.0]), 0.0);
    let u = undefined_cases(&t, &ctx, &[[0.0, 3.0, 0.0], [0.0, 3.0, 2.0], [1.0, 3.0, 0.5]]);
    let name = |u: &Undefined| u.name.map(|k| d.g.tag_names[k as usize].clone());
    let div = u.iter().find(|u| u.what == "division by zero").unwrap();
    assert_eq!((div.count, name(div).as_deref()), (2, Some("ratio")));
    let log = u.iter().find(|u| u.what == "ln of a negative").unwrap();
    assert_eq!((log.count, name(log).as_deref(), log.at), (1, Some("log"), [0.0, 3.0, 2.0]));
    assert_eq!(u.len(), 2);
}

#[test]
fn an_undefined_case_in_constants_is_reported_where_a_value_depends_on_it() {
    let d = doc("(def c (- (segment-distance-at here2 (vec 1 0) (vec 1 0)) 1))");
    assert!(d.load_warnings.is_empty(), "{:?}", d.load_warnings);
    let ink::lang::Value::Field(f, _) = d.def("c").unwrap().clone() else { panic!() };
    let (t, ctx) = (Tape::new(&d.g, f), Ctx::new(0.0, vec![]));
    assert_eq!(eval_point(&t, &ctx, [1.0, 2.0, 0.0]), 1.0);
    assert!(undefined_cases(&t, &ctx, &[[1.0, 2.0, 0.0], [5.0, 0.0, 0.0]]).is_empty());
    let d = doc("(def f (+ (sphere 1) (ln -1)))\n(for i (range (/ 3 0)) (def k i))");
    let ink::lang::Value::Field(f, _) = d.def("f").unwrap().clone() else { panic!() };
    let u = undefined_cases(&Tape::new(&d.g, f), &Ctx::new(0.0, vec![]), &[[0.0; 3]]);
    assert_eq!(u.iter().map(|u| u.what).collect::<Vec<_>>(), ["ln of a negative"]);
    assert!(d.load_warnings.len() == 1 && d.load_warnings[0].starts_with("test:3: division by zero"), "{:?}", d.load_warnings);
}

#[test]
fn distances_are_one_lipschitz_from_the_rules_alone() {
    use ink::interval::{I, lipschitz};
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::new(1.0, 2.0), I::new(-3.0, -1.0), I::new(0.5, 4.0)];
    for src in
        ["(- (sqrt (+ (square x) (square y) (square z))) 3)", "(let ((u (+ (* 0.6 x) (* 0.8 y))) (v (- (* 0.8 x) (* 0.6 y)))) (- (sqrt (+ (square u) (square v) (square z))) 3))"]
    {
        let (_d, t) = tape_of(src);
        let l = lipschitz(&eval_interval_grad(&t, &ctx, b));
        assert!((1.0..1.0 + 1e-9).contains(&l), "{src}: {l}");
    }
}

#[test]
fn every_path_takes_one_derivative() {
    let fields = [
        "(warp baked (* 1e308 x) 0 0)",
        "(warp baked (+ (* 1.7 x) (* 0.3 y)) (* 1.3 (- y (* 0.2 z))) (+ z (* 0.4 x) (/ t 1s)))",
        "(diff (warp baked (* 2 x) (* 3 y) (+ z (* p x))) x)",
        "(diff (diff (warp baked (* x y) (- y z) (* p z)) y) z)",
        "(warp baked (* 1e200 (sin x)) (* 1e-200 y) (/ z (+ 1 (square p))))",
        "(min (* p x) (+ (* p x) y))",
        "(max (* p x) (- (* p x) y))",
        "(* 1e300 (min (* p x) (* p y)))",
        "(min (* 1e308 x) (+ (* 1.5e308 x) y))",
        "(sqrt (+ 1e-300 (* 1e300 (square x))))",
        "(/ (* 1e300 x) (+ y (* 1e-300 z) 3))",
        "(/ (+ x 1) (* 1e-200 (+ y 2)))",
        "(ln (+ 2 (* 1e-300 x) (* 1e300 (square y))))",
        "(atan2 (* 1e200 x) (+ y (* p z)))",
        "(atan (* 1e160 (+ x y)))",
        "(emax (- (abs x) 1) (- (abs (* p y)) 1))",
        "(pow (+ 2 (abs x)) (+ y p))",
        "(smooth-union (sphere 1) (move (box 1 1 1) 1 0 0) 0.5)",
        "(len2 (- (atan2 y x) pi) z)",
    ];
    let vars = ["x", "y", "z", "t", "p"];
    let mut src = "(param p 0.5) (def baked (grid-bake (rotate-z (box 3 2 1.5) 20) (res 0.25)))\n".to_string();
    for (i, f) in fields.iter().enumerate() {
        src += &format!("(def f{i} {f})\n");
        for v in vars {
            src += &format!("(def f{i}{v} (diff f{i} {v}))\n");
        }
    }
    let d = doc(&src);
    let tape = |d: &Doc, name: &str| {
        let ink::lang::Value::Field(f, _) = d.def(name).unwrap().clone() else { panic!("{name}") };
        Tape::new(&d.g, f)
    };
    let mut rng = Lcg(5);
    let mut pts: Vec<[f64; 3]> = vec![[0.0; 3], [1e-307, 0.0, 0.0], [-1.5e-308, 2e-308, 5e-324], [1.0, 1.0, 1.0], [0.0, 0.25, -0.5], [2.7e-162, 0.0, 0.0]];
    pts.extend((0..60).map(|_| [rng.range(-3.0, 3.0), rng.range(-3.0, 3.0), rng.range(-3.0, 3.0)]));
    for (t, p) in [(0.25, 5e-324), (-0.5, 0.75), (1e-310, 1e300)] {
        let ctx = d.ctx(&[("p".into(), p.into())], t).unwrap();
        for (i, f) in fields.iter().enumerate() {
            let tf = tape(&d, &format!("f{i}"));
            let dv: Vec<Tape> = vars.iter().map(|v| tape(&d, &format!("f{i}{v}"))).collect();
            let grads = eval_grads(&tf, &ctx, &pts);
            for (at, g) in pts.iter().zip(&grads) {
                let dual = eval_dual(&tf, &ctx, *at);
                assert_eq!(g[0], eval_point(&tf, &ctx, *at), "{f} at {at:?}");
                assert_eq!(dual[0], g[0], "{f} at {at:?}");
                for (k, v) in vars.iter().enumerate() {
                    let sym = eval_point(&dv[k], &ctx, *at);
                    assert!(!sym.is_nan());
                    assert_eq!(sym, dual[1 + k], "{f}: d/d{v} at {at:?}, t = {t}, p = {p}: symbolic against dual");
                    if k < 3 {
                        assert_eq!(sym, g[1 + k], "{f}: d/d{v} at {at:?}, t = {t}, p = {p}: symbolic against gradient");
                    }
                }
            }
        }
    }
    let ctx = d.ctx(&[("p".into(), 5e-324.into())], 0.0).unwrap();
    assert_eq!(eval_point(&tape(&d, "f5x"), &ctx, [0.0; 3]), 0.0);
    let slope = eval_grads(&tape(&d, "f0"), &ctx, &[[1e-307, 0.0, 0.0]])[0][1];
    assert!(slope.is_finite() && (0.99e308..1.01e308).contains(&slope), "{slope}");
}

#[test]
fn sampled_slope_ranges_are_finite() {
    let (_d, t) = tape_of("(move (rotate-z (grid-bake (torus-z 8 2) (res 0.5)) 30) 3 -2 1)");
    let ctx = Ctx::new(0.0, vec![]);
    let mut rng = Lcg(11);
    for _ in 0..400 {
        let p = [rng.range(-15.0, 15.0), rng.range(-15.0, 15.0), rng.range(-6.0, 8.0)];
        let gb = eval_interval_grad(&t, &ctx, p.map(|v| I::new(v - 0.2, v + 0.2)));
        assert!(gb.d.iter().all(|d| d.lo.is_finite() && d.hi.is_finite()), "unbounded slope at {p:?}: {:?}", gb.d);
    }
}

#[test]
fn ranges_hold_at_box_corners() {
    use ink::graph::{BinOp as B, UnOp as U};
    use ink::interval::{G, I, bin, g_bin, g_select, g_un, lipschitz};
    assert!(bin(B::Pow, I::point(0.0), I::point(-1.0)).0.contains(f64::INFINITY));
    let r = bin(B::Pow, I::point(-0.5), I::new(47.0, 47.0f64.next_up())).0;
    assert!(r.contains(-(0.5f64.powi(47))), "{r:?}");
    let x = G::coordinate(I::new(-0.01, 0.01), 0);
    assert!(lipschitz(&g_bin(B::Atan2, x, G::constant(-1.0))).is_infinite());
    let (x, y, z) = (G::coordinate(I::new(-1.0, 1.0), 0), G::coordinate(I::new(-1.0, 1.0), 1), G::coordinate(I::new(-1.0, 1.0), 2));
    assert!(lipschitz(&g_select(z, g_bin(B::Min, x, y), g_bin(B::Max, x, y), false)).is_infinite());
    let tiny = g_bin(B::Mul, G::coordinate(I::new(1e200, 2e200), 0), G::constant(1e-200));
    let norm = g_un(U::Sqrt, g_un(U::Square, tiny));
    assert!(lipschitz(&norm) >= 1e-200 && norm.d[0].contains(1e-200), "{norm:?}");
    let q = g_bin(B::Div, G::coordinate(I::new(1e-200, 2e-200), 0), G::constant(1e-200));
    assert!(q.d[0].contains(1e200), "{:?}", q.d[0]);
}

#[test]
fn atan2_ranges_hold_near_the_axes() {
    use ink::graph::{BinOp, atan2_f64};
    use ink::interval::bin;
    let at = |y: I, x: I| bin(BinOp::Atan2, y, x).0;
    for (t, limit) in [(1e-10, 1e-10), (0.002, 0.00199999733333975)] {
        for s in [1.0, -1.0] {
            let r = at(I::point(s * t), I::new(-1.0, 1.0));
            assert!(if s > 0.0 { r.lo < limit } else { r.hi > -limit }, "atan2({}, [-1, 1]): {r:?}", s * t);
        }
    }
    let mags = [1e-300, 1e-20, 1e-10, 2e-3, 0.5, 1.0, 3.0, 1e10, 1e300];
    let mut bad = Vec::new();
    for &y0 in &mags {
        for &y1 in mags.iter().filter(|&&m| m >= y0) {
            for &a in &mags {
                for &b in &mags {
                    for s in [1.0, -1.0] {
                        let (y, x) = (if s > 0.0 { I::new(y0, y1) } else { I::new(-y1, -y0) }, I::new(-a, b));
                        let r = at(y, x);
                        for (yc, xc) in [(y.lo, x.lo), (y.lo, x.hi), (y.hi, x.lo), (y.hi, x.hi)] {
                            let v = atan2_f64(yc, xc);
                            if !(r.lo <= v && v <= r.hi) {
                                bad.push((y, x, (yc, xc), v, r));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} corners outside their range, e.g. {:?}", bad.len(), &bad[..bad.len().min(3)]);
    for (y, x) in [(I::point(0.0), I::new(-3.0, -1.0)), (I::new(0.0, 2.0), I::new(-3.0, -1.0)), (I::point(-0.0), I::point(-1.0))] {
        let r = at(y, x);
        for (yc, xc) in [(y.lo, x.lo), (y.lo, x.hi), (y.hi, x.lo), (y.hi, x.hi)] {
            let v = atan2_f64(yc, xc);
            assert!(r.lo <= v && v <= r.hi, "atan2({yc}, {xc}) = {v} outside {r:?}");
        }
        assert!(r.lo >= atan2_f64(y.hi, x.hi) - 1e-14 && r.hi <= PI + 1e-14, "{r:?}");
    }
    let r = at(I::point(0.002), I::new(-1.0, 1.0));
    assert!(r.lo > 0.002 - 0.002f64.powi(3) / 3.0 - 1e-15 && r.hi < PI, "{r:?}");
}

#[test]
fn sampled_derivatives_hold_at_extreme_spacings() {
    use ink::graph::{Graph, Var};
    use ink::grid::GridData;
    for (h, c, want) in [(1e-170, f32::from_bits(1), 1.401298464324817e295), (1e170, f32::MAX, 3.402823466385289e-302), (1e-170, 0.0, 0.0)] {
        let data = Arc::new(GridData::new([0.0; 3], h, [2; 3], vec![0.0, 0.0, 0.0, c, 0.0, 0.0, 0.0, c]));
        let p = [0.5 * h; 3];
        let raw = data.component(p, 3);
        let mut g = Graph::new();
        let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let f = g.grid(data, at);
        let fx = g.diff(f, Var::X);
        let fxy = g.diff(fx, Var::Y);
        let tape = Tape::new(&g, fxy);
        let ctx = Ctx::new(0.0, vec![]);
        let (v, r) = (eval_point(&tape, &ctx, p), eval_interval(&tape, &ctx, p.map(I::point), None));
        let close = |a: f64| a == want || (a - want).abs() <= 1e-12 * want.abs();
        assert!(close(raw) && close(v) && r.contains(v), "h {h:e}, corner {c:e}: component {raw:e}, point {v:e}, range {r:?}");
    }
}

#[test]
fn grid_slope_ranges_survive_cancellation() {
    use ink::grid::GridData;
    use ink::interval::I;
    let big = 2f64.powi(54) as f32;
    let layer = [0.0f32, 1.0, big, big];
    let g = GridData::new([0.0; 3], 1.0, [2, 2, 2], layer.iter().chain(&layer).copied().collect());
    let v = g.component([0.5, 0.5, 0.0], 3);
    let b = g.component_bound([I::new(0.4, 0.6), I::new(0.4, 0.6), I::new(0.0, 0.0)], 3);
    assert!(b.contains(v) && b.contains(-1.0), "{v} {b:?}");
}

#[test]
fn sampled_ranges_are_exact_within_a_cell() {
    use ink::grid::GridData;
    use ink::interval::I;
    let g = GridData::new([0.0; 3], 1.0, [2, 2, 2], vec![-0.5, -0.5, -0.5, -0.5, 0.5, 0.5, 0.5, 0.5]);
    let r = g.component_bound([I::new(0.2, 0.3), I::new(0.2, 0.3), I::new(0.71, 0.76)], 0);
    assert!(r.lo >= 0.21 - 1e-9 && r.hi <= 0.26 + 1e-9 && r.contains(0.21) && r.contains(0.26), "{r:?}");
}

#[test]
fn sampled_ranges_hold_at_the_points_they_bound() {
    use ink::grid::GridData;
    let g = GridData::new([100.0; 3], 0.1, [2; 3], vec![0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);
    let p = [101.0; 3];
    assert!(g.component_bound(p.map(I::point), 0).contains(g.component(p, 0)));
    let mut bad = Vec::new();
    for origin in [0.0, 1.0, 10.0, 100.0, 1000.0, 1e6, 1e10] {
        for h in [0.1, 0.3, 1.0, 1e-6, 1e-100, 1e100] {
            for dims in [[2, 2, 2], [3, 3, 3], [1, 2, 3]] {
                let values = (0..dims.iter().product::<usize>()).map(|i| ((i * 37 % 17) as f32 - 8.0) * 1.3).collect();
                let g = GridData::new([origin; 3], h, dims, values);
                for mask in 0..8 {
                    for factor in [-1.0, 0.0, 0.3, 1.0, 1.5, 2.0, 3.0, 10.0] {
                        let p = [origin + factor * h; 3];
                        let (r, v) = (g.component_bound(p.map(I::point), mask), g.component(p, mask));
                        if v.is_finite() && !r.contains(v) {
                            bad.push((origin, h, dims, mask, factor, v, r));
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} points outside their range, e.g. {:?}", bad.len(), &bad[..bad.len().min(3)]);
}

#[test]
fn reads_of_samples_are_one_node_only_when_the_same_quantity() {
    use ink::graph::{Fingerprint, Graph, Var};
    use ink::grid::{Band, GridData, Source};
    let h = 0.5;
    let band = Band { err: 0.25, outside: Some(0.5) };
    let source = Source {
        what: "cube.stl".into(),
        at: "test".into(),
        kind: "mesh",
        res: h,
        band: Some(band),
        measured: None,
        note: None,
        unit: "",
        span: None,
        component: None,
        undecided: None,
    };
    let values: Vec<f32> = (0..729).map(|n| ((n % 9) as f32 - 4.0).abs() + 0.1 * (n / 81) as f32).collect();
    let data = Arc::new(GridData::new([-2.0; 3], h, [9; 3], values).with_source(source));
    let mut g = Graph::new();
    let xyz = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let d = g.grid(data.clone(), xyz);
    let dx = g.diff(d, Var::X);
    let dy = g.diff(d, Var::Y);
    let (dxx, dyy, dxy, dyx) = (g.diff(dx, Var::X), g.diff(dy, Var::Y), g.diff(dx, Var::Y), g.diff(dy, Var::X));
    let d3 = g.diff(dxx, Var::X);
    let d4 = g.diff(d3, Var::X);
    let at = |g: &mut Graph, p: [f64; 3]| p.map(|v| g.constant(v));
    let (p1, p2) = (at(&mut g, [-2.5, -2.0, 0.0]), at(&mut g, [-2.0, -2.5, 0.0]));
    let (r1, r2) = (g.grid(data.clone(), p1), g.grid(data.clone(), p2));
    let ctx = Ctx::new(0.0, vec![]);
    let fp = |g: &Graph, f: u32| {
        let mut fp = Fingerprint::default();
        g.fingerprint(&[f], &[], false, &mut fp);
        fp.value()
    };
    let to = at(&mut g, [1.25, 1.3, 0.0]);
    for (a, b) in [(dxx, dyy), (d4, d3), (d4, dxx), (dxy, dyx), (r1, r2)] {
        let fixed = [a, b].map(|f| g.subst(f, &[(Var::X, to[0]), (Var::Y, to[1]), (Var::Z, to[2])]));
        for (a, b) in [(a, b), (fixed[0], fixed[1])] {
            let diff = g.sub(a, b);
            assert!(a != b && g.as_const(diff).is_none() && g.sources(&[diff]).len() == 1, "{a} {b}");
            assert_ne!(fp(&g, a), fp(&g, b));
            let p = [0.1, 0.2, 0.0];
            assert_eq!(eval_point(&Tape::new(&g, a), &ctx, p), eval_point(&Tape::new(&g, b), &ctx, p), "{a} {b}");
        }
    }
    let again = g.diff(dx, Var::X);
    let r1_again = g.grid(data, p1);
    assert!(again == dxx && r1_again == r1);
}

#[test]
fn linear_bounds_are_sound_over_boxes_and_far_sectors() {
    let extra = [
        "(rotate-x (max (- (abs y) (+ 4 (* 0.44 z))) (slab-z -2.5 0)) 180)",
        "(move (rotate-y (box 10 20 30) (* 40 (/ t 1s))) (* 5 (sin (* 1rad/s t))) 0 (* 3 (/ t 1s)))",
        "(min (abs (- x (* 3 y))) (max (+ x z) (- y 2)) (abs (+ (* 2 z) (/ t 1s))))",
        "(repeat-polar (rotate-x (move (box 6 2 1) 20 0 0) 30) 10)",
        "(repeat-polar (move (repeat-polar (move (rotate-y (box 2 1 1) 20) 4 0 0) 6) 18 0 0) 8)",
        "(- (/ (* x y) (+ 1 (len3 x y z))) (atan2 (* x z) (+ 1 (square y))))",
        "(emax (- (sqrt (+ (abs x) 1)) 3) (min (- y z) (* z (- z 4))))",
        "(- (/ (+ 2 z) (+ 3 (square x))) (* (len2 x y) (sin (* 1rad/s t))))",
    ];
    let span = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let mut rng = Lcg(19);
    for src in ZOO.iter().chain(&extra) {
        let (_d, tape) = tape_of(src);
        for k in 0..200 {
            let mut pts = Vec::new();
            let region = if k % 2 == 0 {
                let c = [rng.range(-20.0, 20.0), rng.range(-20.0, 20.0), rng.range(-20.0, 20.0)];
                let s = rng.range(0.01, 8.0);
                for _ in 0..32 {
                    pts.push(c.map(|v| rng.range(v - s, v + s)));
                }
                Region::Box(c.map(|v| I::new(v - s, v + s)))
            } else {
                let c = [rng.range(-20.0, 20.0), rng.range(-20.0, 20.0), rng.range(-20.0, 20.0)];
                let r = [rng.range(1.0, 30.0), rng.range(1.0, 30.0), rng.range(1.0, 30.0)];
                let (axis, side) = ((k / 2) % 3, if rng.next() < 0.5 { -1.0 } else { 1.0 });
                let q: [I; 3] = std::array::from_fn(|a| {
                    if a == axis {
                        I::point(side)
                    } else {
                        let (u, w) = (rng.range(-1.0, 1.0), rng.range(0.0, 0.5));
                        I::new(u, (u + w).min(1.0))
                    }
                });
                let s0 = rng.range(1.0, 100.0);
                let s1 = if rng.next() < 0.3 { f64::INFINITY } else { s0 * rng.range(1.0, 5.0) };
                for _ in 0..32 {
                    let s = rng.range(s0, s1.min(1e3 * s0));
                    pts.push(std::array::from_fn(|a| c[a] + r[a] * s * rng.range(q[a].lo, q[a].hi)));
                }
                Region::Sector { c, r, q, s: I::new(s0, s1) }
            };
            let b = eval_interval_linear(&tape, &span, &region, None);
            for p in pts {
                let t = rng.next();
                let f = eval_point(&tape, &Ctx::new(t, vec![]), p);
                if f.is_nan() {
                    continue;
                }
                let tol = 1e-9 * (1.0 + f.abs());
                assert!(b.lo - tol <= f && f <= b.hi + tol, "{src}: f({p:?}, t {t}) = {f} outside [{}, {}] over {region:?}", b.lo, b.hi);
            }
        }
    }
}

#[test]
fn twist_extents_cover_the_whole_field_and_scope() {
    let part = |src: &str| {
        let d = doc(&format!("(body part (shape {src}))"));
        let tape = Arc::new(Tape::new(&d.g, d.body("part").unwrap().shape));
        let ctx = d.ctx(&[], 0.0).unwrap();
        (tape, ctx)
    };
    let extent = |src: &str, span| {
        let (tape, mut ctx) = part(src);
        ctx.t_span = span;
        query::extent(&tape, &ctx, ink::lang::DEFAULT_DOMAIN)
    };
    use query::Extent::{Bounded, Unbounded};
    // Nothing is solid around the box, out to twice its size, at any of the times.
    let mut rng = Lcg(41);
    let mut holds_all = |src: &str, (lo, hi): ([f64; 3], [f64; 3]), times: &[f64]| {
        let (tape, _) = part(src);
        for &t in times {
            let ctx = Ctx::new(t, vec![]);
            for _ in 0..3000 {
                let p: [f64; 3] = std::array::from_fn(|k| rng.range(lo[k] - 0.5 * (hi[k] - lo[k]) - 1.0, hi[k] + 0.5 * (hi[k] - lo[k]) + 1.0));
                let within = (0..3).all(|k| lo[k] <= p[k] && p[k] <= hi[k]);
                assert!(within || eval_point(&tape, &ctx, p) >= 0.0, "{src}: solid at {p:?}, t {t}, outside {lo:?} {hi:?}");
            }
        }
    };
    let mut bounded = |src: &str, span: Option<(f64, f64)>| match extent(src, span) {
        Bounded(lo, hi) => {
            holds_all(src, (lo, hi), &span.map_or(vec![0.0], |(a, b)| vec![a, 0.5 * (a + b), b]));
            (lo, hi)
        }
        e => panic!("{src}: {e:?}"),
    };
    // Inside the window.
    for src in [
        "(twist-z (move (box 10 6 20) 400 0 0) -720)",
        "(min (move (twist-z (box 20 20 40) 2) 100 0 0) (move (twist-z (box 20 20 40) -3) -100 0 0))",
        "(move (twist-z (sphere 300) 1) 100 0 0)",
        "(move (twist-z (sphere 300) 1) 199.999 0 0)",
        "(move (twist-z (sphere 300) 1e-6) 100 0 0)",
        "(move (twist-z (sphere 300) 1e6) 100 0 0)",
        "(move (twist-z (cylinder-z 300 40) 1) 199.999 0 0)",
        "(move (twist-z (torus-z 250 50) 1) 199.999 0 0)",
        "(move (twist-z (cone-z 100 300 -20 20) 1) 100 0 0)",
        "(move (rotate-x (twist-z (sphere 300) 1) 30) 100 0 0)",
        "(move (twist-z (move (box 20 20 40) 300 0 0) 2) 100 0 0)",
        "(move (twist-z (move (sphere 100) 200 0 0) 1) 199 0 0)",
        "(move (twist-z (min (sphere 300) (box 100 100 100)) 1) 100 0 0)",
        "(move (twist-z (sphere 300) -1e-6) 100 0 0)",
        "(move (twist-z (sphere 300) -1e6) 100 0 0)",
        "(move (twist-z (sphere 300) 0.37) 100 0 0)",
        "(move (twist-z (sphere 300) -45) 100 0 0)",
        "(move (twist-z (sphere 300) 1e305) 100 0 0)",
        "(move (rotate-x (twist-z (sphere 300) 1e305) 30) 100 0 0)",
    ] {
        let (lo, hi) = bounded(src, None);
        let window = ink::lang::DEFAULT_DOMAIN;
        assert!((0..3).all(|k| lo[k] >= window.0[k] - 1e-9 && hi[k] <= window.1[k] + 1e-9), "{src}: {lo:?} {hi:?}");
    }
    // Across the window's faces and past them: a twist keeps height and distance from its axis at any size.
    for src in [
        "(twist-z (min (box 20 20 40) (move (sphere 3) 900 0 0)) 2)",
        "(move (twist-z (min (sphere 300) (move (sphere 5) 450 0 0)) 1) 100 0 0)",
        "(move (twist-z (sphere 300) 1) 200.001 0 0)",
        "(move (twist-z (sphere 300) 1) 201 0 0)",
        "(move (twist-z (cylinder-z 300 40) 1) 200.001 0 0)",
        "(move (twist-z (move (box 20 20 40) 300 0 0) 2) 190 0 0)",
        "(move (twist-z (move (sphere 100) 200 0 0) 1) 200.001 0 0)",
        "(move (twist-z (box 20 20 40) 2) 495 0 0)",
        "(twist-z (move (box 20 20 40) 495 0 0) 1)",
        "(twist-z (move (sphere 300) 100 0 0) 1)",
        "(twist-z (cylinder-z 10 1e9) 1)",
        // The shape leans across the twist's axis, or the axis across x, y and z.
        "(twist-z (rotate-x (box 20 20 400) 30) 1)",
        "(twist-z (rotate-x (cylinder-z 30 3000) 30) 1)",
        "(twist-z (rotate-y (cone-z 100 300 -2000 2000) 20) 0.1)",
        "(twist-z (move (rotate-x (sphere 700) 30) 900 0 300) 1)",
        "(twist-z (max (- (abs x) (+ 20 (* 0.1 z))) (- (abs y) (+ 20 (* 0.1 z))) (slab-z -100 3000)) 1)",
        "(move (rotate-x (twist-z (sphere 1800) 1) 30) 100 0 0)",
        "(rotate-x (twist-z (rotate-x (box 200 200 4000) 30) 1) 30)",
        "(warp (twist-z (rotate-x (box 200 200 4000) 30) 1) y z x)",
        // One twist inside another.
        "(twist-z (move (twist-z (move (box 20 20 40) 300 0 0) 1) 600 0 0) 2)",
        // A helical gear with no cylinder written round it (catalog/parts/gear-metric's finding).
        "(max (twist-z (involute-gear-2d 20 2 20 .06) 1) (slab-z 0 25))",
    ] {
        bounded(src, None);
    }
    // The correction reads both world and turned coordinates. Its maximum
    // is 50/4 where the fields tie, including both ends of the common axis.
    bounded("(smooth-union (twist-z (box 200 200 400) 2) (move (sphere 200) 300 0 0) 50)", None);
    let (lo, hi) = bounded("(smooth-union (twist-z (box 200 200 400) 2) (sphere 200) 50)", None);
    assert!(lo[2] <= -212.5 && hi[2] >= 212.5, "{lo:?} {hi:?}");
    // Zero on every distant probe, but faster than the sphere along (1, 2, 0).
    let unbounded = "(- (min (twist-z (box 200 200 400) 2) (sphere 200)) (max 0 (- (* 4 (abs x)) (* 10 (abs (- y (* 2 x)))))))";
    assert_eq!(extent(unbounded, None), Unbounded);
    // About x, y and z themselves the box is the cylinder's own.
    for (src, half) in [
        ("(twist-z (sphere 1800) 1)", [1800.0; 3]),
        ("(twist-z (sphere 1.8e7) 0.001)", [1.8e7; 3]),
        ("(warp (twist-z (sphere 1800) 1) y z x)", [1800.0; 3]),
        ("(twist-z (twist-z (twist-z (sphere 1800) 1) 2) -5)", [1800.0; 3]),
        ("(twist-z (move (box 20 20 40) 495 0 0) 1)", [505f64.hypot(10.0), 505f64.hypot(10.0), 20.0]),
    ] {
        let (lo, hi) = bounded(src, None);
        assert!((0..3).all(|k| (hi[k] - half[k]).abs() < 1e-6 * half[k] && (lo[k] + half[k]).abs() < 1e-6 * half[k]), "{src}: {lo:?} {hi:?}");
    }
    // An angle that overflows where the part is solid reads sin and cos as 0: the part's axis fills the plane.
    let warp = |angle: &str| format!("(let ((a (deg->rad {angle}))) (warp (box 20 20 40) (+ (* (cos a) x) (* (sin a) y)) (- (* (cos a) y) (* (sin a) x)) z))");
    for (src, at) in [
        ("(twist-z (box 20 20 40) 1e308)".to_string(), [1000.0, 0.0, 10.0]),
        ("(twist-z (sphere 300) 1e306)".into(), [1000.0, 0.0, -191.0]),
        ("(move (twist-z (sphere 300) 1e308) 100 0 0)".into(), [1000.0, 0.0, 10.0]),
        ("(move (twist-z (sphere 300) -1e308) 100 0 0)".into(), [1000.0, 0.0, 10.0]),
        ("(move (twist-z (sphere 300) 1e306) 100 0 0)".into(), [1000.0, 0.0, 191.0]),
        ("(twist-z (sphere 1800) 1e305)".into(), [9e5, -4e6, 1799.0]),
        (warp("(+ (* 1e307 z) (* 1e307 z))"), [1000.0, 0.0, 10.0]),
        (warp("(- (* 1e307 z) (* -1e307 z))"), [1000.0, 0.0, 10.0]),
        (warp("(square (* 1e154 z))"), [1000.0, 0.0, 10.0]),
        (warp("(* 1e305 x z)"), [4000.0, 0.0, 10.0]),
    ] {
        let (tape, ctx) = part(&src);
        let solid = eval_point(&tape, &ctx, at);
        assert!(solid < 0.0, "{src}: {solid}");
        assert_eq!(extent(&src, None), Unbounded, "{src}");
    }
    // The untwisted shape has no end, the warp is no rotation, or the angle is infinite or undefined somewhere solid.
    for src in [
        "(twist-z (rect-2d 20 20) 2)",
        "(twist-z (slab-z -10 10) 1)",
        "(twist-z (- x 5) 1)",
        "(twist-z (max (- x 5) (- (abs (- y 30)) 10) (slab-z -10 10)) 1)",
        "(twist-z (- (len2 x y) (+ 10 (abs z))) 1)",
        "(let ((a (deg->rad (* 2 z)))) (warp (box 20 20 50) (+ (* (cos a) x) (* (sin a) y)) (+ (* (cos a) y) (* (sin a) x)) z))",
        "(let ((a (deg->rad (* 2 z)))) (warp (box 20 20 50) (+ (* (cos a) x) (* (sin a) y)) (- (* (cos a) y) (* (sin a) (* 2 x))) z))",
        "(twist-z (box 20 20 40) (select z (ln 0) 2))",
        "(move (twist-z (sphere 300) (/ 1 z)) 100 0 0)",
    ] {
        assert_eq!(extent(src, None), Unbounded, "{src}");
    }
    // Over a span of time the box holds every moment's part.
    for moving in [
        "(twist-z (move (box 20 20 40) (* 900 (/ t 1s)) 0 0) 2)",
        "(move (twist-z (sphere 300) (+ 1 (* 2 (/ t 1s)))) (* 150 (/ t 1s)) 0 0)",
        "(move (twist-z (sphere 300) 1) (* 250 (/ t 1s)) 0 0)",
    ] {
        bounded(moving, None);
        bounded(moving, Some((0.0, 1.0)));
    }
    let (lo, hi) = bounded("(twist-z (move (box 20 20 40) (* 900 (/ t 1s)) 0 0) 2)", Some((0.0, 1.0)));
    assert!(lo[0] <= -910.0 && hi[0] >= 910.0, "{lo:?} {hi:?}");
    let overflowing = "(twist-z (box 20 20 40) (* 1e308 (/ t 1s)))";
    assert!(matches!(extent(overflowing, None), Bounded(..)));
    assert_eq!(extent(overflowing, Some((0.0, 1.0))), Unbounded);
}

#[test]
fn extents_find_material_anywhere_and_say_when_they_cannot() {
    let window = ink::lang::DEFAULT_DOMAIN;
    let extent = |src: &str| {
        let mut d = doc(&format!("(body b (shape {src}))\n(assembly q (instance i b (at (rot-z 17) (rot-y (* 30 (+ 1 (/ t 1s)))))))"));
        let ctx = d.ctx(&[], 0.0).unwrap();
        let i = d.items("q").unwrap().remove(0);
        let f = d.placed_field(&i);
        query::extent(&Arc::new(Tape::new(&d.g, f)), &ctx, window)
    };
    let bounded = |src: &str| matches!(extent(src), query::Extent::Bounded(..));
    match extent("(move (sphere 1) 20000000 0 0)") {
        query::Extent::Bounded(lo, hi) => assert!(lo[0] < 2e7 && hi[0] > 2e7, "{lo:?} {hi:?}"),
        e => panic!("{e:?}"),
    }
    for src in [
        "(rotate-z (rotate-y (rotate-x (box 10 20 30) 30) 40) 50)",
        "(rotate-x (cylinder-z 30 20) -90)",
        "(- (segment-distance-at here (vec 0 0 7.5) (vec 0 10 7.5)) 2.3)",
        "(blend (sphere 5) (box 8 8 8) 0.3)",
        "(smooth-union (sphere 5) (move (box 8 8 8) 6 0 0) 2)",
        "(max (twist-z (box 8 8 24) 3) (cylinder-z 7 26))",
        "(twist-z (box 8 8 24) 3)",
        "(max x (sphere 1e5))",
        "(max (rotate-x (max (- (abs y) (+ 4 (* 0.44 z))) (slab-z -2.5 0)) 180) (- (abs (- x 3)) 7.5))",
        "(repeat-polar (rotate-x (move (box 6 2 1) 20 0 0) 30) 10)",
        "(repeat-polar (move (rotate-y (repeat-polar (move (rotate-x (box 2 1 1) 20) 4 0 0) 6) 15) 18 0 0) 8)",
    ] {
        assert!(bounded(src), "{src}: {:?}", extent(src));
    }
    for src in ["x", "(gyroid 10)"] {
        assert_eq!(extent(src), query::Extent::Unbounded, "{src}");
    }
    let d = doc("(def u (min (max (slab-z 1 2) (- 1 y) (- y 2) (- (abs (* z x)) 5)) (move (rotate-z (rotate-y (rotate-x (box 10 20 30) 30) 40) 50) 40 0 0)))");
    let Some(ink::lang::Value::Field(u, _)) = d.def("u") else { panic!() };
    let ctx = d.ctx(&[], 0.0).unwrap();
    match query::extent(&Arc::new(Tape::new(&d.g, *u)), &ctx, window) {
        query::Extent::Bounded(lo, hi) => assert!(lo[0] <= -5.0 && hi[0] >= 5.0, "{lo:?} {hi:?}"),
        e => panic!("{e:?}"),
    }
    let d = doc("(fn dup (f i) (min f (tag alias f)))\n(def u (fold dup (sphere 1) (range 40)))");
    let Some(ink::lang::Value::Field(u, _)) = d.def("u") else { panic!() };
    let ctx = d.ctx(&[], 0.0).unwrap();
    assert!(matches!(query::extent(&Arc::new(Tape::new(&d.g, *u)), &ctx, window), query::Extent::Bounded(..)));
    let d = doc("(def ball (move (sphere 1e-8) 5e-7 0 0))");
    let Some(ink::lang::Value::Field(ball, _)) = d.def("ball") else { panic!() };
    let ctx = d.ctx(&[], 0.0).unwrap();
    for window in [([-1e-9; 3], [1e-9; 3]), ([-1e-9, -1.0, -1.0], [1e-9, 1.0, 1.0])] {
        match query::extent(&Arc::new(Tape::new(&d.g, *ball)), &ctx, window) {
            query::Extent::Bounded(lo, hi) => assert!(lo[0] <= 4.9e-7 && hi[0] >= 5.1e-7, "{lo:?} {hi:?}"),
            e => panic!("{window:?}: {e:?}"),
        }
    }
}

#[test]
fn an_intersections_extent_is_its_cheapest_decided_members() {
    let window = ink::lang::DEFAULT_DOMAIN;
    let row: Vec<String> = (0..24).map(|k| format!("(move (sphere 1) {} 0 0)", 10 * k)).collect();
    for r in 1..=8 {
        let d = doc(&format!("(def f (max (min {}) (+ (sphere 1) {r}) x))", row.join(" ")));
        let Some(ink::lang::Value::Field(f, _)) = d.def("f") else { panic!() };
        let ctx = d.ctx(&[], 0.0).unwrap();
        assert_eq!(query::extent(&Arc::new(Tape::new(&d.g, *f)), &ctx, window), query::Extent::Empty, "ball grown {r}");
    }
}
