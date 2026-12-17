use super::*;

#[test]
fn a_views_answers_are_kept_by_the_scope_they_were_found_over() {
    let width = |v: &mut ink::view::ModelView, f: u32| v.bounds(f).unwrap().1[0];
    let (mut v, f) = view_of("(param p 1) (def delta (- (+ p 10000000000000000) 10000000000000000)) (def f (box (+ 2 (* 20 delta)) 2 2))");
    let point = width(&mut v, f);
    let ranged = v.at_point(Ctx { p_spans: ParamSpans::new([(0, (1.0, 1.0))]), ..v.ctx.clone() }, |v| width(v, f));
    assert!(point < 1.2 && ranged >= 11.0 && width(&mut v, f) == point, "{point} {ranged}");
    let (mut v, f) = view_of("(param p 2) (def f (box p 2 2))");
    v.set_param_spans(&[(0, (2.0, 22.0))]).unwrap();
    let mass = |v: &mut ink::view::ModelView| v.moments(f, None, Some(0.5)).unwrap().sums[0];
    let short = mass(&mut v);
    let long = v.at_point(Ctx { params: vec![22.0], ..v.ctx.clone() }, |v| mass(v));
    assert!((short / 8.0 - 1.0).abs() < 0.05 && (long / 88.0 - 1.0).abs() < 0.05 && mass(&mut v) == short, "{short} {long}");
    let (mut v, f) = view_of("(param p 0) (def f (box 2 2 2)) (def rho (+ 1 (* 9 p)))");
    let rho = match v.doc.def("rho").unwrap() {
        ink::lang::Value::Field(f, _) => *f,
        _ => panic!("rho is a field"),
    };
    let weigh = |v: &mut ink::view::ModelView| v.moments(f, Some(rho), Some(0.5)).unwrap().sums[0];
    let light = weigh(&mut v);
    let heavy = v.at_point(Ctx::new(0.0, vec![1.0]), |v| weigh(v));
    assert!((heavy / light - 10.0).abs() < 0.001 && weigh(&mut v) == light, "{light} {heavy}");
}

#[test]
fn a_value_is_taken_in_floats_by_the_params_it_reads_alone() {
    let mut src = "(param p 1) ".to_string();
    for k in 1..=64 {
        src += &format!("(param q{k} 0) ");
    }
    src += "(def delta (- (+ p 10000000000000000) 10000000000000000)) (def f (box (+ 2 (* 20 delta)) 2 2))";
    let width = |ranged: Option<u32>| {
        let (mut v, f) = view_of(&src);
        let spans = ParamSpans::new(ranged.map(|k| (k, (v.ctx.params[k as usize], v.ctx.params[k as usize]))));
        v.at_point(Ctx { p_spans: spans, ..v.ctx.clone() }, |v| v.bounds(f).unwrap().1[0])
    };
    let (none, other, own) = (width(None), width(Some(64)), width(Some(0)));
    assert!(none < 1.2 && other == none && own >= 11.0, "{none} {other} {own}");
}

#[test]
fn checks_report_what_fails_where_it_is_built() {
    let failures = |d: ink::lang::Doc| {
        let v = default_view(d);
        v.doc.check_failures(&v.ctx, v.accuracy(), &[])
    };
    let w = failures(doc("(fn plate (h) (check (value h >= 2) (box 10 10 h))) (param th 1) (body p (shape (plate th))) (body q (shape (move (plate th) 20 0 0)))"));
    assert!(w.len() == 1 && w[0].contains("check (value h >= 2) fails: 1 >= 2 is false") && w[0].contains("plate (test:"), "{w:?}");
    let w = failures(doc("(param h 1) (body p (shape (check (value h > 2) (check (value h >= 2) (box 10 10 h)))))"));
    assert!(w.len() == 2 && w.iter().any(|w| w.contains("h > 2")) && w.iter().any(|w| w.contains("h >= 2")), "{w:?}");
    let dir = crate::common::Scratch::new("check");
    std::fs::write(dir.join("lib.ink"), "(import \"std\") (param r 0.5) (def ball (check (value r <= 1) (sphere r))) (body b (shape (move ball 5 0 0)))").unwrap();
    std::fs::write(dir.join("main.ink"), "(import \"lib.ink\" as L) (body mine (shape (move L.ball 3 0 0)))").unwrap();
    let load = |f: &str, r: f64| {
        let params = [(if f == "lib.ink" { "r" } else { "L.r" }.to_string(), r.into())];
        let d = ink::load_str_with(&std::fs::read_to_string(dir.join(f)).unwrap(), f, &dir, &params).unwrap();
        let ctx = d.ctx(&params, 0.0).unwrap();
        let v = ink::view::ModelView::new(d, ctx);
        v.doc.check_failures(&v.ctx, v.accuracy(), &[])
    };
    assert_eq!(load("main.ink", 0.5), Vec::<String>::new());
    let w = load("main.ink", 2.0);
    assert!(w.len() == 1 && w[0].contains("lib.ink:1 (def ball") && w[0].contains("L.r = 2"), "{w:?}");
    assert_eq!(load("lib.ink", 2.0).len(), 1);
}

#[test]
fn built_in_functions_are_values() {
    let v = |src: &str, p: [f64; 3]| {
        let (d, t) = tape_of(src);
        eval_point(&t, &Ctx::new(0.0, d.params.iter().map(|p| p.default).collect()), p)
    };
    let squares = "(vec (vec (vec -1 -1) (vec 1 -1) (vec 1 1) (vec -1 1)) (vec (vec 4 -1) (vec 6 -1) (vec 6 1) (vec 4 1)))";
    assert_eq!(v(&format!("(reduce min (map polygon {squares}))"), [5.0, 0.0, 0.0]), -1.0);
    assert_eq!(v(&format!("(apply min (map polygon {squares}))"), [0.0, 0.0, 0.0]), -1.0);
    assert_eq!(v("(apply + (map len (vec (vec 1 2) (vec 3))))", [0.0; 3]), 3.0);
    assert_eq!(v("(fold (lambda (a f) (+ a (f 4))) 0 (vec square (lambda (u) (nth (vec 7 u) 1))))", [0.0; 3]), 20.0);
    let e = ink::load_str("(import \"std\") (def v (map if (vec 1) (vec 2) (vec 3)))", "test", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("'if' is a form, not a function") && e.hint.as_deref().unwrap_or("").contains("(lambda"), "{e:?}");
}

#[test]
fn intervals_are_sound_and_simplification_is_exact() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut rng = Lcg(7);
    for src in ZOO {
        let (_d, tape) = tape_of(src);
        for _ in 0..300 {
            let c = [rng.range(-20.0, 20.0), rng.range(-20.0, 20.0), rng.range(-20.0, 20.0)];
            let s = rng.range(0.01, 8.0);
            let b = [I::new(c[0] - s, c[0] + s), I::new(c[1] - s, c[1] + s), I::new(c[2] - s, c[2] + s)];
            let mut ch = vec![0u8; tape.len()];
            let r = eval_interval(&tape, &ctx, b, Some(&mut ch));
            let simple = tape.simplify(&ch);
            let pts: Vec<[f64; 3]> = (0..64).map(|_| [rng.range(b[0].lo, b[0].hi), rng.range(b[1].lo, b[1].hi), rng.range(b[2].lo, b[2].hi)]).collect();
            let (mut full, mut simp) = (Vec::new(), Vec::new());
            eval_points(&tape, &ctx, &pts, &mut full);
            eval_points(&simple, &ctx, &pts, &mut simp);
            for ((p, f), g) in pts.iter().zip(&full).zip(&simp) {
                if f.is_nan() {
                    continue;
                }
                let tol = 1e-9 * (1.0 + f.abs());
                assert!(r.lo - tol <= *f && *f <= r.hi + tol, "{src}: f({p:?}) = {f} outside [{}, {}]", r.lo, r.hi);
                assert!(f == g || (f - g).abs() <= tol, "{src}: simplified tape differs at {p:?}: {f} vs {g}");
            }
        }
    }
}

#[test]
fn a_promised_field_is_bounded_from_its_centre() {
    let m = "(- (+ z 0.5) z)";
    let (_d, tape) = tape_of(&format!("(move (rotate-z (lipschitz 1 (* (- x 3) (/ {m} (sqrt (square {m}))))) 30) 1 2 0)"));
    let ctx = Ctx::new(0.0, vec![]);
    let mut rng = Lcg(11);
    for _ in 0..300 {
        let c = [rng.range(-20.0, 20.0), rng.range(-20.0, 20.0), rng.range(-20.0, 20.0)];
        let s = rng.range(0.01, 8.0);
        let b = c.map(|c| I::new(c - s, c + s));
        let r = eval_interval(&tape, &ctx, b, None);
        assert!(r.hi - r.lo <= 5.0 * s, "[{}, {}] over a box {s} across from {c:?}", r.lo, r.hi);
        for _ in 0..16 {
            let p = [rng.range(b[0].lo, b[0].hi), rng.range(b[1].lo, b[1].hi), rng.range(b[2].lo, b[2].hi)];
            let f = eval_point(&tape, &ctx, p);
            assert!(r.contains(f), "f({p:?}) = {f} outside [{}, {}]", r.lo, r.hi);
        }
    }
}

#[test]
fn a_promise_whose_constants_are_not_real_bounds_nothing() {
    use ink::graph::{BinOp, Graph, Var};
    let fields = |g: &mut Graph| {
        let (x, p) = (g.var(Var::X), g.var(Var::Param(0)));
        let q = g.bin(BinOp::Div, p, p);
        let small = g.constant(0.001);
        let k = g.add(small, q);
        let half = g.constant(0.5);
        let f = g.mul(half, x);
        let in_k = g.lipschitz(f, k);
        let f = g.bin(BinOp::Div, x, k);
        let one = g.constant(1.0);
        let in_f = g.lipschitz(f, one);
        [in_k, in_f]
    };
    let mut g = Graph::default();
    let ctx = Ctx::new(0.0, vec![0.0]);
    let b = [I::new(-1.0, 1.0), I::point(0.0), I::point(0.0)];
    for f in fields(&mut g) {
        let t = Tape::new(&g, f);
        let (v, at) = (eval_interval(&t, &ctx, b, None), eval_point(&t, &ctx, [1.0, 0.0, 0.0]));
        assert!(v.contains(at), "[{}, {}] excludes f(1, 0, 0) = {at}", v.lo, v.hi);
    }
}

#[test]
fn every_undefined_case_voids_a_promise() {
    use ink::graph::{BinOp, Graph, UnOp, Var, undefined_bin, undefined_un};
    assert!(UnOp::ALL.iter().enumerate().all(|(i, op)| op.index() == i));
    assert!(BinOp::ALL.iter().enumerate().all(|(i, op)| op.index() == i));
    let inf = f64::INFINITY;
    let un = |op: UnOp| match op {
        UnOp::Ln => Some(-1.0),
        UnOp::Sin | UnOp::Cos | UnOp::Tan => Some(inf),
        UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Floor | UnOp::Rad | UnOp::Deg => None,
    };
    let bin = |op: BinOp| match op {
        BinOp::Div => Some([1.0, 0.0]),
        BinOp::Add => Some([inf, -inf]),
        BinOp::Sub => Some([inf, inf]),
        BinOp::Mul => Some([0.0, inf]),
        BinOp::Pow => Some([-1.0, 0.5]),
        BinOp::Min | BinOp::Max | BinOp::Atan2 | BinOp::Emax => None,
    };
    let cases = UnOp::ALL
        .iter()
        .filter_map(|&op| un(op).map(|a| (format!("{op:?}"), [a, 0.0], Some(op), None)))
        .chain(BinOp::ALL.iter().filter_map(|&op| bin(op).map(|ab| (format!("{op:?}"), ab, None, Some(op)))));
    for (name, [a, b], u, o) in cases {
        assert!(u.is_some_and(|op| undefined_un(op, a).is_some()) || o.is_some_and(|op| undefined_bin(op, a, b).is_some()), "{name}");
        let mut g = Graph::default();
        let (x, p, q) = (g.var(Var::X), g.var(Var::Param(0)), g.var(Var::Param(1)));
        let c = match (u, o) {
            (Some(op), _) => g.un(op, p),
            (_, Some(op)) => g.bin(op, p, q),
            _ => unreachable!(),
        };
        let small = g.constant(0.001);
        let k = g.add(small, c);
        let half = g.constant(0.5);
        let f = g.mul(half, x);
        let f = g.lipschitz(f, k);
        let t = Tape::new(&g, f);
        let ctx = Ctx::new(0.0, vec![a, b]);
        let v = eval_interval(&t, &ctx, [I::new(-1.0, 1.0), I::point(0.0), I::point(0.0)], None);
        let at = eval_point(&t, &ctx, [1.0, 0.0, 0.0]);
        assert!(v.contains(at), "{name}: [{}, {}] excludes f(1, 0, 0) = {at}", v.lo, v.hi);
    }
}

#[test]
fn a_promise_reads_the_branch_a_select_takes() {
    use ink::graph::{BinOp, Graph, UnOp, Var};
    let mut g = Graph::default();
    let (x, p) = (g.var(Var::X), g.var(Var::Param(0)));
    let minus = g.constant(-1.0);
    let s = g.select(p, x, minus);
    let q = g.un(UnOp::Ln, s);
    let small = g.constant(0.001);
    let d = g.add(small, q);
    let f = g.bin(BinOp::Div, x, d);
    let one = g.constant(1.0);
    let f = g.lipschitz(f, one);
    let t = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![1.0]);
    let b = [I::new(-1.0, 1.0), I::point(0.0), I::point(0.0)];
    let at = eval_point(&t, &ctx, [1.0, 0.0, 0.0]);
    let mut ranged = ctx.clone();
    ranged.p_spans = ParamSpans::new([(0, (1.0, 2.0))]);
    for (how, v) in
        [("plain", eval_interval(&t, &ctx, b, None)), ("ranged", eval_interval_scope(&t, &ranged, b, None)), ("linear", eval_interval_linear(&t, &ctx, &Region::Box(b), None))]
    {
        assert!(v.contains(at), "{how}: [{}, {}] excludes f(1, 0, 0) = {at}", v.lo, v.hi);
    }
}

#[test]
fn a_frames_value_is_0_wherever_it_is_bounded() {
    use ink::graph::{Graph, UnOp, Var};
    let mut g = Graph::default();
    let x = g.var(Var::X);
    let quarter = g.constant(0.25);
    let sx = g.un(UnOp::Sin, x);
    let f = g.mul(quarter, sx);
    let one = g.constant(1.0);
    let f = g.lipschitz(f, one);
    let d = g.derivative(f, Var::X);
    let t = Tape::new(&g, d);
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::new(-1.0, 1.0), I::point(0.0), I::point(0.0)];
    let fr = t.ssa.iter().position(|i| matches!(i.op, ink::tape::Op::Frame)).expect("a frame");
    let every = eval_interval_scope_every(&t, &ctx, &Inputs::default(), b, false);
    assert!(every.v[fr] == I::point(0.0), "the frame's slot holds [{}, {}]", every.v[fr].lo, every.v[fr].hi);
}

#[test]
fn a_promised_bound_reads_each_context() {
    use ink::graph::{BinOp, Graph, UnOp, Var};
    let mut g = Graph::default();
    let (x, z, p, time) = (g.var(Var::X), g.var(Var::Z), g.var(Var::Param(0)), g.var(Var::T));
    let half = g.constant(0.5);
    let zh = g.add(z, half);
    let gap = g.sub(zh, z);
    let sq = g.un(UnOp::Square, gap);
    let len = g.un(UnOp::Sqrt, sq);
    let unit = g.bin(BinOp::Div, gap, len);
    let off = g.add(p, time);
    let delta = g.sub(x, off);
    let f = g.mul(delta, unit);
    let one = g.constant(1.0);
    let f = g.lipschitz(f, one);
    let t = Tape::new(&g, f);
    let b = [I::new(-1.0, 1.0); 3];
    for k in 0..20 {
        let ctx = Ctx::new(k as f64, vec![2.0 * k as f64]);
        let v = eval_interval(&t, &ctx, b, None);
        for x in [-1.0, 0.0, 1.0] {
            let at = eval_point(&t, &ctx, [x, 0.0, 0.0]);
            assert!(v.contains(at), "at t = {k}: [{}, {}] excludes {at}", v.lo, v.hi);
        }
    }
    let mut ctx = Ctx::new(0.0, vec![0.0]);
    ctx.t_span = Some((-5.0, 7.0));
    ctx.p_spans = ParamSpans::new([(0, (-9.0, 11.0))]);
    let v = eval_interval(&t, &ctx, b, None);
    assert!(v.contains(-19.0) && v.contains(15.0), "over the spans: [{}, {}]", v.lo, v.hi);
}

#[test]
fn span_bounds_are_sound_and_first_order() {
    let mut fields: Vec<String> =
        ZOO.iter().map(|s| format!("(move (rotate-z (rotate-x {s} (* 50 (/ t 1s))) (* 90 (/ t 1s))) (* 3 (sin (* 4 (/ t 1s)))) 0 (* 2 (/ t 1s)))")).collect();
    fields.extend(
        [
            "(+ (sphere 5) (floor (* 7 (/ t 1s))))",
            "(select (- (/ t 1s) 0.37) (sphere 8) (move (box 6 6 6) 4 0 0))",
            "(/ (sphere 5) (- (/ t 1s) 0.5))",
            "(atan2 (- (/ t 1s) 0.5) (- (* 0.1 x) 1))",
            "(rotate-z (extrude-z (involute-gear-2d 18 1.5 20 0.05) -5 5) (* 20 (/ t 1s)))",
            "(* (sqrt (abs (- (/ t 1s) 0.5))) (sphere 4))",
            "(max (sphere 4) (- (* 3 (/ t 1s)) x) (abs (- y (* 10 (/ t 1s)))))",
            "(pow (- (/ t 1s) 0.3) (+ 2 (* 0.1 z)))",
            "(+ (tan (* 3 (/ t 1s))) (ln (abs (- (/ t 1s) 0.6))) (exp (/ t 1s)) (atan (* (/ t 1s) y)))",
            "(rotate-z (repeat-polar (move (box 4 2 2) 10 0 0) 12) (* 90 (/ t 1s)))",
            "(rotate-z (repeat-polar (move (repeat-polar (move (box 2 1 1) 4 0 0) 6) 9 0 0) 8) (* 45 (/ t 1s)))",
            "(rotate-z (extrude-z (gt-pulley-teeth-2d 20 2 0) -3 3) (* 360 (/ t 1s)))",
            "(move (repeat-x (sphere 2) 10) (* 13 (/ t 1s)) 0 0)",
            "(+ (atan2 (- y (* 3 (/ t 1s))) (- x 2)) (* 0.1 (floor (+ x (* 5 (/ t 1s))))))",
            "(max (move (cylinder-z 3 10) (* 9 (/ t 1s)) 0 0) (neg (move (cylinder-z 3.1 10) (* 9 (/ t 1s)) 0 0)))",
            "(min (rotate-z (move (sphere 2) 4 0 0) (* 200 (/ t 1s))) (neg (rotate-z (move (sphere 2.2) 4 0 0) (* 200 (/ t 1s)))))",
            "(- (* (- x (* 3 (/ t 1s))) (+ y (sin (* 5 (/ t 1s))))) (/ (+ z 1) (+ 3 (cos (* 2 (/ t 1s))))))",
            "(max (sqrt (+ (square (- x (* 4 (cos (* 6 (/ t 1s)))))) (square (- y (* 4 (sin (* 6 (/ t 1s)))))))) (- (abs z) (* (/ t 1s) (/ t 1s))))",
            "(emax (- x (* 2 (/ t 1s))) (- y (/ t 1s)) (- (* 0.5 z) (exp (* 0.3 (/ t 1s)))))",
        ]
        .map(String::from),
    );
    let mut rng = Lcg(23);
    for src in &fields {
        let (_d, tape) = tape_of(src);
        for _ in 0..150 {
            let c = [rng.range(-12.0, 12.0), rng.range(-12.0, 12.0), rng.range(-12.0, 12.0)];
            let s = rng.range(0.01, 4.0);
            let b = c.map(|v| I::new(v - s, v + s));
            let t0 = rng.range(-0.2, 1.0);
            let len = match rng.next() {
                x if x < 0.1 => 0.0,
                x if x < 0.3 => 1.0,
                _ => rng.range(1e-3, 0.3),
            };
            let span = (t0, t0 + len);
            let mid = 0.5 * (span.0 + span.1);
            let ctx = Ctx { t_span: Some(span), ..Ctx::new(if rng.next() < 0.2 { span.1 + 0.4 } else { mid }, vec![]) };
            let mut ch = vec![0u8; tape.len()];
            let r = eval_interval_scope(&tape, &ctx, b, Some(&mut ch));
            let (rt, rate) = eval_interval_rates(&tape, &ctx, b, &Inputs { t: true, params: Vec::new() });
            let lower = [centred_lower_max(&[(&tape, 0.0)], &ctx, b).unwrap_or(f64::NEG_INFINITY)];
            let mut last = [0.0; 3];
            let simple = tape.simplify(&ch);
            for k in 0..96 {
                let p = if k % 24 == 0 { b.map(|x| rng.range(x.lo, x.hi)) } else { [0.0; 3] };
                let p = if k % 24 == 0 {
                    last = p;
                    p
                } else {
                    last
                };
                let t = match k % 24 {
                    0 => span.0,
                    1 => span.1,
                    2 => mid,
                    j => span.0 + (span.1 - span.0) * (j - 2) as f64 / 21.0,
                };
                let at = Ctx::new(t, vec![]);
                let (f, g) = (eval_point(&tape, &at, p), eval_point(&simple, &at, p));
                if f.is_nan() {
                    continue;
                }
                let tol = 1e-9 * (1.0 + f.abs());
                assert!(r.lo - tol <= f && f <= r.hi + tol, "{src}: f({p:?}, t {t}) = {f} outside [{}, {}] over {span:?}", r.lo, r.hi);
                assert!(rt.lo - tol <= f && f <= rt.hi + tol, "{src}: f({p:?}, t {t}) = {f} outside first order [{}, {}] over {span:?}", rt.lo, rt.hi);
                assert!(lower.iter().all(|&lo| lo <= f + tol), "{src}: centred lower bounds {lower:?} above f({p:?}, t {t}) = {f} over {span:?}");
                assert!(f == g || (f - g).abs() <= tol, "{src}: simplified tape differs at {p:?}, t {t}: {f} vs {g}");
                let dt = eval_dual(&tape, &at, p)[4];
                let rtol = 1e-9 * (1.0 + dt.abs());
                assert!(!dt.is_finite() || rate[0].lo - rtol <= dt && dt <= rate[0].hi + rtol, "{src}: d/dt at {p:?}, t {t} = {dt} outside rates {:?} over {span:?}", rate[0]);
            }
        }
    }
    let (_d, tape) = tape_of("(rotate-z (cylinder-z 3.1 100) (* 360 (/ t 1s)))");
    let b = [I::new(3.0, 3.05), I::new(0.0, 0.05), I::new(0.0, 0.05)];
    let ctx = Ctx { t_span: Some((0.3, 0.31)), ..Ctx::new(0.305, vec![]) };
    let (r, plain) = (eval_interval_rates(&tape, &ctx, b, &Inputs { t: true, params: Vec::new() }).0, eval_interval(&tape, &ctx, b, None));
    // The plain and rates bounds both stay tight here because the cos/sin
    // squared sum folds to x² + y² on the tape; the rates bound still proves
    // the sign over the span.
    assert!(r.hi < 0.0 && r.hi - r.lo < 0.1, "[{}, {}], plain [{}, {}]", r.lo, r.hi, plain.lo, plain.hi);
}

#[test]
fn scope_bounds_are_sound_and_first_order_in_params() {
    let mut fields: Vec<String> = ZOO.iter().map(|s| format!("(move (rotate-z (rotate-x {s} (* 50 p)) (* 90 (+ q (/ t 1s)))) (* 3 (sin (* 4 p))) q (* 2 p q))")).collect();
    fields.extend(
        [
            "(+ (sphere 5) (floor (* 7 p)))",
            "(select (- p 0.37) (sphere 8) (move (box 6 6 6) 4 0 0))",
            "(move (box 2 2 2) (select (- p 0.37) 0 3) 0 0)",
            "(/ (sphere 5) (- p 0.5))",
            "(* (- p 0.5) (/ 1 (- p 0.5)))",
            "(atan2 (- p 0.5) (- (* 0.1 x) 1))",
            "(* (sqrt (abs (- p 0.5))) (sphere 4))",
            "(pow (- p 0.3) (+ 2 (* 0.1 z)))",
            "(+ (tan (* 3 p)) (ln (abs (- q 0.6))) (exp p) (atan (* p y)))",
            "(max (lipschitz 1 (- x (* 1000 p))) (move (box 1 1 1) 5.5 0 0))",
            "(max (move (box (+ 10 p) 10 10) (/ (+ 10 p) 2) 0 0) (move (box (+ 10 q) 10 10) (+ 10 p (/ (+ 10 q) 2)) 0 0))",
            "(max (cylinder-z (+ 4 p) 10) (neg (cylinder-z (+ 4.05 p) 12)))",
            "(max (move (sphere 3) (* 10 p) 0 0) (neg (move (sphere 3.5) (+ (* 10 p) (* 0.1 q)) 0 0)))",
            "(move (grid-bake (torus-z 8 2) (res 0.5)) (* 4 p) q 0)",
            "(rotate-z (repeat-polar (move (box 4 2 2) 10 0 0) 12) (* 90 (+ p q)))",
            "(rotate-z (repeat-polar (move (repeat-polar (move (box 2 1 1) 4 0 0) 6) 9 0 0) 8) (* 45 p))",
            "(rotate-z (extrude-z (gt-pulley-teeth-2d 20 2 0) -3 3) (* 360 p))",
            "(move (repeat-x (sphere 2) 10) (* 13 p) q 0)",
            "(repeat-polar (move (rotate-x (box 4 2 2) (* 40 p)) 10 (* 3 q) 0) 12)",
            "(- (sqrt (+ (square (- x (* 3 q) (/ t 1s))) (square y))) (* 2 p))",
            "(* (sqrt (abs (- q 0.5))) (+ (sphere 4) p))",
        ]
        .map(String::from),
    );
    let mut rng = Lcg(29);
    for src in &fields {
        let (d, tape) = field(&format!("(param p 0) (param q 0) (def f {src})"), "f");
        let (kp, kq) = (d.param_index("p").unwrap() as u32, d.param_index("q").unwrap() as u32);
        for _ in 0..150 {
            let c = [rng.range(-12.0, 12.0), rng.range(-12.0, 12.0), rng.range(-12.0, 12.0)];
            let s = rng.range(0.01, 4.0);
            let b = c.map(|v| I::new(v - s, v + s));
            let span = |rng: &mut Lcg| {
                let a = rng.range(-0.2, 1.0);
                let len = match rng.next() {
                    x if x < 0.1 => 0.0,
                    x if x < 0.3 => 1.0,
                    _ => rng.range(1e-3, 0.3),
                };
                (a, a + len)
            };
            let (sp, sq) = (span(&mut rng), span(&mut rng));
            let st = (rng.next() < 0.3).then(|| span(&mut rng));
            let mut params = vec![0.0; d.params.len()];
            params[kp as usize] = span_mid(sp);
            params[kq as usize] = span_mid(sq);
            let ctx = Ctx { t_span: st, p_spans: ParamSpans::new([(kp, sp), (kq, sq)]), ..Ctx::new(st.map_or(0.0, span_mid), params) };
            let mut ch = vec![0u8; tape.len()];
            let r = eval_interval_scope(&tape, &ctx, b, Some(&mut ch));
            let inputs = Inputs { t: st.is_some(), ..Inputs::of([&tape], &ctx) };
            let (rt, rates) = eval_interval_rates(&tape, &ctx, b, &inputs);
            let lower = [centred_lower_max(&[(&tape, 0.0)], &ctx, b).unwrap_or(f64::NEG_INFINITY)];
            let simple = tape.simplify(&ch);
            let at_end = |rng: &mut Lcg, s: (f64, f64), k: usize| match k % 4 {
                0 => s.0,
                1 => s.1,
                2 => span_mid(s),
                _ => rng.range(s.0, s.1),
            };
            for k in 0..96 {
                let pt = b.map(|x| rng.range(x.lo, x.hi));
                let t = st.map_or(0.0, |s| at_end(&mut rng, s, k / 4));
                let mut vals = ctx.params.clone();
                vals[kp as usize] = at_end(&mut rng, sp, k);
                vals[kq as usize] = at_end(&mut rng, sq, k / 2);
                let at = Ctx::new(t, vals);
                let (v, g) = (eval_point(&tape, &at, pt), eval_point(&simple, &at, pt));
                if v.is_nan() {
                    continue;
                }
                let tol = 1e-9 * (1.0 + v.abs());
                assert!(r.lo - tol <= v && v <= r.hi + tol, "{src}: f({pt:?}, {:?}, t {t}) = {v} outside [{}, {}] over {sp:?} {sq:?} {st:?}", at.params, r.lo, r.hi);
                assert!(
                    rt.lo - tol <= v && v <= rt.hi + tol,
                    "{src}: f({pt:?}, {:?}, t {t}) = {v} outside first order in t [{}, {}] over {sp:?} {sq:?} {st:?}",
                    at.params,
                    rt.lo,
                    rt.hi
                );
                assert!(lower.iter().all(|&lo| lo <= v + tol), "{src}: centred lower bounds {lower:?} above f({pt:?}, {:?}) = {v} over {sp:?} {sq:?} {st:?}", at.params);
                assert!(v == g || (v - g).abs() <= tol, "{src}: simplified tape differs at {pt:?}, {:?}: {v} vs {g}", at.params);
                let dual = eval_dual(&tape, &at, pt);
                let along = inputs.t.then_some(4).into_iter().chain(inputs.params.iter().map(|&k| 5 + k as usize));
                for (j, x) in along.enumerate() {
                    let (dx, rtol) = (dual[x], 1e-9 * (1.0 + dual[x].abs()));
                    assert!(
                        !dx.is_finite() || rates[j].lo - rtol <= dx && dx <= rates[j].hi + rtol,
                        "{src}: rate {j} at {pt:?}, {:?}, t {t} = {dx} outside {:?}",
                        at.params,
                        rates[j]
                    );
                }
            }
        }
    }
}

#[test]
fn a_rate_along_an_input_nothing_moves_along_is_zero_beside_an_unbounded_one() {
    let (d, tape) = field("(param p 8) (param q 0) (def f (- (sqrt (+ (square (- (* (cos q) y) (* (sin q) z))) (square (+ (* (sin q) y) (* (cos q) z))))) (/ p 2)))", "f");
    let (kp, kq) = (d.param_index("p").unwrap() as u32, d.param_index("q").unwrap() as u32);
    let mut params = vec![0.0; d.params.len()];
    params[kp as usize] = 8.018;
    let ctx = Ctx { p_spans: ParamSpans::new([(kp, (8.0, 8.036)), (kq, (0.0, 1.0))]), ..Ctx::new(0.0, params) };
    let b = [I::new(-1.0, 1.0); 3];
    let (_, d) = eval_interval_rates(&tape, &ctx, b, &Inputs { t: false, params: vec![kp, kq] });
    assert!(d[0].contains(-0.5) && d[0].hi - d[0].lo < 1e-12, "along p: {d:?}");
    assert!(!(d[1].lo.is_finite() && d[1].hi.is_finite()), "along q: {d:?}");
}

#[test]
fn inputs_past_the_first_eight_stay_ranged() {
    let names: Vec<String> = (0..10).map(|k| format!("p{k}")).collect();
    let params: String = names.iter().map(|n| format!("(param {n} 0)")).collect();
    let sum = format!("(+ (/ t 1s) {})", names.join(" "));
    for src in [sum.clone(), format!("(max (+ x {sum}) (- 1 x))")] {
        let (d, tape) = field(&format!("{params} (def f {src})"), "f");
        let ks: Vec<usize> = names.iter().map(|n| d.param_index(n).unwrap()).collect();
        let ctx = Ctx { t_span: Some((-1.0, 1.0)), p_spans: ParamSpans::new(ks.iter().map(|&k| (k as u32, (-1.0, 1.0)))), ..Ctx::new(0.0, vec![0.0; d.params.len()]) };
        assert_eq!(Inputs::of([&tape], &ctx).len(), MAX_INPUTS);
        let b = [I::new(-1.0, 1.0); 3];
        let r = eval_interval_scope(&tape, &ctx, b, None);
        let lower = centred_lower_max(&[(&tape, 0.0)], &ctx, b).unwrap();
        for bits in 0..1u32 << 11 {
            let end = |j: u32| if bits & (1 << j) == 0 { -1.0 } else { 1.0 };
            let mut vals = ctx.params.clone();
            for (j, &k) in ks.iter().enumerate() {
                vals[k] = end(j as u32 + 1);
            }
            let v = eval_point(&tape, &Ctx::new(end(0), vals.clone()), [0.25; 3]);
            assert!(r.lo <= v && v <= r.hi && lower <= v, "{src}: f at {vals:?}, t {} = {v}, bounds {r:?}, centred {lower}", end(0));
        }
    }
}

#[test]
fn faces_one_param_moves_together_are_bounded_tight() {
    let d = doc("(param a 10) (def blocks (max (move (box a 10 10) (/ a 2) 0 0) (move (box 10 10 10) (+ a 5) 0 0)))");
    let ink::lang::Value::Field(f, _) = d.def("blocks").unwrap().clone() else { panic!() };
    let tape = Tape::new(&d.g, f);
    let k = d.param_index("a").unwrap() as u32;
    let ctx = Ctx { p_spans: ParamSpans::new([(k, (9.9, 10.1))]), ..Ctx::new(0.0, vec![10.0]) };
    for x0 in [9.88, 9.95, 9.99, 10.05] {
        let b = [I::new(x0, x0 + 0.04), I::new(1.0, 1.04), I::new(-2.0, -1.96)];
        let plain = eval_interval(&tape, &ctx, b, None);
        let lo = centred_lower_max(&[(&tape, 0.0)], &ctx, b).unwrap();
        assert!(plain.lo < -0.01 && lo > -1e-12 && lo <= 0.0, "x {x0}: plain {plain:?}, centred {lo}");
    }
    let d = doc("(param a 10) (def block (move (box a 10 10) (/ a 2) 0 0))");
    let ink::lang::Value::Field(f, _) = d.def("block").unwrap().clone() else { panic!() };
    let tape = Tape::new(&d.g, f);
    let b = [I::new(-0.06, -0.02), I::new(1.0, 1.04), I::new(-2.0, -1.96)];
    let (plain, r) = (eval_interval(&tape, &ctx, b, None), eval_interval_scope(&tape, &ctx, b, None));
    assert!(plain.lo < 0.0 && (r.lo - 0.02).abs() < 1e-12 && (r.hi - 0.06).abs() < 1e-12, "plain {plain:?}, first order {r:?}");
}

#[test]
fn a_floor_forks_at_its_integers() {
    use ink::graph::{BinOp, Graph, UnOp, Var};
    let mut g = Graph::new();
    let (t, z) = (g.var(Var::T), g.var(Var::Z));
    let nt = g.un(UnOp::Neg, t);
    let zero = g.add(t, nt);
    let m = g.min(z, zero);
    let n = g.un(UnOp::Neg, m);
    let n2 = g.add(n, n);
    let f = g.un(UnOp::Floor, n2);
    let c = g.constant(-1.0);
    let out = g.bin(BinOp::Atan2, f, c);
    let tape = Tape::new(&g, out);
    let b = [I::new(0.85, 1.14), I::new(-0.76, -0.43), I::new(-0.71, 0.24)];
    let ctx = Ctx { t_span: Some((0.47, 0.63)), ..Ctx::new(0.55, vec![]) };
    let r = eval_interval_scope(&tape, &ctx, b, None);
    assert!(r.lo <= 3.0 * PI / 4.0 && PI <= r.hi, "{r:?}");
}

#[test]
fn a_grid_face_a_hair_inside_a_span_is_a_jump() {
    use ink::graph::{Graph, Node, Var};
    use ink::grid::GridData;
    let layer = [0.0f32, 0.0, 1.0];
    let data = GridData::new([-1.0, 0.0, 0.0], 1.0, [3, 2, 2], layer.repeat(4));
    let mut g = Graph::new();
    let (t, c) = (g.var(Var::T), g.constant(0.5));
    g.grids.push(Arc::new(data));
    g.nodes.push(Node::Grid(0, 1, [t, c, c]));
    let tape = Tape::new(&g, (g.nodes.len() - 1) as u32);
    let span = (-(2f64.powi(-54)), 0.25);
    let ctx = Ctx { t_span: Some(span), ..Ctx::new(0.125, vec![]) };
    let r = eval_interval_rates(&tape, &ctx, [I::point(0.0); 3], &Inputs { t: true, params: Vec::new() }).0;
    assert!(r.contains(0.0) && r.contains(1.0), "[{}, {}]", r.lo, r.hi);
}

#[test]
fn gradient_is_nonzero_on_box_faces() {
    let (_d, tape) = tape_of("(box 10 10 10)");
    let ctx = Ctx::new(0.0, vec![]);
    let g = eval_grads(&tape, &ctx, &[[5.0, 1.0, 2.0], [0.0, -5.0, 0.0]]);
    assert!(g[0][1] > 0.4 && g[1][2] < -0.4, "{g:?}");
}

#[test]
fn centred_lower_bounds_hold_on_tiny_boxes() {
    let ctx = Ctx::new(0.0, vec![]);
    let u = f64::EPSILON;
    let (o, w) = (I::point(0.0), I::new(-1e230, 3e230));
    let cases = [
        ("(lipschitz 1 (- (select (- x 1.0000000000000002) (- 1.0000000000000002 x) (- x 1.0000000000000002)) 5.551115123125783e-17))", [I::new(1.0, 1.0 + u), o, o], 1.0 + u),
        ("(lipschitz 1 (- (select x (neg x) x) 5e-201))", [I::new(-1e-200, 3e-200), o, o], 0.0),
        ("(warp (lipschitz 1e-200 (- (* 1e-200 (select x (neg x) x)) 2.5e-101)) (* 1e-130 x) (* 1e-130 y) (* 1e-130 z))", [w; 3], 0.0),
    ];
    for (src, b, at) in cases {
        let (_d, tape) = tape_of(src);
        let f = eval_point(&tape, &ctx, [at, 0.0, 0.0]);
        assert!(f < 0.0, "{src}: f = {f:e}");
        let lo = centred_lower_max(&[(&tape, 0.0)], &ctx, b).unwrap();
        assert!(lo <= f, "{src}: lower bound {lo:e} above f({at:e}) = {f:e}");
    }
}

#[test]
fn centred_lower_rounds_its_radius_up_below_the_normal_range() {
    use ink::centred::term_lower;
    use ink::interval::{G, NO_GRAM};
    let (k, u) = (2f64.powi(1023), f64::from_bits(1));
    let q = k * u;
    let d = [I::point(-0.625 * k), I::point(-0.625 * k), I::point(0.0)];
    let a = G { v: I::ENTIRE, d, l: k, s2: None, m: NO_GRAM };
    let ac = G { v: I::point(1.125 * q), ..a };
    let lo = term_lower(ac, a, [u, u, 0.0]);
    assert!(lo <= -0.125 * q, "lower bound {lo:e} above F(u, u, 0) = {:e}", -0.125 * q);
}
