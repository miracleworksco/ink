use super::*;

fn rounding_trap(g: &mut ink::graph::Graph, p: ink::graph::NodeId) -> ink::graph::NodeId {
    let pp = g.mul(p, p);
    let two = g.constant(2.0);
    let one = g.constant(1.0);
    let tp = g.mul(two, p);
    let lin = g.sub(tp, one);
    g.sub(pp, lin)
}

#[test]
fn ranged_params_bound_over_their_spans() {
    use ink::graph::{Graph, Var};
    let mut g = Graph::new();
    let p = g.var(Var::Param(0));
    let pp = g.mul(p, p);
    let tape = Tape::new(&g, pp);
    let b = [I::point(0.0); 3];
    assert_eq!(eval_interval(&tape, &Ctx::new(0.0, vec![1.0]), b, None), I::point(1.0));
    let r = Ctx { p_spans: ParamSpans::new([(0, (1.0, 3.0))]), ..Ctx::new(0.0, vec![1.0]) };
    let v = eval_interval(&tape, &r, b, None);
    assert!(v.lo <= 1.0 && v.hi >= 9.0, "{v:?}");
    let gv = eval_interval_grad(&tape, &r, b);
    assert!(gv.v.lo <= 1.0 && gv.v.hi >= 9.0 && gv.d.iter().all(|d| *d == I::point(0.0)), "{gv:?}");
}

#[test]
fn a_ranged_param_narrowed_to_a_value_keeps_its_real_meaning() {
    use ink::graph::{Graph, Var};
    let (q, tiny) = (1.0 + 2f64.powi(-27), 2f64.powi(-54));
    let mut g = Graph::new();
    let p = g.var(Var::Param(0));
    let f = rounding_trap(&mut g, p);
    let tape = Tape::new(&g, f);
    let b = [I::point(0.0); 3];
    assert_eq!(eval_interval(&tape, &Ctx::new(0.0, vec![q]), b, None), I::point(0.0));
    let one = Ctx { p_spans: ParamSpans::new([(0, (q, q))]), ..Ctx::new(0.0, vec![q]) };
    assert!(eval_interval(&tape, &one, b, None).contains(tiny));
    let wide = Ctx { p_spans: ParamSpans::new([(0, (1.0, 2.0))]), ..Ctx::new(0.0, vec![q]) };
    assert!(eval_interval(&tape, &wide.point(), b, None).contains(tiny));
    assert!(eval_interval_grad(&tape, &wide.point(), b).v.contains(tiny));
}

#[test]
fn a_branch_picked_over_a_span_keeps_reading_its_param() {
    use ink::graph::{Graph, Var};
    use ink::tape::BOTH;
    let (q, tiny) = (1.0 + 2f64.powi(-27), 2f64.powi(-54));
    let mut g = Graph::new();
    let (p, qv, two) = (g.var(Var::Param(0)), g.var(Var::Param(1)), g.constant(2.0));
    let s = g.select(p, qv, two);
    let f = rounding_trap(&mut g, s);
    let tape = Tape::new(&g, f);
    let ctx = Ctx { p_spans: ParamSpans::new([(0, (-2.0, -1.0))]), ..Ctx::new(0.0, vec![-1.5, q]) };
    let b = [I::point(0.0); 3];
    let mut ch = vec![BOTH; tape.len()];
    assert!(eval_interval(&tape, &ctx, b, Some(&mut ch)).contains(tiny));
    let sub = tape.simplify(&ch);
    assert!(sub.len() < tape.len());
    for t in [&sub, &sub.cone(sub.len() - 1)] {
        let v = eval_interval(t, &ctx, b, None);
        assert!(v.contains(tiny), "{v:?}");
    }
}

struct Twice;
impl Derive for Twice {
    fn owns(&self) -> &[u32] {
        &[1]
    }
    fn reads(&self) -> &[u32] {
        &[0]
    }
    fn derive(&self, ctx: &mut Ctx) {
        let (lo, hi) = ctx.p_spans.get(0).unwrap();
        ctx.p_spans.set_span(1, (2.0 * lo, 2.0 * hi));
        ctx.params[1] = 2.0 * ctx.params[0];
    }
    fn rates(&self, _: &Ctx) -> Vec<Vec<f64>> {
        vec![vec![2.0]]
    }
}

#[test]
fn derived_params_follow_the_spans_they_are_derived_from() {
    use ink::graph::{Graph, Var};
    let mut ctx = Ctx::new(0.0, vec![0.5, 1.0]);
    ctx.p_spans = ParamSpans::new([(0, (0.0, 1.0))]).derived(Arc::new(Twice), &[(1, (0.0, 2.0))]);
    let lo = ctx.with_param(0, (0.0, 0.5));
    assert_eq!((lo.p_spans.get(1), lo.params[1]), (Some((0.0, 1.0)), 0.5));
    let mid = ctx.param_mids();
    assert_eq!(mid.p_spans.get(1), Some((1.0, 1.0)));
    let mut w = ctx.clone();
    w.params[0] = 0.8;
    assert_eq!(w.point().p_spans.get(1), Some((1.6, 1.6)));
    assert_eq!(w.into_scope().params[1], 1.6);
    w.params[0] = 3.0;
    assert_eq!(w.point().p_spans.get(1), Some((6.0, 6.0)));
    assert_eq!(ctx.p_spans.values(&ctx.params), vec![(0, 0.5)]);
    assert_eq!(ctx.p_spans.sources(1), vec![0]);
    let mut g = Graph::new();
    let (x, u) = (g.var(Var::X), g.var(Var::Param(1)));
    let f = g.sub(x, u);
    let tape = Tape::new(&g, f);
    assert_eq!(ink::scope::read_params(&tape, &ctx), vec![0]);
    let v = eval_interval(&tape, &ctx, [I::point(0.0); 3], None);
    assert!(v.lo <= -2.0 && v.hi >= 0.0, "{v:?}");
    let (_, d) = eval_interval_rates(&tape, &ctx, [I::new(0.0, 1.0), I::point(0.0), I::point(0.0)], &Inputs { t: false, params: vec![1] });
    assert!(d[0].contains(-1.0) && d[0].hi - d[0].lo < 1e-12, "{d:?}");
    let mut grad = vec![0.0, -1.0];
    ctx.p_spans.chain(&ctx, &mut grad);
    assert_eq!(grad[0], -2.0);
}

#[test]
fn ranged_derivatives_are_eval_duals_own() {
    use ink::graph::{Graph, UnOp, Var};
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let ps: Vec<_> = (0..5).map(|k| g.var(Var::Param(k))).collect();
    let a = g.mul(x, ps[0]);
    let s = g.un(UnOp::Sin, ps[1]);
    let b = g.mul(s, ps[2]);
    let c = g.mul(ps[3], y);
    let d = g.mul(ps[4], ps[4]);
    let (ab, cd) = (g.add(a, b), g.max(c, d));
    let f = g.sub(ab, cd);
    let tape = Tape::new(&g, f);
    let mut ctx = Ctx::new(0.3, vec![0.5, 1.0, 2.0, -1.5, 0.7]);
    ctx.p_spans = ParamSpans::new([(0, (0.0, 1.0)), (3, (-2.0, -1.0))]).derived(Arc::new(Twice), &[(1, (0.0, 2.0))]);
    let p = [1.25, -0.75, 0.5];
    let (all, ranged) = (eval_dual(&tape, &ctx, p), eval_dual_ranged(&tape, &ctx, p));
    assert_eq!(all.len(), ranged.len());
    for (j, (u, v)) in all.iter().zip(&ranged).enumerate() {
        let along = j == 0 || [0, 1, 3].contains(&(j as i64 - 5));
        assert_eq!(v.to_bits(), if along { u.to_bits() } else { 0f64.to_bits() }, "entry {j}: {all:?} {ranged:?}");
    }
    assert!(all[5 + 2] != 0.0 && all[1] != 0.0, "{all:?}");
    // Some params' rates alone, in the order asked: eval_dual's to the bit.
    let some = ink::eval::eval_dual_params(&tape, &ctx, p, &[4, 1]);
    let want: Vec<u64> = all[..5].iter().chain([&all[5 + 4], &all[5 + 1]]).map(|v| v.to_bits()).collect();
    assert_eq!(some.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), want, "{some:?} {all:?}");
}

#[test]
fn centred_lower_bounds_hold_through_shifts_negations_and_choices() {
    let ctx = Ctx::new(0.0, vec![]);
    let fields = [
        "(- (max (sphere 6) (- 2 z)) 0.3)",
        "(max (box 10 10 10) (neg (min (cylinder-z 2 20) (move (sphere 3) 4 0 0))))",
        "(max (cylinder-z 8 6) (neg (max (- (len2 x (- z (clamp z -2 2))) 2) (- 1 y))))",
        "(min (max (sphere 5) (- z 1)) (box 3 3 12))",
        "(+ 0.7 (neg (min (max (- x 1) (- y 2)) (max (- 0 x) (- z 3)))))",
        "(max (- 3 (abs y)) (- (+ (* 0.5 x) (* 0.8660254037844386 z)) 4) (- 1 (+ (* 0.5 x) (* 0.8660254037844386 z))))",
        "(max (slab-z 0 1) (- (slab-z 1.5 3) 0.4))",
    ];
    let mut rng = Lcg(31);
    let boxes = |rng: &mut Lcg| -> [I; 3] {
        let c = [rng.range(-12.0, 12.0), rng.range(-12.0, 12.0), rng.range(-12.0, 12.0)];
        let s = rng.range(0.01, 6.0);
        std::array::from_fn(|k| match (rng.next() < 0.15, rng.next() < 0.5) {
            (true, true) => I::new(c[k] - s, f64::INFINITY),
            (true, false) => I::new(f64::NEG_INFINITY, c[k] + s),
            _ => I::new(c[k] - s, c[k] + s),
        })
    };
    let point = |rng: &mut Lcg, b: &[I; 3]| -> [f64; 3] {
        std::array::from_fn(|k| match (b[k].lo.is_finite(), b[k].hi.is_finite()) {
            (true, true) => rng.range(b[k].lo, b[k].hi),
            (true, false) => rng.range(b[k].lo, b[k].lo + 40.0),
            (false, true) => rng.range(b[k].hi - 40.0, b[k].hi),
            _ => rng.range(-40.0, 40.0),
        })
    };
    for src in fields {
        let (_d, tape) = tape_of(src);
        for _ in 0..300 {
            let b = boxes(&mut rng);
            let Some(lo) = centred_lower_max(&[(&tape, 0.0)], &ctx, b) else { continue };
            for _ in 0..48 {
                let p = point(&mut rng, &b);
                let f = eval_point(&tape, &ctx, p);
                assert!(lo <= f + 1e-9 * (1.0 + f.abs()), "{src}: lower bound {lo} above f({p:?}) = {f} over {b:?}");
            }
        }
    }
    for (a, b, s) in
        [("(sphere 5)", "(neg (sphere 5.5))", 0.4), ("(slab-z 0 1)", "(slab-z 1.5 3)", 0.45), ("(box 6 6 6)", "(neg (min (move (box 6 6 6) 0.2 0 0) (cylinder-z 1 9)))", 0.1)]
    {
        let ((_da, ta), (_db, tb)) = (tape_of(a), tape_of(b));
        for _ in 0..300 {
            let bx = boxes(&mut rng);
            let Some(lo) = centred_lower_max(&[(&ta, 0.0), (&tb, s)], &ctx, bx) else { continue };
            for _ in 0..48 {
                let p = point(&mut rng, &bx);
                let f = eval_point(&ta, &ctx, p).max(eval_point(&tb, &ctx, p) - s);
                assert!(lo <= f + 1e-9 * (1.0 + f.abs()), "max({a}, {b} - {s}): lower bound {lo} above {f} at {p:?} over {bx:?}");
            }
        }
    }
}

#[test]
fn intersections_of_unbounded_shapes_are_proven_empty_everywhere() {
    let ctx = Ctx::new(0.0, vec![]);
    let window = ([-500.0; 3], [500.0; 3]);
    let turned = |s: &str| format!("(rotate-x (rotate-z {s} 25) 30)");
    let cases = [
        ("(max (slab-z 43.99 50.01) (- (slab-z 63.99 70.01) 13.9))".to_string(), true),
        (format!("(max {} {})", turned("(slab-z 0 1)"), turned("(slab-z 1.5 3)")), true),
        ("(max (slab-z 0 1) (slab-z 1.5 3) (- 2 x))".to_string(), true),
        ("(max (slab-z 43.99 50.01) (- (slab-z 63.99 70.01) 13.981))".to_string(), false),
        ("(max (slab-z 0 1) (slab-z 0.9 3))".to_string(), false),
        ("(max (slab-z 0 1) (max (neg x) (- x 1)))".to_string(), false),
    ];
    for (src, empty) in cases {
        let (_d, tape) = tape_of(&src);
        let e = query::extent(&Arc::new(tape), &ctx, window);
        assert_eq!(e == query::Extent::Empty, empty, "{src}: {e:?}");
    }
}

#[test]
fn first_order_bounds_refuse_more_choices_than_they_can_count() {
    let ctx = Ctx::new(0.0, vec![]);
    let (_d, tape) = tape_of("(reduce max (map (lambda (i) (reduce min (map (lambda (j) (+ x (+ 1000 (* 16 i) j))) (range 16)))) (range 16)))");
    let yz = I::new(-1.0, 1.0);
    for b in [[I::new(-2010.0, -1990.0), yz, yz], [I::new(-1250.0, -1230.0), yz, yz], [I::new(f64::NEG_INFINITY, 0.0), yz, yz], [I::ENTIRE; 3]] {
        let least = b[0].lo + 1240.0;
        let lo = centred_lower_max(&[(&tape, 0.0)], &ctx, b).unwrap_or(f64::NEG_INFINITY);
        assert!(lo <= least, "{b:?}: {lo} above the field's least, {least}");
        assert!(!centred_at_least(&[(&tape, 0.0)], &ctx, b, (least + 1.0).max(0.0)), "{b:?}");
    }
    assert_ne!(query::extent(&Arc::new(tape), &ctx, ([-500.0; 3], [500.0; 3])), query::Extent::Empty);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (_d, tape) = tape_of("(- (fold (lambda (a i) (max a (+ a 1))) x (range 40)) 0.5)");
        let b = [I::new(-50.0, -45.0), yz, yz];
        tx.send(centred_lower_max(&[(&tape, 0.0)], &ctx, b).is_none_or(|lo| lo <= -50.0 + 39.5)).ok();
    });
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(30)), Ok(true));
}

#[test]
fn clearance_pairs_prove_thin_margins_with_coarse_cells() {
    let d = doc("(def plate (subtract (box 40 40 10) (cylinder-z 5.5 100))) (def pin (cylinder-z 5 30))");
    let t = |n: &str| {
        let ink::lang::Value::Field(f, _) = d.def(n).unwrap().clone() else { panic!() };
        Arc::new(Tape::new(&d.g, f))
    };
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, hi) = ([-6.0, -6.0, -6.0], [6.0, 6.0, 6.0]);
    assert!(matches!(query::clearance(&[query::Way { grown: t("plate"), covered: t("pin"), lo, hi, swapped: false }], &ctx, 0.49, 0.1, query::BOXES).0, Verdict::Proven));
    match query::clearance(&[query::Way { grown: t("plate"), covered: t("pin"), lo, hi, swapped: false }], &ctx, 0.505, 0.1, query::BOXES).0 {
        Verdict::Disproven { value, .. } => assert!((0.5 - 1e-9..0.505).contains(&value), "{value}"),
        v => panic!("0.505 should be disproven: {v:?}"),
    }
}

#[test]
fn jumps_bound_as_choices_hold_the_field() {
    let cases = [
        "(repeat-polar (move (box 6 2 1) 20 0 0) 9)",
        "(repeat-polar (rotate-x (move (box 6 2 1) 20 0 0) 30) 10)",
        "(repeat-polar (move (repeat-polar (move (box 2 1 1) 4 0 0) 6) 18 0 0) 8)",
        "(repeat-x (sphere 4) 10)",
        "(warp (box 9 0.7 12) (- x (* 18 (- (clamp (floor (+ (/ x 18) 1)) 0 1) 0.5))) y z)",
        "(repeat-x (repeat-y (repeat-z (sphere 3) 8) 8) 8)",
        "(subtract (cylinder-z 30 6) (thread-iso 20 3))",
        "(max (involute-gear-2d 15 4 20 0.03) (slab-z -3 3))",
    ];
    let mut rng = 12345u64;
    let mut u = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    for src in cases {
        let (d, tape) = tape_of(src);
        let ctx = d.ctx(&[], 0.0).unwrap();
        for _ in 0..3000 {
            let c = [60.0 * u() - 30.0, 60.0 * u() - 30.0, 6.0 * u() - 3.0];
            let h = 0.01 + 2.0 * u();
            let b = c.map(|v| I::new(v - h, v + h));
            let mut ch = vec![ink::tape::BOTH; tape.len()];
            let bound = eval_interval(&tape, &ctx, b, Some(&mut ch));
            let linear = eval_interval_linear(&tape, &ctx, &Region::Box(b), None);
            let pruned = tape.simplify(&ch);
            for _ in 0..8 {
                let p = c.map(|v| v - h + 2.0 * h * u());
                let (a, s) = (eval_point(&tape, &ctx, p), eval_point(&pruned, &ctx, p));
                assert!(bound.contains(a) && linear.contains(a), "{src}: {a} outside {bound:?} / {linear:?} at {p:?}");
                assert!(a == s, "{src}: pruned {s} against {a} at {p:?}");
            }
        }
    }
}

#[test]
fn thread_iso_is_its_composed_phase_everywhere() {
    let composed = "(fn composed (d p)
          (let ((r (len2 x y)) (r-minor (- (* 0.5 d) (* 0.5412659 p))) (k (/ (* 2 pi) p))
                (cx (/ x r)) (sx (/ y r)) (cz (cos (* k z))) (sz (sin (* k z)))
                (w (/ (abs (atan2 (- (* cz sx) (* sz cx)) (neg (+ (* cz cx) (* sz sx))))) k)))
            (min (- r r-minor) (max (- r (* 0.5 d)) (+ (* 0.5 (- r r-minor)) (* 0.8660254 (- w (* 0.375 p))))))))";
    let mut rng = 97531u64;
    let mut u = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    for (d, p) in [(5.0, 0.8), (1.0, 1.0), (2.0, 0.4), (3.0, 2.0), (20.0, 3.0)] {
        let doc = doc(&format!("{composed}\n(def a (thread-iso {d} {p}))\n(def b (composed {d} {p}))"));
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let tape = |name: &str| {
            let ink::lang::Value::Field(f, _) = doc.def(name).unwrap().clone() else { panic!() };
            Tape::new(&doc.g, f)
        };
        let (a, b) = (tape("a"), tape("b"));
        let pts = (0..400).map(|i| {
            let (z, t, near) = (4.0 * p * u() - 2.0 * p, 2.0 * PI * u() - PI, [0.0, 1e-300, 1e-12, 1e-6 * u(), 1e-3 * u()]);
            match i % 8 {
                k @ 0..5 => [near[k] * t.cos(), near[k] * t.sin(), z],
                5 => [-0.6 * d * u(), 0.0, z],
                6 => [-0.6 * d * u(), 0.0, p * (z / p).round()],
                _ => [0.7 * d * u() * t.cos(), 0.7 * d * u() * t.sin(), z],
            }
        });
        for q in pts {
            let (va, vb) = (eval_point(&a, &ctx, q), eval_point(&b, &ctx, q));
            assert!((va - vb).abs() <= 1e-12 * (1.0 + vb.abs()), "thread-iso {d} {p} at {q:?}: {va} against {vb}");
        }
    }
}

#[test]
fn slope_bounds_take_a_jump_as_a_choice() {
    use ink::interval::lipschitz;
    let on_cut = [I::new(-2.32, -2.28), I::new(-0.02, 0.02), I::new(-3.02, -2.98)];
    let grad = |src: &str, b: [I; 3]| {
        let (d, tape) = tape_of(src);
        eval_interval_grad(&tape, &d.ctx(&[], 0.0).unwrap(), b)
    };
    let thread = grad("(thread-iso 5 0.8)", on_cut);
    assert!(thread.d[0].hi < -0.3 && lipschitz(&thread).is_finite(), "{thread:?}");
    let wrap = [I::new(-2.32, -2.28), I::new(0.1, 0.14), I::new(-2.02, -1.98)];
    let wrapped = grad("(thread-iso 5 0.8)", wrap);
    assert!(wrapped.d[0].hi < -0.3 && lipschitz(&wrapped).is_finite(), "{wrapped:?}");
    let turned = grad("(cos (- (atan2 y x) z))", on_cut);
    assert!(lipschitz(&turned).is_finite(), "{turned:?}");
    for src in ["(atan2 y x)", "(sin (* 0.5 (atan2 y x)))"] {
        let g = grad(src, on_cut);
        assert!(!g.d[1].hi.is_finite() && g.d[2] == I::point(0.0) && lipschitz(&g).is_infinite(), "{src}: {g:?}");
    }
    let across = [I::new(0.32, 0.35), I::new(-0.01, 0.01), I::new(-0.01, 0.01)];
    assert!(lipschitz(&grad("(abs (- (* 3 x) (floor (* 3 x)) 0.5))", across)).is_finite());
    for src in ["(- (* 3 x) (floor (* 3 x)))", "(abs (- (* 3 x) (floor (* 3 x)) 0.4))"] {
        let g = grad(src, across);
        assert!(!g.d[0].hi.is_finite() && g.d[1] == I::point(0.0) && lipschitz(&g).is_infinite(), "{src}: {g:?}");
    }
    let mut rng = 2468u64;
    let mut u = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    let cases = [
        "(thread-iso 5 0.8)",
        "(cos (- (atan2 y x) z))",
        "(atan2 y x)",
        "(sin (* 0.5 (atan2 y x)))",
        "(abs (atan2 y x))",
        "(* x (floor (* 3 z)))",
        "(abs (- (* 3 x) (floor (* 3 x)) 0.5))",
        "(abs (- (* 3 x) (floor (* 3 x)) 0.4))",
        "(let ((q (- (/ (rad->deg (atan2 y x)) 360) z))) (* y (abs (- q (floor q) 0.5))))",
        "(repeat-polar (move (box 1 0.4 1) 2 0 0) 7)",
    ];
    for src in cases {
        let (d, tape) = tape_of(src);
        let ctx = d.ctx(&[], 0.0).unwrap();
        for _ in 0..2000 {
            let c = [-0.5 - 2.5 * u(), 0.2 * u() - 0.1, 6.0 * u() - 3.0];
            let h = 0.005 + 0.3 * u();
            let b = c.map(|v| I::new(v - h, v + h));
            let g = eval_interval_grad(&tape, &ctx, b);
            let (l, pts): (f64, Vec<[f64; 3]>) = (lipschitz(&g), (0..8).map(|_| c.map(|v| v - h + 2.0 * h * u())).collect());
            let at = eval_grads(&tape, &ctx, &pts);
            for (p, a) in pts.iter().zip(&at) {
                assert!(g.v.contains(a[0]) && (0..3).all(|k| g.d[k].lo - 1e-9 <= a[k + 1] && a[k + 1] <= g.d[k].hi + 1e-9), "{src}: {a:?} outside {g:?} at {p:?}");
            }
            for (i, j) in [(0, 1), (2, 3), (4, 5), (6, 7)] {
                let r = (0..3).map(|k| (pts[i][k] - pts[j][k]).powi(2)).sum::<f64>().sqrt();
                assert!((at[i][0] - at[j][0]).abs() <= l * r * (1.0 + 1e-9) + 1e-12, "{src}: {} apart over {r} with slope {l} in {b:?}", (at[i][0] - at[j][0]).abs());
            }
        }
    }
}

#[test]
fn a_repeat_symmetric_about_its_seam_is_continuous_across_it() {
    use ink::interval::lipschitz;
    let grad = |src: &str, b: [I; 3]| {
        let (d, tape) = tape_of(src);
        eval_interval_grad(&tape, &d.ctx(&[], 0.0).unwrap(), b)
    };
    let across = [I::new(0.69, 0.715), I::new(-0.01, 0.01), I::new(-0.01, 0.01)];
    let folded = grad("(abs (- (mod x 0.7) 0.35))", across);
    assert!(lipschitz(&folded).is_finite() && folded.d[1] == I::point(0.0), "{folded:?}");
    let several = [I::new(0.3, 3.2), I::new(-0.01, 0.01), I::new(-0.01, 0.01)];
    let folded = grad("(abs (- (mod x 0.7) 0.35))", several);
    assert!(lipschitz(&folded) < 1.0 + 1e-12 && folded.d[1] == I::point(0.0), "{folded:?}");
    for src in ["(- (mod x 0.7) 0.35)", "(abs (- (mod x 0.7) 0.3))"] {
        for b in [across, several] {
            let g = grad(src, b);
            assert!(!g.d[0].hi.is_finite() && lipschitz(&g).is_infinite(), "{src}: {g:?}");
        }
    }
    let gear = "(involute-gear-2d 15 1.5 20 0)";
    let tip = [I::new(12.7, 12.8), I::new(-0.02, 0.02), I::new(-0.1, 0.1)];
    let g = grad(gear, tip);
    assert!(g.d[0].lo > 0.5 && lipschitz(&g).is_finite(), "{g:?}");
    let wedge = PI / 20.0;
    let on_face = [I::new(2.45, 2.49), I::new(0.38, 0.4), I::new(-0.1, 0.1)];
    let ring = "(repeat-polar (move (box 1 1.2 1) 2 0 0) 20)";
    let off = "(repeat-polar (move (box 1 1.2 1) 2 0.05 0) 20)";
    let g = grad(ring, on_face);
    assert!(on_face[1].lo < 2.47 * wedge.sin() && 2.47 * wedge.sin() < on_face[1].hi);
    assert!(g.d[0].lo > 0.5 && lipschitz(&g).is_finite(), "{g:?}");
    let g = grad(off, on_face);
    assert!(lipschitz(&g).is_infinite(), "{g:?}");
    let mut rng = Lcg(97);
    let pitch = 2.0 * PI / 15.0;
    let at_seam = |r: &mut Lcg| {
        let (a, rad) = (wedge * (2.0 * r.range(-10.0, 10.0).round() + 1.0) + r.range(-0.02, 0.02), r.range(0.5, 3.2));
        [rad * a.cos(), rad * a.sin(), r.range(-0.6, 0.6)]
    };
    // ISO 606 30-tooth roller-chain sprocket profile.
    let sprocket = "(let ((n 30) (dr 7.92) (rp 60.75) (ro 64) (rho (len2 x y)) (step (/ (* 2 pi) n)) (shift (/ step 2))
        (ax (- (* (cos shift) x) (* (sin shift) y))) (ay (+ (* (sin shift) x) (* (cos shift) y)))
        (a (- (mod (+ (atan2 ax ay) shift (/ step 2)) step) (/ step 2)))
        (u (abs (* rho (sin a)))) (v (- (* rho (cos a)) rp))
        (ri (* .505 dr)) (re (* .12 dr (+ n 2))) (ga (deg->rad (/ (- 140 (/ 90 n)) 2)))
        (vv (- v (- ri (/ dr 2)))) (nx (sin ga)) (ny (neg (cos ga)))
        (cx (* (- ri re) nx)) (cy (* (- ri re) ny))
        (gap (select (+ (* (cos ga) u) (* (sin ga) vv)) (- ri (len2 u vv)) (- re (len2 (- u cx) (- vv cy))))))
      (min (circle-2d (- rp (/ dr 2) .01)) (max (circle-2d ro) gap)))";
    let tooth = 2.0 * PI / 30.0;
    let on_tip = |r: &mut Lcg| {
        let (a, rad) = (PI / 2.0 + tooth * (r.range(-15.0, 15.0).round() + 0.5) + r.range(-0.004, 0.004), r.range(55.0, 66.0));
        [rad * a.cos(), rad * a.sin(), r.range(-0.5, 0.5)]
    };
    let centre = PI / 2.0 + tooth / 2.0;
    let tip = [64.0 * centre.cos(), 64.0 * centre.sin(), 0.0].map(|v| I::new(v - 0.02, v + 0.02));
    let g = grad(sprocket, tip);
    assert!(lipschitz(&g).is_finite(), "{g:?}");
    let cases: [(&str, &dyn Fn(&mut Lcg) -> [f64; 3]); 7] = [
        (sprocket, &on_tip),
        (ring, &at_seam),
        (off, &at_seam),
        ("(abs (- (mod x 0.7) 0.35))", &|r: &mut Lcg| [0.7 * (r.range(-4.0, 4.0).round()) + r.range(-0.05, 0.05), r.range(-1.0, 1.0), 0.0]),
        ("(abs (- (mod x 0.7) 0.3))", &|r: &mut Lcg| [0.7 * (r.range(-4.0, 4.0).round()) + r.range(-0.05, 0.05), r.range(-1.0, 1.0), 0.0]),
        ("(- (mod (* 3 y) 1.3) 0.65)", &|r: &mut Lcg| [r.range(-1.0, 1.0), 1.3 / 3.0 * (r.range(-4.0, 4.0).round()) + r.range(-0.05, 0.05), 0.0]),
        (gear, &|r: &mut Lcg| {
            let (a, rad) = (pitch * r.range(-8.0, 8.0).round() + r.range(-0.01, 0.01), r.range(9.0, 13.0));
            [rad * a.cos(), rad * a.sin(), r.range(-1.0, 1.0)]
        }),
    ];
    for (src, centre) in cases {
        let (d, tape) = tape_of(src);
        let ctx = d.ctx(&[], 0.0).unwrap();
        for _ in 0..3000 {
            let c = centre(&mut rng);
            let h = if rng.range(0.0, 1.0) < 0.75 { rng.range(0.001, 0.2) } else { rng.range(0.2, 2.0) };
            let b = c.map(|v| I::new(v - h, v + h));
            let g = eval_interval_grad(&tape, &ctx, b);
            let l = lipschitz(&g);
            let pts: Vec<[f64; 3]> = (0..12).map(|_| c.map(|v| rng.range(v - h, v + h))).collect();
            let at = eval_grads(&tape, &ctx, &pts);
            for (p, a) in pts.iter().zip(&at) {
                let tol = 1e-9 * (1.0 + a[0].abs());
                assert!(g.v.lo - tol <= a[0] && a[0] <= g.v.hi + tol, "{src}: value {} outside {:?} at {p:?}", a[0], g.v);
                for k in 0..3 {
                    let t = 1e-9 * (1.0 + a[k + 1].abs());
                    assert!(g.d[k].lo - t <= a[k + 1] && a[k + 1] <= g.d[k].hi + t, "{src}: d/d{k} {} outside {:?} at {p:?}", a[k + 1], g.d[k]);
                }
            }
            for i in 0..pts.len() {
                for j in i + 1..pts.len() {
                    let r = (0..3).map(|k| (pts[i][k] - pts[j][k]).powi(2)).sum::<f64>().sqrt();
                    let df = (at[i][0] - at[j][0]).abs();
                    assert!(df <= l * r * (1.0 + 1e-9) + 1e-12, "{src}: {df} apart over {r} with slope {l} in {b:?}");
                }
            }
        }
    }
}

#[test]
fn a_remainders_bounds_lie_between_0_and_its_divisor() {
    let mut rng = Lcg(31);
    let near = |lo: f64, hi: f64| I::new(lo - 1e-14, hi + 1e-14);
    for (src, within) in
        [("(mod x 0.7)", near(0.0, 0.7)), ("(mod (+ x (* 0.3 y)) -0.7)", near(-0.7, 0.0)), ("(let ((a (tag u (- x 1)))) (- a (* (floor (/ a 0.5)) 0.5)))", near(0.0, 0.5))]
    {
        let (d, tape) = tape_of(src);
        let ctx = d.ctx(&[], 0.0).unwrap();
        for _ in 0..500 {
            let c = [rng.range(-5.0, 5.0), rng.range(-5.0, 5.0), 0.0];
            let h = rng.range(0.01, 3.0);
            let b = c.map(|v| I::new(v - h, v + h));
            let (v, g) = (eval_interval(&tape, &ctx, b, None), eval_interval_grad(&tape, &ctx, b).v);
            assert!(within.lo <= v.lo && v.hi <= within.hi && within.lo <= g.lo && g.hi <= within.hi, "{src}: {v:?} {g:?} over {b:?}");
            let pts: Vec<[f64; 3]> = (0..12).map(|_| c.map(|x| rng.range(x - h, x + h))).collect();
            for (p, a) in pts.iter().zip(eval_grads(&tape, &ctx, &pts)) {
                assert!(v.contains(a[0]) && g.contains(a[0]), "{src}: {} outside {v:?} {g:?} at {p:?}", a[0]);
            }
        }
    }
    let (d, tape) = tape_of("(mod (max 1.7 (- x 10)) 0.1)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let b = [I::new(0.0, 20.0), I::point(0.0), I::point(0.0)];
    let (v, g) = (eval_interval(&tape, &ctx, b, None), eval_interval_grad(&tape, &ctx, b).v);
    let r = eval_point(&tape, &ctx, [1.0, 0.0, 0.0]);
    assert!(r < 0.0 && v.contains(r) && g.contains(r) && v.hi < 0.1 + 1e-14 && g.hi < 0.1 + 1e-14, "{r} {v:?} {g:?}");
    let (d, tape) = tape_of("(- x (* 0.7 (floor (/ y 0.7))))");
    let v = eval_interval(&tape, &d.ctx(&[], 0.0).unwrap(), [I::new(0.0, 3.0), I::new(0.0, 3.0), I::new(0.0, 0.0)], None);
    assert!(v.lo < -2.0 && v.hi > 2.0, "{v:?}");
}

#[test]
fn an_overflowing_remainder_is_not_bounded_by_its_divisor() {
    for (src, at) in [
        ("(- 1 (mod x 0.5))", [-1e308, 0.0, 0.0]),
        ("(max (- (+ (square x) (square y) (mod x 0.5)) 10000) (- (abs z) 20))", [1e308, 0.0, 0.0]),
        ("(twist-z (box 20 20 40) (mod (* 1e307 z) 0.5))", [1000.0, 0.0, 10.0]),
    ] {
        let d = doc(&format!("(body part (shape {src}))"));
        let tape = Tape::new(&d.g, d.body("part").unwrap().shape);
        let ctx = d.ctx(&[], 0.0).unwrap();
        let solid = eval_point(&tape, &ctx, at);
        assert!(solid < 0.0, "{src}: {solid}");
        let e = query::extent(&Arc::new(tape), &ctx, ink::lang::DEFAULT_DOMAIN);
        assert_eq!(e, query::Extent::Unbounded, "{src}");
    }
}

#[test]
fn a_select_on_time_alone_keeps_its_branches_slopes() {
    use ink::interval::lipschitz;
    let b = [I::new(-1.0, 1.0), I::new(-1.0, 1.0), I::new(-1.0, 1.0)];
    let (d, tape) = tape_of("(select (- (/ t 1s) 0.5) x (* 2 y))");
    let mut ctx = d.ctx(&[], 0.5).unwrap();
    ctx.t_span = Some((0.0, 1.0));
    let g = eval_interval_grad(&tape, &ctx, b);
    assert!(lipschitz(&g) < 2.0 + 1e-12 && g.d[0] == I::new(0.0, 1.0) && g.d[1] == I::new(0.0, 2.0) && g.d[2] == I::point(0.0), "{g:?}");
    for t in [0.25, 0.75] {
        for a in eval_grads(&tape, &d.ctx(&[], t).unwrap(), &[[0.3, -0.2, 0.1]]) {
            assert!((0..3).all(|k| g.d[k].contains(a[k + 1])), "{a:?} outside {g:?}");
        }
    }
    let (d, tape) = tape_of("(select x y (+ y 1))");
    let g = eval_interval_grad(&tape, &d.ctx(&[], 0.0).unwrap(), b);
    assert!(lipschitz(&g).is_infinite(), "{g:?}");
}

#[test]
fn an_involute_flank_has_bounded_slope_at_its_base_circle() {
    use ink::interval::lipschitz;
    let (d, same) = tape_of("(- (involute-of-tan-squared (square x)) (involute-of-tan x))");
    let ctx = d.ctx(&[], 0.0).unwrap();
    for k in 0..=150 {
        let t = k as f64 / 100.0;
        let e = eval_point(&same, &ctx, [t, 0.0, 0.0]);
        assert!(e.abs() <= 1e-15 * (1.0 + t * t * t), "{t}: {e}");
    }
    let gear = "(involute-gear-2d 50 1.27 14.5 0)";
    let (d, tape) = tape_of(gear);
    let ctx = d.ctx(&[], 0.0).unwrap();
    let rb = 0.5 * 1.27 * 50.0 * (14.5f64).to_radians().cos();
    let a = PI / 100.0 + ((14.5f64).to_radians().tan() - (14.5f64).to_radians());
    let at = [rb * a.cos(), rb * a.sin(), 0.0];
    let b = at.map(|v| I::new(v - 0.01, v + 0.01));
    let g = eval_interval_grad(&tape, &ctx, b);
    assert!(g.v.lo < 0.0 && 0.0 < g.v.hi && lipschitz(&g).is_finite(), "{g:?}");
    let mut rng = Lcg(5);
    for _ in 0..3000 {
        let (t, r) = (2.0 * PI / 50.0 * rng.range(-25.0, 25.0).round() + rng.range(-1.5, 1.5) * a, rb + rng.range(-0.3, 0.3));
        let c = [r * t.cos(), r * t.sin(), 0.0];
        let h = rng.range(0.001, 0.1);
        let b = c.map(|v| I::new(v - h, v + h));
        let g = eval_interval_grad(&tape, &ctx, b);
        let l = lipschitz(&g);
        let pts: Vec<[f64; 3]> = (0..10).map(|_| c.map(|v| rng.range(v - h, v + h))).collect();
        let at = eval_grads(&tape, &ctx, &pts);
        for (p, a) in pts.iter().zip(&at) {
            let tol = 1e-9 * (1.0 + a[0].abs());
            assert!(g.v.lo - tol <= a[0] && a[0] <= g.v.hi + tol, "value {} outside {:?} at {p:?}", a[0], g.v);
            for k in 0..3 {
                let t = 1e-9 * (1.0 + a[k + 1].abs());
                assert!(g.d[k].lo - t <= a[k + 1] && a[k + 1] <= g.d[k].hi + t, "d/d{k} {} outside {:?} at {p:?}", a[k + 1], g.d[k]);
            }
        }
        for i in 0..pts.len() {
            for j in i + 1..pts.len() {
                let r = (0..3).map(|k| (pts[i][k] - pts[j][k]).powi(2)).sum::<f64>().sqrt();
                let df = (at[i][0] - at[j][0]).abs();
                assert!(df <= l * r * (1.0 + 1e-9) + 1e-12, "{df} apart over {r} with slope {l} in {b:?}");
            }
        }
    }
}

#[test]
fn first_order_bounds_take_a_seam_as_a_choice() {
    let arms = "(repeat-polar (move (box 4 2 2) 10 0 0) 12)";
    let a = "(- (mod (+ (atan2 y x) (/ pi 12)) (/ pi 6)) (/ pi 12))";
    let radians = format!("(warp (move (box 4 2 2) 10 0.001 0) (* (len2 x y) (cos {a})) (* (len2 x y) (sin {a})) z)");
    let seam = [I::new(-10.05, -9.95), I::new(-0.05, 0.05), I::new(-0.05, 0.05)];
    let (none, rounding, real) = ((0.0, 0.0), (1e-300, 1e-13), (0.5, 3.0));
    let cases = [
        (format!("(rotate-z {arms} p)"), seam, Some((-1.0, 1.0)), None, I::new(-1.01, -0.7), none),
        (format!("(rotate-z {arms} (* 2 (/ t 1s)))"), seam, None, Some((0.0, 0.5)), I::new(-1.01, -0.7), none),
        (format!("(rotate-z {radians} p)"), seam, Some((-1.0, 1.0)), None, I::new(-1.01, -0.7), rounding),
        ("(move (repeat-x (sphere 2) 10) p 0 0)".into(), [I::new(4.95, 5.05), I::new(-0.05, 0.05), I::new(-0.05, 0.05)], Some((-0.5, 0.5)), None, I::new(2.4, 3.6), none),
        (
            "(repeat-polar (move (rotate-x (box 4 2 2) (* 40 p)) 10 0 0) 12)".into(),
            [I::new(-10.05, -9.95), I::new(-0.05, 0.05), I::new(0.35, 0.45)],
            Some((-0.25, 0.25)),
            None,
            I::new(-0.7, -0.5),
            none,
        ),
        ("(+ (* 0.01 x) (sin (* 0.5 (atan2 (- y (* 0.1 p)) x))))".into(), seam, Some((-1.0, 1.0)), None, I::new(-1.11, 1.11), real),
        ("(sin (mod (- x (* 3 p)) 10))".into(), seam, Some((-0.1, 0.1)), None, I::new(-0.85, 0.4), real),
        ("(max (sin (* 0.5 (atan2 (* 0.1 p) -1))) (- (* 0.01 x) 2))".into(), seam, Some((-1.0, 1.0)), None, I::new(-1.01, 1.01), real),
    ];
    let mut rng = Lcg(31);
    for (src, b, sp, st, within, (jlo, jhi)) in cases {
        let (d, tape) = field(&format!("(param p 0) (def f {src})"), "f");
        let kp = d.param_index("p").unwrap() as u32;
        let mut params = vec![0.0; d.params.len()];
        params[kp as usize] = sp.map_or(0.0, span_mid);
        let ctx = Ctx { t_span: st, p_spans: ParamSpans::new(sp.map(|s| (kp, s))), ..Ctx::new(st.map_or(0.0, span_mid), params) };
        let inputs = Inputs { t: st.is_some(), ..Inputs::of([&tape], &ctx) };
        let (r, rates) = eval_interval_rates(&tape, &ctx, b, &inputs);
        let (_, sides, jump) = eval_interval_rates_jump(&tape, &ctx, b, &inputs);
        let lower = centred_lower_max(&[(&tape, 0.0)], &ctx, b).unwrap_or(f64::NEG_INFINITY);
        assert!(within.contains(r.lo) && within.contains(r.hi), "{src}: {r:?}, not within {within:?}");
        assert!(rates.iter().all(|x| !x.lo.is_nan() && !x.hi.is_nan()) && !lower.is_nan(), "{src}: rates {rates:?}, centred {lower}");
        let finite = rates.iter().all(|x| x.lo.is_finite() && x.hi.is_finite());
        let sided = sides.iter().all(|x| x.lo.is_finite() && x.hi.is_finite());
        assert!(sided && jlo <= jump && jump <= jhi, "{src}: the sides' rates {sides:?}, jump {jump:e}, not in [{jlo:e}, {jhi:e}]");
        assert!(finite == (jump == 0.0), "{src}: rates {rates:?} with a jump of {jump:e}");
        let centre = |pt: [f64; 3]| eval_point(&tape, &Ctx::new(st.map_or(0.0, span_mid), ctx.params.clone()), pt);
        for _ in 0..4000 {
            let pt = b.map(|x| rng.range(x.lo, x.hi));
            let t = st.map_or(0.0, |s| rng.range(s.0, s.1));
            let mut vals = ctx.params.clone();
            vals[kp as usize] = sp.map_or(0.0, |s| rng.range(s.0, s.1));
            let at = Ctx::new(t, vals);
            let v = eval_point(&tape, &at, pt);
            assert!(r.contains(v) && lower <= v, "{src}: f({pt:?}, {:?}, t {t}) = {v} outside {r:?} or below {lower}", at.params);
            let dual = eval_dual(&tape, &at, pt);
            let along: Vec<(usize, f64)> = st.map(|s| (4, t - span_mid(s))).into_iter().chain(sp.map(|s| (5 + kp as usize, at.params[kp as usize] - span_mid(s)))).collect();
            let (mut moved, mut slid) = (0.0, 0.0);
            for (j, &(x, du)) in along.iter().enumerate() {
                assert!(rates[j].contains(dual[x]) || rates[j] == I::ENTIRE, "{src}: rate {j} at {pt:?}, {:?}, t {t} = {} outside {:?}", at.params, dual[x], rates[j]);
                assert!(sides[j].contains(dual[x]), "{src}: rate {j} at {pt:?}, {:?}, t {t} = {} outside the sides' {:?}", at.params, dual[x], sides[j]);
                moved += ink::interval::mag(rates[j]) * du.abs();
                slid += ink::interval::mag(sides[j]) * du.abs();
            }
            let change = (v - centre(pt)).abs();
            assert!(!finite || change <= moved * (1.0 + 1e-9) + 1e-12, "{src}: f({pt:?}, {:?}, t {t}) moved {change} from the centre, rates {rates:?} allow {moved}", at.params);
            assert!(
                change <= slid * (1.0 + 1e-9) + jump + 1e-12,
                "{src}: f({pt:?}, {:?}, t {t}) moved {change} from the centre, the sides' rates {sides:?} and jump {jump:e} allow {}",
                at.params,
                slid + jump
            );
        }
    }
}

#[test]
fn a_part_turned_through_a_ranged_whole_turn_has_a_bounded_reach() {
    let d = doc("(param u 0)\n(def f (rotate-z (move (cylinder-z 3 10) 15 0 0) (* 360 u)))");
    let ink::lang::Value::Field(f, _) = d.def("f").unwrap().clone() else { panic!() };
    let k = d.params.iter().position(|p| p.name == "u").unwrap() as u32;
    let ctx = Ctx { p_spans: ParamSpans::new([(k, (0.0, 1.0))]), ..Ctx::new(0.0, vec![0.0]) };
    let r = d.reach(f, &ctx);
    assert!(r.whole, "{r:?}");
    for (k, radius) in [18.0, 18.0, 5.0].into_iter().enumerate() {
        assert!(r.lo[k] <= -radius && r.hi[k] >= radius, "{r:?}");
    }
}

#[test]
fn twist_z_sphere_cell_bound_uses_untwisted_norm_identity() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // 32 mm cell at (1000, 0, 0) with |y|, |z| < 16, x in [984, 1016]. Without
    // the cos/sin identity, the twisted norm bound covers the full sweep (hi
    // > 1200) since cos·x and sin·y each enlarge the box; with the identity it
    // collapses to sqrt(x² + y² + z²) - 1800, bounded tight around -800.
    let (d, t) = tape_of("(twist-z (sphere 1800) 1)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let b = [I::new(984.0, 1016.0), I::new(-16.0, 16.0), I::new(-16.0, 16.0)];
    let v = eval_interval(&t, &ctx, b, None);
    let at = eval_point(&t, &ctx, [1000.0, 0.0, 0.0]);
    assert!(v.contains(at), "interval {v:?} misses point {at}");
    // Without the fix the bound would still include + sweep; with it, hi < -700.
    assert!(v.hi < -700.0, "expected tight bound < -700 after rotation-norm identity, got {v:?}");
}

#[test]
fn twist_z_cylinder_z_radial_bound_is_untwisted_norm() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // (cylinder-z 1800 400) is max(len2(x, y) - 1800, |z| - 200): at (1000, 0,
    // 0) the second term dominates at -200. Without the rotation identity the
    // twisted len2 bound covers the sweep (>+1000 at hi) and max'd with the
    // z side the envelope stays wide at +1000; with it, max stays ≈ -184.
    let (d, t) = tape_of("(twist-z (cylinder-z 1800 400) 1)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let b = [I::new(984.0, 1016.0), I::new(-16.0, 16.0), I::new(-16.0, 16.0)];
    let v = eval_interval(&t, &ctx, b, None);
    let at = eval_point(&t, &ctx, [1000.0, 0.0, 0.0]);
    assert!(v.contains(at), "{v:?} misses {at}");
    assert!(v.hi < -100.0, "expected tight cylinder bound, got {v:?}");
}

#[test]
fn twist_z_torus_bound_is_untwisted_norm() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    let (d, t) = tape_of("(twist-z (torus-z 1000 200) 1)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let b = [I::new(984.0, 1016.0), I::new(-16.0, 16.0), I::new(-16.0, 16.0)];
    let v = eval_interval(&t, &ctx, b, None);
    let at = eval_point(&t, &ctx, [1000.0, 0.0, 0.0]);
    assert!(v.contains(at), "{v:?} misses {at}");
    // Untwisted this is sqrt((sqrt(x² + y²) - 1000)² + z²) - 200 ∈ ~[-200, -180].
    assert!(v.hi < -100.0, "expected tight torus bound, got {v:?}");
}

#[test]
fn rotation_identity_soundness_point_in_bound() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // Across several boxes where cells cross the twist axis, in a corner and
    // across the plane of symmetry, the point value must lie inside the bound.
    let (d, t) = tape_of("(twist-z (sphere 1800) 1)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    for b in [
        [I::new(0.0, 32.0), I::new(0.0, 32.0), I::new(0.0, 32.0)],
        [I::new(-16.0, 16.0), I::new(-16.0, 16.0), I::new(-16.0, 16.0)],
        [I::new(1700.0, 1800.0), I::new(-50.0, 50.0), I::new(-50.0, 50.0)],
        [I::new(-1800.0, 1800.0), I::new(-1800.0, 1800.0), I::new(-1800.0, 1800.0)],
    ] {
        let v = eval_interval(&t, &ctx, b, None);
        for corner in [[b[0].lo, b[1].lo, b[2].lo], [b[0].hi, b[1].hi, b[2].hi], [b[0].mid(), b[1].mid(), b[2].mid()]] {
            let at = eval_point(&t, &ctx, corner);
            assert!(v.contains(at), "{b:?}: {v:?} misses {at} at {corner:?}");
        }
    }
}

#[test]
fn rotation_identity_declines_when_theta_is_unbounded() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // θ = 1e308·z bounds to ±inf over z crossing 0; sin/cos then collapse to 0
    // under the defined rule and (c·u + s·v)² + (c·v - s·u)² = 0 while u² + v² is
    // positive. The identity must not tighten here.
    let (d, t) = tape_of("(twist-z (sphere 1800) 1e308)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let b = [I::new(-100.0, 100.0), I::new(-100.0, 100.0), I::new(-100.0, 100.0)];
    let v = eval_interval(&t, &ctx, b, None);
    let at = eval_point(&t, &ctx, [0.0, 0.0, 0.0]);
    assert!(v.contains(at), "{v:?} misses {at}");
    assert!(v.lo <= -1800.0 + 1e-6, "bound must include origin's -1800 value, got {v:?}");
}

#[test]
fn rotation_identity_declines_when_angles_differ() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // Rotated coordinates with two different thetas: sin(θ1) and cos(θ2) do not
    // sum to the untwisted norm. Build by composing two warps with distinct
    // angles. The detector keys on the shared θ SSA so it must not match here.
    let (d, t) = tape_of("(warp (sphere 1800) (+ (* (cos (deg->rad (* 1 z))) x) (* (sin (deg->rad (* 2 z))) y)) y z)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let b = [I::new(984.0, 1016.0), I::new(-16.0, 16.0), I::new(-16.0, 16.0)];
    let v = eval_interval(&t, &ctx, b, None);
    let at = eval_point(&t, &ctx, [1000.0, 0.0, 0.0]);
    assert!(v.contains(at), "{v:?} misses {at}");
}

#[test]
fn rotation_identity_declines_for_non_orthonormal_coefficients() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // 2·cos·x + sin·y is not an orthonormal combination; (2c)² + s² is at most
    // 4, not 1. The detector keys on bare cos/sin so it must not fire here; the
    // value at the point must still lie inside the computed bound.
    let (d, t) =
        tape_of("(warp (sphere 1800) (+ (* 2 (* (cos (deg->rad (* 1 z))) x)) (* (sin (deg->rad (* 1 z))) y)) (- (* (cos (deg->rad (* 1 z))) y) (* (sin (deg->rad (* 1 z))) x)) z)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let b = [I::new(984.0, 1016.0), I::new(-16.0, 16.0), I::new(-16.0, 16.0)];
    let v = eval_interval(&t, &ctx, b, None);
    let at = eval_point(&t, &ctx, [1000.0, 0.0, 0.0]);
    assert!(v.contains(at), "{v:?} misses {at}");
}

#[test]
fn rotation_identity_safe_near_f64_max() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // u near f64::MAX: u² overflows to +inf and `u² + v²` carries +inf, so the
    // identity's tight bound stays infinite and meet keeps the loose bound.
    // The point value must still lie inside what comes out.
    let (d, t) = tape_of("(twist-z (sphere 1800) 1)");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let huge = 1e200;
    let b = [I::new(huge, huge + 1.0), I::new(-1.0, 1.0), I::new(-1.0, 1.0)];
    let v = eval_interval(&t, &ctx, b, None);
    let at = eval_point(&t, &ctx, [huge, 0.0, 0.0]);
    assert!(v.contains(at), "{v:?} misses {at}");
}

#[test]
fn twist_z_proves_one_cavity_for_issue_case() {
    use ink::eval::{eval_interval, eval_point};
    use ink::interval::I;
    // At (1000, 0, 0) a 100 mm sphere subtracted from a twisted 1800 mm
    // sphere leaves one cavity. The 32 mm cells around that cavity all
    // evaluate to tight bounds sticking to the untwisted norm, so
    // `cavities(f < 0)` proves 1 instead of running the million-cell budget
    // undecided.
    let (d, t) = tape_of("(subtract (twist-z (sphere 1800) 1) (move (sphere 100) 1000 0 0))");
    let ctx = d.ctx(&[], 0.0).unwrap();
    let mut widest = 0.0f64;
    for i in -3..=3 {
        for j in -3..=3 {
            for k in -3..=3 {
                let c = [i, j, k].map(|k| k as f64 * 32.0);
                let b = [I::new(c[0] - 16.0, c[0] + 16.0), I::new(c[1] - 16.0, c[1] + 16.0), I::new(c[2] - 16.0, c[2] + 16.0)];
                let v = eval_interval(&t, &ctx, [b[0], b[1], I::new(c[2] + 1000.0 - 16.0, c[2] + 1000.0 + 16.0)], None);
                let at = eval_point(&t, &ctx, [c[0], c[1], c[2] + 1000.0]);
                assert!(v.contains(at), "{v:?} misses {at} at cell {c:?}");
                widest = widest.max(v.hi - v.lo);
            }
        }
    }
    // With the identity the width stays O(cell size). Without, bounds exploded
    // beyond 10× that near the pole of the twist.
    assert!(widest < 400.0, "cell widths stayed tight (max {widest})");
}

/// `A = (cos·u + sin·v)²`, `B = (cos·v - sin·u)²` with θ = z. Shared by the
/// rotation-identity regression tests: `A + B = u² + v²` in exact reals but not in f64 rounded,
/// and the detector walks only the path from the summing LCA down to one A and
/// one B — so a duplicate squared leaf or a nested fixed-`+inf` Add must stay
/// in rest without flattening or deduping.
fn rotation_squared_sums(g: &mut ink::graph::Graph, u: ink::graph::NodeId, v: ink::graph::NodeId, theta: ink::graph::NodeId) -> (ink::graph::NodeId, ink::graph::NodeId) {
    use ink::graph::UnOp;
    let (c, s) = (g.un(UnOp::Cos, theta), g.un(UnOp::Sin, theta));
    let (cu, sv, cv, su) = (g.mul(c, u), g.mul(s, v), g.mul(c, v), g.mul(s, u));
    let inner_a = g.add(cu, sv);
    let inner_b = g.sub(cv, su);
    (g.un(UnOp::Square, inner_a), g.un(UnOp::Square, inner_b))
}

#[test]
fn rotation_keeps_duplicate_leaves() {
    // `(A + x) + (B + x)` at u = x = 1, v = y = 0, θ = z in [0, 2] has the
    // exact-reals value `(u² + v²) + 2x = 3` everywhere. The buggy dedupe
    // collapsed rest from [x, x] to [x], meeting the loose bound with
    // [2, 2] and excluding 3 at every point.
    use ink::graph::{Graph, Var};
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (big_a, big_b) = rotation_squared_sums(&mut g, x, y, z);
    let left = g.add(big_a, x);
    let right = g.add(big_b, x);
    let out = g.add(left, right);
    let tape = Tape::new(&g, out);
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::point(1.0), I::point(0.0), I::new(0.0, 2.0)];
    let v = eval_interval(&tape, &ctx, b, None);
    let at = eval_point(&tape, &ctx, [1.0, 0.0, 0.0]);
    assert!((at - 3.0).abs() < 1e-12, "{at}");
    assert!(v.contains(3.0), "{v:?} missed 3 at u=x=1, v=0");
    assert!(v.contains(at), "{v:?} missed point value {at}");
}

#[test]
fn rotation_keeps_duplicate_squared_leaf() {
    // `(A + A) + B` at u = 1, v = 0, θ in [0, 2] reaches 2 at θ = 0. The buggy
    // walker descended into the nested `A + A` and skipped BOTH copies of A
    // (both matched sx), leaving rest empty and meeting the loose bound with
    // [1, 1]: 2 got pruned out.
    use ink::graph::{Graph, Var};
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (big_a, big_b) = rotation_squared_sums(&mut g, x, y, z);
    let aa = g.add(big_a, big_a);
    let out = g.add(aa, big_b);
    let tape = Tape::new(&g, out);
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::point(1.0), I::point(0.0), I::new(0.0, 2.0)];
    let v = eval_interval(&tape, &ctx, b, None);
    let at = eval_point(&tape, &ctx, [1.0, 0.0, 0.0]);
    assert!((at - 2.0).abs() < 1e-12, "{at}");
    assert!(v.contains(2.0), "{v:?} missed 2 at θ = 0");
    assert!(v.contains(at), "{v:?} missed point value {at}");
}

#[test]
fn rotation_skips_identity_when_cos_sin_are_fixed() {
    // Fixed θ = 2^-27: libm supplies cos(θ) = 1.0, sin(θ) = 2^-27 (fixed
    // expressions take their f64 value, IR.md:456). At x = 1, y = 0 the real
    // value of A + B is 1 + 2^-54, not 1. Without the fixed-cos/sin skip the
    // identity collapsed the bound to u² + v² = x² ∈ [0.9801, 1], carving
    // 1 + 2^-54 out at every point whose box touches x = 1.
    use ink::graph::{Graph, Var};
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let theta = g.var(Var::Param(0));
    let (big_a, big_b) = rotation_squared_sums(&mut g, x, y, theta);
    let out = g.add(big_a, big_b);
    let tape = Tape::new(&g, out);
    let ctx = Ctx::new(0.0, vec![2f64.powi(-27)]);
    let b = [I::new(0.99, 1.0), I::point(0.0), I::point(0.0)];
    let v = eval_interval(&tape, &ctx, b, None);
    let at = eval_point(&tape, &ctx, [1.0, 0.0, 0.0]);
    assert!(v.contains(at), "{v:?} missed point value {at} at x = 1");
    assert!(v.hi >= 1.0_f64.next_up(), "{v:?} missed real value 1 + 2^-54");
}

#[test]
fn rotation_preserves_fixed_overflow_leaf() {
    // `(A + r) + (B + (p + q))` with fixed r = -2^971, p = |r|·2^52 = 2^1023,
    // q = -r·2^52 = 2^1023. (p + q) is fixed and evaluates to +inf in f64
    // (overflow of 2·2^1023), so the specified value of the whole sum is +inf
    // at every point. The buggy walker flattened (p + q) into separate leaves
    // [r, p, q] added in SSA order, so tight was a finite-to-+inf interval
    // instead of a point +inf and could carve +inf out of the bound.
    use ink::graph::{Graph, Var};
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (big_a, big_b) = rotation_squared_sums(&mut g, x, y, z);
    let (r, p, q) = (g.var(Var::Param(0)), g.var(Var::Param(1)), g.var(Var::Param(2)));
    let pq = g.add(p, q);
    let ar = g.add(big_a, r);
    let bpq = g.add(big_b, pq);
    let out = g.add(ar, bpq);
    let tape = Tape::new(&g, out);
    let ctx = Ctx::new(0.0, vec![-(2f64.powi(971)), 2f64.powi(1023), 2f64.powi(1023)]);
    let b = [I::point(0.0), I::point(0.0), I::new(0.0, 1.0)];
    let v = eval_interval(&tape, &ctx, b, None);
    let at = eval_point(&tape, &ctx, [0.0, 0.0, 0.5]);
    assert!(at.is_infinite() && at > 0.0, "{at}");
    assert!(v.contains(f64::INFINITY), "{v:?} missed +inf");
    assert!(v.contains(at), "{v:?} missed point value {at}");
}

#[test]
fn rounded_while_does_not_apply_rotation_shortcut() {
    // `eval_interval_rounded_while` bounds exact binary64 arithmetic, where
    // `A + B` can exceed `u² + v²` by ULP rounding of the sum, round-up into
    // the subnormal grid, or overflow to +inf. The shortcut only holds in
    // real arithmetic, so it must not run in this evaluator. Three concrete
    // rounding/overflow boxes: each one's f64 point value must stay inside
    // the bound.
    use ink::eval::eval_interval_rounded_while;
    use ink::graph::{Graph, Var};
    let case = |u_val: f64, extra: Option<f64>, z_range: (f64, f64)| -> (Tape, [I; 3], f64) {
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let (big_a, big_b) = rotation_squared_sums(&mut g, x, y, z);
        let out = match extra {
            None => g.add(big_a, big_b),
            Some(e) => {
                let c = g.constant(e);
                let ar = g.add(big_a, c);
                g.add(ar, big_b)
            }
        };
        let tape = Tape::new(&g, out);
        let b = [I::point(u_val), I::point(0.0), I::new(z_range.0, z_range.1)];
        (tape, b, u_val)
    };
    let ctx = Ctx::new(0.0, vec![]);
    for (u_val, extra, z_range, min_target) in [
        // 25/16 + 2^-52: one ulp of u² = 25/16 at u = 5/4.
        (1.25, None, (0.0, 11.0 * 2f64.powi(-30)), 25.0 / 16.0),
        // 2^-1074 (the least subnormal) when u² = 2^-968 and the sum rounds up.
        (2f64.powi(-484), Some(-(2f64.powi(-968))), (0.0, 3.0 * 2f64.powi(-55)), 0.0),
        // u² huge enough that u² + r = +inf in f64, r = f64::MAX - u².
        (3.0 * 2f64.powi(510), Some(f64::MAX - 9.0 * 2f64.powi(1020)), (0.0, 11.0 * 2f64.powi(-30)), f64::INFINITY),
    ] {
        let (tape, b, u_val) = case(u_val, extra, z_range);
        let bound = eval_interval_rounded_while(&tape, &ctx, b, &[], &mut Vec::new(), || Ok::<_, ()>(())).unwrap().unwrap();
        let mut saw_overflow = false;
        for z in [z_range.0, z_range.1, 0.5 * (z_range.0 + z_range.1)] {
            let at = eval_point(&tape, &ctx, [u_val, 0.0, z]);
            if at.is_infinite() && at > 0.0 {
                saw_overflow = true;
            }
            assert!(bound.contains(at), "u = {u_val}, z = {z}: bound {bound:?} missed f64 value {at}");
        }
        if min_target.is_infinite() {
            assert!(saw_overflow, "u = {u_val}: expected point overflow witness");
        }
        assert!(bound.hi >= min_target || bound.lo >= min_target, "u = {u_val}: bound {bound:?} below target {min_target}");
    }
}
