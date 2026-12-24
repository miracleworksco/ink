use super::region::bent_stray;
use super::triangulate::{ear_clip, incircle_sign, orient_sign, relax};
use super::*;
use crate::mesh::report::Ran;
use crate::octree::Grid;
use ink_core::eval::{Ctx, eval_interval};
use ink_core::graph::{Graph, UnOp, Var};
use ink_core::v3::{cross, norm};

#[test]
fn bent_stray_rounds_extent_and_corner_offset_outward() {
    let ctx = Ctx::new(0.0, vec![]);
    let ran = Ran::default();

    // P2: z = max(x - 1, -x - 2^-54) on [-2^-54, 1] has true deviation 0.5 + 2^-55 > 0.5.
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let (one, eps) = (g.constant(1.0), g.constant(2f64.powi(-54)));
    let (a, nx) = (g.sub(x, one), g.un(UnOp::Neg, x));
    let b = g.sub(nx, eps);
    let sheet = g.max(a, b);
    let f = g.sub(z, sheet);
    let tape = Arc::new(Tape::new(&g, f));
    let member = Flat {
        cell: Cell { i: [0; 3], size: B },
        axis: 2,
        lo: 0,
        hi: 1,
        span: (-3.0, 3.0),
        foot: [I::new(-2.0, 2.0), I::new(-2.0, 2.0)],
        plain: false,
        bent: true,
        line: None,
        slopes: [I::new(-1.0, 1.0), I::point(0.0)],
        rate: 1.0,
        way: 1.0,
        tape: tape.clone(),
    };
    let tri = [[-2f64.powi(-54), 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
    let stray = bent_stray(&[&member], &tape, &ctx, tri, 0.0, None, 2.0, 1.0, &ran).unwrap();
    assert!(stray > 0.5, "bent_stray must round upward past 0.5, got {stray}");

    // P1: catastrophic cancellation at a corner must not under-report its offset as 0.
    let mut g2 = Graph::new();
    let (x2, z2) = (g2.var(Var::X), g2.var(Var::Z));
    let big = g2.constant(2f64.powi(49));
    let off = g2.constant(5.0 / 128.0);
    let scale = g2.constant(1.0 / 1024.0);
    let ax = g2.un(UnOp::Abs, x2);
    let tilt = g2.mul(ax, scale);
    let target = g2.add(off, tilt);
    let lhs = g2.add(big, z2);
    let rhs = g2.add(big, target);
    let f2 = g2.sub(lhs, rhs);
    let tape2 = Tape::new(&g2, f2);
    let v = eval_interval(&tape2, &ctx, [I::point(-3.5), I::point(0.0), I::point(0.0)], None);
    let bound = ink_core::interval::div_o(I::point(v.lo.abs().max(v.hi.abs())), I::point(1.0)).hi;
    assert!(bound >= 5.0 / 128.0, "interval corner offset must catch cancelled offset, got {bound}");
}

#[test]
fn mixed_size_block_corner_marks_transverse_seam_cell_as_rim() {
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let tape = std::sync::Arc::new(Tape::new(&g, z));
    let mk = |i: [i64; 3], size: i64, plain: bool| Flat {
        cell: Cell { i, size },
        lo: i[2],
        hi: i[2] + size,
        span: (i[2] as f64, (i[2] + size) as f64),
        foot: [I::new(i[0] as f64, (i[0] + size) as f64), I::new(i[1] as f64, (i[1] + size) as f64)],
        axis: 2,
        slopes: [I::point(0.0), I::point(0.5)],
        rate: 1.0,
        bent: false,
        line: None,
        plain,
        way: 1.0,
        tape: tape.clone(),
    };
    let flats = vec![mk([0, 0, 0], 16, false), mk([16, 0, 0], 8, false), mk([16, 0, 8], 8, true)];
    let mut blocks = Blocks::new(&flats);
    blocks.region[0] = Some(0);
    blocks.region[1] = Some(0);
    blocks.region[2] = None;
    // Cell (15, 3, 7) is on the closed 16-cell block's transverse wall x=15; neighbor (16, 3, 8)
    // stays inside the 16-cell block's z range [0, 16) and lies in the plain 8-cell block above.
    assert!(rim_cell(&flats, &blocks, flats[0].cell, 2, [false, false], [15, 3, 7]));
}

#[test]
fn near_cocircular_ring_has_consistent_exact_incircle_and_does_not_cycle() {
    let pts = [[-1.0, 0.0], [-24.0 / 25.0, -7.0 / 25.0], [-15.0 / 17.0, -8.0 / 17.0], [-8.0 / 17.0, -15.0 / 17.0], [1.0, 0.0]];
    for i in 0..5 {
        for j in (i + 1)..5 {
            for k in (j + 1)..5 {
                for l in (k + 1)..5 {
                    let s1 = incircle_sign(pts[i], pts[j], pts[k], pts[l]);
                    let s2 = incircle_sign(pts[j], pts[k], pts[l], pts[i]);
                    assert_eq!(s1, -s2, "incircle_sign must be antisymmetric on cyclic permutation");
                }
            }
        }
    }
    let fixed: std::collections::HashSet<(usize, usize)> = [(0, 1), (1, 2), (2, 3), (3, 4), (0, 4)].into_iter().collect();
    let tris = vec![[0, 1, 4], [1, 2, 4], [2, 3, 4]];
    let out = relax(&pts, &pts, tris, &fixed, 1.0);
    assert_eq!(out.len(), 3);
    let has_edge = |a: usize, b: usize| out.iter().any(|t| (0..3).any(|e| (t[e], t[(e + 1) % 3]) == (a, b) || (t[e], t[(e + 1) % 3]) == (b, a)));
    assert!(has_edge(1, 3) && !has_edge(2, 4), "illegal diagonal (2, 4) should be replaced by (1, 3): {out:?}");
    for t in &out {
        assert!(orient_sign(pts[t[0]], pts[t[1]], pts[t[2]]) > 0.0, "degenerate or flipped triangle {t:?}");
    }
}

/// A plus of cells on a grid of thirds: its rounded coordinates leave runs of points a rounding off one line, whose
/// rounded signs contradict each other and stranded the last corners. On exact signs its ears tile it.
#[test]
fn ears_of_a_ring_of_nearly_straight_runs_are_cut_to_the_last_corner() {
    let ring = [[0, 0], [1, 0], [1, 1], [2, 1], [2, 2], [1, 2], [1, 3], [0, 3], [0, 2], [-1, 2], [-1, 1], [0, 1]];
    let p: Vec<[f64; 2]> = ring.iter().map(|c| c.map(|k| -0.5 + k as f64 * (1.0 / 3.0))).collect();
    let tris = ear_clip(&p, &(0..p.len()).collect::<Vec<_>>(), 1.0).unwrap();
    assert!(tris.len() == p.len() - 2 && tris.iter().all(|t| orient_sign(p[t[0]], p[t[1]], p[t[2]]) > 0.0), "{tris:?}");
}

/// The rounded area's sign is taken only past its rounding: against exact integers, over points a few roundings
/// either side of one line and points sharing a row or a column, it is never wrong.
#[test]
fn orientation_signs_match_exact_integers_beside_a_line() {
    let whole = 1i64 << 52;
    let mut at = Vec::new();
    for k in [0i64, 1, 2, 3, 5, 8] {
        for (x, y) in [(k, k), (k + 1, k), (k, k + 1)] {
            at.push([whole + x, whole + y]);
            at.push([whole / 4 * (k + 1) / 4 + x, whole / 4 * (k + 1) / 4 + y]);
        }
    }
    for a in &at {
        for b in &at {
            for c in &at {
                let d = |p: &[i64; 2], k: usize| (p[k] - a[k]) as i128;
                let exact = (d(b, 0) * d(c, 1) - d(b, 1) * d(c, 0)).signum() as f64;
                let f = |p: &[i64; 2]| p.map(|x| x as f64);
                assert_eq!(orient_sign(f(a), f(b), f(c)), exact, "{a:?} {b:?} {c:?}");
            }
        }
    }
}

/// Exponents too far apart to share one scale: the fallback once rescaled by the largest coordinate, rounded the
/// smallest, and cut this ring's first ear reversed.
#[test]
fn signs_hold_where_coordinates_are_far_apart_in_scale() {
    let (s, t) = (2f64.powi(60), 2f64.powi(-1014));
    let (a, b, c) = ([0.0, 0.0], [s, 0.6666666666666669 * s], [2.25 * t, 1.5 * t]);
    assert_eq!(orient_sign(a, b, c), -1.0);
    assert_eq!(orient_sign(b, a, c), 1.0);
    let p = [b, c, [2.0 * s, 0.0], [0.0, 2.0 * s], a];
    let tris = ear_clip(&p, &[0, 1, 2, 3, 4], 1.0).unwrap();
    assert!(tris.len() == 3 && tris.iter().all(|t| orient_sign(p[t[0]], p[t[1]], p[t[2]]) > 0.0), "{tris:?}");
    // On the circle through 0, s and i·s (centre (s + i·s) / 2), then the least float inside it and outside.
    let (o, x, y, e) = ([0.0, 0.0], [s, 0.0], [0.0, s], f64::from_bits(1));
    assert_eq!([[s, s], [e, e], [-e, -e]].map(|d| incircle_sign(o, x, y, d)), [0.0, 1.0, -1.0]);
    assert_eq!(orient_sign([f64::NAN, 0.0], x, y), 0.0);
    assert_eq!(orient_sign([f64::INFINITY, 0.0], x, y), 0.0);
}

#[test]
fn certify_disc_rejects_reversed_projected_winding_after_vertex_move() {
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let tape = std::sync::Arc::new(Tape::new(&g, z));
    let flat = Flat {
        cell: Cell { i: [0, 0, 0], size: 8 },
        lo: 0,
        hi: 8,
        span: (-1.0, 1.0),
        foot: [I::new(0.0, 8.0), I::new(0.0, 8.0)],
        axis: 2,
        slopes: [I::point(0.0), I::point(0.0)],
        rate: 1.0,
        bent: false,
        line: None,
        plain: false,
        way: 1.0,
        tape: tape.clone(),
    };
    let flats = vec![flat];
    let mut blocks = Blocks::new(&flats);
    blocks.region[0] = Some(0);
    let ctx = Ctx::new(0.0, vec![]);
    let cell = [[1, 1, 0], [3, 1, 0], [2, 2, 0]];
    let tris = [[0u32, 1, 2]];
    let ran = Ran::default();
    // Positive projected area passes.
    let good = [[1.0, 1.0, 0.0], [3.0, 1.0, 0.0], [2.0, 2.0, 0.0]];
    assert!(certify_disc(&flats, &blocks, ([I::point(0.0), I::point(0.0)], false, None), &tape, &ctx, &good, &cell, &tris, 1.0, 1.0, &ran).is_some());
    // Moving vertex 2 across edge 0-1 keeps z = 0 (exact zero distance!) but reverses projected winding -> must fail.
    let flipped = [[1.0, 1.0, 0.0], [3.0, 1.0, 0.0], [2.0, 0.5, 0.0]];
    assert!(certify_disc(&flats, &blocks, ([I::point(0.0), I::point(0.0)], false, None), &tape, &ctx, &flipped, &cell, &tris, 1.0, 1.0, &ran).is_none());
}

/// The blocks of B cells (h 0.5) holding points `at` on `tape`'s surface, as `flat` reads them (within 1/60).
fn read_blocks(tape: &Arc<Tape>, at: &[V3]) -> Vec<Vec<Flat>> {
    let (ctx, ran, h) = (Ctx::new(0.0, vec![]), Ran::default(), 0.5);
    let grid = Grid { origin: [0.0; 3], h, clip: ([-1e9; 3], [1e9; 3]) };
    let local = crate::octree::Local::new(tape, &ctx, grid.origin, B as f64 * h);
    at.iter()
        .filter_map(|p| {
            let cell = Cell { i: p.map(|x| (x / h / B as f64).floor() as i64 * B), size: B };
            flat(tape, &local, &ctx, &grid, cell, 0.5 / 30.0, &|_| true, &ran)
        })
        .collect()
}

/// A barrel turned off the grid (23° about x, then 37° about y) is straight along its axis, which runs across the
/// grid's axes: its blocks' slopes along both axes across vary, but read along the axis (`slab::turned`) they are
/// 0 wide, so its side is read bent one way along that line.
#[test]
fn a_turned_barrels_blocks_are_read_straight_along_its_axis() {
    let turn = [23f64.to_radians(), 37f64.to_radians()];
    let (tape, ctx) = crate::mesh::tests::barrel(turn);
    let (c0, s0, c1, s1) = (turn[0].cos(), turn[0].sin(), turn[1].cos(), turn[1].sin());
    // World from the barrel's frame: Ry(turn1) Rx(turn0).
    let world = |p: V3| {
        let (y, z) = (p[1] * c0 - p[2] * s0, p[1] * s0 + p[2] * c0);
        [p[0] * c1 + z * s1, y, -p[0] * s1 + z * c1]
    };
    let axis = world([0.0, 0.0, 1.0]);
    let at: Vec<V3> = (0..24)
        .flat_map(|k| [-8.0, 0.0, 8.0].map(|z| world([30.0 * (k as f64 * std::f64::consts::PI / 12.0).cos(), 30.0 * (k as f64 * std::f64::consts::PI / 12.0).sin(), z])))
        .collect();
    let blocks = read_blocks(&tape, &at);
    let turned: Vec<&Flat> = blocks.iter().flatten().filter(|f| f.line.is_some()).collect();
    assert!(turned.len() * 4 >= at.len(), "{} of {} blocks' slabs read along a turned line", turned.len(), at.len());
    let ran = Ran::default();
    for f in turned {
        let l = f.line.unwrap();
        assert!(f.bent && !f.plain);
        assert!(norm(cross(l, axis)) <= 1e-6 * norm(l), "line {l:?}, axis {axis:?}");
        // The slab's box, as `slab` read it: its slope along the line is 0 wide, along either axis across it is not.
        let (u, v) = ((f.axis + 1) % 3, (f.axis + 2) % 3);
        let mut b = [f.foot[0]; 3];
        (b[u], b[v], b[f.axis]) = (f.foot[0], f.foot[1], I::new(f.span.0, f.span.1));
        let (_, _, s) = super::slab::turned(&tape, &ctx, b, f.axis, l, &ran).unwrap();
        let g = ink_core::eval::eval_interval_grad(&tape, &ctx, b).d;
        let across = [u, v].map(|k| ink_core::interval::div_o(g[k], g[f.axis]));
        assert!(s[1].hi - s[1].lo < 1e-12, "slope along the line {:?}", s[1]);
        assert!(across.iter().all(|s| s.hi - s.lo > 0.05), "slopes along the axes {across:?}");
    }
}

/// Bent both ways (a ball, a torus), no block is read straight along any line: along the line its gradients
/// suggest, its slopes vary as much as across it (`slab::turned_line`), and none of its slabs is turned.
#[test]
fn a_ball_and_a_torus_are_read_straight_along_no_line() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let [xx, yy, zz] = [x, y, z].map(|v| g.un(UnOp::Square, v));
    let (xy, thirty, ten) = (g.add(xx, yy), g.constant(30.0), g.constant(10.0));
    let xyz = g.add(xy, zz);
    let r = g.un(UnOp::Sqrt, xyz);
    let ball = g.sub(r, thirty);
    let ring = g.un(UnOp::Sqrt, xy);
    let off = g.sub(ring, thirty);
    let off2 = g.un(UnOp::Square, off);
    let tube = g.add(off2, zz);
    let tube = g.un(UnOp::Sqrt, tube);
    let torus = g.sub(tube, ten);
    let on_ball: Vec<V3> = (0..12)
        .flat_map(|k| (1..6).map(move |j| (k as f64 * std::f64::consts::FRAC_PI_6, j as f64 * std::f64::consts::FRAC_PI_6)))
        .map(|(p, t)| [30.0 * t.sin() * p.cos(), 30.0 * t.sin() * p.sin(), 30.0 * t.cos()])
        .collect();
    let on_torus: Vec<V3> = (0..12)
        .flat_map(|k| (0..8).map(move |j| (k as f64 * std::f64::consts::FRAC_PI_6, j as f64 * std::f64::consts::FRAC_PI_4)))
        .map(|(p, t)| [(30.0 + 10.0 * t.cos()) * p.cos(), (30.0 + 10.0 * t.cos()) * p.sin(), 10.0 * t.sin()])
        .collect();
    let (ctx, ran, h, within) = (Ctx::new(0.0, vec![]), Ran::default(), 0.5, 0.5 / 30.0);
    for (name, root, at) in [("ball", ball, on_ball), ("torus", torus, on_torus)] {
        let tape = Arc::new(Tape::new(&g, root));
        for p in &at {
            let lo = p.map(|x| (x / h / B as f64).floor() * B as f64 * h);
            let cube: [I; 3] = std::array::from_fn(|k| I::new(lo[k] - 0.5 * h, lo[k] + (B as f64 + 0.5) * h));
            let d = ink_core::eval::eval_interval_grad(&tape, &ctx, cube).d;
            let a = (0..3).max_by(|&x, &y| ink_core::interval::mag(d[x]).total_cmp(&ink_core::interval::mag(d[y]))).unwrap();
            let line = super::slab::turned_line(&tape, &ctx, cube, a, h, within, &ran);
            assert!(line.is_none(), "{name} at {p:?}: read straight along {line:?}");
        }
        assert!(read_blocks(&tape, &at).iter().flatten().all(|f| f.line.is_none()), "{name}: a slab read straight along a turned line");
    }
}

#[test]
fn turned_stray_rejects_adjacent_strips_resting_on_different_roots() {
    // f(z) = z(z - 2)(z - 4) has roots z = 0, 2, 4. The triangle (0,0,0), (4,0,4), (4,1,4)
    // sits in the plane z = x, with corners on the z = 0 and z = 4 roots; the point
    // (1, 0.1, 1) is on the triangle but one unit from the nearest root. Two members with
    // footprints that leave a gap at x = 2 let the left strip certify z = 0 and the right
    // strip certify z = 4 (zero slope, zero corner offsets), so the helper would read zero
    // stray. Certifying a common root across the shared edge must reject.
    let ctx = Ctx::new(0.0, vec![]);
    let ran = Ran::default();
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let (c2, c4) = (g.constant(2.0), g.constant(4.0));
    let z2 = g.sub(z, c2);
    let z4 = g.sub(z, c4);
    let p = g.mul(z, z2);
    let f = g.mul(p, z4);
    let tape = Arc::new(Tape::new(&g, f));
    let mk = |foot_u: I, span: (f64, f64)| Flat {
        cell: Cell { i: [0; 3], size: B },
        axis: 2,
        lo: 0,
        hi: 1,
        span,
        foot: [foot_u, I::new(-1.0, 2.0)],
        plain: false,
        bent: true,
        line: Some([1.0, 0.0, 0.0]),
        slopes: [I::point(0.0), I::point(0.0)],
        rate: 1.0,
        way: 1.0,
        tape: tape.clone(),
    };
    let left = mk(I::new(-1.0, 1.9), (-0.5, 0.5));
    let right = mk(I::new(2.1, 5.0), (3.5, 4.5));
    let tri = [[0.0, 0.0, 0.0], [4.0, 0.0, 4.0], [4.0, 1.0, 4.0]];
    let stray = bent_stray(&[&left, &right], &tape, &ctx, tri, 0.0, Some([1.0, 0.0, 0.0]), 1.0, 1.0, &ran);
    assert!(stray.is_none(), "adjacent strips resting on different roots of f must not certify a tiny stray; got {stray:?}");
}

#[test]
fn turned_height_outward_arithmetic_keeps_the_triangle_axial_range() {
    // A triangle whose u-v projection is nearly collinear makes the plane normal's axial
    // component tiny, and ordinary scalar plane division rounds the height inward; the
    // outward edge-interpolation in `height` must keep the triangle's own axial range so
    // `held` can still narrow onto the sheet. The surface here is z = x: the slab certifies
    // cleanly over the triangle's axial extent iff the height interval is not clamped
    // inward below it.
    let ctx = Ctx::new(0.0, vec![]);
    let ran = Ran::default();
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let f = g.sub(z, x);
    let tape = Arc::new(Tape::new(&g, f));
    let member = Flat {
        cell: Cell { i: [0; 3], size: B },
        axis: 2,
        lo: 0,
        hi: 1,
        span: (-1.0, 2.0),
        foot: [I::new(-1.0, 2.0), I::new(-1.0, 2.0)],
        plain: false,
        bent: true,
        line: Some([1.0, 0.0, 0.0]),
        slopes: [I::point(0.0), I::point(0.0)],
        rate: 1.0,
        way: 1.0,
        tape: tape.clone(),
    };
    // Near-collinear u-v projection: two corners differ by 2^-52 in v.
    let eps = 2f64.powi(-52);
    let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 1.0], [1.0, eps, 1.0]];
    let stray = bent_stray(&[&member], &tape, &ctx, tri, 0.0, Some([1.0, 0.0, 0.0]), 1.0, 1.0, &ran);
    // The surface z = x matches the triangle plane exactly; a correct outward height keeps
    // the slab certification working and reports a small stray. (The failure mode of inward
    // rounding would be to clamp the height interval so narrow that `held` never finds the
    // crossing and `bent_stray` returns None spuriously.)
    assert!(stray.is_some(), "near-collinear triangle on an exact plane must still certify; got {stray:?}");
}

#[test]
fn bent_stray_rejects_nonfinite_intermediate_along_slab_axis() {
    // U = (x + inf) - inf carries a non-finite value enclosure for every box; on the scalar
    // branches of F = max(min(U, x+1), x-1) the chain-rule gradient reads the x-rate from
    // x+1 or x-1 and gets a strictly-positive partial, so the aligned `bent_stray` path
    // on the certification box `[-2, 2]` (face values negative at -2, positive at +2) would
    // certify a tiny stray even though the sheet it meant to read is ill-defined. The
    // finite-intermediate guard must refuse to trust those slopes.
    let ctx = Ctx::new(0.0, vec![]);
    let ran = Ran::default();
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let inf = g.constant(f64::INFINITY);
    let xi = g.add(x, inf);
    let u = g.sub(xi, inf);
    let (one, m1) = (g.constant(1.0), g.constant(-1.0));
    let xp1 = g.add(x, one);
    let xm1 = g.add(x, m1);
    let mn = g.min(u, xp1);
    let f = g.max(mn, xm1);
    let tape = Arc::new(Tape::new(&g, f));
    let member = Flat {
        cell: Cell { i: [0; 3], size: B },
        axis: 0,
        lo: 0,
        hi: 1,
        span: (-3.0, 3.0),
        foot: [I::new(-2.0, 2.0), I::new(-2.0, 2.0)],
        plain: false,
        bent: true,
        line: None,
        slopes: [I::point(0.0), I::point(0.0)],
        rate: 1.0,
        way: 1.0,
        tape: tape.clone(),
    };
    let tri = [[-2.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0]];
    let stray = bent_stray(&[&member], &tape, &ctx, tri, 0.0, None, 1.0, 1.0, &ran);
    assert!(stray.is_none(), "non-finite intermediate must not certify a bent_stray along the slab axis; got {stray:?}");
}
