//! Bounds that hold to rounding: plateaus, cancellation, subnormal volumes and witnesses.

use super::*;

// The upper set must contain every point accepted by the scalar evaluator.
fn may_contain(set: &Set, p: V3) -> bool {
    match set {
        Set::All | Set::Open => true,
        Set::No => false,
        Set::Half { may, .. } => may.is_none_or(|h| h[0] + v3::dot([h[1], h[2], h[3]], p) <= 0.0),
        Set::Known(_, s) | Set::Between(_, s) => may_contain(s, p),
        Set::And(ss) => ss.iter().all(|s| may_contain(s, p)),
        Set::Or(ss) => ss.iter().any(|s| may_contain(s, p)),
    }
}

#[track_caller]
fn includes(g: &Graph, root: NodeId, level: f64, below: bool, p: V3) {
    let tape = Tape::new(g, root);
    let ctx = Ctx::new(0.0, vec![]);
    let value = eval::eval_point(&tape, &ctx, p);
    assert!(if below { value <= level } else { value >= level }, "{value} vs {level}");
    let read = Read::new(&tape, &ctx, [0.0; 3], 1.0, None, None, &vec![false; tape.len()], &mut Ids::default(), None).unwrap();
    let set = read.set(tape.len() - 1, I::point(level), below, false, 0.0);
    assert!(may_contain(&set, p), "{p:?}: {value} vs {level}, {set:?}");
}

#[test]
fn rounding_product_and_quotient_can_lose_the_sign() {
    let mut g = Graph::new();
    let [x, y, _] = xyz(&mut g);
    let (tiny, neg, big) = (g.constant(1e-200), g.constant(-1e-200), g.constant(1e140));
    let a = g.max(x, neg);
    let b = g.max(y, tiny);
    let product = g.mul(a, b);
    includes(&g, product, 0.0, false, [-0.3; 3]);
    let b = g.add(y, big);
    let quotient = g.bin(BinOp::Div, a, b);
    includes(&g, quotient, 0.0, false, [-0.3; 3]);
}

#[test]
fn rounding_square_has_a_zero_plateau() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let tiny = g.constant(1e-200);
    let u = g.max(x, tiny);
    let sq = g.un(UnOp::Square, u);
    includes(&g, sq, 0.0, true, [-0.3; 3]);
}

#[test]
fn rounding_exp_includes_its_subnormal_plateau() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let k = g.constant(-745.0);
    let u = g.add(k, x);
    let e = g.un(UnOp::Exp, u);
    includes(&g, e, f64::from_bits(1), false, [0.25; 3]);
    let (tiny, far) = (g.constant(-1e-200), g.constant(1e140));
    let near_axis = g.max(x, tiny);
    let angle = g.bin(BinOp::Atan2, near_axis, far);
    includes(&g, angle, 0.0, false, [-0.25; 3]);
}

#[test]
fn rounding_floor_keeps_large_integral_endpoints() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let level = 2f64.powi(53);
    let (k, one) = (g.constant(level), g.constant(1.0));
    let u = g.add(one, x);
    let scaled = g.mul(u, k);
    let clamped = g.max(k, scaled);
    let f = g.un(UnOp::Floor, clamped);
    includes(&g, f, level, true, [-0.25; 3]);
    let ctx = Ctx::new(0.0, vec![]);
    for level in [-level, -2f64.powi(52), -1.5, -f64::from_bits(1), 0.0, f64::from_bits(1), 1.5, 2f64.powi(52), level] {
        let k = g.constant(level);
        let delta = g.constant(8.0);
        let shift = g.mul(x, delta);
        let arg = g.add(k, shift);
        let f = g.un(UnOp::Floor, arg);
        let tape = Tape::new(&g, f);
        let read = Read::new(&tape, &ctx, [0.0; 3], 1.0, None, None, &vec![false; tape.len()], &mut Ids::default(), None).unwrap();
        for (below, strict) in [(true, true), (true, false), (false, true), (false, false)] {
            read.fresh();
            let set = read.set(tape.len() - 1, I::point(level), below, strict, 0.0);
            for x in [-0.375, -0.125, 0.0, 0.125, 0.375] {
                let p = [x, 0.0, 0.0];
                let v = eval::eval_point(&tape, &ctx, p);
                if (if below { v < level } else { v > level }) || (!strict && v == level) {
                    assert!(may_contain(&set, p), "floor {v}, level {level}, below {below}, strict {strict}");
                }
            }
        }
    }
}

#[test]
fn rounding_tangent_covers_cancellation_across_the_box() {
    let mut g = Graph::new();
    let [x, y, _] = xyz(&mut g);
    let k = g.constant(2f64.powi(53));
    let (a, b) = (g.add(k, x), g.add(k, y));
    let f = g.sub(a, b);
    includes(&g, f, 0.0, false, [-0.375, 0.375, 0.0]);
}

#[test]
fn rounding_volume_covers_deleted_slabs_and_subnormal_tetrahedra() {
    let half = |p| Set::Half { sure: Some(p), may: Some(p), key: None };
    let (hi, lo) = (2f64.powi(-57), 2f64.powi(-58));
    let (first, second) = (half([-hi, 1.0, 0.0, 0.0]), half([lo, -1.0, 0.0, 0.0]));
    let bound = most(&[&second, &first], 1.0).0;
    let q = 2f64.powi(-349);
    let (lo_v, hi_v) = (least(&[&Set::All], q, None), most(&[&Set::All], q).0);
    assert!(bound >= hi - lo && lo_v <= q * q * q && q * q * q <= hi_v, "slab {bound:e}, cube {lo_v:e}..{hi_v:e}");
}

fn unit_sample(g: &Graph, root: NodeId) -> Told {
    let tape = Arc::new(Tape::new(g, root));
    let ctx = Ctx::new(0.0, vec![]);
    let occ = occupied_spread(&tape, &ctx, &[[0.0; 3]], &[[0.0; 3]], K as f64);
    uncounted_in(&tape, &tape, &ctx, K as f64, &[[0.0; 3]], &[[0.0; 3]], &occ)
}

#[test]
fn rounding_blend_clamp_with_another_consumer_must_be_followed() {
    for literal in [false, true] {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let (zero, one, two, half) = (g.constant(0.0), g.constant(1.0), g.constant(2.0), g.constant(0.5));
        let (bias, offset) = (g.constant(1.75), g.constant(0.225));
        let b = g.add(bias, x);
        // At t = 0 these are the same blend. The literal spelling folds
        // zero minus b into a negation before the tape sees it.
        let a = if literal { zero } else { g.var(Var::T) };
        let m = g.min(a, b);
        let d = g.sub(a, b);
        let d = g.un(UnOp::Abs, d);
        let d = g.bin(BinOp::Div, d, two);
        let n = g.sub(one, d);
        let w = g.max(zero, n);
        let sq = g.un(UnOp::Square, w);
        let term = g.mul(half, sq);
        let blend = g.sub(m, term);
        let reused = g.sub(blend, w);
        let shifted = g.add(reused, offset);
        let tilt = g.mul(half, x);
        let root = g.sub(shifted, tilt);
        let told = unit_sample(&g, root);
        assert!(told.apart.iter().chain(&told.layer).any(|p| p[0] > 0.45) || told.unsettled.is_some());
    }
}

#[test]
fn rounded_clip_span_contains_the_surviving_sliver() {
    let hi = 2f64.powi(-57);
    for sign in [-1.0, 1.0] {
        let plane = [-hi, sign, 0.0, 0.0];
        let half = Set::Half { sure: Some(plane), may: Some(plane), key: None };
        let (_, _, [lo, up]) = most(&[&half], 1.0);
        let x = sign * 2f64.powi(-58);
        assert!(lo[0] <= x && x <= up[0], "{x} outside {lo:?}..{up:?}");
        assert!(lo.iter().all(|&v| v >= -0.5) && up.iter().all(|&v| v <= 0.5));
    }
}

#[test]
fn subnormal_volume_pieces_have_their_centroids() {
    let q = 2f64.powi(-349);
    let plane = [0.0, -1.0, 0.0, 0.0];
    let half = Set::Half { sure: Some(plane), may: Some(plane), key: None };
    for (set, expected) in [(Set::All, 0.0), (half, 0.25)] {
        let mut parts = Vec::new();
        assert!(least(&[&set], q, Some(&mut parts)) > 0.0);
        let &[(v, p)] = parts.as_slice() else { panic!("{parts:?}") };
        assert!(v.is_subnormal() && v > 0.0);
        for (coord, want) in p.into_iter().zip([expected, 0.0, 0.0]) {
            assert!((coord / q - want).abs() < 1e-14, "{p:?}");
        }
    }
}

#[test]
fn mixed_polarity_blend_clamp_finds_missed_material() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let (zero, one, two, half) = (g.constant(0.0), g.constant(1.0), g.constant(2.0), g.constant(0.5));
    let (bias, slope, offset) = (g.constant(2.25), g.constant(1.0 / 64.0), g.constant(1.0 / 512.0));
    let b = g.sub(bias, x);
    let m = g.min(zero, b);
    let d = g.sub(zero, b);
    let d = g.un(UnOp::Abs, d);
    let d = g.bin(BinOp::Div, d, two);
    let n = g.sub(one, d);
    let w = g.max(zero, n);
    let sq = g.un(UnOp::Square, w);
    let term = g.mul(half, sq);
    let blend = g.sub(m, term);
    let rise = g.mul(slope, w);
    let reused = g.add(blend, rise);
    let root = g.add(reused, offset);
    let tape = Tape::new(&g, root);
    let ctx = Ctx::new(0.0, vec![]);
    assert_eq!(eval::eval_point(&tape, &ctx, [0.0; 3]), 1.0 / 512.0);
    assert_eq!(eval::eval_point(&tape, &ctx, [7.0 / 16.0, 0.0, 0.0]), -1.0 / 1024.0);
    let told = unit_sample(&g, root);
    assert!(told.apart.iter().chain(&told.layer).any(|&p| eval::eval_point(&tape, &ctx, p) < 0.0) || told.unsettled.is_some());
}

#[test]
fn rounding_each_of_nine_proven_pieces_has_a_witness() {
    let mut g = Graph::new();
    let [x, y, z] = xyz(&mut g);
    let starts = [-0.375, 0.125, 0.375];
    let width = 1.0 / 512.0;
    let mut bands = |axis| {
        let b = starts.map(|s| band(&mut g, axis, s, s + width));
        let two = g.min(b[0], b[1]);
        g.min(two, b[2])
    };
    let (xs, ys) = (bands(x), bands(y));
    let zs = band(&mut g, z, 0.125, 0.125 + width);
    let xy = g.max(xs, ys);
    let boxes = g.max(xy, zs);
    let air = g.constant(0.01);
    let root = g.min(air, boxes);
    let told = unit_sample(&g, root);
    for a in starts {
        for b in starts {
            assert!(told.apart.iter().any(|p| a < p[0] && p[0] < a + width && b < p[1] && p[1] < b + width), "{a}, {b}: {:?}", told.apart);
        }
    }
}

#[test]
fn rounding_separate_flange_cannot_clear_a_foil() {
    let mut g = Graph::new();
    let [x, _, z] = xyz(&mut g);
    let mut raised = |lo, hi, h| {
        let across = band(&mut g, x, lo, hi);
        let height = band(&mut g, z, -0.1, h);
        g.max(across, height)
    };
    let (foil, flange) = (raised(0.32, 0.40, 0.06), raised(0.55, 0.70, 1.1));
    let raised = g.min(foil, flange);
    let root = g.min(z, raised);
    let tapes = [Tape::new(&g, root), Tape::new(&g, z)];
    let pair = [&tapes[0], &tapes[1]];
    assert!(!thickens(pair, (pair, [I::new(-2.0, 2.0); 3]), &Ctx::new(0.0, vec![]), [0.36, 0.0, 0.03], 1.0));
}
