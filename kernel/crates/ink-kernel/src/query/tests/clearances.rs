use super::*;

fn ball(b: &mut crate::test_fields::B, cx: f64, r: f64, squared: bool) -> ink_core::graph::NodeId {
    use ink_core::graph::{BinOp, UnOp};
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let c = b.c(cx);
    let dx = b.bin(BinOp::Sub, x, c);
    let (xx, yy, zz) = (b.bin(BinOp::Mul, dx, dx), b.bin(BinOp::Mul, y, y), b.bin(BinOp::Mul, z, z));
    let s = b.bin(BinOp::Add, xx, yy);
    let s = b.bin(BinOp::Add, s, zz);
    match squared {
        true => {
            let r2 = b.c(r * r);
            b.bin(BinOp::Sub, s, r2)
        }
        false => {
            let l = b.un(UnOp::Sqrt, s);
            let r = b.c(r);
            b.bin(BinOp::Sub, l, r)
        }
    }
}

#[test]
fn a_param_past_the_first_eight_is_halved_like_them() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    for special in [0, 8] {
        let mut b = B::new();
        let (x, y) = (b.v(Var::X), b.v(Var::Y));
        let ten = b.c(10.0);
        let yy = b.bin(BinOp::Mul, y, ten);
        let p = b.v(Var::Param(special));
        let eps = b.c(0.001);
        let shifted = b.bin(BinOp::Add, p, eps);
        let (cp, cq) = (b.un(UnOp::Cos, p), b.un(UnOp::Cos, shifted));
        let (xp, xq) = (b.bin(BinOp::Mul, yy, cp), b.bin(BinOp::Mul, yy, cq));
        let mut f = b.bin(BinOp::Sub, xp, xq);
        for k in (0..9).filter(|&k| k != special) {
            let (pk, tiny) = (b.v(Var::Param(k)), b.c(1e-6));
            let t = b.bin(BinOp::Mul, pk, tiny);
            f = b.bin(BinOp::Add, f, t);
        }
        let f = b.bin(BinOp::Add, f, x);
        let bar = b.cuboid([1.5, 0.0, 0.0], [0.5, 0.01, 0.01]);
        let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new((0..9).map(|k| (k, (-2.0, 2.0)))), ..Ctx::new(0.0, vec![0.0; 9]) };
        let way = Way { grown: Arc::new(b.tape(f)), covered: Arc::new(b.tape(bar)), lo: [1.0, -0.01, -0.01], hi: [2.0, 0.01, 0.01], swapped: false };
        let (v, ..) = clearance_now(&[way], &ctx, 0.5, 0.025, 20_000);
        assert!(matches!(v, Verdict::Proven), "p{special}: {v:?}");
    }
}

#[test]
fn a_box_over_all_of_space_halves_its_params() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    for special in [0, 8] {
        let mut b = B::new();
        let x = b.v(Var::X);
        let p = b.v(Var::Param(special));
        let eps = b.c(0.001);
        let shifted = b.bin(BinOp::Add, p, eps);
        let (s0, s1) = (b.un(UnOp::Sin, p), b.un(UnOp::Sin, shifted));
        let mut f = b.bin(BinOp::Sub, s0, s1);
        for k in (0..9).filter(|&k| k != special) {
            let (pk, tiny) = (b.v(Var::Param(k)), b.c(1e-6));
            let t = b.bin(BinOp::Mul, pk, tiny);
            f = b.bin(BinOp::Add, f, t);
        }
        let one = b.c(1.0);
        let f = b.bin(BinOp::Add, one, f);
        let covered = b.bin(BinOp::Sub, f, x);
        let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new((0..9).map(|k| (k, (-0.5, 0.5)))), ..Ctx::new(0.0, vec![0.0; 9]) };
        let way = Way { grown: Arc::new(b.tape(x)), covered: Arc::new(b.tape(covered)), lo: [f64::NEG_INFINITY; 3], hi: [f64::INFINITY; 3], swapped: false };
        let (v, ..) = clearance_now(&[way], &ctx, 0.5, 0.1, 20_000);
        assert!(matches!(v, Verdict::Proven), "p{special}: {v:?}");
    }
}

#[test]
fn the_one_search_decides_in_few_boxes() {
    use crate::test_fields::B;
    use ink_core::graph::BinOp;
    let mut b = B::new();
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let (xx, yy) = (b.bin(BinOp::Mul, x, x), b.bin(BinOp::Mul, y, y));
    let r = b.bin(BinOp::Add, xx, yy);
    let r = b.un(ink_core::graph::UnOp::Sqrt, r);
    let (five, bore) = (b.c(5.0), b.c(5.5));
    let pin = b.bin(BinOp::Sub, r, five);
    let hole = b.bin(BinOp::Sub, bore, r);
    let plate = b.cuboid([0.0; 3], [20.0, 20.0, 5.0]);
    let plate = b.bin(BinOp::Max, plate, hole);
    let (plate, pin) = (Arc::new(b.tape(plate)), Arc::new(b.tape(pin)));
    let ways = [(plate.clone(), pin.clone(), false), (pin, plate, true)].map(|(grown, covered, swapped)| Way { grown, covered, lo: [-6.0; 3], hi: [6.0; 3], swapped });
    let (v, _, _, n) = clearance_now(&ways, &Ctx::new(0.0, vec![]), 0.49, 0.0125, BOXES);
    assert!(matches!(v, Verdict::Proven) && n < 100_000, "{v:?} after {n} boxes");
    let mut b = B::new();
    let (a, other) = (b.cuboid([0.0; 3], [50.0; 3]), b.cuboid([130.0, 130.0, 0.0], [50.0; 3]));
    let (a, other) = (Arc::new(b.tape(a)), Arc::new(b.tape(other)));
    let ways = [
        Way { grown: a.clone(), covered: other.clone(), lo: [80.0, 80.0, -50.0], hi: [180.0, 180.0, 50.0], swapped: false },
        Way { grown: other, covered: a, lo: [-50.0; 3], hi: [50.0; 3], swapped: true },
    ];
    let (v, _, _, n) = clearance_now(&ways, &Ctx::new(0.0, vec![]), 31.0, 0.025, BOXES);
    assert!(matches!(v, Verdict::Proven) && n < 10, "{v:?} after {n} boxes");
    let mut b = B::new();
    let diamond = |b: &mut B, cx: f64| {
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let c = b.c(cx);
        let x = b.bin(BinOp::Sub, x, c);
        let (u, v) = (b.bin(BinOp::Add, x, y), b.bin(BinOp::Sub, x, y));
        let k = b.c(std::f64::consts::FRAC_1_SQRT_2);
        let (u, v) = (b.bin(BinOp::Mul, u, k), b.bin(BinOp::Mul, v, k));
        let (u, v, w) = (b.slab(u, 0.0, 50.0), b.slab(v, 0.0, 50.0), b.slab(z, 0.0, 50.0));
        b.max3(u, v, w)
    };
    let gap = 30.0 * std::f64::consts::SQRT_2;
    let reach = 50.0 * std::f64::consts::SQRT_2;
    let (a, other) = (diamond(&mut b, 0.0), diamond(&mut b, 2.0 * reach + gap));
    let (a, other) = (Arc::new(b.tape(a)), Arc::new(b.tape(other)));
    let ways = [
        Way { grown: a.clone(), covered: other.clone(), lo: [reach + gap, -reach, -50.0], hi: [3.0 * reach + gap, reach, 50.0], swapped: false },
        Way { grown: other, covered: a, lo: [-reach, -reach, -50.0], hi: [reach, reach, 50.0], swapped: true },
    ];
    let (v, _, _, n) = clearance_now(&ways, &Ctx::new(0.0, vec![]), 31.0, 0.025, BOXES);
    assert!(matches!(v, Verdict::Proven) && n < 1_000, "{v:?} after {n} boxes");
}

#[test]
fn an_extrusions_clearance_is_searched_as_its_profiles() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let boxes = |solid: bool| {
        let mut b = B::new();
        let (x, y) = (b.v(Var::X), b.v(Var::Y));
        let (xx, yy) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y));
        let rr = b.bin(BinOp::Add, xx, yy);
        let r = b.un(UnOp::Sqrt, rr);
        let (five, bore) = (b.c(5.0), b.c(5.5));
        let pin = b.bin(BinOp::Sub, r, five);
        let hole = b.bin(BinOp::Sub, bore, r);
        let (sx, sy) = (b.slab(x, 0.0, 20.0), b.slab(y, 0.0, 20.0));
        let square = b.bin(BinOp::Max, sx, sy);
        let plate = b.bin(BinOp::Max, square, hole);
        let (plate, pin) = (extrude(&mut b, plate, (0.0, 5.0), solid), extrude(&mut b, pin, (-2.0, 8.0), solid));
        let (plate, pin) = (Arc::new(b.tape(plate)), Arc::new(b.tape(pin)));
        let ways =
            [(plate.clone(), pin.clone(), false), (pin, plate, true)].map(|(grown, covered, swapped)| Way { grown, covered, lo: [-6.0, -6.0, -3.0], hi: [6.0, 6.0, 9.0], swapped });
        let (v, _, _, n) = clearance_now(&ways, &Ctx::new(0.0, vec![]), 0.49, 0.0125, BOXES);
        assert!(matches!(v, Verdict::Proven), "{v:?} after {n} boxes");
        n
    };
    let (solid, plane) = (boxes(true), boxes(false));
    assert!(10 * solid <= 11 * plane, "extruded {solid} boxes, the profiles {plane}");
}

#[test]
fn extrusions_apart_along_their_spans_are_as_far_as_the_gap_and_their_profiles() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let eight = b.c(8.0);
    let dx = b.bin(BinOp::Sub, x, eight);
    let (xx, yy) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, y));
    let rr = b.bin(BinOp::Add, xx, yy);
    let r = b.un(UnOp::Sqrt, rr);
    let two = b.c(2.0);
    let pin = b.bin(BinOp::Sub, r, two);
    let (sx, sy) = (b.slab(x, 0.0, 5.0), b.slab(y, 0.0, 5.0));
    let plate = b.bin(BinOp::Max, sx, sy);
    let (sp, sq) = (b.slab(z, 2.5, 2.5), b.slab(z, 7.5, 1.5));
    let (plate, pin) = (b.bin(BinOp::Max, plate, sp), b.bin(BinOp::Max, pin, sq));
    let (plate, pin) = (Arc::new(b.tape(plate)), Arc::new(b.tape(pin)));
    let ways =
        [(plate.clone(), pin.clone(), false), (pin, plate, true)].map(|(grown, covered, swapped)| Way { grown, covered, lo: [-6.0, -6.0, -1.0], hi: [11.0, 6.0, 10.0], swapped });
    let (v, _, _, n) = clearance_now(&ways, &Ctx::new(0.0, vec![]), 1.4, 0.0125, BOXES);
    assert!(matches!(v, Verdict::Proven), "{v:?} after {n} boxes");
    let (v, pair, _, _) = clearance_now(&ways, &Ctx::new(0.0, vec![]), 1.42, 0.0125, BOXES);
    let Some((p, q)) = pair else { panic!("{v:?}") };
    assert!(distance_up(p, q) < 1.42, "{p:?} {q:?}");
}

/// A strip's end in a slot deeper than high: where the slot's back is far, its two sides alone say how far the wall is, and
/// what lies between them is between the wall's two halves and in neither.
#[test]
fn a_strip_is_clear_between_the_sides_of_a_deep_slot() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let mut b = B::new();
    let (block, slot) = (b.cuboid([0.0, 4.0, 5.5], [8.0, 4.0, 5.5]), b.cuboid([0.0, -1.4662, 9.0], [4.31, 2.5338, 0.945]));
    let beyond = b.un(UnOp::Neg, slot);
    let wall = b.bin(BinOp::Max, block, beyond);
    let far = b.cuboid([30.0, -6.0, 10.0], [8.0, 10.0, 10.0]);
    let wall = b.bin(BinOp::Min, wall, far);
    let strip = b.cuboid([0.0, -15.0, 9.0], [3.81, 15.0, 0.445]);
    let (wall, strip) = (Arc::new(b.tape(wall)), Arc::new(b.tape(strip)));
    let ways = [(wall.clone(), strip.clone(), false), (strip, wall, true)].map(|(grown, covered, swapped)| Way {
        grown,
        covered,
        lo: [-4.31, -30.5, 8.055],
        hi: [4.31, 0.5, 9.945],
        swapped,
    });
    let (v, _, _, n) = clearance_now(&ways, &Ctx::new(0.0, vec![]), 0.4, 0.0125, BOXES);
    assert!(matches!(v, Verdict::Proven), "{v:?} after {n} boxes");
}

#[test]
fn clearances_of_extrusions_agree_with_their_distances() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    #[derive(Clone, Copy)]
    struct Prism {
        c: [f64; 2],
        disc: Option<f64>,
        half: [f64; 2],
        z: [f64; 2],
        emax: bool,
    }
    let mut seed = 12345u64;
    let mut r = |a: f64, b: f64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        a + (b - a) * ((seed >> 11) as f64 / (1u64 << 53) as f64)
    };
    let gap = |a: [f64; 2], b: [f64; 2]| (b[0] - a[1]).max(a[0] - b[1]).max(0.0);
    let apart = |p: &Prism, q: &Prism| {
        let to_rect = |c: [f64; 2], h: [f64; 2], x: [f64; 2]| ((x[0] - c[0]).abs() - h[0]).max(0.0).hypot(((x[1] - c[1]).abs() - h[1]).max(0.0));
        let plane = match (p.disc, q.disc) {
            (Some(a), Some(b)) => ((p.c[0] - q.c[0]).hypot(p.c[1] - q.c[1]) - a - b).max(0.0),
            (Some(a), None) => (to_rect(q.c, q.half, p.c) - a).max(0.0),
            (None, Some(b)) => (to_rect(p.c, p.half, q.c) - b).max(0.0),
            (None, None) => gap([p.c[0] - p.half[0], p.c[0] + p.half[0]], [q.c[0] - q.half[0], q.c[0] + q.half[0]])
                .hypot(gap([p.c[1] - p.half[1], p.c[1] + p.half[1]], [q.c[1] - q.half[1], q.c[1] + q.half[1]])),
        };
        plane.hypot(gap(p.z, q.z))
    };
    let (mut proven, mut found) = (0, 0);
    for case in 0..60 {
        let shape = |r: &mut dyn FnMut(f64, f64) -> f64| -> Vec<Prism> {
            (0..if r(0.0, 1.0) < 0.3 { 2 } else { 1 })
                .map(|_| {
                    let z0 = r(-4.0, 3.0);
                    let disc = (r(0.0, 1.0) < 0.5).then(|| r(0.5, 3.0));
                    Prism { c: [r(-6.0, 6.0), r(-6.0, 6.0)], disc, half: [r(0.3, 3.0), r(0.3, 3.0)], z: [z0, z0 + r(0.5, 5.0)], emax: r(0.0, 1.0) < 0.7 }
                })
                .collect()
        };
        let (pa, pb) = (shape(&mut r), shape(&mut r));
        let truth = pa.iter().flat_map(|p| pb.iter().map(move |q| apart(p, q))).fold(f64::INFINITY, f64::min);
        let d = if case % 2 == 0 { (truth + r(-0.3, 0.3)).max(0.05) } else { r(0.05, 4.0) };
        let mut b = B::new();
        let mut field = |ps: &[Prism]| {
            let parts: Vec<_> = ps
                .iter()
                .map(|p| {
                    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
                    let profile = match p.disc {
                        Some(radius) => {
                            let (cx, cy) = (b.c(p.c[0]), b.c(p.c[1]));
                            let (dx, dy) = (b.bin(BinOp::Sub, x, cx), b.bin(BinOp::Sub, y, cy));
                            let (dx, dy) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, dy));
                            let rr = b.bin(BinOp::Add, dx, dy);
                            let (d, radius) = (b.un(UnOp::Sqrt, rr), b.c(radius));
                            b.bin(BinOp::Sub, d, radius)
                        }
                        None => {
                            let (sx, sy) = (b.slab(x, p.c[0], p.half[0]), b.slab(y, p.c[1], p.half[1]));
                            b.bin(BinOp::Max, sx, sy)
                        }
                    };
                    let span = b.slab(z, 0.5 * (p.z[0] + p.z[1]), 0.5 * (p.z[1] - p.z[0]));
                    b.bin(if p.emax { BinOp::Emax } else { BinOp::Max }, profile, span)
                })
                .collect();
            let f = parts.into_iter().reduce(|p, q| b.bin(BinOp::Min, p, q)).unwrap();
            Arc::new(b.tape(f))
        };
        let (a, c) = (field(&pa), field(&pb));
        let around = |ps: &[Prism]| -> (V3, V3) {
            let reach = |p: &Prism| p.disc.map_or(p.half, |r| [r, r]);
            let lo = ps.iter().fold([f64::INFINITY; 3], |l, p| [l[0].min(p.c[0] - reach(p)[0]), l[1].min(p.c[1] - reach(p)[1]), l[2].min(p.z[0])]);
            let hi = ps.iter().fold([f64::NEG_INFINITY; 3], |h, p| [h[0].max(p.c[0] + reach(p)[0]), h[1].max(p.c[1] + reach(p)[1]), h[2].max(p.z[1])]);
            (lo.map(|v| v - 0.5), hi.map(|v| v + 0.5))
        };
        let ((alo, ahi), (blo, bhi)) = (around(&pa), around(&pb));
        let ways = [Way { grown: a.clone(), covered: c.clone(), lo: blo, hi: bhi, swapped: false }, Way { grown: c, covered: a, lo: alo, hi: ahi, swapped: true }];
        match clearance_now(&ways, &Ctx::new(0.0, vec![]), d, 0.0125, BOXES).0 {
            Verdict::Proven => {
                assert!(truth >= d - 1e-9, "case {case}: {d} proven, the shapes {truth} apart");
                proven += 1;
            }
            Verdict::Disproven { value, .. } => {
                assert!(truth < d + 1e-9 && value < d, "case {case}: {d} found under by {value}, the shapes {truth} apart");
                found += 1;
            }
            Verdict::Unknown { .. } => {}
        }
    }
    assert!(proven > 15 && found > 15, "{proven} proven, {found} found");
}

#[test]
fn an_unknown_clearance_holds_to_the_accuracy_it_attained() {
    let mut b = crate::test_fields::B::new();
    let (p, q) = (ball(&mut b, 0.0, 2.0, true), ball(&mut b, 4.5, 2.0, true));
    let (p, q) = (Arc::new(b.tape(p)), Arc::new(b.tape(q)));
    let mut attained = 0;
    for d in [0.45, 0.499, 0.4999, 0.501, 0.55] {
        let way = Way { grown: p.clone(), covered: q.clone(), lo: [2.0, -2.0, -2.0], hi: [6.5, 2.0, 2.0], swapped: false };
        match clearance_now(&[way], &Ctx::new(0.0, vec![]), d, 0.05, BOXES).0 {
            Verdict::Proven => assert!(d <= 0.5, "{d} proven past the gap"),
            Verdict::Unknown { attained: Some(e), .. } => {
                assert!(d - e <= 0.5, "{d} holds to {e}: past the gap");
                attained += 1;
            }
            v => assert!(d > 0.5 || matches!(v, Verdict::Unknown { .. }), "{d}: {v:?}"),
        }
    }
    assert!(attained > 0, "no unknown attained an accuracy");
}

#[test]
fn a_clearance_that_does_not_read_t_has_its_witness_at_the_moment_asked() {
    let mut g = Graph::new();
    let ball = |g: &mut Graph, cx: f64| {
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let c = g.constant(cx);
        let dx = g.sub(x, c);
        let (xx, yy, zz) = (g.mul(dx, dx), g.mul(y, y), g.mul(z, z));
        let s = g.add(xx, yy);
        let s = g.add(s, zz);
        let r = g.un(ink_core::graph::UnOp::Sqrt, s);
        let one = g.constant(1.0);
        g.sub(r, one)
    };
    let (a, b) = (ball(&mut g, -1.5), ball(&mut g, 1.5));
    let (a, b) = (Arc::new(Tape::new(&g, a)), Arc::new(Tape::new(&g, b)));
    for t in [0.25, 0.75] {
        let ctx = Ctx { t_span: Some((0.0, 1.0)), ..Ctx::new(t, vec![]) };
        let way = Way { grown: a.clone(), covered: b.clone(), lo: [0.0, -1.5, -1.5], hi: [3.0, 1.5, 1.5], swapped: false };
        match clearance(&[way], &ctx, 2.0, 0.25, BOXES).0 {
            Verdict::Disproven { t: at, .. } => assert_eq!(at, t),
            v => panic!("{v:?}"),
        }
    }
}

#[test]
fn witnesses_carry_finite_in_span_moments() {
    let m = span_mid((1e308, 1.1e308));
    assert!((1e308..=1.1e308).contains(&m), "{m}");
    let mut g = Graph::new();
    let (h, t) = (g.constant(0.5), g.var(Var::T));
    let f = g.sub(h, t);
    let tape = Arc::new(Tape::new(&g, f));
    let ctx = Ctx { t_span: Some((1.0, 2.0)), ..Ctx::new(0.0, vec![]) };
    match prove_empty(&tape, &ctx, [-1.0; 3], [1.0; 3], Some(0.5), 0.5, 0.0).verdict {
        Verdict::Disproven { t, witness, .. } => assert!((1.0..=2.0).contains(&t) && witness.iter().all(|x| x.is_finite()), "{t} {witness:?}"),
        v => panic!("{v:?}"),
    }
}

#[test]
fn an_inside_pair_with_a_target_without_interior_ends() {
    if std::env::var_os("INK_INSIDE_PAIR_ALONE").is_some() {
        let mut b = crate::test_fields::B::new();
        let slab = b.cuboid([0.0; 3], [5.0, 5.0, 1.0]);
        let zero = b.c(0.0);
        let (ta, tb) = (Arc::new(b.tape(zero)), Arc::new(b.tape(slab)));
        let c = inside_pair(&ta, &tb, &Ctx::new(0.0, vec![]), ([-2.0, -2.0, 4.0], [2.0, 2.0, 6.0]), ([-5.0, -5.0, -1.0], [5.0, 5.0, 1.0]), 1e-3);
        assert!(c.is_none(), "{c:?}");
        return;
    }
    let (ok, cpu) = crate::test_fields::alone("query::tests::clearances::an_inside_pair_with_a_target_without_interior_ends", "INK_INSIDE_PAIR_ALONE");
    assert!(ok && cpu < 30.0, "{cpu:.1} CPU s (ok: {ok})");
}

#[test]
fn a_proof_refines_past_a_pass_with_many_undecided_cells() {
    use ink_core::graph::{BinOp, UnOp};
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    // The rod's radius is a root, the tube's is x cos a + |y| sin a: nothing says the two faces are alike.
    let (xx, yy) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y));
    let s = b.bin(BinOp::Add, xx, yy);
    let r = b.un(UnOp::Sqrt, s);
    let up = b.un(UnOp::Abs, y);
    let a = b.bin(BinOp::Atan2, up, x);
    let (cos, sin) = (b.un(UnOp::Cos, a), b.un(UnOp::Sin, a));
    let (across, along) = (b.bin(BinOp::Mul, x, cos), b.bin(BinOp::Mul, up, sin));
    let r2 = b.bin(BinOp::Add, across, along);
    let (inner, outer) = (b.c(20.0), b.c(20.002));
    let rod = b.bin(BinOp::Sub, r, inner);
    let tube = b.bin(BinOp::Sub, outer, r2);
    let (span, around) = (b.slab(z, 0.0, 50.0), b.cuboid([0.0; 3], [30.0, 30.0, 50.0]));
    let rod = b.bin(BinOp::Max, rod, span);
    let tube = b.bin(BinOp::Max, tube, around);
    let both = b.bin(BinOp::Max, rod, tube);
    let tape = Arc::new(b.tape(both));
    let s = prove_empty(&tape, &Ctx::new(0.0, vec![]), [-31.0, -31.0, -51.0], [31.0, 31.0, 51.0], None, 0.001, 0.0);
    assert!(matches!(s.verdict, Verdict::Proven) && s.res < 0.2 && s.exact, "{s:?}");
}

#[test]
fn a_witness_lies_in_the_region_asked() {
    use ink_core::graph::BinOp;
    let mut b = crate::test_fields::B::new();
    let x = b.v(Var::X);
    let (k3, k19, k31) = (b.c(0.007), b.c(-19.0), b.c(0.0075));
    let a = b.bin(BinOp::Sub, x, k3);
    let steep = b.bin(BinOp::Mul, k19, x);
    let steep = b.bin(BinOp::Sub, steep, k31);
    let f = b.bin(BinOp::Max, a, steep);
    let (y, z) = (b.v(Var::Y), b.v(Var::Z));
    let (sy, sz) = (b.slab(y, 0.5, 0.5), b.slab(z, 0.5, 0.5));
    let f = b.max3(f, sy, sz);
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]);
    let opts = crate::ranged::ProofOptions { res: Some(0.05), finest: 0.05, depth: 0, tol: 0.0, boxes: crate::query::BOXES };
    let (lo, hi) = ([0.0; 3], [1.0; 3]);
    match crate::ranged::prove(&tape, &ctx, lo, hi, &opts).verdict {
        crate::query::Verdict::Disproven { witness, .. } => {
            assert!((0..3).all(|k| (lo[k]..=hi[k]).contains(&witness[k])), "{witness:?}");
            assert!(eval_point(&tape, &ctx, witness) < 0.0, "{witness:?}");
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn a_ray_finds_material_behind_an_undecided_select() {
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, UnOp};
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (half, k) = (b.c(0.5), b.c(std::f64::consts::FRAC_PI_2));
    let ky = b.bin(BinOp::Mul, k, y);
    let cond = b.un(UnOp::Cos, ky);
    let (ten, zero) = (b.c(10.0), b.c(0.0));
    let sel = b.0.select(cond, ten, zero);
    let ramp = b.bin(BinOp::Sub, half, x);
    let a = b.bin(BinOp::Add, ramp, sel);
    let (sx, sy, sz) = (b.slab(x, 0.75, 0.5), b.slab(y, 1.0, 1.0), b.slab(z, 0.0, 1.0));
    let m = b.max3(sx, sy, sz);
    let f = b.bin(BinOp::Max, a, m);
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]);
    let t = ray_to(&Local::whole(&tape, &ctx), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], (0.0, 2.0), Side::Inside, 2e-9);
    assert!(t.is_some_and(|h| (h.t - 0.5).abs() < 1e-6 && h.rounding.is_some()), "{t:?}");
}

#[test]
fn ray_segment_boxes_hold_the_real_segment() {
    let mut r = 0x9e3779b97f4a7c15u64;
    let mut f = || {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        (r >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    for _ in 0..10000 {
        let (o, dir, t) = ([f(), f(), f()], [f(), f(), f()], f().abs() * 10.0);
        let b = segment_box(o, dir, t, t);
        for k in 0..3 {
            assert!(b[k].contains(t.mul_add(dir[k], o[k])), "{o:?} {dir:?} {t}");
        }
    }
}

#[test]
fn a_way_ended_at_its_floor_proves_a_nearer_question() {
    use crate::test_fields::B;
    let mut b = B::new();
    let wedge = |b: &mut B, apex: V3, across: usize, s: f64, back: f64, h: f64| {
        let p = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let side = |b: &mut B, sign: f64| {
            let (ax, aa) = (b.c(apex[0]), b.c(apex[across]));
            let (dx, da) = (b.bin(BinOp::Sub, p[0], ax), b.bin(BinOp::Sub, p[across], aa));
            let (nx, na) = (b.c(s), b.c(sign * (1.0 - s * s).sqrt()));
            let (u, v) = (b.bin(BinOp::Mul, dx, nx), b.bin(BinOp::Mul, da, na));
            b.bin(BinOp::Add, u, v)
        };
        let (l, r) = (side(b, 1.0), side(b, -1.0));
        let k = b.c(back);
        let cut = b.bin(BinOp::Sub, k, p[0]);
        let lr = b.bin(BinOp::Max, l, r);
        let along = b.slab(p[3 - across], 0.0, h);
        b.max3(lr, cut, along)
    };
    let shape_b = wedge(&mut b, [1.0, 0.0, 0.0], 1, 0.5, -1.0, 1.0);
    let face = b.cuboid([3.0, 0.0, 0.0], [1.0, 2.0, 2.0]);
    let edge = wedge(&mut b, [-3.0, 0.0, 0.0], 2, 0.4, -5.0, 2.0);
    let shape_a = b.bin(BinOp::Min, face, edge);
    let (a, other) = (Arc::new(b.tape(shape_a)), Arc::new(b.tape(shape_b)));
    let ways = [
        Way { grown: a.clone(), covered: other.clone(), lo: [-1.0, -1.16, -1.0], hi: [1.0, 1.16, 1.0], swapped: false },
        Way { grown: other, covered: a, lo: [-5.0, -2.0, -2.0], hi: [4.0, 2.0, 2.0], swapped: true },
    ];
    let m = min_distance_now(&ways, &Ctx::new(0.0, vec![]), 1.2, None, 0.4, 0.05, BOXES);
    let (gap, ..) = m.upper.expect("the pair across the gap of 1");
    assert!((1.0..1.2).contains(&gap), "{m:?}");
    assert!(m.ended.is_none() && m.lower == gap - 0.4, "{m:?}");
}

/// |a - c| - h: a slab of half-width h about c.
fn slab(b: &mut crate::test_fields::B, a: NodeId, c: f64, h: f64) -> NodeId {
    let c = b.c(c);
    let d = b.bin(BinOp::Sub, a, c);
    let d = b.un(UnOp::Abs, d);
    let h = b.c(h);
    b.bin(BinOp::Sub, d, h)
}

fn circle(b: &mut crate::test_fields::B, u: NodeId, v: NodeId, r: f64) -> NodeId {
    let (uu, vv) = (b.un(UnOp::Square, u), b.un(UnOp::Square, v));
    let s = b.bin(BinOp::Add, uu, vv);
    let d = b.un(UnOp::Sqrt, s);
    let r = b.c(r);
    b.bin(BinOp::Sub, d, r)
}

/// x, y, z turned 20 degrees about y, then 30 about x.
fn turned(b: &mut crate::test_fields::B) -> [NodeId; 3] {
    let (ax, ay) = (30.0_f64, 20.0_f64);
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (say, cay) = ay.to_radians().sin_cos();
    let (s_ay, c_ay) = (b.c(say), b.c(cay));
    let (cxv, szv) = (b.bin(BinOp::Mul, c_ay, x), b.bin(BinOp::Mul, s_ay, z));
    let (sxv, czv) = (b.bin(BinOp::Mul, s_ay, x), b.bin(BinOp::Mul, c_ay, z));
    let (x1, z1) = (b.bin(BinOp::Sub, cxv, szv), b.bin(BinOp::Add, sxv, czv));
    let (sax, cax) = ax.to_radians().sin_cos();
    let (s_ax, c_ax) = (b.c(sax), b.c(cax));
    let (cyv, sz2) = (b.bin(BinOp::Mul, c_ax, y), b.bin(BinOp::Mul, s_ax, z1));
    let (cz2, sy2) = (b.bin(BinOp::Mul, c_ax, z1), b.bin(BinOp::Mul, s_ax, y));
    [x1, b.bin(BinOp::Add, cyv, sz2), b.bin(BinOp::Sub, cz2, sy2)]
}

/// A tilted plate extruded along a slanted axis, stacked above a second plate turned the same way,
/// is clear to any distance less than the slab gap along the shared axis. The extrusion detector
/// shares its certification with `feature::tilted`, so the slab bounds carry the same rounding
/// proofs, and the search returns Proven without opening a single box when the gap holds.
#[test]
fn tilted_extrusions_apart_along_their_shared_axis_are_proven_clear() {
    let disk = |b: &mut crate::test_fields::B, z_c: f64| {
        let [x, y, z] = turned(b);
        let prof = circle(b, x, y, 1.0);
        let span = slab(b, z, z_c, 0.1);
        b.bin(BinOp::Emax, prof, span)
    };
    let mut ba = crate::test_fields::B::new();
    let a = disk(&mut ba, 0.0);
    let ta = Arc::new(ba.tape(a));
    let mut bb = crate::test_fields::B::new();
    let b_node = disk(&mut bb, 2.0);
    let tb = Arc::new(bb.tape(b_node));
    let ways = [(ta.clone(), tb.clone(), false), (tb, ta, true)].map(|(grown, covered, swapped)| Way { grown, covered, lo: [-2.5, -2.5, -0.5], hi: [2.5, 2.5, 2.5], swapped });
    let ctx = Ctx::new(0.0, vec![]);
    // Along the shared tilted axis, the disk centres sit 2 apart and each is 0.1 thick: the slab
    // gap is 2 - 0.2 = 1.8, so d of 1.7 settles with zero boxes opened: the shortcut returns
    // Proven straight from the two slab bounds along the shared axis.
    let (v, _, _, n) = clearance_now(&ways, &ctx, 1.7, 0.0125, 1 << 20);
    assert!(matches!(v, Verdict::Proven), "clearance at d=1.7 is Proven, got {v:?}");
    assert_eq!(n, 0, "tilted shortcut opens no boxes");
    // A d above the gap must find a witness through the normal search.
    let (v, pair, _, _) = clearance_now(&ways, &ctx, 1.95, 0.0125, 1 << 20);
    let Some((p, q)) = pair else { panic!("d=1.95 should disprove, got {v:?}") };
    assert!(distance_up(p, q) < 1.95, "witness pair {p:?} {q:?} within d");
}

/// A tilted disk and an obstruction placed between it and another disk — well inside the apparent
/// axial gap — proves the clearance NEVER settles above the obstruction's wall. The tilted
/// shortcut must not short-circuit past a shape it does not see on either way's tapes.
#[test]
fn tilted_obstruction_inside_the_apparent_gap_is_not_missed_by_clearance() {
    // A disk at the origin plane; the "obstruction" disk is a thin tile at z = 1.0 (half way).
    let mut ba = crate::test_fields::B::new();
    let a = {
        let [x, y, z] = turned(&mut ba);
        let prof = circle(&mut ba, x, y, 1.0);
        let span = slab(&mut ba, z, 0.0, 0.1);
        ba.bin(BinOp::Emax, prof, span)
    };
    let ta = Arc::new(ba.tape(a));
    // The covered side is the UNION (min) of a far disk and a tiny obstruction tile across the gap.
    let mut bb = crate::test_fields::B::new();
    let b_node = {
        let [x, y, z] = turned(&mut bb);
        let far_prof = circle(&mut bb, x, y, 1.0);
        let far_span = slab(&mut bb, z, 2.0, 0.1);
        let far = bb.bin(BinOp::Emax, far_prof, far_span);
        let ob_prof = circle(&mut bb, x, y, 0.3);
        let ob_span = slab(&mut bb, z, 1.0, 0.05);
        let obstruction = bb.bin(BinOp::Emax, ob_prof, ob_span);
        bb.bin(BinOp::Min, far, obstruction)
    };
    let tb = Arc::new(bb.tape(b_node));
    let ways = [(ta.clone(), tb.clone(), false), (tb, ta, true)].map(|(grown, covered, swapped)| Way { grown, covered, lo: [-2.5, -2.5, -0.5], hi: [2.5, 2.5, 2.5], swapped });
    let ctx = Ctx::new(0.0, vec![]);
    // The obstruction's cap at z_t = 0.95 lies 0.85 from A's cap at z_t = 0.1: any d above 0.85
    // must find the pair, not settle on the far disk's 1.8 gap.
    let (v, pair, _, _) = clearance_now(&ways, &ctx, 0.9, 0.0125, 1 << 20);
    let Some((p, q)) = pair else { panic!("obstruction at ~0.85 must disprove d=0.9, got {v:?}") };
    assert!(distance_up(p, q) < 0.9, "witness within d: {p:?} {q:?}");
}

/// Projection-error bound: two slabs whose span-form coefficients differ
/// slightly — `x + y` vs `(129 x + 127 y) / 128` — have axes separated by less than one ULP of
/// cosine distance from a shared axis (`cos ≈ 0.999969`), so the old `0.9999` threshold admitted
/// them. Projected along `[-10, 10]^3`, the axis mismatch grows to about `0.12`, dropping the
/// true Euclidean gap well below `d = 0.65`: the shortcut must NOT prove clearance here.
#[test]
fn tilted_shortcut_rejects_near_but_not_identical_axes() {
    use crate::test_fields::B;
    use ink_core::graph::BinOp;
    // Each shape is a cap slab along a near-shared axis combined with a wide `z` half-space.
    // The half-space reads an axis perpendicular to the span, so `tilted::extrusions` detects
    // it as a tilted extrusion (span = cap slab along the near axis, profile = the z range).
    // The axes `(1, 1, 0)` and `(129, 127, 0)` differ by cosine distance `~0.00007` from a
    // true shared axis — the old `|cos| < 0.9999` threshold admitted them, but projected across
    // `[-10, 10]^3` the axis mismatch grows to `~0.12`, dropping the true Euclidean gap well
    // below `d = 0.65`: the shortcut must NOT prove clearance here.
    let make = |b: &mut B, coeffs: (f64, f64), c: f64, h: f64| {
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let (cx, cy) = (b.c(coeffs.0), b.c(coeffs.1));
        let (xc, yc) = (b.bin(BinOp::Mul, cx, x), b.bin(BinOp::Mul, cy, y));
        let sum = b.bin(BinOp::Add, xc, yc);
        // Span (cap slab) along the near-shared axis.
        let span = b.slab(sum, c, h);
        // Profile: a thin `z ∈ [-1, 1]` slab — reads `z` (perpendicular to the span axis) so
        // `tilted::extrusions` classifies it as profile. Half-width 1 is below box extent 10, so
        // the profile actually constrains and is not dropped by `signed` simplification.
        let profile = b.slab(z, 0.0, 1.0);
        b.bin(BinOp::Emax, profile, span)
    };
    let mut ba = B::new();
    let a = make(&mut ba, (1.0, 1.0), 0.0, 1.0);
    let ta = Arc::new(ba.tape(a));
    let mut bb = B::new();
    let b_node = make(&mut bb, (129.0 / 128.0, 127.0 / 128.0), 3.0, 1.0);
    let tb = Arc::new(bb.tape(b_node));
    let ways = [(ta.clone(), tb.clone(), false), (tb, ta, true)].map(|(grown, covered, swapped)| Way { grown, covered, lo: [-10.0; 3], hi: [10.0; 3], swapped });
    let ctx = Ctx::new(0.0, vec![]);
    let (v, _, _, _) = clearance_now(&ways, &ctx, 0.65, 0.5, 1 << 14);
    assert!(!matches!(v, Verdict::Proven), "d=0.65 on near-but-not-identical axes must NOT prove: {v:?}");
}

/// Certified outer slab, not bisected midpoints: `3 x - 1` has its cap at
/// `x = 1/3`, which is not a float. The float immediately below `1/3` evaluates to a tiny
/// negative — `eval_point(3 x - 1) == -1.11e-16` — so a bisected point root can land at
/// `float_below(1/3)`, which is INSIDE the material (`3 x - 1 < 0`). A cap drop relying on that
/// bisected root would then wrongly prove a slab strictly positive past the inward-rounded
/// boundary, dropping a real cap. `certify_span` must instead return outer brackets that
/// enclose the actual zero crossing, never clipping it off by rounding.
#[test]
fn tilted_shortcut_uses_outer_brackets_not_bisected_roots() {
    use crate::feature::{Frame, certify_span};
    use crate::test_fields::B;
    use ink_core::graph::BinOp;
    use ink_core::interval::I;
    // Build a span tape for `3 x - 1` — solid where this is < 0 (i.e. x < 1/3), air where > 0.
    let mut b = B::new();
    let x = b.v(Var::X);
    let three = b.c(3.0);
    let one = b.c(1.0);
    let three_x = b.bin(BinOp::Mul, three, x);
    let s_expr = b.bin(BinOp::Sub, three_x, one);
    // Flank to make it a proper span: take `max(3 x - 1, -(3 x + 1))` → solid in `x ∈ [-1/3, 1/3]`.
    let neg_three_x = b.un(ink_core::graph::UnOp::Neg, three_x);
    let lower_cap = b.bin(ink_core::graph::BinOp::Sub, neg_three_x, one);
    let span_node = b.bin(ink_core::graph::BinOp::Max, s_expr, lower_cap);
    let span_tape = b.tape(span_node);
    let ctx = Ctx::new(0.0, vec![]);
    // Along the world x-axis, use world frame.
    let frame = Frame { e: [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]], axis: Some(0) };
    let line = [0.0, 0.0];
    let s = I::new(-1.0, 1.0);
    // Reasonable sampling and bracketing scales.
    let (h, tol, entry_reach, eps, lean) = (0.1, 1e-6, 1e-4, 5e-3, 0.0);
    let cert = certify_span(&span_tape, &ctx, &frame, line, s, h, tol, entry_reach, eps, lean).expect("certify_span finds the span");
    let (outer_lo, outer_hi) = (cert.outer_lo, cert.outer_hi);
    // tuple-based (pre-fix) verification
    // The true solid extent is x ∈ [-1/3, 1/3]. Certified outer brackets must enclose it — i.e.
    // `outer_lo <= -1/3` and `outer_hi >= 1/3`. Bisected midpoints could sit INSIDE the solid
    // (at `float_below(1/3)` where the point value is -1.11e-16), which would be a `0.333...`
    // float above `outer_hi` — unsound. The fix returns the whole bracket, outer-rounded.
    let one_third = 1.0_f64 / 3.0;
    assert!(outer_lo <= -one_third, "outer_lo {outer_lo} must enclose -1/3 ({})", -one_third);
    assert!(outer_hi >= one_third, "outer_hi {outer_hi} must enclose 1/3 ({one_third})");
    // Sanity: at `outer_lo` and `outer_hi` the span should be in air (positive) on the whole box
    // — i.e. no solid point past the bracket.
    use ink_core::eval::eval_point;
    let at = |xv: f64| eval_point(&span_tape, &ctx, [xv, 0.0, 0.0]);
    assert!(at(outer_lo) > 0.0, "span at outer_lo {outer_lo} is {} (must be > 0)", at(outer_lo));
    assert!(at(outer_hi) > 0.0, "span at outer_hi {outer_hi} is {} (must be > 0)", at(outer_hi));
    // float_below(1/3) sits inside the solid — the bisected root would fall there. The outer
    // bracket must NOT equal float_below(1/3).
    let fb_third = one_third.next_down();
    assert!(at(fb_third) < 0.0, "float_below(1/3) must be inside the solid: span = {}", at(fb_third));
    assert!(outer_hi >= one_third, "outer_hi must enclose the true crossing, not stop at float_below(1/3)");
}

/// Grown certified over `grown_box`, not `way_box`: with two parallel bands
/// in `grown` and only `covered`'s single slab, certifying `grown` over `way_box` misses a
/// second axial band of `grown` that sits just outside `way_box` within `d` of `covered`. The
/// fix certifies `grown` over `grown_box = way_box + d` outward, and the second band blocks
/// extrusion certification (it is no longer a simple extrusion), so the shortcut returns false
/// and the clearance proof must not short-circuit on the `way_box`-local bound.
#[test]
fn tilted_shortcut_rejects_grown_with_band_just_outside_way_box() {
    use crate::test_fields::B;
    use ink_core::graph::BinOp;
    // Each shape is `max(span, bars)` where span = min(slab_in, slab_out) (the union of two
    // z-slabs) and bars are perpendicular `(x, y)` profile bars. Pre-fix certifies `grown` over
    // `way_box` z ∈ [-5, 5], where `slab_out` at z = 5.3 is always positive — the point-level
    // search in `certify_span` sees the `min` as just `slab_in`, and extrusions certifies a
    // clean single z-slab at z = 0. The shortcut then compares this spurious inner-only extent
    // to `covered`'s band at z = 4.6 and falsely proves a `d = 0.8` clearance, even though A's
    // actual outer band at z = 5.3 is only 0.7 away from B. Post-fix certifies over grown_box
    // z ∈ [-5.8, 5.8], where the two bands are both visible and `certify_span` fails on the
    // non-connected axial support.
    // Both axial bands are 0.5 wide (half-width 0.25), well above the extrusion certificate's
    // minimum axial span: with 0.2-wide bands the old shortcut rejected `grown` on span size
    // alone and the test would pass trivially without exercising the certify-over-grown-box
    // fix at all.
    let profile_bars = |b: &mut B| {
        let (x, y) = (b.v(Var::X), b.v(Var::Y));
        let (px, py) = (b.slab(x, 0.0, 3.0), b.slab(y, 0.0, 3.0));
        b.bin(BinOp::Max, px, py)
    };
    let mut ba = B::new();
    let z_a = ba.v(Var::Z);
    let (slab_a_in, slab_a_out) = (ba.slab(z_a, 0.0, 0.25), ba.slab(z_a, 5.3, 0.25));
    let span_a = ba.bin(BinOp::Min, slab_a_in, slab_a_out);
    let bars_a = profile_bars(&mut ba);
    let a_full = ba.bin(BinOp::Max, span_a, bars_a);
    let ta = Arc::new(ba.tape(a_full));
    let mut bb = B::new();
    let z_b = bb.v(Var::Z);
    let slab_b = bb.slab(z_b, 4.6, 0.25);
    let bars_b = profile_bars(&mut bb);
    let band_b = bb.bin(BinOp::Max, slab_b, bars_b);
    let tb = Arc::new(bb.tape(band_b));
    // Single-way setup: grown = A (with the outer band at z = 5.3), covered = B (fits inside
    // `way_box` z ∈ [-5, 5]). Pre-fix certifies A over `way_box` where `slab_out` is always
    // positive and `signed`/`certify_span` see only `slab_in`, so the shortcut treats A as a
    // single z-slab at z = 0 that is 4.4 apart from B — unsoundly Proven. The fix certifies A
    // over `grown_box = way_box + d` (z ∈ [-5.8, 5.8]) where both bands are visible and
    // `certify_span` fails on the disconnected axial support.
    let way = Way { grown: ta, covered: tb, lo: [-5.0, -5.0, -5.0], hi: [5.0, 5.0, 5.0], swapped: false };
    let ctx = Ctx::new(0.0, vec![]);
    let (v, _, _, _) = clearance_now(&[way], &ctx, 0.8, 0.5, 1 << 14);
    assert!(!matches!(v, Verdict::Proven), "grown has a second band within d just outside way_box: must NOT prove: {v:?}");
}

#[test]
fn a_stop_keeps_the_larger_bound_the_other_way_proved() {
    let u = |bound, ended| search::Undecided { bound, cells: 1, volume: 1.0, cell: None, ended, hunt: None };
    for ended in [[u(0.8, Ended::Finest), u(0.1, Ended::Stopped)], [u(0.1, Ended::Stopped), u(0.8, Ended::Finest)]] {
        let want = if ended[0].bound == 0.8 { 0 } else { 1 };
        let (k, b) = best(&ended.map(Some)).expect("both ended");
        assert_eq!((k, b.bound, b.ended), (want, 0.8, Ended::Stopped));
    }
    let (k, b) = best(&[Some(u(0.3, Ended::Finest)), Some(u(0.3, Ended::Limit))]).expect("both ended");
    assert_eq!((k, b.ended), (0, Ended::Finest), "the first on a tie");
}

/// A plate 2 thick with a tab on its top edge (x 10..30, y up to 20), and the tab cut from it past y = -2: the
/// plate the tab folded out of. `side` is where the outline's edge beside the tab stands and `cut` where the
/// cut's does, each read at `x` (the plate's own x, moved or not). At 10 both, the field is 0 on the plane
/// x = 10 over the tab's length and above 0 either side.
fn plate_less_its_tab(b: &mut crate::test_fields::B, x: NodeId, side: NodeId, cut: NodeId) -> NodeId {
    let (y, z) = (b.v(Var::Y), b.v(Var::Z));
    let most = |b: &mut crate::test_fields::B, terms: &[NodeId], op: BinOp| terms[1..].iter().fold(terms[0], |m, &t| b.bin(op, m, t));
    let past = |b: &mut crate::test_fields::B, v: NodeId, c: f64, over: bool| {
        let c = b.c(c);
        if over { b.bin(BinOp::Sub, v, c) } else { b.bin(BinOp::Sub, c, v) }
    };
    let plate = [past(b, x, 0.0, false), past(b, x, 80.0, true), past(b, y, -30.0, false), past(b, y, 0.0, true)];
    let plate = most(b, &plate, BinOp::Max);
    let tab = [b.bin(BinOp::Sub, side, x), past(b, x, 30.0, true), past(b, y, -6.5, false), past(b, y, 20.0, true)];
    let tab = most(b, &tab, BinOp::Max);
    let outline = b.bin(BinOp::Min, plate, tab);
    let taken = [b.bin(BinOp::Sub, x, cut), past(b, x, 30.0, false), past(b, y, -2.0, true)];
    let taken = most(b, &taken, BinOp::Min);
    let thick = b.slab(z, 1.0, 1.0);
    b.max3(outline, taken, thick)
}

fn beside_the_tab(side: f64, cut: f64, [px, y]: [f64; 2]) -> Verdict {
    let mut b = crate::test_fields::B::new();
    let (x, side, cut) = (b.v(Var::X), b.c(side), b.c(cut));
    let plate = plate_less_its_tab(&mut b, x, side, cut);
    let probe = b.cuboid([px, y, 1.0], [1.0; 3]);
    let way = Way { grown: Arc::new(b.tape(plate)), covered: Arc::new(b.tape(probe)), lo: [px - 1.0, y - 1.0, 0.0], hi: [px + 1.0, y + 1.0, 2.0], swapped: false };
    clearance_now(&[way], &Ctx::new(0.0, vec![]), 5.0, 0.01, 200_000).0
}

#[test]
fn space_a_cut_left_beside_its_outline_s_edge_is_clear_and_a_sliver_there_is_not() {
    // The cut's side on the outline's: no material within 5 of a box across their plane, 9 beyond the plate.
    assert!(matches!(beside_the_tab(10.0, 10.0, [10.0, 12.0]), Verdict::Proven));
    // The outline a hair proud of the cut, or the cut a hair short of the outline: a fin of material 22 long and
    // far thinner than any cell. Never clear; found or not, it is not proven away.
    for (side, cut) in [(10.0 - 1e-9, 10.0), (10.0f64.next_down(), 10.0), (10.0, 10.0 + 1e-9), (10.0, 10.0f64.next_up())] {
        assert!(!matches!(beside_the_tab(side, cut, [10.0, 12.0]), Verdict::Proven), "outline at {side:?}, cut at {cut:?}");
    }
    // Nearer the plate a box is 4 from its edge, plane or no plane.
    assert!(!matches!(beside_the_tab(10.0, 10.0, [10.0, 5.0]), Verdict::Proven));
    let near = beside_the_tab(10.0, 10.0, [3.0, 5.0]);
    assert!(matches!(near, Verdict::Disproven { .. }), "{near:?}");
}

#[test]
fn a_cut_meeting_its_outline_s_edge_is_clear_as_both_move_and_not_where_a_band_parts_them() {
    use crate::test_fields::B;
    // Plate and probe slide together at a rate no float product is exact at: the plane moves, the faces still meet.
    let moving = |proud: f64, band: Option<f64>| {
        let mut b = B::new();
        let (x, t, rate) = (b.v(Var::X), b.v(Var::T), b.c(7.3));
        let travel = b.bin(BinOp::Mul, rate, t);
        let x = b.bin(BinOp::Sub, x, travel);
        let ten = b.c(10.0);
        let side = match band {
            Some(_) => {
                let p = b.v(Var::Param(0));
                b.bin(BinOp::Add, ten, p)
            }
            None => b.c(10.0 - proud),
        };
        let plate = plate_less_its_tab(&mut b, x, side, ten);
        let (y, z) = (b.v(Var::Y), b.v(Var::Z));
        let (px, py, pz) = (b.slab(x, 10.0, 1.0), b.slab(y, 12.0, 1.0), b.slab(z, 1.0, 1.0));
        let probe = b.max3(px, py, pz);
        let ctx = Ctx { t_span: Some((0.0, 1.0)), p_spans: ink_core::eval::ParamSpans::new(band.map(|w| (0, (-w, w)))), ..Ctx::new(0.5, vec![0.0]) };
        let way = Way { grown: Arc::new(b.tape(plate)), covered: Arc::new(b.tape(probe)), lo: [9.0, 11.0, 0.0], hi: [18.3, 13.0, 2.0], swapped: false };
        clearance_now(&[way], &ctx, 5.0, 0.01, 200_000).0
    };
    assert!(matches!(moving(0.0, None), Verdict::Proven));
    assert!(!matches!(moving(1e-9, None), Verdict::Proven), "a fin a hair thick rides along");
    // The outline's edge within a band of the cut's: at the band's low end it stands proud, a fin.
    assert!(!matches!(moving(0.0, Some(1e-6)), Verdict::Proven));
}

#[test]
fn matching_faces_at_one_float_or_one_moment_cannot_prove_air() {
    let mut b = crate::test_fields::B::new();
    let (x, t, ten) = (b.v(Var::X), b.v(Var::T), b.c(10.0));
    let probe = b.cuboid([10.0, 12.0, 1.0], [1.0; 3]);
    let covered = Arc::new(b.tape(probe));
    let cell = [I::new(9.0, 11.0), I::new(11.0, 13.0), I::new(0.0, 2.0)];
    let check = |plate: Tape, ctx: &Ctx| {
        assert!(!ink_core::sign::none_inside_where_faces_meet(&plate, ctx, cell));
        let way = Way { grown: Arc::new(plate), covered: covered.clone(), lo: cell.map(|v| v.lo), hi: cell.map(|v| v.hi), swapped: false };
        clearance_now(&[way], ctx, 5.0, 0.01, 200_000).0
    };

    // The real sum is a quarter of a floating-point step above 10. Its point
    // evaluation rounds to the outline edge, but the interval includes the fin.
    let at = Ctx::new(0.5, vec![]);
    let width = b.c((10.0f64.next_up() - 10.0) / 4.0);
    let cut = b.0.bin_real(BinOp::Add, ten, width);
    assert_eq!(eval_point(&b.tape(cut), &at, [0.0; 3]), 10.0);
    assert!(eval_interval(&b.tape(cut), &at, [I::point(0.0); 3], None).hi > 10.0);
    let plate = plate_less_its_tab(&mut b, x, ten, cut);
    assert!(!matches!(check(b.tape(plate), &at), Verdict::Proven));

    // Opposite velocities. At the midpoint the faces coincide everywhere,
    // but at t = 1 the probe runs through a full millimetre of material.
    let half = b.c(0.5);
    let travel = b.bin(BinOp::Sub, t, half);
    let local_x = b.bin(BinOp::Sub, x, travel);
    let relative = b.bin(BinOp::Add, travel, travel);
    let side = b.bin(BinOp::Sub, ten, relative);
    let plate = plate_less_its_tab(&mut b, local_x, side, ten);
    let plate = b.tape(plate);
    assert!(ink_core::sign::none_inside_where_faces_meet(&plate, &at, cell));
    assert!(eval_point(&plate, &Ctx::new(1.0, vec![]), [10.0, 12.0, 1.0]) < 0.0);
    let verdict = check(plate, &Ctx { t_span: Some((0.0, 1.0)), ..at });
    assert!(matches!(verdict, Verdict::Disproven { .. }), "{verdict:?}");
}
