use super::*;

#[test]
fn a_web_covers_the_ribs_steep_slope() {
    let mut g = Graph::new();
    let (y, z) = (g.var(Var::Y), g.var(Var::Z));
    let (five, two, cap_height) = (g.constant(5.0), g.constant(2.0), g.constant(2.75));
    let web = g.sub(y, five);
    let web = g.sub(web, two);
    let cap = g.sub(cap_height, z);
    let (slope_lo, slope_hi, skin) = (g.constant(-0.7072), g.constant(1.01), g.constant(0.05));
    let ctx = Ctx::new(0.0, vec![]);
    let lo = [-0.05, 6.95, 2.7];
    let hi = [0.05, 7.075, 2.8];
    let query = |g: &mut Graph, p| {
        let dp = g.derivative(p, Var::Z);
        let below = g.bin_real(BinOp::Sub, dp, slope_lo);
        let above = g.bin_real(BinOp::Sub, slope_hi, dp);
        let bad = g.min(below, above);
        let outside = g.neg(p);
        let inside_skin = g.sub(p, skin);
        let region = g.max(outside, inside_skin);
        let f = g.max(region, bad);
        Arc::new(Tape::new(g, f))
    };
    for protrusion in [0.0, 1e-3, 1e-5, 1e-7] {
        let at = g.constant(7.0 + protrusion);
        let face = g.sub(y, at);
        let rib = g.bin(BinOp::Emax, face, cap);
        let p = g.min(web, rib);
        let tape = query(&mut g, p);
        let proof = prove_empty(&tape, &ctx, lo, hi, None, 0.025, 0.0);
        if protrusion == 0.0 {
            assert_eq!(proof.verdict, Verdict::Proven);
        } else {
            let at = [0.0, 7.0 + protrusion * 0.5, 2.75 - protrusion * 0.25];
            assert!(eval_interval(&tape, &ctx, at.map(I::point), None).hi < 0.0, "{protrusion}");
            assert_ne!(proof.verdict, Verdict::Proven, "{protrusion}");
        }
    }
    let slab = g.max(web, cap);
    let rib = g.bin(BinOp::Emax, web, cap);
    let p = g.min(slab, rib);
    let tape = query(&mut g, p);
    let at = [0.0, 6.975, 2.725];
    assert!(eval_interval(&tape, &ctx, at.map(I::point), None).hi < 0.0);
    assert_ne!(prove_empty(&tape, &ctx, lo, hi, None, 0.025, 0.0).verdict, Verdict::Proven);
}

#[derive(Clone, Copy)]
struct Nut {
    turn: f64,
    pitch: f64,
    left: bool,
}

fn seated(nut: Nut, tol: f64) -> (Proof, usize) {
    seated_at(nut, tol, None, &Ctx::new(0.0, vec![]))
}

fn seated_at(nut: Nut, tol: f64, lift: Option<Var>, ctx: &Ctx) -> (Proof, usize) {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (xx, yy) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y));
    let rr = b.bin(BinOp::Add, xx, yy);
    let r = b.un(UnOp::Sqrt, rr);
    let cylinder = |b: &mut crate::test_fields::B, radius: f64, lo: f64, hi: f64| {
        let k = b.c(radius);
        let wall = b.bin(BinOp::Sub, r, k);
        let ends = b.slab(z, 0.5 * (lo + hi), 0.5 * (hi - lo));
        b.bin(BinOp::Max, wall, ends)
    };
    let thread = b.thread_iso([x, y, z], 2.94, 0.5);
    let shank = b.slab(z, -4.0, 4.0);
    let shank = b.bin(BinOp::Max, thread, shank);
    let head = cylinder(&mut b, 2.75, 0.0, 3.0);
    let screw = b.bin(BinOp::Min, shank, head);
    let (c, s) = (b.c(nut.turn.to_radians().cos()), b.c(nut.turn.to_radians().sin()));
    let (cx, sy) = (b.bin(BinOp::Mul, c, x), b.bin(BinOp::Mul, s, y));
    let u = b.bin(BinOp::Add, cx, sy);
    let ms = b.un(UnOp::Neg, s);
    let (sx, cy) = (b.bin(BinOp::Mul, ms, x), b.bin(BinOp::Mul, c, y));
    let v = b.bin(BinOp::Add, sx, cy);
    let v = if nut.left { b.un(UnOp::Neg, v) } else { v };
    let h = b.c(-5.5);
    let h = match lift {
        Some(v) => {
            let l = b.v(v);
            b.bin(BinOp::Add, h, l)
        }
        None => h,
    };
    let w = b.bin(BinOp::Sub, z, h);
    let tapped = b.thread_iso([u, v, w], 3.08, nut.pitch);
    let body = cylinder(&mut b, 4.0, -6.0, -2.0);
    let tapped = b.un(UnOp::Neg, tapped);
    let nut = b.bin(BinOp::Max, body, tapped);
    let f = b.bin(BinOp::Max, screw, nut);
    let tape = Arc::new(b.tape(f));
    empty_now(&tape, None, ctx, [-6.0, -6.0, -9.0], [6.0, 6.0, 4.0], None, 0.0125, tol)
}

const SLIDER: f64 = 0.02575;

#[test]
fn a_seated_thread_is_proven_on_its_cross_section() {
    let (p, tested) = seated(Nut { turn: 0.0, pitch: 0.5, left: false }, SLIDER);
    assert_eq!(p.verdict, Verdict::Proven);
    assert!(p.exact, "held to the accuracy only");
    assert!(tested < 200, "{tested} boxes");
}

#[test]
fn threads_out_of_phase_or_crossed_are_caught() {
    let nuts = [90.0, 120.0, 180.0, -90.0]
        .map(|turn| Nut { turn, pitch: 0.5, left: false })
        .into_iter()
        .chain([Nut { turn: 0.0, pitch: 0.45, left: false }, Nut { turn: 0.0, pitch: 0.5, left: true }]);
    for nut in nuts {
        let (p, _) = seated(nut, SLIDER);
        assert!(matches!(p.verdict, Verdict::Disproven { .. }), "turned {}, pitch {}, left {}: {:?}", nut.turn, nut.pitch, nut.left, p.verdict);
    }
}

#[test]
fn threads_that_barely_meet_are_not_proven_clear() {
    for turn in [30.0, 60.0] {
        let nut = Nut { turn, pitch: 0.5, left: false };
        let (p, _) = seated(nut, SLIDER);
        assert!(!(p.verdict == Verdict::Proven && p.exact), "turned {turn}: {:?}", p.verdict);
    }
    let (p, _) = seated(Nut { turn: 30.0, pitch: 0.5, left: false }, 0.0);
    assert_ne!(p.verdict, Verdict::Proven);
}

#[test]
fn a_cross_section_holds_only_in_the_scope_it_was_proven_in() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let a = b.bin(BinOp::Atan2, y, x);
    let a = b.un(UnOp::Deg, a);
    let c360 = b.c(360.0);
    let a = b.bin(BinOp::Div, a, c360);
    let q = b.bin(BinOp::Sub, a, z);
    let fl = b.un(UnOp::Floor, q);
    let w = b.bin(BinOp::Sub, q, fl);
    let (lo, hi) = (b.c(0.25), b.c(0.75));
    let (l, r) = (b.bin(BinOp::Sub, w, lo), b.bin(BinOp::Sub, hi, w));
    let f = b.bin(BinOp::Max, l, r);
    let p = b.v(Var::Param(0));
    let f = b.bin(BinOp::Sub, f, p);
    let tape = Arc::new(b.tape(f));
    let region = [I::new(1.0, 2.0), I::new(0.1, 0.2), I::new(0.0, 1.0)];
    let q = Empty {
        tol: 0.0,
        region,
        asked: region,
        loose: Default::default(),
        t_band: None,
        read: [true; 3],
        finest: 0.01,
        sections: Default::default(),
        room: crate::memory::Held::new,
        brief: false,
    };
    assert!(q.by_section(&tape, &Arc::new(Ctx::new(0.0, vec![0.0])), region));
    let other = Arc::new(Ctx::new(0.0, vec![0.4]));
    assert!(eval_point(&tape, &other, [1.5, 0.15, 0.5158627587152768]) < 0.0);
    assert!(!q.by_section(&tape, &other, region), "held at p = 0.4 by the cross-section proven at p = 0");
}

#[test]
fn a_seated_thread_moved_over_a_range_is_proven_over_each_value() {
    let nut = Nut { turn: 0.0, pitch: 0.5, left: false };
    let param = |span: (f64, f64)| Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, span)]), ..Ctx::new(0.0, vec![0.5 * (span.0 + span.1)]) };
    let time = |span: (f64, f64)| Ctx { t_span: Some(span), ..Ctx::new(span.0, vec![]) };
    for (lift, ctx) in [(Var::Param(0), param((0.0, 0.125))), (Var::T, time((0.0, 0.125)))] {
        let (p, _) = seated_at(nut, SLIDER, Some(lift), &ctx);
        assert_ne!(p.verdict, Verdict::Proven, "{lift:?}");
    }
    for (lift, ctx) in [(Var::Param(0), param((0.0, 0.005))), (Var::T, time((0.0, 0.005)))] {
        let (p, _) = seated_at(nut, SLIDER, Some(lift), &ctx);
        assert!(p.verdict == Verdict::Proven && p.exact, "{lift:?}: {:?} exact {}", p.verdict, p.exact);
    }
}

#[test]
fn a_nut_turned_within_its_clearance_is_proven_clear() {
    let (p, tested) = seated(Nut { turn: 2.0, pitch: 0.5, left: false }, SLIDER);
    assert_eq!(p.verdict, Verdict::Proven);
    assert!(p.exact && tested < 200, "{tested} boxes");
}

#[test]
fn a_witness_over_a_span_is_at_a_moment_of_its_own() {
    let mut b = crate::test_fields::B::new();
    let a = b.cuboid([0.0; 3], [1.0; 3]);
    let (x, y, z, t) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z), b.v(Var::T));
    let ten = b.c(10.0);
    let moved = b.bin(ink_core::graph::BinOp::Mul, ten, t);
    let x = b.bin(ink_core::graph::BinOp::Sub, x, moved);
    let (sx, sy, sz) = (b.slab(x, 0.0, 1.0), b.slab(y, 0.0, 1.0), b.slab(z, 0.0, 1.0));
    let m = b.max3(sx, sy, sz);
    let both = b.bin(ink_core::graph::BinOp::Max, a, m);
    let tape = Arc::new(b.tape(both));
    let (lo, hi) = ([-2.0; 3], [6.0, 2.0, 2.0]);
    let ctx = Ctx { t_span: Some((0.1, 0.4)), ..Ctx::new(0.25, vec![]) };
    let inside = |t: f64, w: V3| (0.1..0.2).contains(&t) && eval_point(&tape, &Ctx::new(t, vec![]), w) < 0.0;
    let s = prove_empty(&tape, &ctx, lo, hi, None, 0.05, 0.0);
    assert!(matches!(s.verdict, Verdict::Disproven { witness, t, .. } if inside(t, witness)), "{s:?}");
    let opts = crate::ranged::ProofOptions { res: None, finest: 0.05, depth: 8, tol: 0.0, boxes: crate::query::BOXES };
    let p = crate::ranged::prove(&tape, &ctx, lo, hi, &opts);
    assert!(matches!(p.verdict, crate::query::Verdict::Disproven { witness, t, .. } if inside(t, witness)), "{p:?}");
}

#[test]
fn a_witness_at_a_corner_of_the_params_is_found_in_few_boxes() {
    use crate::test_fields::B;
    use ink_core::graph::BinOp;
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (pa, pb, pc, pg) = (b.v(Var::Param(0)), b.v(Var::Param(1)), b.v(Var::Param(2)), b.v(Var::Param(3)));
    let ab = b.bin(BinOp::Add, pa, pb);
    let end = b.bin(BinOp::Add, ab, pc);
    let past = b.bin(BinOp::Sub, x, end);
    let before = b.bin(BinOp::Sub, pg, x);
    let (sy, sz) = (b.slab(y, 0.0, 5.0), b.slab(z, 0.0, 5.0));
    let f = b.max3(past, before, sy);
    let f = b.bin(BinOp::Max, f, sz);
    let tape = Arc::new(b.tape(f));
    let band = |v: f64| (v - 0.1, v + 0.1);
    let ranged =
        Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, band(10.0)), (1, band(10.0)), (2, band(10.0)), (3, band(30.2))]), ..Ctx::new(0.0, vec![10.0, 10.0, 10.0, 30.2]) };
    let (lo, hi) = ([29.0, -6.0, -6.0], [31.0, 6.0, 6.0]);
    let (s, n) = empty_now(&tape, None, &ranged, lo, hi, None, 0.025, 0.05);
    let Verdict::Disproven { witness, params, .. } = &s.verdict else { panic!("{s:?}") };
    let at = |k: u32| params.iter().find(|p| p.0 == k).unwrap().1;
    assert!(at(0) + at(1) + at(2) - at(3) >= 0.1 && (at(3)..=at(0) + at(1) + at(2)).contains(&witness[0]) && n < 10_000, "{s:?} after {n} boxes");
    let nominal = Ctx::new(0.0, vec![10.0, 10.0, 10.0, 30.2]);
    assert!(matches!(prove_empty(&tape, &nominal, lo, hi, None, 0.025, 0.05).verdict, Verdict::Proven));
}

#[test]
fn several_views_halve_only_the_one_nearest_settling() {
    use crate::test_fields::B;
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let round = |b: &mut B, (u, v): (NodeId, NodeId), (cu, cv): (f64, f64), r: f64, (w, c, h): (NodeId, f64, f64)| {
        let (cu, cv) = (b.c(cu), b.c(cv));
        let (du, dv) = (b.bin(BinOp::Sub, u, cu), b.bin(BinOp::Sub, v, cv));
        let (uu, vv) = (b.bin(BinOp::Mul, du, du), b.bin(BinOp::Mul, dv, dv));
        let d = b.bin(BinOp::Add, uu, vv);
        let d = b.un(UnOp::Sqrt, d);
        let r = b.c(r);
        let d = b.bin(BinOp::Sub, d, r);
        let along = b.slab(w, c, h);
        b.bin(BinOp::Max, d, along)
    };
    let part = |b: &mut B, x, y, z| {
        let stock = {
            let (a, c, d) = (b.slab(x, 0.0, 30.0), b.slab(y, 0.0, 20.0), b.slab(z, 8.0, 8.0));
            b.max3(a, c, d)
        };
        let bore = round(b, (y, z), (0.0, 8.0), 1.6, (x, 22.0, 15.0));
        let hole = round(b, (x, y), (-15.0, 0.0), 2.2, (z, 8.0, 20.0));
        let holes = b.bin(BinOp::Min, bore, hole);
        let out = b.un(UnOp::Neg, holes);
        b.bin(BinOp::Max, stock, out)
    };
    let band = {
        let bore = round(&mut b, (y, z), (0.0, 8.0), 1.1, (x, 18.5, 11.0));
        let hole = round(&mut b, (x, y), (-15.0, 0.0), 1.7, (z, 8.0, 8.0));
        b.bin(BinOp::Min, bore, hole)
    };
    let ahead = |b: &mut B, k: u32, axis: usize, by: f64| {
        let s = b.v(Var::Param(k));
        let d = b.c(by);
        let d = b.bin(BinOp::Mul, s, d);
        let mut p = [x, y, z];
        p[axis] = b.bin(BinOp::Add, p[axis], d);
        part(b, p[0], p[1], p[2])
    };
    let (up, down, side) = (ahead(&mut b, 0, 2, 16.0), ahead(&mut b, 1, 2, -16.0), ahead(&mut b, 2, 0, 60.0));
    let f = b.max3(band, up, down);
    let f = b.bin(BinOp::Max, f, side);
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new((0..3).map(|k| (k, (0.0, 1.0)))), ..Ctx::new(0.0, vec![0.5; 3]) };
    let (s, n) = empty_now(&tape, None, &ctx, [-30.0, -20.0, 0.0], [30.0, 20.0, 16.0], None, 0.025, 0.05);
    assert!(matches!(s.verdict, Verdict::Proven) && n < 2_000, "{s:?} after {n} boxes");
}

#[test]
fn groups_reading_params_alone_are_halved() {
    use crate::test_fields::B;
    let field = |g: &dyn Fn(&mut B, NodeId) -> NodeId| {
        let mut b = B::new();
        let cube = b.cuboid([0.0; 3], [0.5; 3]);
        let (p, q) = (b.v(Var::Param(0)), b.v(Var::Param(1)));
        let (gp, gq) = (g(&mut b, p), g(&mut b, q));
        let f = b.max3(cube, gp, gq);
        Arc::new(b.tape(f))
    };
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new((0..2).map(|k| (k, (0.0, 12.0)))), ..Ctx::new(0.0, vec![6.0; 2]) };
    let (lo, hi) = ([-1.0; 3], [1.0; 3]);
    let below = field(&|b: &mut B, v| {
        let c = b.un(UnOp::Cos, v);
        let h = b.c(0.5);
        b.bin(BinOp::Add, c, h)
    });
    let s = prove_empty(&below, &ctx, lo, hi, None, 0.025, 0.05);
    assert!(matches!(s.verdict, Verdict::Disproven { .. }), "{s:?}");
    let above = field(&|b: &mut B, v| {
        let (c, s) = (b.un(UnOp::Cos, v), b.un(UnOp::Sin, v));
        let d = b.bin(BinOp::Add, c, s);
        let h = b.c(1.6);
        let d = b.bin(BinOp::Add, d, h);
        let ten = b.c(10.0);
        b.bin(BinOp::Mul, ten, d)
    });
    let s = prove_empty(&above, &ctx, lo, hi, None, 0.025, 0.05);
    assert!(matches!(s.verdict, Verdict::Proven), "{s:?}");
}

#[test]
fn a_search_that_will_not_fit_ends_early() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let sq = [x, y, z].map(|v| b.un(UnOp::Square, v));
    let rr = b.bin(BinOp::Add, sq[0], sq[1]);
    let rr = b.bin(BinOp::Add, rr, sq[2]);
    let (r, size, area, scale) = (b.un(UnOp::Sqrt, rr), b.c(20.0), b.c(1600.0), b.c(160.0));
    let ball = b.bin(BinOp::Sub, r, size);
    let two = b.c(2.0);
    let sq2 = [x, y, z].map(|v| {
        let v2 = b.bin(BinOp::Mul, two, v);
        b.un(UnOp::Square, v2)
    });
    let rr2 = b.bin(BinOp::Add, sq2[0], sq2[1]);
    let rr2 = b.bin(BinOp::Add, rr2, sq2[2]);
    let envelope = b.bin(BinOp::Sub, rr2, area);
    let envelope = b.bin(BinOp::Div, envelope, scale);
    let outside = b.un(UnOp::Neg, envelope);
    let f = b.bin(BinOp::Max, ball, outside);
    let tape = Arc::new(b.tape(f));
    let (s, n) = empty_now(&tape, None, &Ctx::new(0.0, vec![]), [-21.0; 3], [21.0; 3], None, 0.00005, 0.0001);
    assert!(matches!(s.verdict, Verdict::Unknown { ended: Ended::Limit, .. }) && n < 100_000, "{s:?} after {n} boxes");
}

#[test]
fn faces_that_touch_are_covered_whatever_their_area() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let dip = 1.9999999999999996;
    for (side, lift, holds, most) in [(49.0, 2.0, true, 10), (49.0, dip, true, 5_000), (49.0, 1.9, false, 5_000), (50.0, dip, true, 3_000)] {
        let mut b = B::new();
        let plate = b.cuboid([0.0, 0.0, lift], [side, side, 2.0]);
        let envelope = b.cuboid([0.0, 0.0, 15.0], [50.0, 50.0, 15.0]);
        let outside = b.un(UnOp::Neg, envelope);
        let f = b.bin(BinOp::Max, plate, outside);
        let tape = Arc::new(b.tape(f));
        let (s, n) = empty_now(&tape, None, &Ctx::new(0.0, vec![]), [-51.0, -51.0, -1.0], [51.0, 51.0, 31.0], None, 0.005, 0.01);
        let ok = match s.verdict {
            Verdict::Proven => holds && s.exact == (lift == 2.0),
            Verdict::Disproven { witness, .. } => !holds && witness[2] < 0.0,
            _ => false,
        };
        assert!(ok && n < most, "plate {side} lifted {lift}: {s:?} after {n} boxes");
    }
}

#[test]
fn an_extrusion_is_searched_as_its_profile() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let boxes = |solid: bool| {
        let mut b = B::new();
        let (x, y) = (b.v(Var::X), b.v(Var::Y));
        let (xx, yy) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y));
        let rr = b.bin(BinOp::Add, xx, yy);
        let (d, r) = (b.un(UnOp::Sqrt, rr), b.c(18.9));
        let disc = b.bin(BinOp::Sub, d, r);
        let w = b.c(1.1);
        let inner = b.bin(BinOp::Add, disc, w);
        let hole = b.un(UnOp::Neg, inner);
        let band = b.bin(BinOp::Max, disc, hole);
        let (a, c) = (extrude(&mut b, band, (3.0, 4.0), solid), extrude(&mut b, disc, (2.9, 4.1), solid));
        let out = b.un(UnOp::Neg, c);
        let h = b.bin(BinOp::Max, a, out);
        let e = Except { a: Arc::new(b.tape(a)), b: Arc::new(b.tape(c)) };
        let (s, n) = empty_now(&Arc::new(b.tape(h)), Some(&e), &Ctx::new(0.0, vec![]), [-25.0, -25.0, 0.0], [25.0, 25.0, 5.0], None, 0.025, 0.05);
        assert!(matches!(s.verdict, Verdict::Proven), "{s:?} after {n} boxes");
        n
    };
    let (solid, plane) = (boxes(true), boxes(false));
    assert!(solid <= 4 * plane, "extruded {solid} boxes, the profile {plane}");
}

#[test]
fn a_tapered_ring_is_checked_across_its_full_height() {
    use crate::test_fields::B;
    let ring = |half, slope| {
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let [xx, yy] = [x, y].map(|v| b.un(UnOp::Square, v));
        let rr = b.bin(BinOp::Add, xx, yy);
        let r = b.un(UnOp::Sqrt, rr);
        let wall = b.slab(r, 1.0, half);
        let k = b.c(slope);
        let extra = b.bin(BinOp::Mul, z, k);
        let f = b.bin(BinOp::Sub, wall, extra);
        let tape = Arc::new(b.tape(f));
        empty_now(&tape, None, &Ctx::new(0.0, vec![]), [-1.5, -1.5, 0.0], [1.5, 1.5, 12.0], None, 0.025, 0.05)
    };
    // The half width grows to 0.01512 mm, everywhere below the 0.05 mm accuracy.
    let (thin, work) = ring(0.015, 1e-5);
    let (straight, profile) = ring(0.015, 0.0);
    assert!(matches!(thin.verdict, Verdict::Proven) && matches!(straight.verdict, Verdict::Proven));
    // A change of only 0.021 mm still suggests a column. The middle is thin,
    // but at (1, 0, 11) the ring holds a whole cube of half side 0.05 mm.
    assert!(matches!(ring(0.035, 0.00175).0.verdict, Verdict::Disproven { .. }));
    assert!(work < 4 * profile, "tapered {work} boxes, straight {profile}");
}

#[test]
fn depth_is_half_the_width_not_the_float_middles() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (big, one, w) = (b.c(1e16), b.c(1.0), b.c(0.75));
    let d = b.bin(BinOp::Sub, x, big);
    let d = b.bin(BinOp::Sub, d, one);
    let d = b.un(UnOp::Abs, d);
    let fx = b.bin(BinOp::Sub, d, w);
    let (fy, fz) = (b.slab(y, 0.0, 2.0), b.slab(z, 0.0, 2.0));
    let f = b.max3(fx, fy, fz);
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]);
    let Extent::Bounded(lo, hi) = extent(&tape, &ctx, ([-500.0; 3], [500.0; 3])) else { panic!("unbounded") };
    let (lo, hi, _) = bounds(&tape, &ctx, lo, hi).unwrap();
    for tol in [0.0, 0.1, 0.5] {
        let s = prove_empty(&tape, &ctx, lo, hi, None, 0.05, tol);
        match s.verdict {
            Verdict::Unknown { attained, .. } => assert!(attained.is_none_or(|a| a >= 0.75), "{tol}: {s:?}"),
            _ => panic!("{tol}: {s:?}"),
        }
    }
}

#[test]
fn radial_extent_bounds_the_real_radii() {
    let mut g = Graph::new();
    let n = g.constant(-1.0);
    let tape = Tape::new(&g, n);
    let ctx = Ctx::new(0.0, vec![]);
    let at = |lo: V3, hi: V3| radial_extent(&tape, &ctx, lo, hi, false, 0.0, 100).unwrap();
    let (lower, upper) = at([1e-200, 0.0, 0.0], [2e-200, 0.0, 0.0]);
    assert!(lower > 0.0 && lower <= 2e-200 && upper >= 2e-200, "{lower} {upper}");
    let (lower, upper) = at([1e154, 1e154, 0.0], [1e154, 1e154, 0.0]);
    assert!(lower < 1.4142135624e154 && upper > 1.4142135623e154 && upper - lower < 1e140, "{lower} {upper}");
    let p = [1.0506403964780062, 1.2001782726657002, 0.0];
    let (lower, upper) = at(p, p);
    assert!(lower < 1.5950777814546493 && upper > 1.5950777814546493 && upper - lower < 1e-14, "{lower} {upper}");
}

#[test]
fn faces_of_a_field_scaled_to_subnormals_cover_nothing() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp, Var};
    let mut b = B::new();
    let (k, x) = (b.c(1e-323), b.v(Var::X));
    let kx = b.bin(BinOp::Mul, k, x);
    let k2 = b.c(2e-323);
    let right = b.bin(BinOp::Sub, kx, k2);
    let left = b.un(UnOp::Neg, kx);
    let f = b.bin(BinOp::Max, right, left);
    let tape = Arc::new(b.tape(f));
    let (s, _) = empty_now(&tape, None, &Ctx::new(0.0, vec![]), [-10.0; 3], [10.0; 3], None, 0.01, 0.01);
    assert!(!matches!(s.verdict, Verdict::Proven), "{s:?}");
}

#[test]
fn a_part_outside_its_own_feature_is_settled_at_any_size() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    for (head, holds) in [(9.0, true), (6.5, false)] {
        let mut b = B::new();
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let sq = [x, y, z].map(|v| b.un(UnOp::Square, v));
        let rr = b.bin(BinOp::Add, sq[0], sq[1]);
        let rr = b.bin(BinOp::Add, rr, sq[2]);
        let (r, five) = (b.un(UnOp::Sqrt, rr), b.c(5.0));
        let feature = b.bin(BinOp::Sub, r, five);
        let cap = b.cuboid([0.0, 0.0, head], [1.0, 1.0, 1.0]);
        let part = b.bin(BinOp::Min, feature, cap);
        let other = b.cuboid([0.0, 0.0, 4.0], [4.5, 4.5, 2.5]);
        let out = b.un(UnOp::Neg, feature);
        let f = b.bin(BinOp::Max, part, other);
        let f = b.bin(BinOp::Max, f, out);
        let tape = Arc::new(b.tape(f));
        let (s, n) = empty_now(&tape, None, &Ctx::new(0.0, vec![]), [-6.0; 3], [6.0, 6.0, 11.0], None, 0.005, 0.01);
        let ok = match s.verdict {
            Verdict::Proven => holds,
            Verdict::Disproven { witness, .. } => !holds && witness[2] > 5.5,
            _ => false,
        };
        assert!(ok && n < 5_000, "head at {head}: {s:?} after {n} boxes");
    }
}

#[test]
fn boxes_waiting_share_their_parents_tapes() {
    use crate::test_fields::B;
    use ink_core::graph::BinOp;
    let mut b = B::new();
    let cubes: Vec<_> = (0..64).map(|k| b.cuboid([(k % 8) as f64, (k / 8) as f64, 0.0], [0.5, 0.5, 0.5])).collect();
    let union = cubes.into_iter().reduce(|x, y| b.bin(BinOp::Min, x, y)).unwrap();
    let (x, y, z, tilt) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z), b.c(1e-4));
    let rise = b.bin(BinOp::Mul, tilt, x);
    let up = b.bin(BinOp::Sub, z, rise);
    let (sx, sy, sz) = (b.slab(x, 3.5, 4.0), b.slab(y, 3.5, 4.0), b.slab(up, 0.985, 0.5));
    let plate = b.max3(sx, sy, sz);
    let f = b.bin(BinOp::Max, union, plate);
    let tape = Arc::new(b.tape(f));
    let (lo, hi) = ([-0.5, -0.5, -0.5], [7.5, 7.5, 1.5]);
    let region = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let q = Empty {
        tol: 0.01,
        region,
        asked: region,
        loose: Default::default(),
        t_band: None,
        read: [true; 3],
        finest: 0.01,
        sections: Default::default(),
        room: crate::memory::Held::new,
        brief: false,
    };
    let root = search::Node { b: lattice(lo, hi, 0.01).unwrap(), ctx: Arc::new(Ctx::new(0.0, vec![])), state: (Kept::of(&tape), Kept::of(&tape), None) };
    let mut s = search::Search::new(&q, vec![root], search::Precision::holds(0.015));
    for _ in 0..20 {
        if s.round(&q, BOXES).is_some() {
            break;
        }
    }
    let left: Vec<_> = s.left().collect();
    let held: std::collections::HashSet<*const Tape> = left.iter().map(|n| Arc::as_ptr(&n.state.0.tape())).collect();
    assert!(left.len() > 500 && 3 * held.len() < 2 * left.len(), "{} boxes hold {} tapes", left.len(), held.len());
}

/// Where there is no room to keep what each box cut down, it is cut again as it was, over the box it was cut over and not the
/// part of it that is left to look at: the search goes on as it would have. Two shapes with nothing in them: of the first,
/// what is left of a box leaves out where its second term rises.
#[test]
fn a_search_with_no_room_answers_as_one_with_room() {
    use crate::test_fields::B;
    let mut b = B::new();
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let [half, one, bow, near, two, three, eight, far, steep] = [0.5, 1.0, 1.6, 1.5, 2.0, 3.0, 8.0, 9.5, 20.0].map(|v| b.c(v));
    let hump = |b: &mut B, y: NodeId| {
        let rest = b.bin(BinOp::Sub, one, y);
        let hump = b.bin(BinOp::Mul, y, rest);
        b.bin(BinOp::Mul, bow, hump)
    };
    // max(1 + max(-(x - 2)^2, 3x - 9.5), 1.5 - x - hump(y)), y in [0, 1]
    let away = b.bin(BinOp::Sub, x, two);
    let away = b.un(UnOp::Square, away);
    let away = b.un(UnOp::Neg, away);
    let rise = b.bin(BinOp::Mul, three, x);
    let rise = b.bin(BinOp::Sub, rise, far);
    let most = b.bin(BinOp::Max, away, rise);
    let first = b.bin(BinOp::Add, most, one);
    let (left, h) = (b.bin(BinOp::Sub, near, x), hump(&mut b, y));
    let left = b.bin(BinOp::Sub, left, h);
    let within = b.slab(y, 0.5, 0.5);
    let first = b.max3(first, left, within);
    // 0.5 - hump(y - 8), y in [8, 9]
    let up = b.bin(BinOp::Sub, y, eight);
    let h = hump(&mut b, up);
    let left = b.bin(BinOp::Sub, half, h);
    let within = b.slab(up, 0.5, 0.5);
    let within = b.bin(BinOp::Mul, steep, within);
    let long = b.slab(x, 2.0, 2.0);
    let second = b.max3(within, left, long);
    let f = b.bin(BinOp::Min, first, second);
    let tape = Arc::new(b.tape(f));
    let (lo, hi) = ([0.0; 3], [4.0, 9.0, 1.0]);
    let region = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    for tol in [0.0, 0.01] {
        let told = [crate::memory::Held::new as Room, |_| None].map(|room| {
            let q = Empty { tol, region, asked: region, loose: Default::default(), t_band: None, read: [true; 3], finest: 0.01, sections: Default::default(), room, brief: false };
            let root = search::Node { b: lattice(lo, hi, 0.01).unwrap(), ctx: Arc::new(Ctx::new(0.0, vec![])), state: (Kept::of(&tape), Kept::of(&tape), None) };
            let mut s = search::Search::new(&q, vec![root], search::Precision::holds(0.015));
            let end = (0..64).find_map(|_| s.round(&q, BOXES));
            let end = match end {
                Some(search::Outcome::Proven) => "clear".to_string(),
                Some(search::Outcome::Found(at)) => format!("{at:?}"),
                _ => "open".to_string(),
            };
            (end, format!("{:?}", s.left().map(|n| (n.b, n.state.0.tape().len())).collect::<Vec<_>>()))
        });
        assert_eq!(told[0].0, "clear");
        assert_eq!(told[0], told[1], "{tol}");
    }
}

#[test]
fn a_step_a_ranged_param_moves_is_halved_where_its_seam_reaches() {
    use crate::test_fields::B;
    // Air outside a bore whose radius p moves, a step (as std's clear-air) made each way a
    // field can step, and a wall around a smaller bore, off centre, that the air never enters.
    #[derive(Clone, Copy, Debug)]
    enum Step {
        Select,
        Floor,
        Atan2,
    }
    let field = |travel: f64, step: Step| {
        // A select is asked a side at a time, which settles a wall that is not close to the seam.
        let bore = if matches!(step, Step::Select) { 1.79 } else { 1.5 };
        let mut b = B::new();
        let (x, y, p) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Param(0)));
        let radius = |b: &mut B, cx: f64| {
            let c = b.c(cx);
            let dx = b.bin(BinOp::Sub, x, c);
            let (xx, yy) = (b.bin(BinOp::Mul, dx, dx), b.bin(BinOp::Mul, y, y));
            let d = b.bin(BinOp::Add, xx, yy);
            b.un(UnOp::Sqrt, d)
        };
        let (one, less, two, by, bore) = (b.c(1.0), b.c(-1.0), b.c(2.0), b.c(travel), b.c(bore));
        let (ra, rb) = (radius(&mut b, 0.0), radius(&mut b, 0.2));
        let moved = b.bin(BinOp::Mul, by, p);
        let edge = b.bin(BinOp::Add, two, moved);
        let seam = b.bin(BinOp::Sub, ra, edge);
        let air = match step {
            Step::Select => b.0.select(seam, one, less),
            Step::Floor => {
                let steps = b.un(UnOp::Floor, seam);
                let down = b.bin(BinOp::Mul, two, steps);
                b.bin(BinOp::Sub, less, down)
            }
            Step::Atan2 => {
                let (turn, back) = (b.bin(BinOp::Atan2, seam, less), b.c(-std::f64::consts::FRAC_1_PI));
                b.bin(BinOp::Mul, back, turn)
            }
        };
        let wall = b.bin(BinOp::Sub, rb, bore);
        let f = b.bin(BinOp::Max, air, wall);
        Arc::new(b.tape(f))
    };
    // A cell the seam enters as p moves, halved once: what is left of it.
    let whole = (0.0, 0.25);
    let halved = |travel: f64, step: Step| -> Vec<(f64, (f64, f64))> {
        let region = [I::new(-4.0, 4.0); 3];
        let q = Empty {
            tol: 0.05,
            region,
            asked: region,
            loose: Default::default(),
            t_band: None,
            read: [true, true, false],
            finest: 0.025,
            sections: Default::default(),
            room: crate::memory::Held::new,
            brief: false,
        };
        let tape = field(travel, step);
        let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, whole)]), ..Ctx::new(0.0, vec![0.125]) };
        let cell = search::Node { b: [I::new(1.1, 2.1), I::new(-0.25, 0.25), I::new(-0.5, 0.5)], ctx: Arc::new(ctx.into_scope()), state: (Kept::of(&tape), Kept::of(&tape), None) };
        let mut s = search::Search::new(&q, vec![cell], search::Precision::holds(1.5 * q.finest));
        assert!(s.round(&q, BOXES).is_none(), "{step:?}: halved once, still open");
        s.left().map(|n| (n.b[0].hi - n.b[0].lo, n.ctx.p_spans.get(0).unwrap())).collect()
    };
    for step in [Step::Select, Step::Floor, Step::Atan2] {
        // p moves the seam an eighth of the cell's width: space is halved, p left whole.
        let left = halved(1.0, step);
        assert!(!left.is_empty() && left.iter().all(|&(w, p)| w < 0.75 && p == whole), "{step:?} {left:?}");
        // 64 times as far, past the cell: p is halved, the cell left whole.
        let left = halved(64.0, step);
        assert!(!left.is_empty() && left.iter().all(|&(w, p)| w > 0.75 && p == (0.0, 0.125)), "{step:?} {left:?}");
    }
}

#[test]
fn a_seam_is_weighed_where_the_cell_holds_it_along_what_moves_it() {
    use crate::test_fields::B;
    const INF: f64 = f64::INFINITY;
    // Over p in 0 to 0.25, each field's seams in a cell: their reach along x, y, z and p.
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, (0.0, 0.25))]), ..Ctx::new(0.0, vec![0.125]) }.into_scope();
    let weighed = |x: (f64, f64), z: (f64, f64), field: &dyn Fn(&mut B, [NodeId; 4]) -> NodeId| {
        let mut b = B::new();
        let v = [b.v(Var::X), b.v(Var::Y), b.v(Var::Z), b.v(Var::Param(0))];
        let f = field(&mut b, v);
        let (space, shares, t) = seams(&Arc::new(b.tape(f)), &ctx, [I::new(x.0, x.1), I::new(-0.25, 0.25), I::new(z.0, z.1)]);
        assert!(t == 0.0 && shares.len() <= 1, "p alone is ranged: {shares:?}, t {t}");
        // A share is rounded up.
        (space, shares.first().map_or(0.0, |s| (s.1 * 1e9).round() / 1e9))
    };
    // a x + b p + c.
    let line = |b: &mut B, [x, _, _, p]: [NodeId; 4], by: (f64, f64), c: f64| {
        let (bx, bp, c) = (b.c(by.0), b.c(by.1), b.c(c));
        let (ax, ap) = (b.bin(BinOp::Mul, bx, x), b.bin(BinOp::Mul, bp, p));
        let s = b.bin(BinOp::Add, ax, ap);
        b.bin(BinOp::Add, s, c)
    };
    let step = |b: &mut B, c: NodeId| {
        let (one, less) = (b.c(1.0), b.c(-1.0));
        b.0.select(c, one, less)
    };
    let (wide, far) = ((-4.0, 4.0), (1.0, 2.0));

    // A select's seam x = 1.5 + p: along x and p, and not along z, though the field reads
    // z and the cell is widest there.
    let seam = |b: &mut B, v: [NodeId; 4]| {
        let c = line(b, v, (1.0, -1.0), -1.5);
        step(b, c)
    };
    let with_z = |b: &mut B, v: [NodeId; 4]| {
        let s = seam(b, v);
        b.bin(BinOp::Max, s, v[2])
    };
    assert_eq!(weighed(far, wide, &with_z), ([0.5, 0.0, 0.0], 0.125));
    // A condition of one sign over the cell steps nowhere in it.
    let unmet = |b: &mut B, v: [NodeId; 4]| {
        let c = line(b, v, (1.0, 64.0), 9.0);
        step(b, c)
    };
    assert_eq!(weighed(far, wide, &unmet), ([0.0; 3], 0.0));

    // A floor steps only over two whole numbers.
    let floor = |to: f64| {
        move |b: &mut B, v: [NodeId; 4]| {
            let u = line(b, v, (0.0, to), 0.05);
            b.un(UnOp::Floor, u)
        }
    };
    assert_eq!(weighed(far, wide, &floor(3.6)), ([0.0; 3], 0.0), "0.05 to 0.95");
    assert_eq!(weighed(far, wide, &floor(4.0)), ([0.0; 3], 0.5), "0.05 to 1.05");

    // atan2(y, x) of y = 100 (p - 0.125) steps on its cut, y = 0 where x < 0: not right
    // of it; left of it as y moves; and where the cell holds the cut's end, as x does too.
    let turn = |b: &mut B, v: [NodeId; 4]| {
        let y = line(b, v, (0.0, 100.0), -12.5);
        b.bin(BinOp::Atan2, y, v[0])
    };
    assert_eq!(weighed(far, wide, &turn), ([0.0; 3], 0.0));
    assert_eq!(weighed((-2.0, -1.0), wide, &turn), ([0.0; 3], 12.5));
    assert_eq!(weighed((-1.0, 1.0), wide, &turn), ([1.0, 0.0, 0.0], 12.5));
    // atan2(0, x + p - 0.125) steps where its second argument alone crosses 0.
    let end = |b: &mut B, v: [NodeId; 4]| {
        let (y, x) = (b.c(0.0), line(b, v, (1.0, 1.0), -0.125));
        b.bin(BinOp::Atan2, y, x)
    };
    assert_eq!(weighed((-1.0, 1.0), wide, &end), ([1.0, 0.0, 0.0], 0.125));
    assert_eq!(weighed(far, wide, &end), ([0.0; 3], 0.0));

    // A seam whose own argument steps (a floor of x, itself a seam) is not placed: p, which
    // it reads, stays unbounded beside the placed seam that reads p too.
    let nested = |b: &mut B, v: [NodeId; 4]| {
        let (placed, steps) = (seam(b, v), b.un(UnOp::Floor, v[0]));
        let c = line(b, [steps, v[1], v[2], v[3]], (1.0, -1.0), -1.5);
        let unplaced = step(b, c);
        b.bin(BinOp::Add, placed, unplaced)
    };
    assert_eq!(weighed(far, wide, &nested), ([0.5, 0.0, 0.0], INF));

    // A rate unbounded along a side of no width (sqrt z at z = 0) moves nothing: the seam
    // is placed by x and p.
    let rooted = |b: &mut B, v: [NodeId; 4]| {
        let (root, c) = (b.un(UnOp::Sqrt, v[2]), line(b, v, (1.0, -1.0), -1.5));
        let c = b.bin(BinOp::Add, c, root);
        step(b, c)
    };
    assert_eq!(weighed(far, (0.0, 0.0), &rooted), ([0.5, 0.0, 0.0], 0.125));
    assert_eq!(weighed(far, (0.0, 1.0), &rooted), ([0.0; 3], INF), "over a width it is unbounded");
}

#[test]
fn a_parameter_step_does_not_place_an_outer_seam() {
    use crate::test_fields::B;
    let mut b = B::new();
    let (x, p, q) = (b.v(Var::X), b.v(Var::Param(0)), b.v(Var::Param(1)));
    let (half, yes, no) = (b.c(0.5), b.c(1.0), b.c(-1.0));
    let steps = b.un(UnOp::Floor, p);
    let scaled = b.bin(BinOp::Mul, x, steps);
    let moved = b.bin(BinOp::Add, scaled, q);
    let condition = b.bin(BinOp::Sub, moved, half);
    let field = b.0.select(condition, yes, no);
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, (0.75, 1.25)), (1, (0.0, 0.25))]), ..Ctx::new(0.0, vec![1.0, 0.125]) }.into_scope();
    let scores = seams(&Arc::new(b.tape(field)), &ctx, [I::new(1.0, 2.0), I::point(0.0), I::point(0.0)]);
    assert_eq!(scores, ([0.0; 3], vec![(0, f64::INFINITY), (1, f64::INFINITY)], 0.0));
}

#[test]
fn a_parameter_root_keeps_priority_beside_a_finite_seam() {
    use crate::search::Question;
    use crate::test_fields::B;
    let mut b = B::new();
    let (x, p, zero, offset) = (b.v(Var::X), b.v(Var::Param(0)), b.c(0.0), b.c(0.02));
    let condition = b.bin(BinOp::Add, x, p);
    let seam = b.0.select(condition, zero, offset);
    let root = b.un(UnOp::Sqrt, p);
    let gap = b.bin(BinOp::Sub, root, p);
    let field = b.bin(BinOp::Add, seam, gap);
    let tape = Arc::new(b.tape(field));
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, (0.0, 1.0))]), ..Ctx::new(0.0, vec![0.5]) }.into_scope();
    let region = [I::new(-1.0, 1.0); 3];
    let query = Empty {
        tol: 0.0,
        region,
        asked: region,
        loose: Default::default(),
        t_band: None,
        read: tape.space_read(),
        finest: 0.025,
        sections: Default::default(),
        room: crate::memory::Held::new,
        brief: false,
    };
    let cell = search::Node { b: region, ctx: Arc::new(ctx), state: (Kept::of(&tape), Kept::of(&tape), None) };
    let search::Test::Open { smear, .. } = query.test(&cell) else { panic!("expected an undecided cell") };
    assert_eq!(smear.params, [(0, f64::INFINITY)]);
}

#[test]
fn a_narrow_side_keeps_a_representable_share() {
    assert_eq!(shares_of([1e-200, 1e200, 0.0], 1e200), [1e-200, 1e200, 0.0]);
}

#[test]
fn a_share_is_a_number_to_the_ends_of_the_floats() {
    const INF: f64 = f64::INFINITY;
    let tiny = f64::from_bits(1);
    assert_eq!((reach(1.5, 4.0), reach(INF, 0.0), reach(0.0, INF), reach(INF, 4.0)), (3.0, 0.0, 0.0, INF));
    // The least rate across a wide side, and the largest across a side of 2: neither is lost.
    assert_eq!((reach(tiny, 1e300), reach(1e300, tiny), reach(f64::MAX, 2.0)), (tiny * 0.5e300, tiny * 0.5e300, f64::MAX));
    assert!(tiny * 0.5e300 > 1e-24 && tiny * 0.5 == 0.0, "halved first, it is 0");

    assert_eq!(shares_of([1.0, 3.0, 0.0], 8.0), [2.0, 6.0, 0.0]);
    // Neither a width times the spread nor the widths' sum is representable.
    assert_eq!(shares_of([1e200, 1e200, 0.0], 1e200), [0.5e200, 0.5e200, 0.0]);
    assert_eq!(shares_of([f64::MAX; 3], 3.0), [1.0; 3]);
    assert_eq!(shares_of([0.5 * f64::MAX, f64::MAX, 0.0], f64::MAX), [f64::MAX / 3.0, f64::MAX / 1.5, 0.0]);
    // No width, no share; a side reaching infinity takes it all.
    assert_eq!((shares_of([0.0; 3], INF), shares_of([0.0, 2.0, 0.0], INF), shares_of([INF, 1.0, 0.0], 6.0)), ([0.0; 3], [0.0, INF, 0.0], [6.0, 0.0, 0.0]));

    let ends = [0.0, tiny, f64::MIN_POSITIVE, 1.0, f64::MAX, INF];
    for a in ends.into_iter().chain([f64::NAN]) {
        for b in ends.into_iter().chain([f64::NAN]) {
            assert!(reach(a, b) >= 0.0, "reach({a:e}, {b:e}) = {}", reach(a, b));
            for (c, spread) in ends.into_iter().flat_map(|c| ends.map(|s| (c, s))) {
                let shares = shares_of([a, b, c], spread);
                assert!(shares.iter().all(|s| (0.0..=spread).contains(s)), "shares_of([{a:e}, {b:e}, {c:e}], {spread:e}) = {shares:?}");
            }
        }
    }
}

#[test]
fn a_seam_in_a_cell_at_the_finest_leaves_its_param_to_be_halved() {
    use crate::test_fields::B;
    // A step at x = 0.4, between 0 and 1, and |p - 0.3| + 0.07 written as a select: above 0
    // for every p, which its bounds show only over a part of p's span. The cells over
    // x = 0.4 are no wider than the finest, where the step reaches further along x than
    // p's does along p.
    let mut b = B::new();
    let (x, p) = (b.v(Var::X), b.v(Var::Param(0)));
    let (steep, at, zero, one) = (b.c(1000.0), b.c(0.4), b.c(0.0), b.c(1.0));
    let dx = b.bin(BinOp::Sub, x, at);
    let c = b.bin(BinOp::Mul, steep, dx);
    let stepped = b.0.select(c, zero, one);
    let (seam, below, above) = (b.c(0.3), b.c(0.37), b.c(0.23));
    let (c, down, up) = (b.bin(BinOp::Sub, p, seam), b.bin(BinOp::Sub, below, p), b.bin(BinOp::Sub, p, above));
    let folded = b.0.select(c, down, up);
    let f = b.bin(BinOp::Add, stepped, folded);
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, (0.0, 1.0))]), ..Ctx::new(0.0, vec![0.5]) };
    let proof = prove_empty(&tape, &ctx, [0.0; 3], [1.0; 3], None, 0.025, 0.0);
    assert_eq!(proof.verdict, Verdict::Proven);
}

#[test]
fn a_flat_zero_in_b_blocks_the_subset_before_select_cases() {
    use crate::search::{Question, Test};

    // A is everywhere inside. B is zero on the left and negative on the
    // right, so the field max(A, -B) is never negative, yet A is outside B.
    let mut g = Graph::new();
    let (x, zero, minus) = (g.var(Var::X), g.constant(0.0), g.constant(-1.0));
    let left = g.select(x, zero, minus);
    let h = g.neg(left);
    let [a, b, h] = [minus, left, h].map(|f| Arc::new(Tape::new(&g, f)));
    let region = [I::new(-1.0, 1.0); 3];
    let q = Empty {
        tol: 0.0,
        region,
        asked: region,
        loose: Default::default(),
        t_band: None,
        read: h.space_read(),
        finest: 0.025,
        sections: Default::default(),
        room: crate::memory::Held::new,
        brief: false,
    };
    let state = (Kept::of(&h), Kept::of(&h), Some((Kept::of(&a), Kept::of(&b))));
    let cell = search::Node { b: region, state, ctx: Arc::new(Ctx::new(0.0, vec![])) };
    assert!(ink_core::eval::eval_interval_cases_none_inside(&h, &cell.ctx, region));
    WORK.set((0, 0));
    assert!(matches!(q.test(&cell), Test::Open { .. }));
    assert!(WORK.get().1 < h.len(), "case analysis ran despite the flat zero");
}

#[test]
fn a_folded_sweep_needs_every_piece_and_one_shared_budget() {
    use crate::test_fields::B;

    // The only collision is in the interior of the 24th pitch. The endpoints
    // and all 17 regularly spaced moments are clear.
    let mut b = B::new();
    let p = b.v(Var::Param(0));
    let pitch = b.un(UnOp::Floor, p);
    let tooth = b.slab(pitch, 23.0, 0.25);
    let phase = b.slab(p, 23.5, 0.125);
    let block = b.cuboid([0.0; 3], [1.0; 3]);
    let f = b.max3(tooth, phase, block);
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]).with_band(0, (0.0, 32.0));
    let ask = |boxes| prove_empty_within(&tape, None, &ctx, [-2.0; 3], [2.0; 3], None, 0.025, 0.05, boxes);
    assert!(matches!(ask(1).verdict, Verdict::Unknown { ended: Ended::Limit, .. }));
    let proof = ask(BOXES);
    let Verdict::Disproven { params, .. } = proof.verdict else { panic!("{proof:?}") };
    assert!(matches!(params[..], [(0, t)] if (t - 23.5).abs() < 0.125), "{params:?}");
}

#[test]
fn a_close_pass_and_a_stationary_pair_visible_only_at_midspan() {
    use crate::test_fields::B;

    // Two unit cylinders, separated along (1,1) by just over two radii.
    // Sliding one along the tangent (1,-1) brings it closest at p = 0.
    let mut b = B::new();
    let (x, y, p) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Param(0)));
    let cylinder = |b: &mut B, x, y, centre| {
        let c = b.c(centre);
        let (u, v) = (b.bin(BinOp::Sub, x, c), b.bin(BinOp::Sub, y, c));
        let (uu, vv) = (b.bin(BinOp::Mul, u, u), b.bin(BinOp::Mul, v, v));
        let r2 = b.bin(BinOp::Add, uu, vv);
        let (r, one) = (b.un(UnOp::Sqrt, r2), b.c(1.0));
        b.bin(BinOp::Sub, r, one)
    };
    let fixed = cylinder(&mut b, x, y, -0.7072);
    let (u, v) = (b.bin(BinOp::Add, x, p), b.bin(BinOp::Sub, y, p));
    let moving = cylinder(&mut b, u, v, 0.7072);
    let pass = b.bin(BinOp::Max, moving, fixed);

    // The same two quarter points are empty if a time window just hides
    // stationary cylinders. Splitting time would duplicate the spatial work.
    let still = cylinder(&mut b, x, y, 0.7072);
    let window = b.slab(p, 0.0, 0.00001);
    let gated = b.max3(still, fixed, window);
    // Giving the window a slight slope makes it read x too, but it still
    // hides the same cylinders at both probes.
    let slope = b.c(0.000001);
    let bias = b.bin(BinOp::Mul, slope, x);
    let tilted = b.bin(BinOp::Add, window, bias);
    let sloping = b.max3(still, fixed, tilted);
    let scale = b.c(0.01);
    let slope = b.bin(BinOp::Mul, scale, p);
    let bias = b.bin(BinOp::Mul, slope, x);
    let rotating = b.bin(BinOp::Add, window, bias);
    let turning = b.max3(still, fixed, rotating);
    // A varying radius misses both samples even though the centers stay fixed.
    let scale = b.c(0.9);
    let distance = b.un(UnOp::Abs, p);
    let shrink = b.bin(BinOp::Mul, scale, distance);
    let smaller = b.bin(BinOp::Add, still, shrink);
    let radial = b.bin(BinOp::Max, smaller, fixed);
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, (-1.0, 1.0))]), ..Ctx::new(0.0, vec![0.0]) };
    for (f, budget) in [(pass, 7000), (gated, 128), (sloping, 128), (turning, 128), (radial, 96)] {
        let proof = prove_empty_within(&Arc::new(b.tape(f)), None, &ctx, [-1.0; 3], [1.0; 3], None, 0.00002, 0.00004, budget);
        assert_eq!(proof.verdict, Verdict::Proven);
    }
}
