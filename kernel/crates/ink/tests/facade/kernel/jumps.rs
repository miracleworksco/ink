use super::*;

#[test]
fn answers_outside_the_range_of_validity_are_unknown() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let ask = |src: &str| check_doc(src).asserts;
    let bead = |at: &str| format!("(def bead (max (- (abs (- (- x {at}) 1)) 0.75) (- (abs y) 2) (- (abs z) 2))) (require e (empty bead) (accuracy 0.1))");
    let outside = |src: &str, what: &str| {
        let a = ask(src);
        let c = &a[0].check;
        assert!(c.status == Status::Unknown && c.accuracy.is_none(), "{src}: {c:?}");
        assert!(matches!(&c.evidence, Evidence::Outside(why) if why.contains(what)), "{src}: {:?}", c.evidence);
    };
    outside(&bead("1e16"), "a coordinate 1.7");
    assert_eq!(ask(&bead("100"))[0].check.status, Status::Fails);
    outside("(require e (empty (move (sphere 1) 1e8 0 0)) (accuracy 0.01))", "finer than");
    outside("(require e (empty (sphere 1)) (accuracy 1e-7))", "finer than");
    assert_eq!(ask("(require e (empty (move (sphere 1) 1e6 0 0)) (accuracy 0.01))")[0].check.status, Status::Fails);
    outside("(require p (subset (probe 1e12 0 0) (move (sphere 1) 1e12 0 0)))", "a coordinate 1e12 mm");
    outside("(def tiny (max (- (abs x) 1e-200) (- (abs y) 1e-200) (- (abs z) 1e-200))) (def reach (profile-reach tiny)) (require r (value reach < 1e-200))", "1e-200");
    let strip = |p: &str, a: &str, b: &str, c: &str| {
        format!(
            "(param p {p}) (def a {a}) (def b {b}) (def c {c})
            (def u (* (* x (* (* p a) b)) c)) (def v (* (* (* y (* p b)) a) c))
            (def strip (- (sqrt (+ (square u) (square v))) 0.01))
            (body rotor (shape (max strip (cylinder-z 2 1)))) (body post (shape (sphere 0.006)))
            (t-span 0 1s)
            (assembly root (instance r rotor (at) (turn z (* 360deg/s t))) (instance p post (at (move 0 1.5 0))))
            (require no-collision (disjoint (shape-of root/r) (shape-of root/p)) (accuracy 0.001))"
        )
    };
    let in_motion = |src: &str| {
        let d = doc(src);
        let mut v = default_view(d);
        v.set_motion(Some((0.0, 1.0))).unwrap();
        run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts.remove(0).check
    };
    let c = in_motion(&strip("1e-200", "1e-200", "1e300", "1e100"));
    assert!(c.status == Status::Unknown && matches!(&c.evidence, Evidence::Outside(why) if why.contains("1e-200")), "{c:?}");
    assert_eq!(in_motion(&strip("1", "0", "1", "1")).status, Status::Fails);
}

#[test]
fn switches_at_one_moment_are_read_by_value() {
    use ink::graph::{BinOp, Graph, Var};
    let span = (0.5, 1.0);
    let ctx = Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![]) };
    let at = [I::point(0.0); 3];
    let mut g = Graph::new();
    let (t, one, zero) = (g.var(Var::T), g.constant(1.0), g.constant(0.0));
    let (k075, k15, k2) = (g.constant(0.75), g.constant(1.5), g.constant(2.0));
    let rising = g.bin(BinOp::Sub, t, k075);
    let two_t = g.bin(BinOp::Mul, k2, t);
    let falling = g.bin(BinOp::Sub, k15, two_t);
    let square = g.bin(BinOp::Mul, t, t);
    let half = g.constant(0.5);
    let curved = g.bin(BinOp::Sub, square, half);
    let before = g.select(rising, one, zero);
    let after = g.select(falling, one, zero);
    let both = g.bin(BinOp::Add, before, after);
    let tape = Tape::new(&g, both);
    let m = |t: &Tape| moment(t, &ctx, t.ssa.len() - 1, at);
    assert_eq!(m(&Tape::new(&g, rising)), Some(Moment { var: Var::T, at: 0.75, rising: true }));
    assert_eq!(m(&Tape::new(&g, falling)), Some(Moment { var: Var::T, at: 0.75, rising: false }));
    assert_eq!(m(&Tape::new(&g, curved)), None);
    let v = eval_interval_cases(&tape, &ctx, at);
    assert!(v.lo >= 0.0 && v.hi == 1.0, "{v:?}");
    let inputs = Inputs { t: true, params: Vec::new() };
    for (lift, joined) in [(0.75, true), (0.8, false)] {
        let k = g.constant(lift);
        let then = g.bin(BinOp::Add, t, k);
        let f = g.select(rising, two_t, then);
        let r = eval_interval_rates(&Tape::new(&g, f), &ctx, at, &inputs).1[0];
        assert_eq!(r.hi.is_finite(), joined, "lift {lift}: {r:?}");
        if joined {
            assert!(r.lo >= 1.0 && r.hi <= 2.0, "{r:?}");
        }
    }
}

#[test]
fn switches_on_a_ranged_param_are_read_by_value() {
    use ink::graph::{BinOp, Graph, Var};
    let ctx = Ctx { p_spans: ParamSpans::new([(0, (0.5, 1.0))]), ..Ctx::new(0.0, vec![0.75]) };
    let at = [I::point(0.0); 3];
    let mut g = Graph::new();
    let (p, one, zero) = (g.var(Var::Param(0)), g.constant(1.0), g.constant(0.0));
    let (k075, k15, k2) = (g.constant(0.75), g.constant(1.5), g.constant(2.0));
    let rising = g.bin(BinOp::Sub, p, k075);
    let two_p = g.bin(BinOp::Mul, k2, p);
    let falling = g.bin(BinOp::Sub, k15, two_p);
    let before = g.select(rising, one, zero);
    let after = g.select(falling, one, zero);
    let both = g.bin(BinOp::Add, before, after);
    let v = eval_interval_cases(&Tape::new(&g, both), &ctx, at);
    assert!(v.lo >= 0.0 && v.hi == 1.0, "{v:?}");
    let then = g.bin(BinOp::Add, p, k075);
    let f = g.select(rising, two_p, then);
    let r = eval_interval_rates(&Tape::new(&g, f), &ctx, at, &Inputs { t: false, params: vec![0] }).1[0];
    assert!(r.lo >= 1.0 && r.hi <= 2.0, "{r:?}");
}

#[test]
fn wraps_at_one_moment_jump_by_their_sides_difference() {
    let wraps = "(def w1 (mod (* 10 (/ t 1s)) (* 2 pi))) (def w2 (* 0.5 (mod (* 20 (/ t 1s)) (* 4 pi)))) \
                 (def w3 (* 2 (mod (* 5 (/ t 1s)) pi))) (def w4 (* 0.25 (mod (* 40 (/ t 1s)) (* 8 pi))))";
    let span = (0.62, 0.64);
    for (f, lo, hi) in [
        ("(* 0.25 (+ (cos w1) (cos w2) (cos w3) (cos w4)))", 1e-300, 1e-12),
        ("(* 0.25 (+ (sin w1) (sin w2) (sin w3) (sin w4)))", 1e-300, 1e-12),
        ("(* 0.25 (+ (cos (* 0.75 w1)) (cos (* 0.75 w2)) (cos (* 0.75 w3)) (cos (* 0.75 w4))))", 1.0, 2.0),
    ] {
        let (d, tape) = field(&format!("{wraps} (def f {f})"), "f");
        let ctx = Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![0.0; d.params.len()]) };
        let b = [I::point(0.0); 3];
        let (r, sides, jump) = eval_interval_rates_jump(&tape, &ctx, b, &Inputs { t: true, params: Vec::new() });
        let rate = ink::interval::mag(sides[0]);
        assert!(rate.is_finite() && lo <= jump && jump <= hi, "{f}: the sides' rate {:?}, jump {jump:e}, not in [{lo:e}, {hi:e}]", sides[0]);
        let at = |t: f64| eval_point(&tape, &Ctx::new(t, ctx.params.clone()), [0.0; 3]);
        let c = at(span_mid(span));
        for k in 0..=2000 {
            let t = span.0 + (span.1 - span.0) * k as f64 / 2000.0;
            let v = at(t);
            assert!(r.contains(v), "{f}: at t {t}, {v} outside {r:?}");
            let allow = rate * (t - span_mid(span)).abs() * (1.0 + 1e-9) + jump + 1e-12;
            assert!((v - c).abs() <= allow, "{f}: at t {t} moved {} from the centre, the sides' rate {rate} and jump {jump:e} allow {allow}", (v - c).abs());
        }
    }
}

#[test]
fn a_speed_keeps_its_drives_jump_across_a_fork() {
    let (d, tape) = field("(def f (diff (mod (* 360 (/ t 1s)) 360) t))", "f");
    for span in [(0.0, 1.5), (0.75, 1.5), (0.99, 1.01)] {
        let ctx = Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![0.0; d.params.len()]) };
        let (_, rates) = eval_interval_rates(&tape, &ctx, [I::ENTIRE; 3], &Inputs { t: true, params: Vec::new() });
        assert_eq!(rates, [I::ENTIRE], "over t in {span:?}");
    }
}

#[test]
fn a_turn_wrapped_at_a_whole_turn_does_not_jump() {
    use ink::graph::{BinOp, Graph, UnOp, Var};
    let span = (0.9, 1.1);
    for (trig, period, rad, exact) in
        [(UnOp::Sin, 360.0, true, true), (UnOp::Cos, 360.0, true, true), (UnOp::Sin, 720.0, true, true), (UnOp::Sin, 360.0, false, false), (UnOp::Cos, 180.0, true, false)]
    {
        let mut g = Graph::new();
        let (t, k360, p) = (g.var(Var::T), g.constant(360.0), g.constant(period));
        let deg = g.bin(BinOp::Mul, k360, t);
        let q = g.bin(BinOp::Div, deg, p);
        let n = g.un(UnOp::Floor, q);
        let whole = g.bin(BinOp::Mul, p, n);
        let wrapped = g.bin(BinOp::Sub, deg, whole);
        let r = if rad {
            g.un(UnOp::Rad, wrapped)
        } else {
            let k = g.constant(PI / 180.0);
            g.bin(BinOp::Mul, wrapped, k)
        };
        let f = g.un(trig, r);
        let tape = Tape::new(&g, f);
        let what = format!("{trig:?} of {} wrapped at {period}", if rad { "rad" } else { "times pi / 180" });
        let ctx = Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![]) };
        let inputs = Inputs { t: true, params: Vec::new() };
        let (_, rates, jump) = eval_interval_rates_jump(&tape, &ctx, [I::point(0.0); 3], &inputs);
        assert!(rates[0].lo.is_finite() && rates[0].hi.is_finite(), "{what}: {rates:?}");
        assert_eq!(jump == 0.0, exact, "{what}: jump {jump:e}");
        let continuous = eval_interval_rates(&tape, &ctx, [I::point(0.0); 3], &inputs).1[0];
        assert_eq!(continuous.hi.is_finite(), exact, "{what}: {continuous:?}");
    }
}

#[test]
fn whole_turns_are_counted_exactly() {
    use ink::graph::{BinOp, Graph, UnOp, Var};
    let span = (0.9, 1.1);
    let ctx = Ctx { t_span: Some(span), ..Ctx::new(1.0, vec![]) };
    let inputs = Inputs { t: true, params: Vec::new() };
    let jump = |g: &Graph, f| eval_interval_rates_jump(&Tape::new(g, f), &ctx, [I::point(0.0); 3], &inputs).2;
    for (step, jumps) in [(1e20, true), (360.0 * 9007199254740992.0, false), (360.0, false)] {
        let mut g = Graph::new();
        let (t, k) = (g.var(Var::T), g.constant(step));
        let n = g.un(UnOp::Floor, t);
        let deg = g.bin(BinOp::Mul, n, k);
        let rad = g.un(UnOp::Rad, deg);
        let f = g.un(UnOp::Sin, rad);
        let j = jump(&g, f);
        assert!(if jumps { j > 0.9 } else { j == 0.0 }, "{step} degrees a step: jump {j}");
    }
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let n = g.un(UnOp::Floor, t);
    let (big, one) = (g.constant(360.0 * 9007199254740992.0), g.constant(360.0));
    let (a, b) = (g.bin(BinOp::Mul, big, n), g.bin(BinOp::Mul, one, n));
    let (a, b) = (g.un(UnOp::Rad, a), g.un(UnOp::Rad, b));
    let sum = g.add(a, b);
    let back = g.sub(sum, a);
    let half = g.constant(0.5);
    let half = g.mul(back, half);
    let f = g.un(UnOp::Cos, half);
    let j = jump(&g, f);
    assert!(j >= 2.0, "half a turn a step: jump {j}");
}

#[test]
fn a_degree_conversions_derivative_keeps_pi_exact() {
    use ink::graph::{Graph, UnOp, Var};
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let rad = g.un(UnOp::Rad, t);
    let d = g.derivative(rad, Var::T);
    let r = eval_interval(&Tape::new(&g, d), &Ctx::new(0.5, vec![]), [I::point(0.0); 3], None);
    assert!(r.lo <= PI / 180.0 && r.hi > PI / 180.0, "{r:?}");
    let a = check_doc("(t-span 0 1s) (def r (diff (deg->rad (* 1e21 (/ t 1s))) t)) (require false-upper (value r <= 17453292519943294976))").asserts;
    assert!(!a[0].check.holds_guaranteed(), "{:?}", a[0].check);
}

#[test]
fn a_void_count_follows_a_slope_into_smaller_cells() {
    for (src, most) in
        [("(def f (subtract (box 20 20 20) (sphere 4)))", 450), ("(def f (subtract (box 20 20 20) (move (rotate-z (rotate-x (box 6 6 6) 30) 20) 0.3 0.2 0.1)))", 1500)]
    {
        let c = count_voids(src, 0.05);
        assert!(c.count() == Some(1) && c.cells <= most, "{src}: {c:?}");
    }
}

#[test]
fn jumps_are_forked_where_the_output_reads_them() {
    let screw = |i: usize| format!("(move (thread-iso 3 0.5) {} 0 0)", 5 * i);
    let screws: String = (0..10).map(|i| format!(" (max {} (- z 4))", screw(i))).collect();
    let nuts: String = (0..10).map(|i| format!(" (max (neg {}) (move (box 8 8 2) {} 0 -20))", screw(i), 5 * i)).collect();
    let (d, tape) = tape_of(&format!("(min{screws}{nuts})"));
    let ctx = d.ctx(&[], 0.0).unwrap();
    let forks = |b: [I; 3]| {
        let before = forked_count();
        let v = eval_interval(&tape, &ctx, b, None);
        let g = eval_interval_grad(&tape, &ctx, b);
        (forked_count() - before, v, g)
    };
    let far = [I::new(-30.0, -29.9), I::new(-0.01, 0.01), I::new(0.1, 0.12)];
    let (n, v, g) = forks(far);
    assert_eq!(n, 0, "{v:?} {g:?}");
    let near = [I::new(18.66, 18.68), I::new(-0.01, 0.01), I::new(0.1, 0.12)];
    let (n, v, g) = forks(near);
    assert!(n > 0 && n <= 4 && ink::interval::lipschitz(&g).is_finite(), "{n} {v:?} {g:?}");
}

#[test]
fn selects_on_one_condition_fork_once_together() {
    use ink::claims::{ClaimOptions, Status, moves, run_asserts};
    let dir = crate::common::Scratch::new("handed");
    for turns in [2, 4, 8, 16] {
        let v = crate::common::over_motion(&dir, &crate::common::handed(turns));
        let span = v.motion.expect("a motion");
        let claim = v.doc.asserts[0].claim.clone();
        let roots = v.doc.claim_roots(&claim);
        let before = forked_count();
        assert!(moves(&v, &roots, span) && forked_count() == before, "{turns} turns");
        let over = Ctx { t: span_mid(span), t_span: Some(span), ..v.ctx.clone() };
        for &f in &roots {
            let tape = Tape::new(&v.doc.g, f);
            let before = forked_count();
            eval_interval_scope(&tape, &over, [I::ENTIRE; 3], None);
            let n = forked_count() - before;
            assert!(n <= 3, "{turns} turns: {n} forks, {} jumps", tape.jumps.len());
            for (c, s) in [([10.0, 0.0, 0.0], (0.25, 0.35)), ([9.0, 1.0, 1.0], (0.55, 0.65)), ([5.0, 5.0, 0.0], (0.2, 0.7)), ([0.0, 10.0, 0.0], (0.5, 0.9))] {
                let b = c.map(|x: f64| I::new(x - 2.0, x + 2.0));
                let bound = eval_interval_scope(&tape, &Ctx { t: span_mid(s), t_span: Some(s), ..v.ctx.clone() }, b, None);
                for k in 0..5 * 5 * 5 * 11 {
                    let p = [k % 5, k / 5 % 5, k / 25 % 5].map(|j| j as f64 - 2.0);
                    let t = s.0 + (s.1 - s.0) * (k / 125) as f64 / 10.0;
                    let x = eval_point(&tape, &Ctx { t, ..v.ctx.clone() }, [c[0] + p[0], c[1] + p[1], c[2] + p[2]]);
                    assert!(bound.lo <= x && x <= bound.hi, "{turns} turns, t {t}: {x} outside {bound:?}");
                }
            }
        }
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let (status, n) = pool.install(|| {
            let mut v = crate::common::over_motion(&dir, &crate::common::handed(turns));
            let before = forked_count();
            let a = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
            (a.asserts[0].check.status, forked_count() - before)
        });
        // Handed from one frame to another it is in one place and then another: clear at each moment, and no more is said.
        assert!(status == Status::Unknown && n < 2_000, "{turns} turns: {status:?}, {n} forks");
    }
}

#[test]
fn a_select_riding_a_fork_it_reads_jumps_with_it() {
    use ink::graph::{Graph, Var};
    let mut g = Graph::new();
    let (t, y) = (g.var(Var::T), g.var(Var::Y));
    let (half, two) = (g.constant(0.5), g.constant(2.0));
    let c = g.sub(t, half);
    let inner = g.select(c, y, two);
    let s = g.select(c, inner, two);
    let ts = g.sub(t, s);
    let f = g.max(s, ts);
    let tape = Tape::new(&g, f);
    let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let at = |t: f64| eval_point(&tape, &Ctx::new(t, vec![]), [0.0, -1.0, 0.0]);
    assert_eq!((at(0.25), at(0.5)), (1.25, 2.0));
    let b = [I::point(0.0), I::point(-1.0), I::point(0.0)];
    let (_, rate) = eval_interval_rates(&tape, &ctx, b, &Inputs { t: true, params: Vec::new() });
    assert!(!ink::interval::mag(rate[0]).is_finite(), "{rate:?}");
}

#[test]
fn a_jump_read_again_the_same_way_joins_at_once() {
    let copy = |j: usize| format!("(move (thread-iso 3 0.5) {} 0 0)", 0.05 * j as f64);
    let twice: String = (0..10).map(|j| format!(" (max {c} (- z 4)) (max {c} (- -4 z))", c = copy(j))).collect();
    let once: String = (0..10).map(|j| format!(" (max {} (min (- z 4) (- -4 z)))", copy(j))).collect();
    let near = [I::new(-1.34, -1.32), I::new(-0.01, 0.01), I::new(0.1, 0.12)];
    let bound = |src: &str| {
        let (d, tape) = tape_of(src);
        let ctx = d.ctx(&[], 0.0).unwrap();
        (tape.forked_steps() as f64 / tape.len() as f64, eval_interval(&tape, &ctx, near, None))
    };
    let (runs, twice) = bound(&format!("(min{twice})"));
    let (_, once) = bound(&format!("(min{once})"));
    assert!(runs <= 4.0 && twice == once, "{runs} runs, {twice:?}; read once: {once:?}");
}

#[test]
fn a_jump_read_as_a_select_condition_joins_at_once() {
    let copy = |j: usize| format!("(move (thread-iso 3 0.5) {} 0 0)", 0.05 * j as f64);
    let each: String = (0..10).map(|j| format!(" (select {} 1 -1)", copy(j))).collect();
    let union: String = (0..10).map(|j| format!(" {}", copy(j))).collect();
    let near = [I::new(-1.34, -1.32), I::new(-0.01, 0.01), I::new(0.1, 0.12)];
    let bound = |src: &str| {
        let (d, tape) = tape_of(src);
        let ctx = d.ctx(&[], 0.0).unwrap();
        (tape.forked_steps() as f64 / tape.len() as f64, eval_interval(&tape, &ctx, near, None))
    };
    let (runs, each) = bound(&format!("(min{each})"));
    let (_, once) = bound(&format!("(select (max{union}) 1 -1)"));
    assert!(runs <= 2.0 && each == once, "{runs} runs, {each:?}; through one select: {once:?}");
}

#[test]
fn a_bridge_part_tape_keeps_jumps_bounded() {
    let d = doc("(def bridge (unbridged (subtract (move (box 16 12 8) 0 0 4) (move (box 8 20 5) 0 0 2.5) (move (thread-iso 3 0.5) 5 0 0)) 0 45 1 10 0.8))");
    let ink::lang::Value::Print(p) = d.def("bridge").unwrap() else { panic!() };
    let tape = Tape::new(&d.g, p.shape);
    assert!(!tape.jumps.is_empty() && tape.forked_steps() <= 4 * tape.len() as u64, "{} jumps, {} forked steps of {}", tape.jumps.len(), tape.forked_steps(), tape.len());
}
#[test]
fn a_family_draws_each_member_of_its_table() {
    let dir = crate::common::Scratch::new("family");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write("cube.ink", "(import \"std\")\n(members spec its-name)\n(def size (get spec \"size\"))\n(body part (shape (box size size size)) (attr spec spec))\n");
    let index = r#"{"cube": {"record": {"family": "cube", "size": 1}, "members": {"cube-S": {}}, "groups": [{"record": {"size": 3}, "members": {"608": {"name": "large"}}}]}}"#;
    write("families.json", index);
    let num = |d: &Doc, n: &str| match d.def(n) {
        Some(ink::lang::Value::Field(f, _)) => d.g.as_const(*f),
        _ => None,
    };
    let load = |name: &str| ink::load_file(&dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let (small, large) = (load("cube-S.ink"), load("608.ink"));
    assert_eq!((num(&small, "size"), num(&large, "size"), num(&load("cube.ink"), "size")), (Some(1.0), Some(3.0), Some(1.0)));
    assert_ne!(small.sources(), large.sources());
    let called = |d: &Doc| match d.def("its-name") {
        Some(ink::lang::Value::Str(s)) => s.to_string(),
        _ => String::new(),
    };
    assert_eq!([called(&small), called(&large), called(&load("cube.ink"))], ["cube-S", "608", "cube-S"]);
    write(
        "two.ink",
        "(import \"cube-S.ink\" as s)\n(import \"608.ink\" as l)\n(def l-size (get (read-json \"608.json\") \"size\"))\n\
         (assembly root (instance a s.part) (instance b l.part (at (move 5 0 0))))\n",
    );
    let two = load("two.ink");
    assert_eq!((num(&two, "s.size"), num(&two, "l.size"), num(&two, "l-size")), (Some(1.0), Some(3.0), Some(3.0)));
    let names = two.imported_files();
    assert!(names.iter().any(|f| f.ends_with("cube-S.ink")) && names.iter().any(|f| f.ends_with("608.ink")) && !names.iter().any(|f| f.ends_with("cube.ink")), "{names:?}");
    let err = |name: &str| ink::load_file(&dir.join(name)).err().unwrap_or_else(|| panic!("{name} loads"));
    write("typo.ink", "(import \"cube-M.ink\")\n");
    let e = err("typo.ink");
    assert!(e.message.contains("names no member cube-M") && e.hint.as_deref().is_some_and(|h| h.contains("cube-S.ink")), "{e:?}");
    write("families.json", &index.replace("}}]}}", "}},]}}"));
    assert!(err("cube-S.ink").message.contains("invalid JSON in"), "a broken index says so");
    write("families.json", &index.replace(r#""cube-S": {}"#, r#""cube-S": 3"#));
    assert!(err("608.ink").message.contains("a member's record is an object"), "a broken record says so");
    write("families.json", index);
    write("608.json", "{\"size\": 7}");
    assert!(err("608.ink").message.contains("remove the file or the member"), "a file of a member's name is an error");
    write("reads.ink", "(def l-size (get (read-json \"608.json\") \"size\"))\n");
    assert!(err("reads.ink").message.contains("remove the file or the member"), "read-json of a member's record too");
}

#[test]
fn a_moving_seam_jumps_only_where_its_copies_differ() {
    let cut = [I::new(-10.05, -9.95), I::new(-0.05, 0.05), I::new(-0.05, 0.05)];
    let edge = [I::new(9.61, 9.71), I::new(2.54, 2.64), I::new(-0.05, 0.05)];
    let cell = [I::new(4.9, 5.1), I::new(-0.1, 0.1), I::new(-0.1, 0.1)];
    let polar = |tile: &str| format!("(rotate-z (repeat-polar {tile} 12) (* 90 (/ t 1s)))");
    let folded = |tile: &str, a: &str| format!("(rotate-z (warp {tile} (* (len2 x y) (cos {a})) (* (len2 x y) (sin {a})) z) (* 90 (/ t 1s)))");
    let radians = "(- (mod (+ (atan2 y x) (/ pi 12)) (/ pi 6)) (/ pi 12))";
    let gear = "(rotate-z (extrude-z (involute-gear-2d 15 1.5 20 0) -5 5) (* 90 (/ t 1s)))";
    let near = |x: f64, y: f64| [I::new(x - 0.05, x + 0.05), I::new(y - 0.05, y + 0.05), I::new(-0.05, 0.05)];
    let kink = [I::new(-0.1, 0.3), I::new(0.9, 1.1), I::new(-0.1, 0.1)];
    let plate = |right: &str| format!("(rotate-z (select x (- y (* 0.5 x)) {right}) (* 90 (/ t 1s)))");
    let plate_box = [I::new(-0.1, 0.1), I::new(0.9, 1.1), I::new(-0.1, 0.1)];
    let ring_box = [I::new(4.9, 5.3), I::new(-0.1, 0.1), I::new(-0.1, 0.1)];
    let cases: Vec<(String, [I; 3], Option<f64>)> = vec![
        ("(move (repeat-x (box 4 4 4) 10) (* 10 (/ t 1s)) 0 0)".into(), cell, None),
        ("(move (repeat-x (sphere 2) 10) (* 10 (sin (* 3 (/ t 1s)))) 0 0)".into(), cell, None),
        ("(move (repeat-x (cylinder-z 2 4) 10) (* 50 (/ t 1s) (/ t 1s)) 0 0)".into(), cell, None),
        ("(rotate-z (move (repeat-x (box 4 4 4) 10) (* 10 (/ t 1s)) 0 0) 30)".into(), [I::new(4.2, 4.4), I::new(2.4, 2.6), I::new(-0.1, 0.1)], None),
        ("(move (repeat-x (repeat-y (sphere 2) 8) 10) (* 10 (/ t 1s)) (* 3 (/ t 1s)) 0)".into(), [I::new(4.9, 5.1), I::new(3.9, 4.1), I::new(-0.1, 0.1)], None),
        (polar("(move (box 4 2 2) 10 0 0)"), cut, None),
        (polar("(move (box 4 2 2) 10 0 0)"), edge, None),
        (polar("(move (rotate-y (box 4 2 2) 30) 10 0 0)"), edge, None),
        (polar("y"), cut, None),
        (polar("(move (rotate-z (box 4 2 2) 10) 10 0 0)"), cut, None),
        (folded("(move (box 4 2 2) 10 0 0)", radians), cut, None),
        (gear.into(), near(-12.0, 0.0), None),
        (gear.into(), near(12.0 * (PI / 15.0).cos(), 12.0 * (PI / 15.0).sin()), None),
        (gear.into(), near(12.7, 0.0), None),
        ("(move (repeat-x (move (box 4 4 4) 1 0 0) 10) (* 10 (/ t 1s)) 0 0)".into(), cell, Some(1.0)),
        ("(move (repeat-x (- x 1) 10) (* 10 (/ t 1s)) 0 0)".into(), cell, Some(5.0)),
        ("(move (+ (abs (- (mod x 10) 5)) (mod x 5)) (* 10 (/ t 1s)) 0 0)".into(), cell, Some(3.0)),
        (polar("(move (box 4 2 2) 10 0.5 0)"), edge, Some(0.5)),
        (polar("(move (rotate-z (box 4 2 2) 10) 10 0 0)"), edge, Some(0.05)),
        (polar("y"), edge, Some(1.0)),
        (polar("(move (rotate-x (box 4 2 2) 30) 10 0 0)"), [edge[0], edge[1], I::new(0.95, 1.05)], Some(0.05)),
        (folded("y", "(deg->rad (- (mod (+ (rad->deg (atan2 y x)) 179.95) 359.9) 179.95))"), cut, Some(0.01)),
        (folded("y", radians), cut, Some(0.0)),
        // A select whose switch moves through space: its branches meet on it
        // (the seam solved for one atom and substituted), or differ there.
        ("(move (select x (- y x) y) (* 10 (/ t 1s)) 0 0)".into(), kink, None),
        ("(move (select x (+ y x) (* y (+ 1 x))) (* 10 (/ t 1s)) 0 0)".into(), kink, None),
        (plate("(- y (* 2 x))"), plate_box, None),
        ("(move (select (- (len2 x y) 5) (- (- (len2 x y) 5) z) (neg z)) (* 10 (/ t 1s)) 0 0)".into(), ring_box, None),
        // At x = 0, sqrt(x^2 + y^2) = |y|: a real-valued identity the form
        // comparison now sees, so the kink has a bounded rate.
        ("(move (select x (sqrt (+ (* x x) (* y y))) (abs y)) (* 10 (/ t 1s)) 0 0)".into(), kink, None),
        // The same identity from a translated seam at x = 1.
        ("(move (select (- x 1) (sqrt (+ (* (- x 1) (- x 1)) (* y y))) (abs y)) (* 10 (/ t 1s)) 1 0)".into(), kink, None),
        // ||y|| = |y|, (-y)^2 = y^2, and sqrt(y^2) = |y|: the branches meet
        // trivially on any switch not touching y.
        ("(move (select x (abs (abs y)) (abs y)) (* 10 (/ t 1s)) 0 0)".into(), kink, None),
        ("(move (select x (sqrt (* y y)) (abs y)) (* 10 (/ t 1s)) 0 0)".into(), kink, None),
        ("(move (select x (* y y) (* (neg y) (neg y))) (* 10 (/ t 1s)) 0 0)".into(), kink, None),
        ("(move (select x (- y x) (+ y 1)) (* 10 (/ t 1s)) 0 0)".into(), kink, Some(0.5)),
        (plate("(- (- y (* 2 x)) 0.5)"), plate_box, Some(0.2)),
        ("(move (select (- (len2 x y) 5) (- (- (len2 x y) 4) z) (neg z)) (* 10 (/ t 1s)) 0 0)".into(), ring_box, Some(0.5)),
        // sqrt(1 + y^2) != |y|: the extra constant breaks the identity, so the
        // rate must stay unbounded at the moving switch.
        ("(move (select x (sqrt (+ 1 (* y y))) (abs y)) (* 10 (/ t 1s)) 0 0)".into(), kink, Some(0.05)),
        // sqrt(|y|) != |y| (y = 1.1 gives 1.0488 vs 1.1): also unbounded.
        ("(move (select x (sqrt (abs y)) (abs y)) (* 10 (/ t 1s)) 0 0)".into(), kink, Some(0.005)),
        // Equal only where y is 0 or 1, and only at t = 0.
        ("(move (select x y (* y y)) (* 10 (/ t 1s)) 0 0)".into(), kink, Some(0.0)),
        ("(select (- x (* 10 (/ t 1s))) (- y x) y)".into(), kink, Some(0.0)),
    ];
    let span = (0.0, 0.02);
    let mut rng = Lcg(57);
    for (src, b, real) in cases {
        let (_d, tape) = tape_of(&src);
        let ctx = Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![]) };
        let inputs = Inputs { t: true, params: Vec::new() };
        let (_, sides, jump) = eval_interval_rates_jump(&tape, &ctx, b, &inputs);
        let (_, rates) = eval_interval_rates(&tape, &ctx, b, &inputs);
        let rate = ink::interval::mag(rates[0]);
        let side = ink::interval::mag(sides[0]);
        assert!(sides[0].lo.is_finite() || real.is_some(), "{src}: the sides' rates {sides:?}");
        match real {
            None => assert!(jump == 0.0 && rate.is_finite(), "{src}: its copies meet, but jump {jump:e}, rates {rates:?}"),
            Some(_) => assert!(!rate.is_finite(), "{src}: its copies differ, but rates {rates:?} (jump {jump:e})"),
        }
        let mut most = 0.0f64;
        for _ in 0..4000 {
            let p = b.map(|x| rng.range(x.lo, x.hi));
            let t1 = rng.range(span.0, span.1);
            let t2 = if rng.next() < 0.5 { rng.range(span.0, span.1) } else { (t1 + rng.range(0.0, 1e-4)).min(span.1) };
            let (f1, f2) = (eval_point(&tape, &Ctx::new(t1, vec![]), p), eval_point(&tape, &Ctx::new(t2, vec![]), p));
            let dt = (t2 - t1).abs();
            if rate.is_finite() {
                assert!((f2 - f1).abs() <= rate * dt * (1.0 + 1e-9) + 1e-12, "{src}: f({p:?}) moved {} from t {t1} to {t2}, its rate {rate} allows {}", (f2 - f1).abs(), rate * dt);
            }
            if side.is_finite() {
                most = most.max((f2 - f1).abs() - side * dt);
            }
        }
        if let Some(least) = real.filter(|&x| x > 0.0 && side.is_finite()) {
            assert!(most >= least, "{src}: no pair of moments jumps by {least} (most {most}), yet its rate is unbounded");
        }
    }
}

#[test]
fn a_floor_seam_at_two_to_the_53_does_not_hang() {
    let b = [I::new(0.25, 0.75), I::new(-0.1, 0.1), I::new(-0.1, 0.1)];
    let (_, static_tape) = tape_of("(abs (- (- (+ x 9007199254740991) (floor (+ x 9007199254740991))) 0.5))");
    let g = eval_interval_grad(&static_tape, &Ctx::new(0.0, vec![]), b);
    assert!(g.v.contains(0.0) && g.v.contains(0.25));

    let (_, moving_tape) = tape_of("(move (abs (- (- (+ x 9007199254740991) (floor (+ x 9007199254740991))) 0.5)) (* 1 (/ t 1s)) 0 0)");
    let span = (0.0, 0.25);
    let ctx = Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![]) };
    let inputs = Inputs { t: true, params: Vec::new() };
    let (v, _, _) = eval_interval_rates_jump(&moving_tape, &ctx, b, &inputs);
    assert!(v.contains(0.0) && v.contains(0.25));
}
