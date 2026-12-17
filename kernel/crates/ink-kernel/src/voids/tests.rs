use super::ask::values_of;
use super::land::Lands;
use super::reach::{max_dist_to, settle_by_reach};
use super::*;
use crate::test_fields::{B, at};
use ink_core::eval::{eval_point, eval_points};
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval;
use ink_core::tape::{BOTH, Op};

fn bx(lo: V3, hi: V3) -> [I; 3] {
    std::array::from_fn(|k| I::new(lo[k], hi[k]))
}

#[test]
fn a_simplified_fields_values_are_shown_the_wholes() {
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let one = b.c(1.0);
    let xy = b.bin(BinOp::Max, x, y);
    let a = b.bin(BinOp::Sub, xy, one);
    let nz = b.un(UnOp::Neg, z);
    let f = b.bin(BinOp::Max, a, nz);
    let whole = b.tape(f);
    let cell = bx([0.0, 2.0, -0.5], [1.0, 3.0, 0.5]);
    let mut ch = vec![BOTH; whole.len()];
    eval_interval(&whole, &at(0.0), cell, Some(&mut ch));
    let sub = whole.simplify(&ch);
    assert!(sub.len() < whole.len());
    let ids = values_of(&whole, &ch, &sub).expect("shown");
    let p = [[0.5, 2.5, 0.25], [0.1, 2.9, -0.4]];
    for (k, &w) in ids.iter().enumerate() {
        let (mut u, mut v) = (Vec::new(), Vec::new());
        eval_points(&sub.cone(k), &at(0.0), &p, &mut u);
        eval_points(&whole.cone(w as usize), &at(0.0), &p, &mut v);
        assert_eq!(u, v, "value {k} as the whole's {w}");
    }
    let mut changed = sub.clone();
    let c = changed.ssa.iter().position(|i| matches!(i.op, Op::Const(_))).unwrap();
    changed.ssa[c].op = Op::Const(2.0);
    assert!(values_of(&whole, &ch, &changed).is_none());
}

#[test]
fn a_term_is_one_value_of_the_whole_in_each_cell() {
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let xy = b.bin(BinOp::Min, x, y);
    let nz = b.un(UnOp::Neg, z);
    let f = b.bin(BinOp::Max, xy, nz);
    let ask = Ask::new(&Arc::new(b.tape(f)), 0.0);
    let terms = |lo: V3, hi: V3| whole_terms(&ask, &at(0.0), bx(lo, hi)).expect("terms");
    let of = |t: &[Term]| *t.iter().find(|t| t.ways & 0b11 != 0 || t.ways & 0b1100 != 0).expect("the min's term");
    let (xs, ys, both) = (terms([-1.0, 1.0, -1.0], [0.0, 2.0, 1.0]), terms([1.0, -1.0, -1.0], [2.0, 0.0, 1.0]), terms([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]));
    let [a, c, m] = [&xs, &ys, &both].map(|t| of(t));
    assert!(a.is(&m) && c.is(&m) && a.is(&c));
    assert_ne!(a.values[1], c.values[1]);
    let z = *both.iter().find(|t| t.ways & 0b110000 != 0).expect("the slab's term");
    assert!(!z.is(&m));
}

#[test]
fn max_dist_to_bounds_corner_distance_outward() {
    let up_dist = |a: [f64; 3]| -> f64 {
        let s0 = interval::mul_up(a[0], a[0]);
        let s1 = interval::mul_up(a[1], a[1]);
        let s2 = interval::mul_up(a[2], a[2]);
        interval::sqrt_up(interval::add_up(interval::add_up(s0, s1), s2))
    };
    let s = 0.03125;
    let c = bx([0.0, 0.0, 0.0], [s, s, s]);
    let d = bx([s, 0.0, 0.0], [2.0 * s, s, s]);
    let m = max_dist_to(c, d);
    assert!(m >= s && m < s * (1.0 + 1e-12), "{m}");
    let q = bx([s, 0.0, 0.0], [1.5 * s, 0.5 * s, 0.5 * s]);
    let exact_up = up_dist([s, 0.5 * s, 0.5 * s]);
    let mq = max_dist_to(c, q);
    assert!(mq >= exact_up && mq * mq >= 1.5 * s * s && mq < exact_up * (1.0 + 1e-12), "{mq} vs {exact_up}");
    let gap = 0.01;
    let far = bx([s + gap, 0.0, 0.0], [2.0 * s + gap, s, s]);
    let far_up = interval::sub_o(I::point(far[0].lo), I::point(c[0].lo)).hi;
    let mf = max_dist_to(c, far);
    assert!(mf >= far_up && mf < far_up * (1.0 + 1e-12), "{mf} vs {far_up}");
    let inner = bx([s, 0.1 * s, 0.0], [2.0 * s, 0.3 * s, s]);
    let inner_up = up_dist([interval::sub_o(I::point(inner[0].lo), I::point(c[0].lo)).hi, interval::sub_o(I::point(c[1].hi), I::point(inner[1].hi)).hi, 0.0]);
    let mi = max_dist_to(c, inner);
    assert!(mi >= inner_up && mi < inner_up * (1.0 + 1e-12), "{mi} vs {inner_up}");
    for scale in [2f64.powi(660), 2f64.powi(-660), 1e200, 1e-200] {
        let c_ext = bx([0.0, 0.0, 0.0], [3.0 * scale, 4.0 * scale, 12.0 * scale]);
        let d_ext = bx([3.0 * scale, 0.0, 0.0], [4.0 * scale, 0.0, 0.0]);
        let expected = 13.0 * scale;
        let got = max_dist_to(c_ext, d_ext);
        assert!(got.is_finite() && got >= expected && got < expected * (1.0 + 1e-12), "scale {scale:e}: {got:e} vs {expected:e}");
    }
}

#[test]
fn settle_by_reach_checks_individual_face_neighbors_off_center_line() {
    let mut b = B::new();
    let x = b.v(Var::X);
    let tape = Arc::new(b.tape(x));
    let grid = Grid::new([0.0, 0.0, 0.0], 0.01);
    let root = Cell { i: [0, 0, 0], size: 16 };
    let target = Cell { i: [6, 6, 6], size: 2 };
    let off_center = Cell { i: [8, 6, 6], size: 1 };
    let others = [Cell { i: [8, 7, 6], size: 1 }, Cell { i: [8, 6, 7], size: 1 }, Cell { i: [8, 7, 7], size: 1 }];
    let pad = Cell { i: [0, 0, 0], size: 16 };
    let leaves = vec![
        Leaf::new(target, Kind::Open, tape.clone()),
        Leaf::new(off_center, Kind::Open, tape.clone()),
        Leaf::new(others[0], Kind::Open, tape.clone()),
        Leaf::new(others[1], Kind::Open, tape.clone()),
        Leaf::new(others[2], Kind::Open, tape.clone()),
        Leaf::new(pad, Kind::Open, tape),
    ];
    let at = |p: [i64; 3]| -> Option<usize> {
        for (idx, l) in leaves[..5].iter().enumerate() {
            if (0..3).all(|k| p[k] >= l.cell.i[k] && p[k] < l.cell.i[k] + l.cell.size) {
                return Some(idx);
            }
        }
        (0..3).all(|k| p[k] >= 0 && p[k] < root.size).then_some(5)
    };
    let beyond =
        |c: Cell, k: usize, s: i64| -> Option<Vec<usize>> { if c.i == target.i && c.size == target.size && k == 0 && s == 1 { Some(vec![1, 2, 3, 4]) } else { Some(vec![5]) } };
    let outside = 6;
    let group_root: Vec<usize> = (0..=outside).collect();
    let tol = 0.05;
    let lands = vec![Lands::Open; leaves.len()];
    let for_target = |res: &[(usize, Vec<usize>)]| res.iter().find(|(i, _)| *i == 0).map(|(_, g)| g.clone());
    assert_eq!(for_target(&settle_by_reach(&grid, root, &leaves, &lands, &[], &group_root, outside, tol, &at, &beyond)), None);
    let mut lands_solid = lands.clone();
    lands_solid[1] = Lands::None;
    assert_eq!(for_target(&settle_by_reach(&grid, root, &leaves, &lands_solid, &[], &group_root, outside, tol, &at, &beyond)), Some(Vec::new()));
    let mut lands_out = lands.clone();
    lands_out[1] = Lands::Group(outside);
    assert_eq!(for_target(&settle_by_reach(&grid, root, &leaves, &lands_out, &[], &group_root, outside, tol, &at, &beyond)), Some(Vec::new()));
    let mut lands_grp = lands;
    lands_grp[1] = Lands::Group(3);
    assert_eq!(for_target(&settle_by_reach(&grid, root, &leaves, &lands_grp, &[], &group_root, outside, tol, &at, &beyond)), Some(vec![3]));
}

/// std's `(box-bounds ...)` over coordinates `at`, each spanning lo..hi: exact, with Emax.
fn block(b: &mut B, at: &[ink_core::graph::NodeId], lo: &[f64], hi: &[f64]) -> ink_core::graph::NodeId {
    let sides: Vec<_> = (0..at.len())
        .map(|k| {
            let (l, h) = (b.c(lo[k]), b.c(hi[k]));
            let below = b.bin(BinOp::Sub, l, at[k]);
            let above = b.bin(BinOp::Sub, at[k], h);
            b.bin(BinOp::Max, below, above)
        })
        .collect();
    sides[1..].iter().fold(sides[0], |f, &s| b.bin(BinOp::Emax, f, s))
}

fn union(b: &mut B, fs: &[ink_core::graph::NodeId]) -> ink_core::graph::NodeId {
    fs[1..].iter().fold(fs[0], |f, &g| b.bin(BinOp::Min, f, g))
}

fn subtract(b: &mut B, f: ink_core::graph::NodeId, cut: ink_core::graph::NodeId) -> ink_core::graph::NodeId {
    let out = b.un(UnOp::Neg, cut);
    b.bin(BinOp::Max, f, out)
}

/// Faces placed flush are inside (a 0 with the shape on every side): a void they seal is a void, wherever the 0
/// along their seam leads. Walls 1.3 wide put cells centred on the seam within a bridge of the outside's.
#[test]
fn a_void_sealed_by_blocks_placed_flush_is_never_ruled_out() {
    let count = |lift: f64, cut_each: bool, w: f64, h: f64| {
        let mut b = B::new();
        let xyz = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let lower = block(&mut b, &xyz, &[-w, -w, -2.0], &[w, w, 0.0]);
        let upper = block(&mut b, &xyz, &[-w, -w, lift], &[w, w, 2.0]);
        let f = if cut_each {
            // (min (box-bounds -w w -w w -2 0) (subtract (box-bounds -w w -w w lift 2) (box-bounds -1 1 -1 1 -1 1)))
            let cavity = block(&mut b, &xyz, &[-1.0; 3], &[1.0; 3]);
            let upper = subtract(&mut b, upper, cavity);
            union(&mut b, &[lower, upper])
        } else {
            // (subtract (min (box-bounds -w w -w w -2 0) (box-bounds -w w -w w lift 2)) (box-bounds -1 1 -1 1 -0.5 0.5)): the seam halves it
            let cavity = block(&mut b, &xyz, &[-1.0, -1.0, -0.5], &[1.0, 1.0, 0.5]);
            let both = union(&mut b, &[lower, upper]);
            subtract(&mut b, both, cavity)
        };
        voids(&Arc::new(b.tape(f)), &at(0.0), [-w, -w, -2.0], [w, w, 2.0], h, 0.05)
    };
    for (cut_each, w, h) in [(true, 2.0, 0.0625), (false, 2.0, 0.0625), (false, 1.3, 0.0625), (true, 1.3, 0.01), (false, 1.3, 0.01)] {
        let case = format!("cut each {cut_each}, walls to {w}, cells {h}");
        let c = count(0.0, cut_each, w, h);
        assert_eq!(c.at_most, Some(1), "placed flush, {case}: {c:?}");
        let c = count(-0.001, cut_each, w, h);
        assert_eq!(c.at_most, Some(1), "overlapping, {case}: {c:?}");
        let c = count(0.2, cut_each, w, h);
        assert_eq!(c.count(), Some(0), "a slit 0.2 wide leads out, {case}: {c:?}");
    }
}

/// A turned body and its nut meeting flush (a compression fitting): the ring of air between them, 0.7 by 1 mm, is
/// sealed below by their flush faces and above by 5 um of overlap.
#[test]
fn a_turned_ring_of_air_sealed_by_a_nut_placed_flush_is_never_ruled_out() {
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let (xx, yy) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y));
    let rr = b.bin(BinOp::Add, xx, yy);
    let r = b.un(UnOp::Sqrt, rr);
    // Each a (revolve-z (polygon ...)) of rectangles in (r, z), unioned.
    let mut ring = |rz: [[f64; 2]; 2]| block(&mut b, &[r, z], &rz[0], &rz[1]);
    let body = [[[-1.0, 0.0], [11.0, 6.0]], [[-1.0, 0.0], [9.3, 7.0]], [[-1.0, 7.0], [9.505, 7.5]], [[-1.0, 7.5], [10.005, 11.5]]].map(&mut ring);
    let nut = [[[10.0, 6.0], [11.5, 14.0]], [[9.5, 6.5], [11.5, 14.0]]].map(&mut ring);
    let parts: Vec<_> = body.into_iter().chain(nut).collect();
    let f = union(&mut b, &parts);
    let tape = Arc::new(b.tape(f));
    assert!(eval_point(&tape, &at(0.0), [9.65, 0.0, 6.25]) >= 0.2, "a 0.2 mm ball of air");
    for h in [0.125, 0.0625] {
        let c = voids(&tape, &at(0.0), [-11.5, -11.5, 0.0], [11.5, 11.5, 14.0], h, 0.05);
        assert!(c.at_most.is_none_or(|m| m >= 1), "h {h}: {c:?}");
    }
}

#[test]
fn material_grid_does_not_invent_depth_on_an_unsplittable_axis() {
    let mut b = B::new();
    let x0 = 2.0_f64.powi(52) + 4.0;
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (lo, hi) = (b.c(x0), b.c(x0 + 1.0));
    let (a, d) = (b.bin(BinOp::Sub, lo, x), b.bin(BinOp::Sub, x, hi));
    let sx = b.bin(BinOp::Max, a, d);
    let (sy, sz) = (b.slab(y, 0.125, 0.125), b.slab(z, 0.125, 0.125));
    let f = b.max3(sx, sy, sz);
    let result = solids(&Arc::new(b.tape(f)), &at(0.0), [x0, 0.0, 0.0], [x0 + 1.0, 0.25, 0.25], 0.25, 0.25);
    assert_eq!(result.at_least, 0, "{result:?}");
    assert_eq!(result.count(), None);
}

#[test]
fn a_ball_touching_the_cube_faces_is_not_strictly_in_material() {
    let mut b = B::new();
    let cube = b.cuboid([0.5; 3], [0.5; 3]);
    let tape = Arc::new(b.tape(cube));
    let smaller = solids(&tape, &at(0.0), [0.0; 3], [1.0; 3], 0.125, 0.49);
    assert_eq!(smaller.count(), Some(1), "{smaller:?}");
    let tangent = solids(&tape, &at(0.0), [0.0; 3], [1.0; 3], 1.0, 0.5);
    assert_eq!(tangent.at_least, 0, "{tangent:?}");
    // Exercise the whole-cell shortcut directly. At coarse resolution the
    // surrounding cells can independently keep the count unresolved.
    let field = b.un(UnOp::Neg, cube);
    let mut ask = Ask::new(&Arc::new(b.tape(field)), 0.5);
    ask.material = true;
    assert!(!ask.deep(&at(0.0), bx([0.0; 3], [1.0; 3])));
}
