//! Following thin material: walks, the pieces in a box, and what the material joins.

use super::*;

#[test]
fn a_sheet_tilted_or_bent_is_followed_to_the_bodies_it_joins() {
    use ink_core::graph::{Graph, NodeId, Var};
    let mut g = Graph::new();
    let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let slab = |g: &mut Graph, f: NodeId, lo: f64, hi: f64| {
        let (l, h) = (g.constant(lo), g.constant(hi));
        let (under, over) = (g.sub(l, f), g.sub(f, h));
        g.max(under, over)
    };
    let all = |g: &mut Graph, of: &[NodeId], least: bool| of[1..].iter().fold(of[0], |a, &b| if least { g.min(a, b) } else { g.max(a, b) });
    let boxed = |g: &mut Graph, lo: V3, hi: V3| {
        let sides: Vec<_> = (0..3).map(|a| slab(g, at[a], lo[a], hi[a])).collect();
        all(g, &sides, false)
    };
    let blocks = [boxed(&mut g, [-2.0, -2.0, -2.0], [0.0, 2.0, 2.0]), boxed(&mut g, [1.0, -2.0, -2.0], [3.0, 2.0, 2.0])];
    let seen = |p: V3| p[0] <= 0.0 || p[0] >= 1.0;
    let ctx = Ctx::new(0.0, Vec::new());
    let sides = |g: &mut Graph, sheet: NodeId, from: V3| -> (bool, bool) {
        let part = all(g, &[blocks[0], blocks[1], sheet], true);
        let tape = Arc::new(Tape::new(g, part));
        let mut follow = Follow::new(&tape, &ctx, 0.25);
        follow.from(from, &seen);
        let led = follow.followed();
        assert!(led.short.is_none(), "a sheet's free edge is its end: {:?}", led.short);
        let held = || led.at.iter().zip(&led.held).filter(|h| *h.1).map(|h| h.0);
        (held().any(|p| p[0] <= 0.0), held().any(|p| p[0] >= 1.0))
    };
    for to in [1.2, 0.95] {
        let level = boxed(&mut g, [-0.2, -0.5, 0.3], [to, 0.5, 0.302]);
        assert_eq!(sides(&mut g, level, [0.5, 0.1, 0.301]), (true, to > 1.0), "level, to {to}");
        let tilted = {
            let k = g.constant(0.3);
            let kx = g.mul(k, at[0]);
            let across = g.sub(at[2], kx);
            let of = [slab(&mut g, across, 0.3, 0.302), slab(&mut g, at[0], -0.2, to), slab(&mut g, at[1], -0.5, 0.5)];
            all(&mut g, &of, false)
        };
        assert_eq!(sides(&mut g, tilted, [0.5, 0.1, 0.451]), (true, to > 1.0), "tilted, to {to}");
        let bent = {
            let runs =
                [boxed(&mut g, [-0.2, -0.5, 0.3], [0.5, 0.5, 0.302]), boxed(&mut g, [0.498, -0.5, 0.3], [0.5, 0.5, 0.9]), boxed(&mut g, [0.498, -0.5, 0.898], [to, 0.5, 0.9])];
            all(&mut g, &runs, true)
        };
        assert_eq!(sides(&mut g, bent, [0.2, 0.1, 0.301]), (true, to > 1.0), "bent, to {to}");
    }
    let level = boxed(&mut g, [-0.2, -0.5, 0.3], [1.2, 0.5, 0.302]);
    let part = all(&mut g, &[blocks[0], blocks[1], level], true);
    let tape = Arc::new(Tape::new(&g, part));
    for (most, short) in [(10, true), (MOST, false)] {
        let mut follow = Follow::new(&tape, &ctx, 0.25).at_most(most);
        follow.from([0.5, 0.1, 0.301], &seen);
        assert_eq!(follow.followed().short.is_some(), short, "{most} points");
    }
    // A walk already short, here started in air, follows nothing more: it is told short whatever
    // else it would follow.
    let mut follow = Follow::new(&tape, &ctx, 0.25);
    follow.start_at([0.5, 0.1, 0.4], &seen);
    assert!(follow.short().is_some());
    follow.from([0.5, 0.1, 0.301], &seen);
    assert!(follow.followed().at.is_empty());
    // Nor is material followed whole from a point (`start_at`) after any was followed by probes
    // alone: it would be joined to that and taken as followed whole.
    let mut follow = Follow::new(&tape, &ctx, 0.25);
    follow.from([0.5, 0.1, 0.301], &seen);
    assert!(follow.short().is_none());
    follow.start_at([0.5, 0.3, 0.301], &seen);
    assert!(follow.short().is_some());
}

// S3: where every probe misses, the material is not taken to end.
#[test]
fn material_no_probe_leads_on_from_is_followed_only_to_an_end_that_is_shown() {
    use ink_core::graph::{Graph, NodeId, UnOp, Var};
    let ctx = Ctx::new(0.0, Vec::new());
    let s = 0.25;
    let c: V3 = [0.3, 0.2, 0.1];
    let from = |g: &mut Graph| -> [NodeId; 3] {
        std::array::from_fn(|a| {
            let (x, at) = (g.var([Var::X, Var::Y, Var::Z][a]), g.constant(c[a]));
            g.sub(x, at)
        })
    };
    let sum = |g: &mut Graph, of: [NodeId; 3]| {
        let xy = g.add(of[0], of[1]);
        g.add(xy, of[2])
    };
    let led = |g: &Graph, root: NodeId, start: V3, seen: &dyn Fn(V3) -> bool| {
        let tape = Arc::new(Tape::new(g, root));
        let mut follow = Follow::new(&tape, &ctx, s);
        follow.from(start, seen);
        follow.followed()
    };
    // A wire along (1, 2, 3), a billionth of a sample in radius, by its squared distance:
    // no slope on its axis, and no probe from a point of the axis lands in it.
    let mut g = Graph::new();
    let r = from(&mut g);
    let d = v3::unit([1.0, 2.0, 3.0]);
    let squares = r.map(|x| g.un(UnOp::Square, x));
    let rr = sum(&mut g, squares);
    let parts: [NodeId; 3] = std::array::from_fn(|a| {
        let k = g.constant(d[a]);
        g.mul(k, r[a])
    });
    let along = sum(&mut g, parts);
    let along = g.un(UnOp::Square, along);
    let (off, radius) = (g.sub(rr, along), g.constant((1e-9 * s).powi(2)));
    let wire = g.sub(off, radius);
    let out = led(&g, wire, c, &|_| false);
    assert!(out.short.is_some(), "a wire through a point no probe leads on from: {:?}", out.steps);
    // A speck a thousandth of a sample across ends in the air all round it.
    let mut g = Graph::new();
    let r = from(&mut g);
    let squares = r.map(|x| g.un(UnOp::Square, x));
    let rr = sum(&mut g, squares);
    let radius = g.constant((1e-3 * s).powi(2));
    let speck = g.sub(rr, radius);
    let out = led(&g, speck, c, &|_| false);
    assert!(out.short.is_none() && out.at.len() == 1 && out.steps.is_empty(), "a speck: {:?}", out.short);
    // A rod from a block the cells hold ends free: its tip is an end, and is shown one.
    let mut g = Graph::new();
    let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let slab = |g: &mut Graph, f: NodeId, lo: f64, hi: f64| {
        let (l, h) = (g.constant(lo), g.constant(hi));
        let (under, over) = (g.sub(l, f), g.sub(f, h));
        g.max(under, over)
    };
    let boxed = |g: &mut Graph, lo: V3, hi: V3| {
        let sides: Vec<_> = (0..3).map(|a| slab(g, at[a], lo[a], hi[a])).collect();
        let xy = g.max(sides[0], sides[1]);
        g.max(xy, sides[2])
    };
    let (block, rod) = (boxed(&mut g, [-2.0, -2.0, -2.0], [0.0, 2.0, 2.0]), boxed(&mut g, [-0.2, -0.004, -0.004], [1.0, 0.004, 0.004]));
    let part = g.min(block, rod);
    let out = led(&g, part, [0.5, 0.0, 0.0], &|p| p[0] <= 0.0);
    assert!(out.short.is_none(), "a rod's free tip: {:?}", out.short);
    assert!(out.held.iter().any(|h| *h) && out.at.iter().any(|p| p[0] > 0.95), "followed to the block and to the tip");
}

#[test]
fn changes_connection_span_and_empty_touch() {
    let run5: Vec<([i64; 3], V3)> = (0..5).map(|x| ([x, 1, 0], [x as f64, 1.0, 0.0])).collect();
    let res = changes_connection(run5, &|c| c[1] == 0 && (-1..=5).contains(&c[0]) && c[2] == 0);
    assert!(res.as_ref().is_some_and(|(_, _, w)| w.contains("more than a tip's")), "{res:?}");

    let run2: Vec<([i64; 3], V3)> = (0..2).map(|x| ([x, 1, 0], [x as f64, 1.0, 0.0])).collect();
    let res = changes_connection(run2, &|c| c[1] == 0 && (0..=1).contains(&c[0]) && c[2] == 0);
    assert!(res.is_none(), "{res:?}");

    let isolated = vec![([0, 0, 0], [0.0, 0.0, 0.0])];
    let res = changes_connection(isolated, &|_| false);
    assert!(res.as_ref().is_some_and(|(_, _, w)| w.contains("joins no material")), "{res:?}");

    let bridge = vec![([0, 1, 0], [0.0, 1.0, 0.0]), ([0, 2, 0], [0.0, 2.0, 0.0])];
    let res = joins(bridge, &|c| c == [0, 0, 0] || c == [0, 3, 0], &|_| true);
    assert!(res.as_ref().is_some_and(|(_, _, w)| w.contains("2 places apart")), "{res:?}");
}

#[test]
fn a_skin_along_held_material_joins_nothing_and_a_foil_beside_it_does() {
    let sheet: Vec<([i64; 3], V3)> = (0..20).map(|x| ([x, 1, 0], [x as f64, 1.0, 0.0])).collect();
    let seen = |c: [i64; 3]| c[1] == 0 && (0..20).contains(&c[0]) && c[2] == 0;
    assert!(joins(sheet.clone(), &seen, &|_| false).is_some());
    assert!(joins(sheet.clone(), &seen, &|_| true).is_none());
    let res = joins(sheet, &seen, &|c| c[0] != 10);
    assert!(res.as_ref().is_some_and(|(_, _, w)| w.contains("more than a tip's")), "{res:?}");
}

#[test]
fn convex_below_does_not_discard_branch_via_threshold_rounding() {
    // `(min(a, b) + 1.0) - 1e-17 < 0` is equivalent to `min(a, b) < -1.0 + 1e-17`.
    // In plain f64, `-1.0 + 1e-17` rounds down to `-1.0`, which would falsely discard branch `a`
    // (`a = x - 1.0`, `lo = -1.0` on `x in [0, 1]`) even though `a` is strictly below `-1.0 + 1e-17`
    // near `x = 0`, leaving a two-piece non-convex union `min(a, b)` misclassified as convex.
    use ink_core::graph::{Graph, UnOp, Var};
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let one = g.constant(1.0);
    let eps = g.constant(1e-17);
    let a = g.sub(x, one);
    let neg_x = g.un(UnOp::Neg, x);
    let b = g.sub(neg_x, eps);
    let u = g.min(a, b);
    let shifted = g.add(u, one);
    let root = g.sub(shifted, eps);
    let tape = Tape::new(&g, root);
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [ink_core::interval::I::new(0.0, 1.0), ink_core::interval::I::new(0.0, 1.0), ink_core::interval::I::new(0.0, 1.0)];
    assert!(!convex_below(&tape, &ctx, bx), "rounding threshold backward must not discard strictly-negative branch");
}

#[test]
fn a_turned_corner_is_one_convex_piece_and_a_union_under_it_is_not() {
    // The exact distance outside the corner of two turned planes: affine sides, `Emax` of them
    // convex. The same corner of a union of two slabs apart is not shown convex.
    use ink_core::graph::{BinOp, Graph, Var};
    let mut g = Graph::new();
    let [x, y] = [Var::X, Var::Y].map(|v| g.var(v));
    let turned = |g: &mut Graph, c: f64, s: f64| {
        let (c, s, one) = (g.constant(c), g.constant(s), g.constant(1.0));
        let (cx, sy) = (g.mul(c, x), g.mul(s, y));
        let along = g.add(cx, sy);
        g.sub(along, one)
    };
    let (a, b) = (turned(&mut g, 0.6, 0.8), turned(&mut g, 0.8, -0.6));
    let corner = g.bin(BinOp::Emax, a, b);
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [ink_core::interval::I::new(-3.0, 3.0); 3];
    assert!(convex_below(&Tape::new(&g, corner), &ctx, bx));
    let far = turned(&mut g, -0.6, -0.8);
    let apart = g.min(a, far);
    let union = g.bin(BinOp::Emax, apart, b);
    assert!(!convex_below(&Tape::new(&g, union), &ctx, bx));
}

#[test]
fn a_search_that_cannot_decide_a_box_never_says_it_holds_no_material() {
    use crate::slivers::follow::pieces;
    use crate::slivers::found::{Found, material_found};
    use ink_core::graph::{Graph, Var};
    use ink_core::interval::I;
    // The field of a box from `lo` to `hi`.
    let block = |lo: V3, hi: V3| {
        let mut g = Graph::new();
        let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let mut f = None;
        for a in 0..3 {
            let (l, h) = (g.constant(lo[a]), g.constant(hi[a]));
            let (under, over) = (g.sub(l, at[a]), g.sub(at[a], h));
            let m = g.max(under, over);
            f = Some(f.map_or(m, |f| g.max(f, m)));
        }
        std::sync::Arc::new(Tape::new(&g, f.expect("three axes")))
    };
    let ctx = Ctx::new(0.0, Vec::new());
    let unit = [I::new(0.0, 1.0); 3];
    let (floor, most) = (1.0 / 4096.0, 4096);
    // A wire 1e-7 across, wholly between the middles of the boxes the search halves to: no middle
    // reads it, nor can any bound clear the boxes about it.
    let wire = block([0.30013, 0.60013, -1.0], [0.3001301, 0.6001301, 2.0]);
    assert_eq!(material_found(&wire, &ctx, unit, floor, true, most), Found::Undecided);
    assert_eq!(material_found(&wire, &ctx, unit, floor, true, usize::MAX), Found::Undecided);
    assert_eq!(pieces(&wire, &ctx, unit, unit), None, "a wire no search finds is not taken as none");
    // One thicker is found; one wholly outside is shown none.
    let rod = block([0.3, 0.6, -1.0], [0.31, 0.61, 2.0]);
    assert!(matches!(material_found(&rod, &ctx, unit, floor, true, most), Found::At(p) if p[0] > 0.3 && p[0] < 0.31));
    let beside = block([1.5, 0.6, -1.0], [1.6, 0.61, 2.0]);
    assert_eq!(material_found(&beside, &ctx, unit, floor, true, most), Found::Empty);
    assert_eq!(pieces(&beside, &ctx, unit, unit), Some(Vec::new()));
    // A part lying on a face of material, where the field is zero all over it, holds none strictly
    // below zero, shown at once; on it, `!below`, a point is found.
    let slab = block([-1.0, -1.0, -1.0], [2.0, 0.5, 2.0]);
    let face = [I::new(0.0, 1.0), I::point(0.5), I::new(0.0, 1.0)];
    assert_eq!(material_found(&slab, &ctx, face, floor, true, 1), Found::Empty);
    assert!(matches!(material_found(&slab, &ctx, face, floor, false, most), Found::At(_)));

    // 1. Rounded negative sample: ((2^53 + x) - 2^53) - 1/8 on x in [0, 0.5] has float value -1/8
    // at x = 0.25 while its real value is +1/8. `material_found` must certify the point interval
    // and return a real negative seed (x < 0.125), never x = 0.25.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let big = g.constant(2.0f64.powi(53));
    let eighth = g.constant(0.125);
    let shifted = g.add(big, x);
    let back = g.sub(shifted, big);
    let rounded = g.sub(back, eighth);
    let rounded_tape = Tape::new(&g, rounded);
    let bx = [I::new(0.0, 0.5), I::point(0.0), I::point(0.0)];
    let seed = material_found(&rounded_tape, &ctx, bx, 1e-6, true, most);
    assert!(matches!(seed, Found::Undecided) || matches!(seed, Found::At(p) if p[0] < 0.125), "must not accept rounded-negative midpoint: {seed:?}");

    // 2. Unsplitable ULP box [1, next_up(1)] with floor = 0 and unbounded budget (`usize::MAX`):
    // abs((x - 1) * 2^52 - 0.5) - 0.25 is positive at both endpoints and negative in the real interior.
    // Must terminate immediately as Undecided instead of re-queueing the identical box.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let one = g.constant(1.0);
    let scale = g.constant(2.0f64.powi(52));
    let half = g.constant(0.5);
    let quarter = g.constant(0.25);
    let dx = g.sub(x, one);
    let scaled = g.mul(dx, scale);
    let centered = g.sub(scaled, half);
    let abs_c = g.un(ink_core::graph::UnOp::Abs, centered);
    let ulp_field = g.sub(abs_c, quarter);
    let ulp_tape = Tape::new(&g, ulp_field);
    let ulp_box = [I::new(1.0, 1.0f64.next_up()), I::point(0.0), I::point(0.0)];
    assert_eq!(material_found(&ulp_tape, &ctx, ulp_box, 0.0, true, usize::MAX), Found::Undecided);
}

#[test]
fn a_certified_box_exit_advances_the_walk_instead_of_linking_back_to_itself() {
    use crate::slivers::follow::Follow;
    use ink_core::graph::{Graph, UnOp, Var};
    // Skew thin rod missing directional and sphere probes from the origin:
    // max(|y - x/16|, |z - 3x/16|) - 2^-30.
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let k1 = g.constant(1.0 / 16.0);
    let k3 = g.constant(3.0 / 16.0);
    let r = g.constant(2.0f64.powi(-30));
    let yx = g.mul(k1, x);
    let dy = g.sub(y, yx);
    let ay = g.un(UnOp::Abs, dy);
    let zx = g.mul(k3, x);
    let dz = g.sub(z, zx);
    let az = g.un(UnOp::Abs, dz);
    let m = g.max(ay, az);
    let rod = g.sub(m, r);
    let tape = std::sync::Arc::new(Tape::new(&g, rod));
    let ctx = Ctx::new(0.0, Vec::new());
    // s = 0.25 gives a stride of 1/16; cap steps so the infinite rod hits budget instead of stopping at the origin.
    let mut follow = Follow::new(&tape, &ctx, 0.25).at_most(12);
    follow.start_at([0.0; 3], &|_| false);
    assert!(follow.short().is_some(), "infinite skew rod must advance until budget runs out, not stop at origin");
    let followed = follow.followed();
    assert!(followed.at.len() > 1, "walk must advance beyond the origin: {:?}", followed.at);
    assert!(followed.at.iter().any(|p| p[0] > 0.3) && followed.at.iter().any(|p| p[0] < -0.3), "walk must follow both directions: {:?}", followed.at);
}

// A float field may hold material where the real one is air: a walk leaving a box where interval
// bounds show material goes on only into material they show, joined to where it left.
#[test]
fn a_walk_leaving_a_box_steps_only_into_material_shown() {
    use crate::slivers::follow::Follow;
    use ink_core::graph::{Graph, UnOp, Var};
    // The skew rod below, ended at x = 1/8 by a cap floats round to material past it: there
    // ((2^53 + x) - 2^53) is 0, so 2 ((2^53 + x) - 2^53 - 1/8) is -1/4.
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (k1, k3, r) = (g.constant(1.0 / 16.0), g.constant(3.0 / 16.0), g.constant(2.0f64.powi(-30)));
    let (yx, zx) = (g.mul(k1, x), g.mul(k3, x));
    let (dy, dz) = (g.sub(y, yx), g.sub(z, zx));
    let (ay, az) = (g.un(UnOp::Abs, dy), g.un(UnOp::Abs, dz));
    let m = g.max(ay, az);
    let rod = g.sub(m, r);
    let (eighth, big, two) = (g.constant(0.125), g.constant(2.0f64.powi(53)), g.constant(2.0));
    let real = g.sub(x, eighth);
    let shifted = g.add(big, x);
    let back = g.sub(shifted, big);
    let back = g.sub(back, eighth);
    let rounded = g.mul(two, back);
    let cap = g.min(real, rounded);
    let capped = g.max(rod, cap);
    let tape = Arc::new(Tape::new(&g, capped));
    let ctx = Ctx::new(0.0, Vec::new());
    let mut f = Vec::new();
    eval_points(&tape, &ctx, &[[0.25, 0.25 / 16.0, 0.75 / 16.0]], &mut f);
    assert!(f[0] < 0.0, "floats hold material past the cap: {f:?}");
    let mut follow = Follow::new(&tape, &ctx, 0.25).at_most(40);
    follow.start_at([0.0; 3], &|_| false);
    let led = follow.followed();
    assert!(led.at.iter().any(|p| p[0] > 0.1), "the walk reaches the cap: {:?}", led.at);
    assert!(led.at.iter().all(|p| p[0] <= 0.125), "the walk steps past the cap into air: {:?}", led.at);
}

// Squared distances underflow unevenly: p = 0, q = (a, a, a), r = (-4u, u, u), u an ulp of a,
// has r back past p, (r - p).(q - p) = -2au, while rounded norms put r 1/sqrt(3) as far from q as
// p is. A way on from p to q never joins r.
#[test]
fn a_way_on_never_joins_a_point_back_past_its_start() {
    use crate::slivers::follow::Follow;
    use ink_core::graph::Graph;
    // 0x1.6a09e667f3bcdp-538.
    let a = f64::from_bits(0x1e56_a09e_667f_3bcd);
    let u = a.next_up() - a;
    let (p, q, r) = ([0.0; 3], [a; 3], [-4.0 * u, u, u]);
    let near = |x: V3, y: V3| v3::norm(v3::sub(x, y));
    assert!(near(r, q) < 0.75 * near(q, p), "rounded norms put r beside q: {} of {}", near(r, q), near(q, p));
    let mut g = Graph::new();
    let solid = g.constant(-1.0);
    let solid = Arc::new(Tape::new(&g, solid));
    let ctx = Ctx::new(0.0, Vec::new());
    for reach in [0.75 * near(q, p), 0.75 * STRIDE_AT_QUARTER] {
        assert!(!Follow::new(&solid, &ctx, 0.25).meets_ahead(&solid, p, q, r, reach), "reach {reach}");
    }
    // Ahead of p, beside q, it is joined.
    assert!(Follow::new(&solid, &ctx, 0.25).meets_ahead(&solid, [0.0; 3], [0.01; 3], [0.011, 0.01, 0.01], 0.75 * STRIDE_AT_QUARTER));

    // Overflowing squared reach (2^512 -> [f64::MAX, +inf]) fails closed, and huge coordinates
    // saturating i64 bucket indices (2^63) never panic.
    assert!(!Follow::new(&solid, &ctx, 4.0).meets_ahead(&solid, [0.0; 3], [1.0, 0.0, 0.0], [1.25, 0.0, 0.0], 2.0f64.powi(512)));
    assert!(!Follow::new(&solid, &ctx, 4.0).meets_ahead(&solid, [0.0; 3], [2.0f64.powi(63), 0.0, 0.0], [1.0, 0.0, 0.0], 1.0));

    // Exact half-step rejects q = (0.5, 0, 0) when ||c - p|| = sqrt(1 + 2^-54) > 1, and NaN
    // endpoints are rejected even on a constant-solid tape.
    assert!(!Follow::test_at_least_half_step([0.0; 3], [1.0, 2.0f64.powi(-27), 0.0], [0.5, 0.0, 0.0]));
    assert!(!Follow::test_segment_certified(&solid, &ctx, [f64::NAN, 0.0, 0.0], [0.0; 3]));

    // A full walk starting at (2^69, 0, 0) with s = 4 exercises `over()` and `near()` without
    // panicking on saturated i64 block indices.
    for all in [true, false] {
        let mut big_walk = Follow::new(&solid, &ctx, 4.0).at_most(4);
        if all { big_walk.start_at([2.0f64.powi(69), 0.0, 0.0], &|_| false) } else { big_walk.from([2.0f64.powi(69), 0.0, 0.0], &|_| false) }
    }

    // Two huge coordinates sharing one `over()` block key whose cached bounds collapse past the
    // second point must not return a tape narrowed away from the second point.
    let (x1, x2) = (9570149208162320.0_f64, 9570149208162322.0_f64);
    let mut g2 = Graph::new();
    let x = g2.var(ink_core::graph::Var::X);
    let cut = g2.constant(x2);
    let air = g2.constant(1.0);
    let mat = g2.constant(-1.0);
    let cond = g2.sub(x, cut);
    let switched = g2.select(cond, air, mat);
    let switched_tape = Arc::new(Tape::new(&g2, switched));
    let mut f_same_key = Follow::new(&switched_tape, &ctx, 17.0 / 256.0);
    let _ = f_same_key.test_over([x1, 0.0, 0.0]);
    let t2 = f_same_key.test_over([x2, 0.0, 0.0]);
    let mut vals = Vec::new();
    eval_points(&t2, &ctx, &[[x2, 0.0, 0.0]], &mut vals);
    assert!(vals[0] < 0.0, "same-key cache lookup must not exclude x2: {vals:?}");
}

// Where a walked point lies a step from a wall its foil joins, a part of its box's faces holds the
// corner between them: two pieces of a union, not one convex piece. Each is given a point where
// the field shows the union there, however it is clipped, cut or rounded.
#[test]
fn a_corner_of_a_union_in_a_part_of_a_face_is_given_a_point_of_each_piece() {
    use crate::slivers::follow::pieces;
    use ink_core::graph::{BinOp, Graph, UnOp, Var};
    use ink_core::interval::I;
    let ctx = Ctx::new(0.0, Vec::new());
    // A wall, y > 1/2, and a foil against it, z < 1/2, clipped to a block, x < `clip`: the corner
    // between them in a part of the face x = 0.
    let clipped = |clip: Option<f64>, across: bool| {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let half = g.constant(0.5);
        let (wall, foil) = (g.sub(half, y), g.sub(z, half));
        let mut f = g.min(wall, foil);
        if let Some(c) = clip {
            let c = g.constant(c);
            let block = g.sub(if across { y } else { x }, c);
            f = g.max(block, f);
        }
        Arc::new(Tape::new(&g, f))
    };
    let part = [I::point(0.0), I::new(0.25, 0.75), I::new(0.25, 0.75)];
    for clip in [None, Some(10.0)] {
        let at = pieces(&clipped(clip, false), &ctx, part, part).unwrap_or_else(|| panic!("clipped at {clip:?}: no points"));
        assert!(at.len() == 2 && at.iter().any(|q| q[1] > 0.5) && at.iter().any(|q| q[2] < 0.5), "clipped at {clip:?}: {at:?}");
    }
    // A clip through the part is no side of the union: what it leaves, an L, is not shown in pieces.
    assert_eq!(pieces(&clipped(Some(0.6), true), &ctx, part, part), None);

    // A wall an edge of the part lies one rounding inside: its sliver there is too thin to find,
    // and is found in as much again of the face beside the part. Sought no wider, it is not taken
    // as none; nor is a wire too thin to find there either.
    let wall = clipped(None, false);
    let edge = [I::point(0.0), I::new(0.49997, 0.5f64.next_up()), I::new(0.6, 0.61)];
    let around = [I::point(0.0), I::new(0.49994, 0.50003), I::new(0.59, 0.62)];
    assert_eq!(pieces(&wall, &ctx, edge, edge), None);
    let at = pieces(&wall, &ctx, edge, around).expect("the wall beside the part");
    assert!(at.len() == 1 && at[0][1] > 0.5 && at[0][0] == 0.0, "{at:?}");
    let wire = {
        let mut g = Graph::new();
        let [y, z] = [Var::Y, Var::Z].map(|v| g.var(v));
        let (cy, cz, thin) = (g.constant(0.49998513), g.constant(0.60513), g.constant(5e-8));
        let (dy, dz) = (g.sub(y, cy), g.sub(z, cz));
        let (ay, az) = (g.un(UnOp::Abs, dy), g.un(UnOp::Abs, dz));
        let m = g.max(ay, az);
        let f = g.sub(m, thin);
        Arc::new(Tape::new(&g, f))
    };
    assert_eq!(pieces(&wire, &ctx, edge, around), None, "a wire no search finds in the part, nor beside it");

    // A rod's end, the distance outside the corner of a cylinder's side and a slab's faces: one
    // convex piece where it is below zero, though a cylinder's distance is not shown convex.
    let rod = {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let (y2, z2) = (g.un(UnOp::Square, y), g.un(UnOp::Square, z));
        let r2 = g.add(y2, z2);
        let r = g.un(UnOp::Sqrt, r2);
        let (half, ten) = (g.constant(0.5), g.constant(10.0));
        let side = g.sub(r, half);
        let ax = g.un(UnOp::Abs, x);
        let ends = g.sub(ax, ten);
        let end = g.bin(BinOp::Emax, side, ends);
        Arc::new(Tape::new(&g, end))
    };
    let on_its_side = [I::point(0.01), I::new(0.4, 0.6), I::new(-0.1, 0.1)];
    assert!(convex_below(&rod, &ctx, on_its_side));
    let at = pieces(&rod, &ctx, on_its_side, on_its_side).expect("the rod");
    assert!(at.len() == 1 && at[0][1] < 0.5, "{at:?}");

    // A bar a slit is cut from, off the slit's corners: the slit's wall there is one plane, the
    // bar beside it one convex piece. At a corner of the slit the bar is an L, not shown so.
    let slit = {
        let mut g = Graph::new();
        let [x, z] = [Var::X, Var::Z].map(|v| g.var(v));
        let (mid, wide, deep) = (g.constant(2.1), g.constant(0.2), g.constant(1.95));
        let dx = g.sub(x, mid);
        let (ax, az) = (g.un(UnOp::Abs, dx), g.un(UnOp::Abs, z));
        let (sx, sz) = (g.sub(ax, wide), g.sub(az, deep));
        let cut = g.bin(BinOp::Emax, sx, sz);
        let bar = g.un(UnOp::Neg, cut);
        Arc::new(Tape::new(&g, bar))
    };
    let on_its_wall = [I::new(1.899, 1.901), I::point(0.0), I::new(0.0, 1.0)];
    assert!(convex_below(&slit, &ctx, on_its_wall));
    let at = pieces(&slit, &ctx, on_its_wall, on_its_wall).expect("the bar beside the slit");
    assert!(at.len() == 1 && at[0][0] <= 1.9, "{at:?}");
    let at_its_corner = [I::new(1.85, 1.95), I::point(0.0), I::new(1.9, 2.0)];
    assert!(!convex_below(&slit, &ctx, at_its_corner));
    assert_eq!(pieces(&slit, &ctx, at_its_corner, at_its_corner), None);
}

// A foil from a tine the cells hold, in a part clipped to a block: a point walked a step from the
// tine has the corner between them in a part of its box's faces. The walk follows the foil to the
// tine and ends. So does one of a layer on the tine's face, each of whose points has the tine in
// its box: its faces are read by the union's terms whole, not parted to find them.
#[test]
fn a_foil_against_a_wall_is_followed_to_it_in_as_many_points_as_cover_it() {
    use crate::slivers::follow::Follow;
    use ink_core::graph::{BinOp, Graph, UnOp, Var};
    // A tine, y from 0.225, and a sheet beside it, clipped to a block: followed from `start`.
    let walked = |mid: V3, half: V3, start: V3| {
        let mut g = Graph::new();
        let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let slab = |g: &mut Graph, mid: V3, half: V3| {
            let mut f = None;
            for a in 0..3 {
                let (m, h) = (g.constant(mid[a]), g.constant(half[a]));
                let d = g.sub(at[a], m);
                let d = g.un(UnOp::Abs, d);
                let d = g.sub(d, h);
                f = Some(f.map_or(d, |f| g.bin(BinOp::Emax, f, d)));
            }
            f.expect("three axes")
        };
        let tine = slab(&mut g, [5.0, 2.225, 0.0], [5.0, 2.0, 1.0]);
        let sheet = slab(&mut g, mid, half);
        let block = slab(&mut g, [5.0, 0.0, 0.0], [7.0, 6.25, 3.0]);
        let part = g.min(tine, sheet);
        let part = g.max(block, part);
        let tape = Arc::new(Tape::new(&g, part));
        let ctx = Ctx::new(0.0, Vec::new());
        let mut follow = Follow::new(&tape, &ctx, 0.25).at_most(1000);
        follow.start_at(start, &|p: V3| p[1] >= 0.225);
        assert_eq!(follow.short(), None, "the sheet is followed to all it joins");
        (follow.parts(), follow.followed())
    };
    // A foil 2 by 0.2 clear of the tine, its points a stride of 1/16 apart: 33 by 4 would cover it.
    let (_, led) = walked([9.0, 0.175, 0.3], [1.0, 0.15, 0.001], [8.257582521472479, 0.22242627147247765, 0.3]);
    assert!(led.held.iter().any(|h| *h), "the walk reaches the tine");
    assert!(led.at.iter().any(|p| p[0] > 9.9) && led.at.iter().any(|p| p[0] < 8.1) && led.at.iter().any(|p| p[1] < 0.05), "the walk covers the foil: {} points", led.at.len());
    // A layer 2 by 0.5 on the tine's face, a hundredth of a stride thick.
    let (parts, led) = walked([9.0, 0.2245, 0.3], [1.0, 0.001, 0.25], [8.26, 0.2244, 0.3]);
    assert!(led.held.iter().any(|h| *h), "the walk reaches the tine");
    assert!(led.at.iter().any(|p| p[0] > 9.9) && led.at.iter().any(|p| p[0] < 8.1) && led.at.iter().any(|p| p[2] > 0.5), "the walk covers the layer: {} points", led.at.len());
    // About 5 parts a point; parted 16 a side before the terms are asked, about 20.
    assert!(parts < 8 * led.at.len(), "{parts} parts of faces for {} points", led.at.len());
}

/// The stride of a walk of sample 0.25.
const STRIDE_AT_QUARTER: f64 = 0.0625;

#[test]
fn each_from_sets_aside_its_starts_as_from_turns_them_back() {
    use ink_core::graph::{Graph, NodeId, Var};
    let mut g = Graph::new();
    let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let slab = |g: &mut Graph, f: NodeId, lo: f64, hi: f64| {
        let (l, h) = (g.constant(lo), g.constant(hi));
        let (under, over) = (g.sub(l, f), g.sub(f, h));
        g.max(under, over)
    };
    let all = |g: &mut Graph, of: &[NodeId], least: bool| of[1..].iter().fold(of[0], |a, &b| if least { g.min(a, b) } else { g.max(a, b) });
    let boxed = |g: &mut Graph, lo: V3, hi: V3| {
        let sides: Vec<_> = (0..3).map(|a| slab(g, at[a], lo[a], hi[a])).collect();
        all(g, &sides, false)
    };
    // Thin foil between two blocks + air points + thick-held points (> 256 points to exercise parallel prefilter).
    let b0 = boxed(&mut g, [-2.0, -2.0, -2.0], [0.0, 2.0, 2.0]);
    let b1 = boxed(&mut g, [1.0, -2.0, -2.0], [3.0, 2.0, 2.0]);
    let foil = boxed(&mut g, [-0.1, -0.4, -0.01], [1.1, 0.4, 0.01]);
    let part = all(&mut g, &[b0, b1, foil], true);
    let tape = Arc::new(Tape::new(&g, part));
    let ctx = Ctx::new(0.0, Vec::new());
    let seen = |p: V3| p[0] <= 0.0 || p[0] >= 1.0;

    let mut pts = Vec::new();
    for i in 0..320 {
        let t = i as f64 / 319.0;
        let x = -0.5 + 2.0 * t; // spans block0 (thick+seen), foil (thin), and block1 (thick+seen)
        let y = -0.3 + 0.6 * ((i * 37) % 100) as f64 / 100.0;
        let z = if i % 7 == 0 { 0.5 } else { 0.0 }; // includes air points (z=0.5)
        pts.push([x, y, z]);
    }

    let mut seq = Follow::new(&tape, &ctx, 0.25);
    for &p in &pts {
        seq.from(p, &seen);
    }
    let led_seq = seq.followed();

    let kept = Follow::keep_probe_starts(&tape, None, &ctx, 0.25, &pts, &seen);
    assert!(!kept.is_empty() && kept.len() < pts.len(), "some starts set aside, some kept: {} of {}", kept.len(), pts.len());
    let mut fast = Follow::new(&tape, &ctx, 0.25);
    fast.each_from(&pts, &seen);
    let led_fast = fast.followed();

    assert_eq!(led_seq.short, led_fast.short);
    assert_eq!(led_seq.at, led_fast.at);
    assert_eq!(led_seq.held, led_fast.held);
    assert_eq!(led_seq.steps, led_fast.steps);
}
