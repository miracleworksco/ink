use super::*;

fn box_moments(m: f64, c: V3, h: V3) -> Moments {
    let s = |i: usize| m * (h[i] * h[i] / 3.0 + c[i] * c[i]);
    Moments { about: [0.0; 3], m: [m, m * c[0], m * c[1], m * c[2], s(0), s(1), s(2), m * c[0] * c[1], m * c[1] * c[2], m * c[2] * c[0]] }
}

fn close(a: &[f64], b: &[f64], tol: f64) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol * (1.0 + x.abs().max(y.abs())))
}

#[test]
fn a_turn_composed_with_its_inverse_is_rewritten_as_what_is_left() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let k = g.constant(6.0);
    let a = g.mul(k, t);
    let k2 = g.constant(0.3);
    let s2 = g.un(UnOp::Sin, t);
    let b = g.mul(k2, s2);
    let ab = g.add(a, b);
    let turn = |g: &mut Graph, x: NodeId| -> [[NodeId; 2]; 2] {
        let (c, s) = (g.un(UnOp::Cos, x), g.un(UnOp::Sin, x));
        let ns = g.neg(s);
        [[c, ns], [s, c]]
    };
    let (ra, rab) = (turn(&mut g, a), turn(&mut g, ab));
    let (tx, ty) = (g.constant(15.0), g.constant(-4.0));
    let dot = |g: &mut Graph, u: [NodeId; 2], w: [NodeId; 2]| {
        let (p, q) = (g.mul(u[0], w[0]), g.mul(u[1], w[1]));
        g.add(p, q)
    };
    let col = |m: &[[NodeId; 2]; 2], j: usize| [m[0][j], m[1][j]];
    let mut entries = Vec::new();
    for m in [&ra, &rab] {
        for i in 0..2 {
            for j in 0..2 {
                entries.push(dot(&mut g, col(&ra, i), col(m, j)));
            }
        }
    }
    let moved = [dot(&mut g, ra[0], [tx, ty]), dot(&mut g, ra[1], [tx, ty])];
    for i in 0..2 {
        entries.push(dot(&mut g, col(&ra, i), moved));
    }
    let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let out = simplified(&mut g, &entries, &ctx).expect("read as polynomials");
    let konst = |n: NodeId| g.as_const(n);
    assert_eq!([0, 1, 2, 3].map(|i| konst(out[i])), [Some(1.0), Some(0.0), Some(0.0), Some(1.0)]);
    assert_eq!([konst(out[8]), konst(out[9])], [Some(15.0), Some(-4.0)]);
    let (cb, sb) = (g.un(UnOp::Cos, b), g.un(UnOp::Sin, b));
    let nsb = g.neg(sb);
    for (i, want) in [cb, nsb, sb, cb].into_iter().enumerate() {
        let tape = ink_core::tape::Tape::new(&g, out[4 + i]);
        let w = ink_core::tape::Tape::new(&g, want);
        for q in 0..=20 {
            let c = Ctx::new(q as f64 / 20.0, vec![]);
            let (x, y) = (ink_core::eval::eval_point(&tape, &c, [0.0; 3]), ink_core::eval::eval_point(&w, &c, [0.0; 3]));
            assert!((x - y).abs() < 1e-12, "entry {i} at t {}: {x} vs {y}", c.t);
        }
    }
    for (e, o) in entries.iter().zip(&out) {
        let (te, to) = (ink_core::tape::Tape::new(&g, *e), ink_core::tape::Tape::new(&g, *o));
        for q in 0..=20 {
            let c = Ctx::new(q as f64 / 20.0, vec![]);
            let (x, y) = (ink_core::eval::eval_point(&te, &c, [0.0; 3]), ink_core::eval::eval_point(&to, &c, [0.0; 3]));
            assert!((x - y).abs() < 1e-12, "at t {}: {x} vs {y}", c.t);
        }
    }
}

#[test]
fn a_fixed_turn_seen_from_a_spin_is_nearly_constant() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let [s30, c30] = {
        let d = g.constant(30.0);
        g.turn_components(d)
    };
    let [s31, c31] = {
        let d = g.constant(31.0);
        g.turn_components(d)
    };
    let (ct, st) = (g.un(UnOp::Cos, t), g.un(UnOp::Sin, t));
    let (zero, p, q) = (g.constant(0.0), g.var(Var::Param(0)), g.var(Var::Param(1)));
    let (zero, read) = (g.with_reads_of(zero, p), g.with_reads_of(s30, q));
    let kept = g.frame_bin(BinOp::Mul, zero, read);
    assert!(matches!(g.nodes[kept as usize], Node::Within(..)) && matches!(g.construction(kept), Node::Const(_)), "{:?}", g.nodes[kept as usize]);
    let (a, b) = (g.mul(c30, ct), g.mul(c30, st));
    let (a2, b2, s2) = (g.un(UnOp::Square, a), g.un(UnOp::Square, b), g.un(UnOp::Square, s30));
    let sum = g.add(a2, b2);
    let sum = g.add(sum, s2);
    let one = g.add(sum, kept);
    let ctx = Ctx { t_span: Some((0.0, 2.0)), ..Ctx::new(1.0, vec![2.0, 3.0]) };
    let (c, d) = nearly_constant(&g, one, &ctx).expect("read");
    assert!((c - 1.0).abs() < 1e-14 && d < 1e-14, "{c} within {d}");
    let (ct2, st2) = (g.un(UnOp::Square, ct), g.un(UnOp::Square, st));
    let spun = g.add(ct2, st2);
    let pinion = g.mul(c31, spun);
    let (c, d) = nearly_constant(&g, pinion, &ctx).expect("read");
    assert!((c - 31f64.to_radians().cos()).abs() < 1e-14 && d < 1e-14, "{c} within {d}");
    assert_eq!(nearly_constant(&g, ct, &ctx), Some((0.0, 1.0)));
    let (x, y) = (g.mul(c31, ct), g.mul(s31, st));
    let off = g.add(x, y);
    let (c, d) = nearly_constant(&g, off, &ctx).expect("read");
    assert!(c.abs() < 1e-14 && d >= 1.0, "{c} within {d}");
}

#[test]
fn skew_axis_constant_subtrees_are_read_soundly() {
    let mut g = Graph::new();
    let (zero, one, t) = (g.constant(0.0), g.constant(1.0), g.var(Var::T));
    let ax = [0.3, -0.5, 0.8].map(|v| g.constant(v));
    let sq: [NodeId; 3] = ax.map(|a| g.un_real(UnOp::Square, a));
    let n2 = g.bin_real(BinOp::Add, sq[0], sq[1]);
    let n2 = g.bin_real(BinOp::Add, n2, sq[2]);
    let len = g.un_real(UnOp::Sqrt, n2);
    let u: [NodeId; 3] = ax.map(|a| g.bin_real(BinOp::Div, a, len));
    let deg37 = g.constant(37.0);
    let [s37, c37] = g.turn_components(deg37);
    let omc = g.frame_bin(BinOp::Sub, one, c37);
    let mut r_skew = [[zero; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let uu = g.frame_bin(BinOp::Mul, u[i], u[j]);
            r_skew[i][j] = if i == j {
                let rest = g.frame_bin(BinOp::Sub, one, uu);
                let cr = g.frame_bin(BinOp::Mul, c37, rest);
                g.frame_bin(BinOp::Add, uu, cr)
            } else {
                let e = g.frame_bin(BinOp::Mul, omc, uu);
                let kk = 3 - i - j;
                let sgn = g.constant(if (i + 1) % 3 == j { -1.0 } else { 1.0 });
                let su = g.frame_bin(BinOp::Mul, s37, u[kk]);
                let term = g.frame_bin(BinOp::Mul, sgn, su);
                g.frame_bin(BinOp::Add, e, term)
            };
        }
    }
    let (ct, st) = (g.un(UnOp::Cos, t), g.un(UnOp::Sin, t));
    let nst = g.neg(st);
    let rz = [[ct, nst, zero], [st, ct, zero], [zero, zero, one]];
    let mul3 = |g: &mut Graph, a: [[NodeId; 3]; 3], b: [[NodeId; 3]; 3]| -> [[NodeId; 3]; 3] {
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let mut acc = zero;
                for k in 0..3 {
                    let p = g.frame_bin(BinOp::Mul, a[i][k], b[k][j]);
                    acc = g.frame_bin(BinOp::Add, acc, p);
                }
                acc
            })
        })
    };
    let composed = mul3(&mut g, r_skew, rz);
    let ctx = Ctx { t_span: Some((0.0, 2.0)), ..Ctx::new(1.0, vec![0.5]) };
    let wound = own_turn(&g, &composed, &ctx, |n| g.depends_on(n, |v| v == Var::T)).expect("skew own_turn");
    assert_eq!(wound, vec![(t, -1)]);
    let composed_t = std::array::from_fn(|i| std::array::from_fn(|j| composed[j][i]));
    let id = mul3(&mut g, composed_t, composed);
    for i in 0..3 {
        for j in 0..3 {
            let (c, d) = nearly_constant(&g, id[i][j], &ctx).expect("skew nearly_constant");
            let want = if i == j { 1.0 } else { 0.0 };
            assert!((c - want).abs() < 1e-12 && d < 1e-12, "({i},{j}): {c} within {d}");
        }
    }
    let t2 = g.un(UnOp::Square, t);
    let one_t2 = g.add(one, t2);
    let denom_t = g.un(UnOp::Sqrt, one_t2);
    let div_t = g.bin(BinOp::Div, ct, denom_t);
    assert_eq!(nearly_constant(&g, div_t, &ctx), None);
    let p0 = g.var(Var::Param(0));
    let zero_real = g.un_real(UnOp::Sqrt, zero);
    let div_zero = g.bin_real(BinOp::Div, ct, zero_real);
    assert_eq!(nearly_constant(&g, div_zero, &ctx), None);
    let huge = g.constant(1e308);
    let ten = g.constant(10.0);
    let inf_const = g.bin_real(BinOp::Mul, huge, ten);
    let div_inf_const = g.bin_real(BinOp::Div, ct, inf_const);
    assert_eq!(nearly_constant(&g, div_inf_const, &ctx), None);
    let half_huge = g.bin_real(BinOp::Mul, huge, p0);
    let inf_real = g.bin_real(BinOp::Mul, half_huge, ten);
    let iv_inf = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(&g, inf_real), &ctx, [I::point(0.0); 3], None);
    assert!(!iv_inf.lo.is_finite() || !iv_inf.hi.is_finite(), "expected non-finite interval: {iv_inf:?}");
    let div_inf_real = g.bin_real(BinOp::Div, ct, inf_real);
    assert_eq!(nearly_constant(&g, div_inf_real, &ctx), None);
    let three = g.constant(3.0);
    let p0_over_3 = g.bin_real(BinOp::Div, p0, three);
    let p0_back = g.bin_real(BinOp::Mul, p0_over_3, three);
    let round_err = g.bin_real(BinOp::Sub, p0_back, p0);
    let tiny = g.constant(1e-20);
    let straddle = g.bin_real(BinOp::Add, round_err, tiny);
    let iv_straddle = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(&g, straddle), &ctx, [I::point(0.0); 3], None);
    assert!(iv_straddle.lo < 0.0 && iv_straddle.hi > 0.0, "expected straddling-zero interval: {iv_straddle:?}");
    let div_straddle = g.bin_real(BinOp::Div, ct, straddle);
    assert_eq!(nearly_constant(&g, div_straddle, &ctx), None);
    let p_sq = g.un_real(UnOp::Square, p0);
    let one_p_sq = g.bin_real(BinOp::Add, one, p_sq);
    let p_len = g.un_real(UnOp::Sqrt, one_p_sq);
    let p_div = g.bin_real(BinOp::Div, p0, p_len);
    let ranged = ctx.clone().with_band(0, (0.2, 0.8));
    assert_eq!(nearly_constant(&g, p_div, &ranged), None);
    let (c, d) = nearly_constant(&g, p_div, &ctx).expect("fixed param");
    let want = 0.5 / 1.25f64.sqrt();
    assert!((c - want).abs() < 1e-14 && d < 1e-14, "{c} within {d}");
}

#[test]
fn moved_moments_are_the_moved_body_s() {
    let local = box_moments(2.5, [3.0, 1.0, 0.5], [3.0, 2.0, 1.0]);
    let rg = Rigid { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [1.0, 2.0, 3.0] };
    let world = box_moments(2.5, [0.0, 5.0, 3.5], [2.0, 3.0, 1.0]);
    let moved = rg.moments(&local);
    assert!(close(&moved.about([0.0; 3]).m, &world.m, 1e-14), "{moved:?} vs {world:?}");
    let p = mass_props(&moved).unwrap();
    let (a, b, c) = (2.0, 3.0, 1.0);
    let want = [2.5 * (b * b + c * c) / 3.0, 2.5 * (a * a + c * c) / 3.0, 2.5 * (a * a + b * b) / 3.0];
    assert!(close(&p.center, &[0.0, 5.0, 3.5], 1e-14));
    assert!(close(&[p.inertia[0][0], p.inertia[1][1], p.inertia[2][2]], &want, 1e-12), "{:?}", p.inertia);
    let mut sorted = want;
    sorted.sort_by(f64::total_cmp);
    assert!(close(&p.principal_moments, &sorted, 1e-12), "{:?}", p.principal_moments);
    assert!(p.principal_axes[0][1].abs() > 1.0 - 1e-12, "{:?}", p.principal_axes);
    assert!(mass_props(&Moments { about: [0.0; 3], m: [0.0; 10] }).is_none());
    let neg = Moments { about: world.about, m: world.m.map(|x| -x) };
    let n = mass_props(&neg).unwrap();
    assert!(n.mass == -2.5 && close(&n.center, &p.center, 1e-14), "{n:?}");
    assert!(close(&n.principal_moments, &sorted.map(|x| -x).into_iter().rev().collect::<Vec<_>>(), 1e-12), "{n:?}");
}

#[test]
fn a_distant_body_keeps_its_moments() {
    let far = 1e8;
    let local = box_moments(0.001, [0.0; 3], [0.5; 3]);
    let rg = Rigid { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [far; 3] };
    let one = rg.moments(&local);
    let two = one.plus(&Rigid { t: [far + 1.0, far, far], ..rg }.moments(&local));
    let p = mass_props(&one).unwrap();
    assert!(close(&p.center, &[far; 3], 1e-15) && close(&p.principal_moments, &[1.0 / 6000.0; 3], 1e-12), "{p:?}");
    let q = mass_props(&two).unwrap();
    let across = 2.0 * (1.0 / 6000.0 + 0.001 * 0.25);
    assert!(close(&q.principal_moments, &[2.0 / 6000.0, across, across], 1e-12), "{q:?}");
}

#[test]
fn moved_box_rounds_outward() {
    let rg = Rigid { t: [0.1, 0.0, 0.0], ..Rigid::IDENTITY };
    let (lo, hi) = rg.aabb([0.7; 3], [0.7; 3]);
    assert!(lo[0] <= 0.1 + 0.7 && hi[0] > 0.1 + 0.7, "{lo:?} {hi:?}");
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let rg = Rigid { r: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], t: [5.0, -2.0, 7.0] };
    let (blo, bhi) = ([-1.0, 0.0, -2.0], [4.0, 3.0, 2.0]);
    let (lo, hi) = rg.aabb(blo, bhi);
    let corners: Vec<V3> = (0..8).map(|k| rg.apply([[blo[0], bhi[0]][k & 1], [blo[1], bhi[1]][(k >> 1) & 1], [blo[2], bhi[2]][(k >> 2) & 1]])).collect();
    for i in 0..3 {
        let (a, b) = corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), w| (a.min(w[i]), b.max(w[i])));
        assert!(lo[i] <= a && b <= hi[i] && a - lo[i] < 1e-14 && hi[i] - b < 1e-14, "{i}: {lo:?} {hi:?} vs {a} {b}");
    }
    let b = ([f64::NEG_INFINITY, 0.25, -3.0], [1.0, 1.0, 1.5]);
    assert_eq!(Rigid::IDENTITY.aabb(b.0, b.1), b);
    let quarter = Rigid { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [1.0, 2.0, 3.0] };
    assert_eq!(quarter.aabb(b.0, b.1), ([0.0, f64::NEG_INFINITY, 0.0], [0.75, 3.0, 4.5]));
}

#[test]
fn turn_bounds_hold_rotations_and_their_floats() {
    use ink_core::eval::ParamSpans;
    let mut g = Graph::new();
    let (zero, one) = (g.constant(0.0), g.constant(1.0));
    let turn = |g: &mut Graph, axis: usize| {
        let a = g.var(Var::Param(0));
        let k = g.constant(std::f64::consts::PI / 180.0);
        let r = g.mul(a, k);
        let (c, s) = (g.un(UnOp::Cos, r), g.un(UnOp::Sin, r));
        let (omc, ns) = (g.sub(one, c), g.neg(s));
        let on = g.add(omc, c);
        let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut m = [[zero; 3]; 3];
        m[axis][axis] = on;
        (m[i][i], m[i][j], m[j][i], m[j][j]) = (c, ns, s, c);
        m
    };
    let product = |g: &mut Graph, a: [[NodeId; 3]; 3], b: [[NodeId; 3]; 3]| -> [[NodeId; 3]; 3] {
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let mut e = g.constant(0.0);
                for k in 0..3 {
                    let p = g.mul(a[i][k], b[k][j]);
                    e = g.add(e, p);
                }
                e
            })
        })
    };
    let whole = Ctx { p_spans: ParamSpans::new([(0, (0.0, 360.0))]), ..Ctx::new(0.0, vec![0.0]) };
    let rz = turn(&mut g, 2);
    assert_eq!(turn_bounds(&g, &rz, &whole), Some(TurnBounds { det: I::point(1.0), skew: 0.0 }));
    let cs = g.mul(rz[0][0], rz[0][0]);
    let ss = g.mul(rz[1][0], rz[1][0]);
    let plain = g.add(cs, ss);
    let plain = ink_core::eval::eval_interval(&ink_core::tape::Tape::new(&g, plain), &whole, [I::ENTIRE; 3], None);
    assert!(plain.lo <= 0.0 && plain.hi >= 2.0, "{plain:?}");
    let a = f64::from_bits(30f64.to_radians().cos().to_bits() & !((1u64 << 27) - 1));
    let exact = a * a + 0.25;
    assert!(exact != 1.0 && a.mul_add(a, 0.25) == exact, "{exact}");
    let (ca, cb, nb) = (g.constant(a), g.constant(0.5), g.constant(-0.5));
    let floats = [[ca, nb, zero], [cb, ca, zero], [zero, zero, one]];
    let rx = turn(&mut g, 0);
    let r = product(&mut g, floats, rx);
    let b = turn_bounds(&g, &r, &whole).unwrap();
    assert!(b.det.contains(exact) && b.det.hi - b.det.lo < 1e-14, "{b:?}");
    assert!(b.skew >= (exact - 1.0).abs() && b.skew < 1e-7, "{b:?}");
    assert_eq!(constant_over(&g, rz[2][2], &whole), Some(1.0));
    let p = g.var(Var::Param(0));
    let e = g.un(UnOp::Exp, p);
    let e1 = g.add(e, one);
    let cancels = g.sub(e1, e);
    let up_to = |hi: f64| Ctx { p_spans: ParamSpans::new([(0, (0.0, hi))]), ..Ctx::new(0.0, vec![0.0]) };
    assert_eq!((constant_over(&g, cancels, &up_to(1.0)), constant_over(&g, cancels, &up_to(1000.0))), (Some(1.0), None));
    let (two, z) = (g.constant(2.0), zero);
    let stretch = [[two, z, z], [z, one, z], [z, z, one]];
    let r = product(&mut g, stretch, rz);
    let b = turn_bounds(&g, &r, &whole).unwrap();
    assert!(b.det.contains(2.0) && b.det.hi - b.det.lo < 1e-14 && b.skew >= 3.0, "{b:?}");
    {
        use ink_core::eval::eval_interval;
        use ink_core::tape::Tape;
        let mut g = Graph::new();
        let (zero, one) = (g.constant(0.0), g.constant(1.0));
        let p = g.var(Var::Param(0));
        let p1 = g.add(p, one);
        let d = g.sub(p1, p);
        let at = |v: f64, ranged: bool| Ctx { p_spans: ParamSpans::new(ranged.then_some((0, (v, v)))), ..Ctx::new(0.0, vec![v]) };
        let bound = |n: NodeId, ctx: &Ctx| eval_interval(&Tape::new(&g, n), ctx, [I::ENTIRE; 3], None);
        assert_eq!((bound(d, &at(1e16, false)), constant_over(&g, d, &at(1e16, false))), (I::point(0.0), Some(0.0)));
        assert!(bound(d, &at(1e16, true)).contains(1.0) && constant_over(&g, d, &at(1e16, true)) == Some(1.0));
        let (c, s) = (g.un(UnOp::Cos, p), g.un(UnOp::Sin, p));
        let ns = g.neg(s);
        let r = [[c, ns, zero], [s, c, zero], [zero, zero, one]];
        let (cf, sf) = (1f64.cos(), 1f64.sin());
        let (a1, b1) = (cf * cf, sf * sf);
        let (a2, b2) = (cf.mul_add(cf, -a1), sf.mul_add(sf, -b1));
        let s1 = a1 + b1;
        let e1 = (a1 - (s1 - (s1 - a1))) + (b1 - (s1 - a1));
        // `s1` is within 2x of 1.0, so `s1 - 1.0` is exact by Sterbenz's lemma.
        let defect = (s1 - 1.0) + e1 + a2 + b2;
        assert!(defect > 4.8e-17 && defect < 4.9e-17, "{defect}");
        let b = turn_bounds(&g, &r, &at(1.0, false)).unwrap();
        assert!(b.det.lo <= 1.0 && b.det.hi > 1.0 && b.det.hi - b.det.lo < 1e-15 && b.skew >= defect && b.skew < 1e-15, "{b:?}");
        assert_eq!(turn_bounds(&g, &r, &at(1.0, true)), Some(TurnBounds { det: I::point(1.0), skew: 0.0 }));
    }
}

#[test]
fn quotients_by_constants_are_read() {
    use ink_core::eval::ParamSpans;
    let mut g = Graph::new();
    let a = g.var(Var::Param(0));
    let (m5, c24, k) = (g.constant(-5.0), g.constant(24.0), g.constant(5.0 / 24.0));
    let n = g.mul(m5, a);
    let q = g.bin(BinOp::Div, n, c24);
    let p = g.mul(k, a);
    let sum = g.add(q, p);
    let (four, three) = (g.constant(4.0), g.constant(3.0));
    let quarter = g.bin(BinOp::Div, a, four);
    let x = g.mul(three, quarter);
    let c = g.constant(0.75);
    let y = g.mul(c, a);
    let exact = g.sub(x, y);
    let ctx = Ctx { p_spans: ParamSpans::new([(0, (0.0, 1e5))]), ..Ctx::new(0.0, vec![0.0]) };
    let mut read = Reading::new(&g, &ctx);
    let p = read.poly(sum).unwrap();
    let b = bound(&g, &ctx, &read.finite().unwrap(), &mut HashMap::new(), p).unwrap();
    assert!(interval::mag(b) < 1e-9, "{b:?}");
    assert_eq!(constant_over(&g, exact, &ctx), Some(0.0));
}

#[test]
fn frame_delta_cancels_a_motion_the_frame_and_world_share() {
    let mut g = Graph::new();
    let (zero, one) = (g.constant(0.0), g.constant(1.0));
    let t = g.var(Var::T);
    let mut x = zero;
    for (k, n) in [(1000.0, 3), (-1500.0, 4), (600.0, 5)] {
        let mut p = g.constant(k);
        for _ in 0..n {
            p = g.mul(p, t);
        }
        x = g.add(x, p);
    }
    let id = [[one, zero, zero], [zero, one, zero], [zero, zero, one]];
    let (sn, cs) = 30f64.to_radians().sin_cos();
    let (c, sp, sm) = (g.constant(cs), g.constant(sn), g.constant(-sn));
    let r = [[c, sm, zero], [sp, c, zero], [zero, zero, one]];
    let q = [g.constant(3.7), g.constant(0.1), zero];
    let entries = |r: [[NodeId; 3]; 3], t: [NodeId; 3]| -> [NodeId; 12] { std::array::from_fn(|n| if n < 9 { r[n / 3][n % 3] } else { t[n - 9] }) };
    let world = |g: &mut Graph, x: NodeId| -> [NodeId; 12] {
        let w: [NodeId; 3] = std::array::from_fn(|i| if i == 0 { g.add(q[0], x) } else { q[i] });
        entries(r, w)
    };
    let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let (s, qe) = (entries(id, [x, zero, zero]), entries(r, q));
    let w = world(&mut g, x);
    let (m, d) = frame_delta(&g, &ctx, &s, &qe, &w).unwrap();
    assert!(m.iter().chain(&d).all(|e| interval::mag(*e) < 1e-12), "{m:?} {d:?}");
    let further = g.add(x, one);
    let w = world(&mut g, further);
    let (_, d) = frame_delta(&g, &ctx, &s, &qe, &w).unwrap();
    let length = d.iter().map(|e| e.mid() * e.mid()).sum::<f64>().sqrt();
    assert!((length - 1.0).abs() < 1e-9, "{d:?}");
}

#[test]
fn frame_delta_collapses_constant_real_rotations_under_moving_turn() {
    let mut g = Graph::new();
    let (zero, one) = (g.constant(0.0), g.constant(1.0));
    let t = g.var(Var::T);
    let sixty = g.constant(60f64.to_radians());
    let ang = g.mul(sixty, t);
    let (c, s) = (g.un(UnOp::Cos, ang), g.un(UnOp::Sin, ang));
    let ns = g.neg(s);
    let rz_t = [[c, ns, zero], [s, c, zero], [zero, zero, one]];
    let deg30 = g.constant(30.0);
    let [s1, c1] = g.turn_components(deg30);
    let ns1 = g.neg(s1);
    let r_a = [[c1, ns1, zero], [s1, c1, zero], [zero, zero, one]];
    let three = g.constant(3.0);
    let two = g.constant(2.0);
    let sq3 = g.un_real(UnOp::Sqrt, three);
    let c2 = g.bin_real(BinOp::Div, sq3, two);
    let s2 = g.bin_real(BinOp::Div, one, two);
    let ns2 = g.un_real(UnOp::Neg, s2);
    let r_b = [[c2, ns2, zero], [s2, c2, zero], [zero, zero, one]];
    let mat_mul = |g: &mut Graph, a: [[NodeId; 3]; 3], b: [[NodeId; 3]; 3]| -> [[NodeId; 3]; 3] {
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let mut acc = g.constant(0.0);
                for k in 0..3 {
                    let p = g.bin_real(BinOp::Mul, a[i][k], b[k][j]);
                    acc = g.bin_real(BinOp::Add, acc, p);
                }
                acc
            })
        })
    };
    let fa = mat_mul(&mut g, r_a, rz_t);
    let xf = mat_mul(&mut g, r_b, rz_t);
    let fa_t = std::array::from_fn(|i| std::array::from_fn(|j| fa[j][i]));
    let rel = mat_mul(&mut g, fa_t, xf);
    let id = [[one, zero, zero], [zero, one, zero], [zero, zero, one]];
    let entries = |r: [[NodeId; 3]; 3]| -> [NodeId; 12] { std::array::from_fn(|n| if n < 9 { r[n / 3][n % 3] } else { zero }) };
    let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let (m, d) = frame_delta(&g, &ctx, &entries(rel), &entries(id), &entries(id)).unwrap();
    assert!(m.iter().chain(&d).all(|e| interval::mag(*e) < 1e-12), "{m:?} {d:?}");
}

#[test]
fn a_deadline_during_frame_cancellation_stops_before_the_next_node() {
    let mut g = Graph::new();
    let (t, x) = (g.var(Var::T), g.var(Var::X));
    let sum = g.add(t, x);
    let root = g.sub(sum, t);
    let ctx = Ctx { t_span: Some((0., 1.)), ..Ctx::new(0., vec![]) };
    let expired = std::cell::Cell::new(false);
    let reads = |v| {
        assert!(!expired.replace(true), "kept traversing after timeout");
        v == Var::T
    };
    let map = cancelled_until(&mut g, &[root], &ctx, &reads, || expired.get());
    assert!(expired.get() && map.is_empty());
    assert!(cancelled(&mut g, &[root], &ctx, &|v| v == Var::T).contains_key(&root));
}

#[test]
fn a_closed_motion_is_rejected_before_expansion_unless_coefficients_can_widen() {
    let mut g = Graph::new();
    let (a, b, t) = (g.constant(2f64.powi(-600)), g.constant(2f64.powi(-480)), g.var(Var::T));
    let ctx = Ctx { t_span: Some((0., 1.)), ..Ctx::new(0.5, vec![]) };
    // Both powers go from zero to one. Their difference moves in between.
    let u = (0..6).fold(t, |n, _| g.un(UnOp::Square, n));
    let v = g.un(UnOp::Square, u);
    let path = g.sub(u, v);
    let mut read = Reading::new(&g, &ctx);
    let mut values = HashMap::new();
    for n in g.reachable(&[path]) {
        values.insert(n, read.probe(n, true, &values));
    }
    assert!(values[&path].varies());

    // Scaled by 2^-1080, both coefficients are enclosed by bands touching
    // zero. Keep the original rewrite with those bands, including its time read.
    let mut scale = |n| {
        let x = g.mul(n, a);
        g.mul(x, b)
    };
    let (u, v) = (scale(u), scale(v));
    let path = g.sub(u, v);
    let same = cancelled(&mut g, &[path], &ctx, &|v| v == Var::T);
    assert!(g.depends_on_t(same[&path]));
}

#[test]
fn what_rides_together_is_cancelled_and_nothing_else_is_rewritten() {
    let mut g = Graph::new();
    let (x, y, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::T));
    let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let reads = |v: Var| v == Var::T;
    let moves = |g: &Graph, n: NodeId| g.depends_on(n, |v| v == Var::T);
    let (fifty, two) = (g.constant(50.0), g.constant(2.0));
    let sq = g.un(UnOp::Square, t);
    let u = g.mul(fifty, sq);
    let at = g.add(x, u);
    let s = g.sub(at, u);
    let d = g.bin(BinOp::Div, s, two);
    let f = g.un(UnOp::Floor, d);
    let k = g.mul(two, f);
    let tooth = g.sub(s, k);
    let same = cancelled(&mut g, &[tooth], &ctx, &reads);
    let still = g.replace_equal(tooth, &same);
    assert!(moves(&g, tooth) && !moves(&g, still));
    let tape = |g: &Graph, n: NodeId| ink_core::tape::Tape::new(g, n);
    let b = [I::new(3.1, 3.2), I::point(0.0), I::point(0.0)];
    let v = ink_core::eval::eval_interval(&tape(&g, still), &ctx, b, None);
    assert!(v.lo >= 1.1 - 1e-12 && v.hi <= 1.2 + 1e-12, "{v:?}");
    let r = g.constant(6.366197723675814);
    let a = g.bin(BinOp::Div, u, r);
    let back = g.mul(a, r);
    let s = g.sub(at, back);
    let same = cancelled(&mut g, &[s], &ctx, &reads);
    let nearly = g.replace_equal(s, &same);
    let v = ink_core::eval::eval_interval(&tape(&g, nearly), &ctx, b, None);
    assert!(nearly != s && v.lo >= 3.1 - 1e-9 && v.hi <= 3.2 + 1e-9, "{v:?}");
    let ahead = g.constant(1.02);
    let more = g.mul(ahead, u);
    let s = g.sub(at, more);
    assert!(cancelled(&mut g, &[s], &ctx, &reads).is_empty());
    let (c, sn) = (g.un(UnOp::Cos, t), g.un(UnOp::Sin, t));
    let (xc, ys) = (g.mul(x, c), g.mul(y, sn));
    let turned = g.sub(xc, ys);
    assert!(cancelled(&mut g, &[turned], &ctx, &reads).is_empty());
    let far = Ctx { t_span: Some((0.0, 4.0)), ..Ctx::new(0.5, vec![]) };
    let (one, less) = (g.constant(1.0), g.sub(t, two));
    let pole = g.bin(BinOp::Div, one, less);
    let with = g.add(x, pole);
    let s = g.sub(with, pole);
    assert!(cancelled(&mut g, &[s], &far, &reads).is_empty());
}

#[test]
fn a_sum_cancelled_is_written_within_the_rounding_of_what_it_cancelled() {
    // (A + 4) - A with A = 2^56 cos(t / 2^60): 4 in real numbers, and 0 in the floats
    // the evaluator computes, where A + 4 rounds to A.
    let mut g = Graph::new();
    let (x, t) = (g.var(Var::X), g.var(Var::T));
    let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let reads = |v: Var| v == Var::T;
    let (big, slow, four) = (g.constant(2f64.powi(56)), g.constant(2f64.powi(-60)), g.constant(4.0));
    let angle = g.mul(slow, t);
    let c = g.un(UnOp::Cos, angle);
    let a = g.mul(big, c);
    let a4 = g.add(a, four);
    let k = g.sub(a4, a);
    let tape = |g: &Graph, n: NodeId| ink_core::tape::Tape::new(g, n);
    let at = Ctx::new(0.5, vec![]);
    assert_eq!(ink_core::eval::eval_point(&tape(&g, k), &at, [0.0; 3]), 0.0);
    let same = cancelled(&mut g, &[k], &ctx, &reads);
    let still = g.replace_equal(k, &same);
    let v = ink_core::eval::eval_interval(&tape(&g, still), &ctx, [I::point(0.0); 3], None);
    assert!(still != k && !g.depends_on(still, reads), "written with no t");
    assert!(v.lo <= 0.0 && 4.0 <= v.hi && v.hi - v.lo < 1e3, "{v:?}");
    // A coordinate has no bounds, so what rides it is within roundings of its own size:
    // tight near the origin, and wide where the coordinate is.
    let (fifty, sq) = (g.constant(50.0), g.un(UnOp::Square, t));
    let u = g.mul(fifty, sq);
    let at_x = g.add(x, u);
    let s = g.sub(at_x, u);
    let same = cancelled(&mut g, &[s], &ctx, &reads);
    let still = g.replace_equal(s, &same);
    let near = ink_core::eval::eval_interval(&tape(&g, still), &ctx, [I::new(3.0, 3.0), I::point(0.0), I::point(0.0)], None);
    let far = ink_core::eval::eval_interval(&tape(&g, still), &ctx, [I::new(1e20, 1e20), I::point(0.0), I::point(0.0)], None);
    assert!(near.lo < 3.0 && 3.0 < near.hi && near.hi - near.lo < 1e-12, "{near:?}");
    assert!(far.hi - far.lo > 1e4 && far.hi - far.lo < 1e8, "{far:?}");
    // Two of them multiplied have no bound to write: the sum is left as it is.
    let xx = g.mul(x, x);
    let with = g.add(xx, u);
    let s = g.sub(with, u);
    assert!(cancelled(&mut g, &[s], &ctx, &reads).is_empty());
}

#[test]
fn turn_bounds_refuse_powers_past_their_type() {
    use ink_core::eval::ParamSpans;
    let mut g = Graph::new();
    let zero = g.constant(0.0);
    let a = g.var(Var::Param(0));
    let c = g.un(UnOp::Cos, a);
    let ctx = Ctx { p_spans: ParamSpans::new([(0, (0.5, 0.6))]), ..Ctx::new(0.0, vec![0.55]) };
    let scaled = |g: &mut Graph, k: usize| {
        let e = (1..k).fold(c, |e, _| g.mul(e, c));
        [[e, zero, zero], [zero, e, zero], [zero, zero, e]]
    };
    let r = scaled(&mut g, 85);
    let b = turn_bounds(&g, &r, &ctx).unwrap();
    assert!(b.det.lo <= 0.6f64.cos().powi(255) && 0.5f64.cos().powi(255) <= b.det.hi && b.det.hi < 1e-14, "{b:?}");
    for k in [86, 128] {
        let r = scaled(&mut g, k);
        assert_eq!(turn_bounds(&g, &r, &ctx), None, "{k}");
    }
}

#[test]
fn turns_composed_are_as_near_rotations_as_their_factors() {
    type M = [[f64; 3]; 3];
    let mul = |a: &M, b: &M| -> M { std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum())) };
    let skew = |a: &M| {
        let e = |i: usize, j: usize| (0..3).map(|k| a[k][i] * a[k][j]).sum::<f64>() - if i == j { 1.0 } else { 0.0 };
        (0..3).map(|i| (0..3).map(|j| e(i, j).abs()).sum::<f64>()).fold(0.0, f64::max)
    };
    let det = ink_core::v3::det3;
    let id: M = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1.0 } else { 0.0 }));
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut rand = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    };
    let exact = TurnBounds { det: I::point(1.0), skew: 0.0 };
    assert_eq!(TurnBounds::composed(&[exact; 5]), exact);
    for trial in 0..300 {
        let size = [1e-6, 1e-4, 1e-2, 1e-1][trial % 4];
        let scale = trial % 5 == 0;
        let (mut p, mut factors) = (id, Vec::new());
        for _ in 0..1 + trial % 8 {
            let v = [rand(), rand(), rand()];
            let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let u = v.map(|x| x / n);
            let (s, c) = (3.0 * rand()).sin_cos();
            let turn: M = std::array::from_fn(|i| {
                std::array::from_fn(|j| {
                    let cross = match (i, j) {
                        (0, 1) => -u[2],
                        (1, 0) => u[2],
                        (0, 2) => u[1],
                        (2, 0) => -u[1],
                        (1, 2) => -u[0],
                        (2, 1) => u[0],
                        _ => 0.0,
                    };
                    (1.0 - c) * u[i] * u[j] + s * cross + if i == j { c } else { 0.0 }
                })
            });
            let off: M = std::array::from_fn(|i| std::array::from_fn(|j| id[i][j] + size * if scale { id[i][j] } else { rand() }));
            let f = mul(&turn, &off);
            let d = det(&f);
            factors.push(TurnBounds { det: I::new(d - 1e-12, d + 1e-12), skew: skew(&f) * (1.0 + 1e-9) + 1e-15 });
            p = mul(&p, &f);
        }
        let b = TurnBounds::composed(&factors);
        assert!(skew(&p) <= b.skew && b.det.contains(det(&p)), "{trial}: {} {:?} {b:?}", skew(&p), det(&p));
        assert!(!scale || b.skew <= 2.0 * skew(&p) * (1.0 + 1e-6) + 1e-12, "{trial}: {} {b:?}", skew(&p));
    }
}

#[test]
fn an_isometry_is_a_rotation_with_a_finite_translation_over_the_scope() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let k = g.constant(std::f64::consts::TAU);
    let a = g.mul(k, t);
    let (c, s, z, o) = (g.un(UnOp::Cos, a), g.un(UnOp::Sin, a), g.constant(0.0), g.constant(1.0));
    let ns = g.neg(s);
    let r = [[c, ns, z], [s, c, z], [z, z, o]];
    let half = g.constant(0.5);
    let d = g.sub(t, half);
    let sq = g.un(UnOp::Square, d);
    let far = g.un(UnOp::Ln, sq);
    let two = g.constant(2.0);
    let scaled = r.map(|row| row.map(|n| if n == z || n == o { n } else { g.mul(two, n) }));
    let scope = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    assert!(Isometry::over(&g, &r, &[t, z, z], &scope).is_some());
    assert!(Isometry::over(&g, &r, &[far, z, z], &scope).is_none());
    assert!(Isometry::over(&g, &scaled, &[t, z, z], &scope).is_none());
}

#[test]
fn constant_turns_composed_stay_exactly_rigid() {
    let mut g = Graph::new();
    let (zero, one) = (g.constant(0.0), g.constant(1.0));
    let turn = |g: &mut Graph, deg: f64| {
        let a = g.constant(deg);
        let [s, c] = g.turn_components(a);
        let ns = g.neg(s);
        [[c, ns, zero], [s, c, zero], [zero, zero, one]]
    };
    let then = |g: &mut Graph, a: [[NodeId; 3]; 3], b: [[NodeId; 3]; 3]| -> [[NodeId; 3]; 3] {
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let mut acc = g.constant(0.0);
                for k in 0..3 {
                    let p = g.frame_bin(BinOp::Mul, b[i][k], a[k][j]);
                    acc = g.frame_bin(BinOp::Add, acc, p);
                }
                acc
            })
        })
    };
    let scope = Ctx::new(0.0, vec![]);
    let rigid = TurnBounds { det: I::point(1.0), skew: 0.0 };
    for (a, b) in [(30.0, 30.0), (30.0, -30.0), (45.0, 45.0), (30.0, 45.0), (17.0, 23.0), (-60.0, 15.0)] {
        let (ra, rb) = (turn(&mut g, a), turn(&mut g, b));
        let r = then(&mut g, ra, rb);
        assert_eq!(turn_bounds(&g, &r, &scope), Some(rigid), "{a} then {b}");
        let r3 = then(&mut g, r, ra);
        assert_eq!(turn_bounds(&g, &r3, &scope), Some(rigid), "{a} then {b} then {a}");
    }
}

#[test]
fn cancelled_rejects_overflowing_polynomial_coefficient_without_panicking() {
    // t^3 over [0, 2^-300] multiplied by 2^300 four times stays finite when evaluated,
    // while its expanded coefficient 2^1200 overflows f64: must not panic in Graph::within.
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let t2 = g.mul(t, t);
    let mut a = g.mul(t2, t);
    let scale = g.constant(2f64.powi(300));
    for _ in 0..4 {
        a = g.mul(a, scale);
    }
    let four = g.constant(4.0);
    let a4 = g.add(a, four);
    let expr = g.sub(a4, a);
    let ctx = Ctx { t_span: Some((0.0, 2f64.powi(-300))), ..Ctx::new(0.0, vec![]) };
    let map = cancelled(&mut g, &[expr], &ctx, &|v| v == Var::T);
    assert!(map.is_empty(), "overflowing polynomial must not be rewritten: {map:?}");
}

#[test]
fn co_rotating_phase_offset_and_negated_turns_cancel_to_constants() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let speed = g.constant(360.0);
    let theta = g.mul(speed, t);
    let phase = g.constant(30.0);
    let shifted = g.add(phase, theta);
    let neg_shifted = g.neg(shifted);
    let turn = |g: &mut Graph, deg: NodeId| -> [[NodeId; 3]; 3] {
        let [s, c] = g.turn_components(deg);
        let ns = g.neg(s);
        let (z, o) = (g.constant(0.0), g.constant(1.0));
        [[c, ns, z], [s, c, z], [z, z, o]]
    };
    let dot = |g: &mut Graph, u: [NodeId; 3], w: [NodeId; 3]| -> NodeId {
        let p0 = g.bin_real(BinOp::Mul, u[0], w[0]);
        let p1 = g.bin_real(BinOp::Mul, u[1], w[1]);
        let p2 = g.bin_real(BinOp::Mul, u[2], w[2]);
        let s = g.bin_real(BinOp::Add, p0, p1);
        g.bin_real(BinOp::Add, s, p2)
    };
    let col = |m: &[[NodeId; 3]; 3], j: usize| [m[0][j], m[1][j], m[2][j]];
    let rx = |g: &mut Graph, sgn: f64| -> [[NodeId; 3]; 3] {
        let (z, o, s, ns) = (g.constant(0.0), g.constant(1.0), g.constant(sgn), g.constant(-sgn));
        [[o, z, z], [z, z, ns], [z, s, z]]
    };
    let mat_mul = |g: &mut Graph, a: [[NodeId; 3]; 3], b: [[NodeId; 3]; 3]| -> [[NodeId; 3]; 3] { std::array::from_fn(|i| std::array::from_fn(|j| dot(g, a[i], col(&b, j)))) };
    let (r_a, r_b, r_c) = (turn(&mut g, theta), turn(&mut g, shifted), turn(&mut g, neg_shifted));
    let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };

    // Phase-offset co-rotation: Rz(theta)^T * Rz(30 + theta) = Rz(30) (t-independent).
    let rel_ab: Vec<NodeId> = (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).map(|(i, j)| dot(&mut g, col(&r_a, i), col(&r_b, j))).collect();
    let out_ab = simplified(&mut g, &rel_ab, &ctx).expect("phase-offset turns simplify");
    assert!(out_ab.iter().all(|&n| !g.depends_on_t(n)), "theta must cancel out of phase-offset co-rotation");
    let c30 = 30f64.to_radians().cos();
    let s30 = 30f64.to_radians().sin();
    let want = [c30, -s30, 0.0, s30, c30, 0.0, 0.0, 0.0, 1.0];
    for (i, (&n, w)) in out_ab.iter().zip(want).enumerate() {
        let v = ink_core::eval::eval_point(&ink_core::tape::Tape::new(&g, n), &Ctx::new(0.37, vec![]), [0.0; 3]);
        assert!((v - w).abs() < 1e-12, "entry {i}: {v} vs {w}");
    }

    // Opposite-axis co-rotation: (Rx(-90)*Rz(30+theta))^T * (Rx(90)*Rz(-(30+theta))) = diag(1, -1, -1).
    let (rxm, rxp) = (rx(&mut g, -1.0), rx(&mut g, 1.0));
    let fa = mat_mul(&mut g, rxm, r_b);
    let xf = mat_mul(&mut g, rxp, r_c);
    let rel_ac: Vec<NodeId> = (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).map(|(i, j)| dot(&mut g, col(&fa, i), col(&xf, j))).collect();
    let out_ac = simplified(&mut g, &rel_ac, &ctx).expect("opposite-axis turns simplify");
    assert!(out_ac.iter().all(|&n| !g.depends_on_t(n)), "opposite-axis co-rotation must cancel t");
    let want_ac = [1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, -1.0];
    for (i, (&n, w)) in out_ac.iter().zip(want_ac).enumerate() {
        let v = ink_core::eval::eval_point(&ink_core::tape::Tape::new(&g, n), &Ctx::new(0.73, vec![]), [0.0; 3]);
        assert!((v - w).abs() < 1e-12, "opp entry {i}: {v} vs {w}");
    }

    // Different speeds (2*theta vs theta) must NOT cancel t.
    let two = g.constant(2.0);
    let twice = g.mul(two, theta);
    let r_2 = turn(&mut g, twice);
    let rel_diff: Vec<NodeId> = (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).map(|(i, j)| dot(&mut g, col(&r_a, i), col(&r_2, j))).collect();
    let out_diff = simplified(&mut g, &rel_diff, &ctx).expect("different speeds still read");
    assert!(out_diff.iter().any(|&n| g.depends_on_t(n)), "different speeds must retain t dependence");
}

#[test]
fn simplified_cancels_inexact_constant_frame_sums_across_two_drives() {
    use num_rational::BigRational as Q;
    // Direct check of exact-rational enclosure across exact, inexact, tiny, and huge values.
    let samples = [
        Q::from_integer(0.into()),
        Q::from_float(25.0).unwrap(),
        Q::from_float(-10.05).unwrap(),
        Q::from_float(40.0).unwrap() + Q::from_float(16.95).unwrap(),
        Q::new(1.into(), 3.into()),
        Q::new((-7).into(), 11.into()),
        Q::from_float(f64::MIN_POSITIVE).unwrap(),
        Q::from_float(f64::from_bits(1)).unwrap(),
        Q::from_float(f64::from_bits(1)).unwrap() / Q::from_integer(3.into()),
        Q::from_float(f64::MAX).unwrap() * Q::from_integer(2.into()),
        -Q::from_float(f64::MAX).unwrap() * Q::from_integer(2.into()),
    ];
    for q in &samples {
        let iv = poly::Coeff::from_rat_for_test(q.clone()).to_interval();
        assert!(iv.lo <= iv.hi, "{q}: {iv:?}");
        if iv.lo.is_finite() {
            assert!(Q::from_float(iv.lo).unwrap() <= *q, "lo > q for {q}: {iv:?}");
        }
        if iv.hi.is_finite() {
            assert!(*q <= Q::from_float(iv.hi).unwrap(), "hi < q for {q}: {iv:?}");
        }
        if iv.lo == iv.hi {
            assert_eq!(Q::from_float(iv.lo).unwrap(), *q);
        }
    }

    // Two-drive placement where fa.t[2] = frame_bin(Add, 40.0, 16.95) (a Node::Within over Node::Real)
    // and xf.t = fa.t + R_fa * [1.3, 2.7, 25.0]: R_fa^T * (xf.t - fa.t) must cancel both the
    // non-dyadic constant frame sum and both moving rotations exactly to [1.3, 2.7, 25.0].
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let c40 = g.constant(40.0);
    let c1695 = g.constant(16.95);
    let c25 = g.constant(25.0);
    let c13 = g.constant(1.3);
    let c27 = g.constant(2.7);
    let z_fa = g.frame_bin(BinOp::Add, c40, c1695);
    assert!(matches!(g.nodes[z_fa as usize], Node::Within(..)));
    let p = {
        let k = g.constant(1.5);
        g.mul(k, t)
    };
    let q = {
        let k = g.constant(3.0);
        g.mul(k, t)
    };
    let (cp, sp) = (g.un(UnOp::Cos, p), g.un(UnOp::Sin, p));
    let (cq, sq) = (g.un(UnOp::Cos, q), g.un(UnOp::Sin, q));
    let (z, o) = (g.constant(0.0), g.constant(1.0));
    let (nsp, nsq) = (g.neg(sp), g.neg(sq));
    let dot = |g: &mut Graph, u: [NodeId; 3], v: [NodeId; 3]| {
        let a = g.frame_bin(BinOp::Mul, u[0], v[0]);
        let b = g.frame_bin(BinOp::Mul, u[1], v[1]);
        let c = g.frame_bin(BinOp::Mul, u[2], v[2]);
        let s = g.frame_bin(BinOp::Add, a, b);
        g.frame_bin(BinOp::Add, s, c)
    };
    let col = |m: &[[NodeId; 3]; 3], j: usize| [m[0][j], m[1][j], m[2][j]];
    let rz_p = [[cp, nsp, z], [sp, cp, z], [z, z, o]];
    let rx_q = [[o, z, z], [z, cq, nsq], [z, sq, cq]];
    let r_fa: [[NodeId; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| dot(&mut g, rz_p[i], col(&rx_q, j))));
    let t_fa = [z, z, z_fa];
    let local = [c13, c27, c25];
    let t_xf: [NodeId; 3] = std::array::from_fn(|i| {
        let d = dot(&mut g, r_fa[i], local);
        g.frame_bin(BinOp::Add, t_fa[i], d)
    });
    let diff: [NodeId; 3] = std::array::from_fn(|i| g.bin_real(BinOp::Sub, t_xf[i], t_fa[i]));
    let rel_t: Vec<NodeId> = (0..3).map(|i| dot(&mut g, col(&r_fa, i), diff)).collect();
    let ctx = Ctx { t_span: Some((0.0, 4.0)), ..Ctx::new(2.0, vec![]) };
    let out = simplified(&mut g, &rel_t, &ctx).expect("inexact constant frame sum cancels cleanly");
    assert_eq!(out.iter().map(|&n| g.as_const(n)).collect::<Vec<_>>(), vec![Some(1.3), Some(2.7), Some(25.0)]);

    // A genuinely non-dyadic constant relative offset (40 + 16.95) still simplifies to a
    // static 1-ulp Within node with no time dependence.
    let shifted_t: [NodeId; 3] = std::array::from_fn(|i| {
        let d = dot(&mut g, r_fa[i], [z, z, z_fa]);
        g.frame_bin(BinOp::Add, t_fa[i], d)
    });
    let diff2: [NodeId; 3] = std::array::from_fn(|i| g.bin_real(BinOp::Sub, shifted_t[i], t_fa[i]));
    let rel_t2: Vec<NodeId> = (0..3).map(|i| dot(&mut g, col(&r_fa, i), diff2)).collect();
    let out2 = simplified(&mut g, &rel_t2, &ctx).expect("non-dyadic static offset simplifies");
    assert!(out2.iter().all(|&n| !g.depends_on_t(n)));
    let (mid, band) = g.enclosed_constant(out2[2]).expect("enclosed constant");
    assert!((mid - 56.95).abs() < 1e-13 && band.lo < band.hi && band.lo.next_up() == band.hi, "{mid} {band:?}");
}

#[test]
fn non_binary_real_offsets_cancel_exactly_in_simplified_and_constant_over() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let c = g.un(UnOp::Cos, t);
    let s = g.un(UnOp::Sin, t);
    let ctx = Ctx { t_span: Some((0.0, 4.0)), ..Ctx::new(0.5, vec![]) };

    // (40 + 16.95 + 25) - (40 + 16.95) == 25 exactly in real arithmetic.
    let a40 = g.constant(40.0);
    let a1695 = g.constant(16.95);
    let a25 = g.constant(25.0);
    let base_z = g.bin_real(BinOp::Add, a40, a1695);
    let top_z = g.bin_real(BinOp::Add, base_z, a25);
    let dz = g.bin_real(BinOp::Sub, top_z, base_z);
    assert_eq!(constant_over(&g, dz, &ctx), Some(25.0));

    // Rotating a difference whose static offset is (-10 + 10.05) must cancel the offset and t.
    let am10 = g.constant(-10.0);
    let a1005 = g.constant(10.05);
    let a30 = g.constant(30.0);
    let base_x = g.bin_real(BinOp::Add, am10, a1005);
    let cx = g.bin_real(BinOp::Mul, c, a30);
    let sx = g.bin_real(BinOp::Mul, s, a30);
    let xf_x = g.bin_real(BinOp::Add, base_x, cx);
    let dx = g.bin_real(BinOp::Sub, xf_x, base_x);
    let proj_x = {
        let p0 = g.bin_real(BinOp::Mul, c, dx);
        let p1 = g.bin_real(BinOp::Mul, s, sx);
        g.bin_real(BinOp::Add, p0, p1)
    };
    let out = simplified(&mut g, &[proj_x, dz], &ctx).expect("exact rational simplification succeeds");
    assert!(out.iter().all(|&n| !g.depends_on_t(n)), "moving terms must cancel");
    assert_eq!(constant_over(&g, out[0], &ctx), Some(30.0));
    assert_eq!(constant_over(&g, out[1], &ctx), Some(25.0));

    // Adversarial control: 0.1_f64 + 0.2_f64 != 0.3_f64 in real numbers (exact dyadics differ).
    let (p1, p2, p3) = (g.constant(0.1), g.constant(0.2), g.constant(0.3));
    let sum12 = g.bin_real(BinOp::Add, p1, p2);
    let diff = g.bin_real(BinOp::Sub, sum12, p3);
    assert_ne!(constant_over(&g, diff, &ctx), Some(0.0), "distinct dyadic reals must never cancel to 0");
    assert!(!same_entries_over(&g, &[sum12], &[p3], &ctx));

    // Associativity: ((a + b) + c) == (a + (b + c)) in exact real arithmetic, while a 1e-12 shift is not.
    let ab = g.bin_real(BinOp::Add, a40, a1695);
    let bc = g.bin_real(BinOp::Add, a1695, a25);
    let left_assoc = g.bin_real(BinOp::Add, ab, a25);
    let right_assoc = g.bin_real(BinOp::Add, a40, bc);
    let eps = g.constant(1e-12);
    let shifted = g.bin_real(BinOp::Add, right_assoc, eps);
    assert!(same_entries_over(&g, &[left_assoc], &[right_assoc], &ctx));
    assert!(!same_entries_over(&g, &[left_assoc], &[shifted], &ctx));
}
