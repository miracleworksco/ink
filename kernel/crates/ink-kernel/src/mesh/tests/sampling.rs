use super::super::contour::refine_crossings;
use super::super::proof::sheet;
use super::super::report::Ran;
use super::super::samples::Samples;
use super::super::{Limit, mesh_checked};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_points};
use ink_core::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink_core::interval::I;
use ink_core::tape::{Pass, Sheet, Tape};
use std::sync::Arc;

/// The real field has one face at x = 2. Its rounded values at 1.5, 2.5,
/// and 3.5 change sign twice. The geometric proof alone cannot clear a mesh
/// containing those samples, even on a finer grid or with a transverse slope.
#[test]
fn a_field_rounded_across_a_cell_leaves_its_mesh_undecided() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let [half, one, big] = [0.5, 1.0, 9007199254740992.0].map(|v| g.constant(v));
    let (hx, up) = (g.mul(half, x), g.add(big, x));
    let back = g.sub(up, big);
    let s = g.sub(back, hx);
    let f = g.sub(s, one);
    let xy = g.add(f, y);
    let xyz = g.add(xy, z);
    for root in [f, xy, xyz] {
        let tape = Arc::new(Tape::new(&g, root));
        let pts = [1.5, 2.5, 3.5].map(|x| [x, 0.0, 0.0]);
        let mut vals = Vec::new();
        eval_points(&tape, &ctx, &pts, &mut vals);
        assert_eq!(vals, [0.25, -0.25, 1.25]);
        let (lo, hi) = ([1.5, -1.0, -1.0], [3.5, 1.0, 1.0]);
        assert_eq!(sheet(&tape, &ctx, lo, hi, &mut 0).0, Sheet::One);
        let samples = Samples::new(&tape, &tape, &ctx, std::array::from_fn(|k| I::new(lo[k], hi[k])), None);
        samples.read(&pts, &mut vals);
        for (i, real) in [-0.25, 0.25, 0.75].into_iter().enumerate() {
            assert!(vals[i].is_nan() || (vals[i] < 0.0) == (real < 0.0));
        }
        for h in [1.0, 0.5, 0.25] {
            for within in [0.0, 0.1 * h] {
                let (_, report) = mesh_checked(&tape, &ctx, lo, hi, h, Limit { search: 5000.0, ..Limit::GRID }, within).unwrap();
                assert!(report.undecided > 0 && report.thinner_than > 0.0, "h={h}, within={within}: {report:?}");
            }
        }
    }
}

#[test]
fn edge_refinement_keeps_its_bracket_when_the_trial_sign_is_unknown() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let big = g.constant(2f64.powi(53));
    let up = g.add(big, x);
    let back = g.sub(up, big);
    let quarter = g.constant(0.25);
    let f = g.sub(back, quarter);
    let tape = Tape::new(&g, f);
    let a = [0.0; 3];
    let b = [2.0, 0.0, 0.0];
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 2.0); 3], None);
    let mut bracket = [(a, -0.25, b, 1.75)];
    let (_, open) = refine_crossings(&samples, &mut bracket);
    assert_eq!(open, [[0.25, 0.0, 0.0]]);
    assert_eq!(bracket, [(a, -0.25, b, 1.75)]);
}

#[test]
fn subnormal_and_overflowing_samples_do_not_decide_a_sign() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let half = g.constant(0.5);
    let m = g.constant(f64::from_bits(1));
    let mx = g.mul(m, x);
    let tiny = g.sub(mx, m);
    let big = g.constant(f64::MAX);
    let huge = g.mul(big, x);
    let back = g.sub(huge, big);
    let shift = g.sub(back, half);
    for (f, p) in [(tiny, 0.75), (shift, 2.0)] {
        let tape = Tape::new(&g, f);
        let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 2.0); 3], None);
        let mut v = Vec::new();
        assert!(!samples.read(&[[p, 0.0, 0.0]], &mut v) && v[0].is_nan());
    }
}

#[test]
fn a_well_conditioned_plane_keeps_its_samples_and_vertices() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let offset = g.constant(0.25);
    let f = g.sub(x, offset);
    let tape = Arc::new(Tape::new(&g, f));
    let (lo, hi) = ([-1.0; 3], [1.0; 3]);
    let (m, report) = mesh_checked(&tape, &ctx, lo, hi, 0.5, Limit::GRID, 0.0).unwrap();
    assert_eq!(report.cells, 0);
    assert!(!m.tris.is_empty() && m.verts.iter().all(|p| p[0] == 0.25));
    let ran = Ran::default();
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(-1.0, 1.0); 3], Some(&ran));
    let before = ran.boxes.load(std::sync::atomic::Ordering::Relaxed);
    let pts = [-0.7, 0.2, 0.6].map(|x| [x, 0.0, 0.0]);
    let mut got = Vec::new();
    assert!(samples.read(&pts, &mut got));
    assert_eq!(got, pts.map(|p| p[0] - 0.25));
    assert_eq!(ran.boxes.load(std::sync::atomic::Ordering::Relaxed), before);
}

#[test]
fn a_rounded_select_condition_cannot_vouch_for_its_chosen_sign() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let big = g.constant(2f64.powi(53));
    let up = g.add(big, x);
    let back = g.sub(up, big);
    let limit = g.constant(0.75);
    let guard = g.sub(back, limit);
    let f = g.select(guard, y, z);
    let tape = Tape::new(&g, f);
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 8.0), I::point(-1.0), I::point(1.0)], None);
    let mut vals = Vec::new();
    // 0.875 - 0.75 is positive, but the ordinary guard reads -0.75.
    for n in [1, 7, 8, 64, 73] {
        let pts: Vec<_> = (0..n).map(|k| [if k % 2 == 0 { 0.875 } else { 8.0 }, -1.0, 1.0]).collect();
        eval_points(&tape, &ctx, &pts, &mut vals);
        assert_eq!(vals[0], -1.0);
        samples.read(&pts, &mut vals);
        for (j, &v) in vals.iter().enumerate() {
            assert!(v == 1.0 || j % 2 == 0 && v.is_nan(), "lane {j} of {n}: {v}");
        }
    }
}

#[test]
fn a_floor_whose_operand_rounds_across_an_integer_does_not_certify_a_sign() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let big = g.constant(2f64.powi(53));
    let sum = g.add(big, x);
    let delta = g.sub(sum, big);
    let floor = g.un(UnOp::Floor, delta);
    let half = g.constant(0.5);
    let f = g.sub(floor, half);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let p = [[1.0, 0.0, 0.0]];
    let mut v = Vec::new();
    eval_points(&tape, &ctx, &p, &mut v);
    assert_eq!(v, [-0.5]);
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 2.0); 3], None);
    samples.read(&p, &mut v);
    assert!(v[0].is_nan() || v[0] > 0.0);
}

#[test]
fn a_refined_crossing_stays_inside_its_certified_bracket() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let root = g.constant(1e-30);
    let f = g.sub(root, x);
    let t = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let samples = Samples::new(&t, &t, &ctx, [I::new(0.0, 1.0); 3], None);
    let end = [1e-30, 0.0, 0.0];
    let mut br = [([1.0, 0.0, 0.0], -1.0, end, 0.0)];
    let (cross, open) = refine_crossings(&samples, &mut br);
    assert!(open.is_empty());
    assert_eq!(cross, [end], "bracket {br:?}");
}

#[test]
fn collapsed_grid_cells_cannot_clear_the_sheet_report() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let q = g.constant(0.25);
    let f = g.sub(y, q);
    let t = Arc::new(Tape::new(&g, f));
    let origin = 2f64.powi(53);
    let lo = [origin, 0.0, 0.0];
    let hi = [origin + 4.0, 4.0, 4.0];
    for within in [0.0, 0.1] {
        let (_, report) = mesh_checked(&t, &Ctx::new(0.0, vec![]), lo, hi, 0.5, Limit::GRID, within).unwrap();
        assert!(report.undecided > 0, "{report:?}");
    }
}

#[test]
fn refinement_reports_multiple_crossings_seen_by_its_probes() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let z = g.var(Var::Z);
    let [a, b, c] = [0.25, 0.5, 0.75].map(|r| {
        let r = g.constant(r);
        g.sub(x, r)
    });
    let ab = g.mul(a, b);
    let abc = g.mul(ab, c);
    let f = g.add(z, abc);
    let t = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let samples = Samples::new(&t, &t, &ctx, [I::new(0.0, 1.0); 3], None);
    let initial = ([0.0; 3], -0.09375, [1.0, 0.0, 0.0], 0.09375);
    let mut br = [initial];
    let (_, open) = refine_crossings(&samples, &mut br);
    assert_eq!(open, [[0.5, 0.0, 0.0]]);
    assert_eq!(br, [initial]);
}

fn folded_edge(g: &mut Graph, x: NodeId, [a, b, c]: [NodeId; 3]) -> NodeId {
    let (first, middle, last) = (g.sub(x, a), g.sub(b, x), g.sub(x, c));
    let tail = g.max(middle, last);
    g.min(first, tail)
}

// Probe the full unit edge with opposite signs of equal magnitude.
fn open_probes(g: &Graph, field: NodeId) -> Vec<V3> {
    let t = Tape::new(g, field);
    let ctx = Ctx::new(0.0, vec![]);
    let samples = Samples::new(&t, &t, &ctx, [I::new(0.0, 1.0); 3], None);
    let mut br = [([0.0; 3], -0.125, [1.0, 0.0, 0.0], 0.125)];
    refine_crossings(&samples, &mut br).1
}

#[test]
fn proof_trials_follow_the_tightened_bracket_on_a_three_crossing_edge() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let [a, b, c, floor, cap, big] = [0.49999955, 0.5000001, 0.5000004, -0.125, 0.125, 2f64.powi(53)].map(|v| g.constant(v));
    let folded = folded_edge(&mut g, x, [a, b, c]);
    let capped = g.min(folded, cap);
    let clipped = g.max(capped, floor);
    let sum = g.add(big, y);
    let back = g.sub(sum, big);
    let f = g.add(clipped, back);
    let open = open_probes(&g, f);
    // The trial between the first two roots is outside, with solid probes on either side.
    assert!(matches!(open.as_slice(), [[x, 0.0, 0.0]] if 0.49999955 < *x && *x < 0.5000001), "{open:?}");
}

#[test]
fn drawing_sample_outside_the_proof_bracket_reports_contradicting_sign() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let [a, b, c, floor, cap] = [0.375, 0.46875, 0.5, -0.125, 0.125].map(|v| g.constant(v));
    let folded = folded_edge(&mut g, x, [a, b, c]);
    let capped = g.min(folded, cap);
    let clipped = g.max(capped, floor);
    let open = open_probes(&g, clipped);
    assert!(open.iter().any(|p| (p[0] - 0.45).abs() < 1e-12), "{open:?}");
}

#[test]
fn nonfinite_drawing_sample_outside_the_proof_bracket_falls_back_to_singleton_sign() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let [a, b, c, half, split, two, floor, cap] = [0.375, 0.4499998, 0.475, 0.5, 0.45, 2.0, -0.125, 0.125].map(|v| g.constant(v));
    let folded = folded_edge(&mut g, x, [a, b, c]);
    let dx = g.sub(x, half);
    let pinch = g.un(UnOp::Abs, dx);
    let base = g.min(folded, pinch);
    let twice = g.mul(two, base);
    let guard = g.sub(x, split);
    let selected = g.select(guard, twice, base);
    let capped = g.min(selected, cap);
    let clipped = g.max(capped, floor);
    let open = open_probes(&g, clipped);
    assert!(open.iter().any(|p| (p[0] - 0.45).abs() < 1e-12), "{open:?}");
}

#[test]
fn an_exact_zero_side_probe_exposes_multiple_crossings() {
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let [q, half, last, floor, cap] = [0.4999995, 0.5, 0.75, -0.125, 0.125].map(|v| g.constant(v));
    let folded = folded_edge(&mut g, x, [q, half, last]);
    let capped = g.min(cap, folded);
    let clipped = g.max(floor, capped);
    let f = g.add(z, clipped);
    // The lower probe is a surface zero. Also put a flush join at the
    // upper probe: its zero is inside the solid on both sides of the join.
    let right = g.constant(0.5000005);
    let dx = g.sub(x, right);
    let distance = g.un(UnOp::Abs, dx);
    let join = g.neg(distance);
    let joined = g.max(f, join);
    let ctx = Ctx::new(0.0, vec![]);
    for field in [f, joined] {
        let tape = Tape::new(&g, field);
        let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 1.0); 3], None);
        let initial = ([0.0; 3], -0.125, [1.0, 0.0, 0.0], 0.125);
        let mut br = [initial];
        let (_, open) = refine_crossings(&samples, &mut br);
        assert_eq!(open, [[0.5, 0.0, 0.0]]);
        assert_eq!(br, [initial]);
    }
}

#[test]
fn agreeing_exterior_probes_preserve_a_bracket_with_an_undecided_midpoint() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let [q, half, one, offset] = [0.4999995, 0.5, 1.0, 0.75 * f64::EPSILON].map(|v| g.constant(v));
    let first = g.sub(x, q);
    let dx = g.sub(x, half);
    let distance = g.un(UnOp::Abs, dx);
    // At y = half an ulp, (1 + y) - 1 loses the depth of a thin interior strip.
    let sum = g.add(one, y);
    let back = g.sub(sum, one);
    let depth = g.sub(back, offset);
    let strip = g.add(distance, depth);
    let field = g.min(first, strip);
    let [floor, cap] = [-0.125, 0.125].map(|v| g.constant(v));
    let capped = g.min(field, cap);
    let clipped = g.max(capped, floor);
    let tape = Tape::new(&g, clipped);
    let ctx = Ctx::new(0.0, vec![]);
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 1.0); 3], None);
    let point = |x| [x, 0.5 * f64::EPSILON, 0.0];
    let bounds = |x| eval_interval(&tape, &ctx, point(x).map(I::point), None);
    assert_eq!(bounds(0.4999995), I::point(0.0));
    assert_eq!(ink_core::sign::at(&tape, &ctx, point(0.4999995), 0.0), Some(false));
    assert!(bounds(0.5000005).lo > 0.0);
    let mid = bounds(0.5);
    assert!(mid.lo < 0.0 && mid.hi > 0.0);

    let initial = (point(0.0), -0.125, point(1.0), 0.125);
    let mut br = [initial];
    let (_, open) = refine_crossings(&samples, &mut br);
    assert_eq!(open, [point(0.5)]);
    assert_eq!(br, [initial]);
}

/// A cylinder about the brick's edge: the square root's operand reaches 0 on the axis, so the brick's
/// rounding bound is far above a probe's value a few hundred-millionths from the surface, and the
/// half of the brick away from the axis has a bound far under it. One bound shows every pair in that
/// half; a tape no box has a bound for (a corner's reach) has none made. Each pair is counted as its
/// own bound either way: what a mesh counts is what a view's budget is fitted to.
#[test]
fn probe_pairs_in_one_part_of_a_brick_share_its_rounding_bound() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let (xx, yy) = (g.un(UnOp::Square, x), g.un(UnOp::Square, y));
    let sum = g.add(xx, yy);
    let far = g.un(UnOp::Sqrt, sum);
    let r = g.constant(6.0);
    let f = g.sub(far, r);
    let ctx = Ctx::new(0.0, vec![]);
    let read = |ran: &Ran| ran.boxes.load(std::sync::atomic::Ordering::Relaxed);
    let pair = |samples: &Samples, z: f64| {
        let q = [[6.0 - 4e-8, 0.0, z], [6.0 + 4e-8, 0.0, z]];
        let mut v = Vec::new();
        samples.raw(&q, &mut v);
        assert!(v.iter().all(|&f| f != 0.0 && !samples.certain(f)), "{v:?}: the brick's bound shows neither");
        samples.strict_pair(&q, &[v[0], v[1]])
    };
    let tape = Tape::new(&g, f);
    let ran = Ran::default();
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 8.0); 3], Some(&ran));
    let bound = tape.work(Pass::Box) + tape.len();
    assert_eq!(read(&ran), bound);
    assert!(pair(&samples, 1.0));
    assert_eq!(samples.bounds.get(), 1, "the half's bound");
    assert!(pair(&samples, 3.0) && pair(&samples, 0.5));
    assert_eq!(samples.bounds.get(), 1, "shared by each pair in the half");
    assert!(pair(&samples, 5.0));
    assert_eq!(samples.bounds.get(), 2, "another half, another bound");
    assert_eq!(read(&ran), 5 * bound, "the brick's and four pairs'");
    // The same field through a corner's reach that is 0 here (its guard is not below 0).
    let (one, off) = (g.constant(1.0), g.constant(1.0));
    let reach = g.corner_reach(x, y, one, off);
    let through = g.add(f, reach);
    let tape = Tape::new(&g, through);
    let ran = Ran::default();
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(0.0, 8.0); 3], Some(&ran));
    assert!(!pair(&samples, 1.0));
    assert_eq!(samples.bounds.get(), 0, "no box is read for a bound none has");
    assert_eq!(read(&ran), 2 * (tape.work(Pass::Box) + tape.len()));
}

/// What `Samples::read` gave before a brick's sides showed a sample: its value within the field's bounds
/// at the point, NaN where they reach across 0.
fn read_by_bounds(tape: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<f64> {
    let mut vals = Vec::new();
    eval_points(tape, ctx, pts, &mut vals);
    let bounded = |(p, v): (&V3, f64)| {
        let r = eval_interval(tape, ctx, p.map(I::point), None);
        let open = !r.is_finite() || (r.lo <= 0.0 && r.hi >= 0.0 && r != I::point(0.0));
        if open { f64::NAN } else { v.clamp(r.lo, r.hi) }
    };
    pts.iter().zip(vals).map(bounded).collect()
}

fn bits(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| v.to_bits()).collect()
}

fn filleted_corner() -> (Graph, [NodeId; 3]) {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let nodes = corner(&mut g, x, y, 1.0);
    (g, nodes)
}

fn corner(g: &mut Graph, x: NodeId, y: NodeId, radius: f64) -> [NodeId; 3] {
    let (r, guard, least) = (g.constant(radius), g.constant(-1.0), g.constant(radius * 1e-6));
    let reach = g.corner_reach(x, y, r, guard);
    let fill = g.sub(least, reach);
    let sharp = g.min(x, y);
    let (u, v) = (g.sub(r, x), g.sub(r, y));
    let far = g.bin(BinOp::Emax, u, v);
    let round = g.sub(r, far);
    let f = g.select(fill, round, sharp);
    [f, round, sharp]
}

fn corner_points() -> Vec<V3> {
    (0..=40).flat_map(|i| (0..=40).map(move |j| [-0.5 + 0.05 * i as f64 + 0.003, -0.5 + 0.05 * j as f64 + 0.007, 0.25])).collect()
}

fn corner_boundary_points() -> Vec<V3> {
    // Where rounding is nearest to turning a sample: within a few doubles of the reach's threshold
    // (max(x, y) = 1 - 1e-6), of the wall and the floor (x = 0, y = 0), of the fillet's face, and on the
    // diagonal, where the corner's faces tie. Each still reads as its bounds at the point had it.
    let beside = |v: f64| (-3..=3).map(move |k: i32| (0..k.abs()).fold(v, |v, _| if k < 0 { v.next_down() } else { v.next_up() }));
    let on_face = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
    let lines = [1.0 - 1e-6, 0.0, on_face, 0.5];
    lines.iter().flat_map(|&a| lines.iter().flat_map(move |&b| beside(a).flat_map(move |x| beside(b).map(move |y| [x, y, 0.25])))).collect()
}

/// A wall (x < 0) on a floor (y < 0), their corner filled to radius 1 where a corner's reach says: no
/// rounding is bounded for the reach, so the brick has no bound of its own. Its sides, the fillet and the
/// sharp corner, each have one, and show every sample they agree on: all but those in the fill itself,
/// where the fillet is below 0 and the corner above. Each sample reads as its field's bounds at the point
/// had it, and is counted as those bounds.
#[test]
fn a_brick_switched_by_a_corners_reach_is_shown_by_its_sides() {
    let ctx = Ctx::new(0.0, vec![]);
    let (g, [f, round, sharp]) = filleted_corner();
    let tape = Tape::new(&g, f);
    let pts = corner_points();
    let ran = Ran::default();
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(-0.5, 1.75), I::new(-0.5, 1.75), I::new(0.0, 1.0)], Some(&ran));
    let mut got = Vec::new();
    assert!(samples.read(&pts, &mut got));
    assert!(got.iter().all(|&v| !samples.certain(v)), "the brick has no bound of its own");
    assert_eq!(bits(&got), bits(&read_by_bounds(&tape, &ctx, &pts)));
    let (round, sharp) = (Tape::new(&g, round), Tape::new(&g, sharp));
    let (mut rounds, mut sharps) = (Vec::new(), Vec::new());
    eval_points(&round, &ctx, &pts, &mut rounds);
    eval_points(&sharp, &ctx, &pts, &mut sharps);
    let agreed = rounds.iter().zip(&sharps).filter(|(a, b)| (**a < 0.0) == (**b < 0.0)).count();
    assert!(agreed > 1000 && pts.len() - agreed > 50, "{agreed} of {}", pts.len());
    assert_eq!(samples.sided.get(), agreed);
    let read = ran.boxes.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(read, tape.work(Pass::Box) + tape.len() + pts.len() * tape.work(Pass::Box), "the brick's bound and each sample's");
    // A probe of the brick, one at a time, is shown or not as its samples were.
    samples.sided.set(0);
    let shown: Vec<bool> = pts.iter().zip(&got).map(|(&p, &v)| samples.drawn_at(p, v, None) == Some(v) && samples.sided.replace(0) == 1).collect();
    assert_eq!(shown.iter().filter(|&&s| s).count(), agreed);
    // A step's probes asked of the sides together (`refine_crossings`) are each shown as asked alone, and
    // drawn and counted as alone.
    assert_eq!(samples.sided(&pts, &got), shown);
    let counted = |shown: Option<&[bool]>| {
        let before = ran.boxes.load(std::sync::atomic::Ordering::Relaxed);
        let drawn: Vec<Option<u64>> = pts.iter().zip(&got).enumerate().map(|(i, (&p, &v))| samples.drawn_at(p, v, shown.map(|s| s[i])).map(f64::to_bits)).collect();
        (drawn, ran.boxes.load(std::sync::atomic::Ordering::Relaxed) - before)
    };
    assert_eq!(counted(Some(&shown)), counted(None));
    samples.sided.set(0);
    let near = corner_boundary_points();
    let mut got = Vec::new();
    samples.read(&near, &mut got);
    assert_eq!(bits(&got), bits(&read_by_bounds(&tape, &ctx, &near)));
    assert!(got.iter().any(|v| v.is_nan()) && got.contains(&0.0), "a sample no bounds show, and one on a face");
}

/// A face at an angle about an axis turned from the grid's: the atan2 reads sums, rounded, and is bounded
/// only off its cut. The brick has no bound of its own, and its one side is its tape: off the cut it shows
/// every sample, and in a brick the cut crosses those in the parts of it the cut does not. Each reads as its
/// field's bounds at the point had it.
#[test]
fn a_brick_turned_about_an_axis_is_shown_off_the_cut() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let (c, s, tilt) = (g.constant(0.8), g.constant(0.6), g.constant(0.25));
    let (xc, ys, xs, yc) = (g.mul(x, c), g.mul(y, s), g.mul(x, s), g.mul(y, c));
    let (u, v) = (g.add(xc, ys), g.sub(yc, xs));
    let angle = g.bin(BinOp::Atan2, v, u);
    let f = g.sub(angle, tilt);
    let tape = Tape::new(&g, f);
    let lattice = |b: [I; 3]| -> Vec<V3> {
        let at = |k: usize, i: usize| b[k].lo + (b[k].hi - b[k].lo) * (i as f64 + 0.37) / 24.0;
        (0..24).flat_map(|i| (0..24).map(move |j| [at(0, i), at(1, j), 0.5])).collect()
    };
    // u > 0 throughout: right of the cut.
    let b = [I::new(1.0, 3.0), I::new(-1.0, 1.0), I::new(0.0, 1.0)];
    let ran = Ran::default();
    let samples = Samples::new(&tape, &tape, &ctx, b, Some(&ran));
    let pts = lattice(b);
    let mut got = Vec::new();
    assert!(samples.read(&pts, &mut got));
    assert!(got.iter().all(|&v| !samples.certain(v)), "the brick has no bound of its own");
    assert_eq!(samples.sided.get(), pts.len());
    assert_eq!(bits(&got), bits(&read_by_bounds(&tape, &ctx, &pts)));
    let read = ran.boxes.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(read, tape.work(Pass::Box) + tape.len() + pts.len() * tape.work(Pass::Box), "the brick's bound and each sample's");
    // The cut (v = 0, u < 0: the line y = 0.75 x, x < 0) crosses this one.
    let b = [I::new(-3.0, -1.0), I::new(-2.5, -0.5), I::new(0.0, 1.0)];
    let samples = Samples::new(&tape, &tape, &ctx, b, None);
    let pts = lattice(b);
    samples.read(&pts, &mut got);
    let shown = samples.sided.get();
    assert!(shown > pts.len() / 4 && shown < pts.len(), "{shown} of {}", pts.len());
    assert_eq!(bits(&got), bits(&read_by_bounds(&tape, &ctx, &pts)));
}

/// Two cylinders of radius 3 for the wall and the floor, tangent to them along z = 0: the balls a
/// corner's reach reads are along gradients that turn across a box, so its bound over a cell is far
/// wider than the cell.
fn filleted_round_corner() -> (Graph, NodeId) {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (one, three, guard, least) = (g.constant(1.0), g.constant(3.0), g.constant(-1.0), g.constant(1e-6));
    let drum = |g: &mut Graph, c: NodeId| {
        let off = g.add(c, three);
        let (o2, z2) = (g.un(UnOp::Square, off), g.un(UnOp::Square, z));
        let sum = g.add(o2, z2);
        let r = g.un(UnOp::Sqrt, sum);
        g.sub(r, three)
    };
    let (a, b) = (drum(&mut g, x), drum(&mut g, y));
    let reach = g.corner_reach(a, b, one, guard);
    let fill = g.sub(least, reach);
    let sharp = g.min(a, b);
    let (u, v) = (g.sub(one, a), g.sub(one, b));
    let far = g.bin(BinOp::Emax, u, v);
    let round = g.sub(one, far);
    let f = g.select(fill, round, sharp);
    (g, f)
}

/// The samples of crossings closing on a fillet's face from inside its fill, as `refine_crossings`
/// reads them: each run nearer its crossing by half. A cell's box settles the switch of none of them;
/// the boxes inside a cell settle them all, each read as its bounds at the point had it.
#[test]
fn a_fills_samples_closing_on_its_face_are_settled_by_boxes_inside_a_cell() {
    let ctx = Ctx::new(0.0, vec![]);
    let (g, f) = filleted_round_corner();
    let tape = Tape::new(&g, f);
    let pts: Vec<V3> = (0..12)
        .flat_map(|run| {
            let (y, z) = (0.03 + 0.02 * run as f64, 0.05 + 0.02 * run as f64);
            (1..=10).map(move |k| [0.02 + 0.2 * (1.0 - 0.5f64.powi(k)), y, z])
        })
        .collect();
    // A brick whose cells are over twice the fillet's radius, as a coarse view's are.
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(-8.5, 9.5); 3], None);
    let mut got = Vec::new();
    assert!(samples.read(&pts, &mut got));
    assert!(got.iter().all(|&v| v < 0.0), "each is in the fill");
    assert_eq!(bits(&got), bits(&read_by_bounds(&tape, &ctx, &pts)));
    assert_eq!(samples.switched.get(), pts.len(), "settled by a box's switch: a cell's alone settles none");
}

#[test]
fn a_brick_switched_by_a_corners_reach_resolves_its_fill_by_sub_box_switches() {
    let ctx = Ctx::new(0.0, vec![]);
    let (g, [f, ..]) = filleted_corner();
    let tape = Tape::new(&g, f);
    let pts = corner_points();
    let samples = Samples::new(&tape, &tape, &ctx, [I::new(-0.5, 1.75), I::new(-0.5, 1.75), I::new(0.0, 1.0)], None);
    let mut got = Vec::new();
    assert!(samples.read(&pts, &mut got));
    assert_eq!(bits(&got), bits(&read_by_bounds(&tape, &ctx, &pts)));
    assert!(samples.switched.get() >= 80, "expected fill samples to resolve via sub-box switches, got {}", samples.switched.get());
    let near = corner_boundary_points();
    let mut got_near = Vec::new();
    samples.read(&near, &mut got_near);
    assert_eq!(bits(&got_near), bits(&read_by_bounds(&tape, &ctx, &near)));
}

/// Sample each face of the finest subdivision and its two neighbours, then reuse
/// the same switch masks in reverse order. The wall is thinner than a sub-box.
#[test]
fn shared_corner_switches_match_point_bounds_across_thin_walls() {
    let ctx = Ctx::new(0.0, vec![]);
    for radius in [1.0, 1e-9] {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let (width, scale, slope) = (g.constant(radius / 1024.0), g.constant(4.0), g.constant(1e-8));
        let distance = g.un(UnOp::Abs, x);
        let wall = g.sub(distance, width);
        let scaled = g.mul(scale, y);
        let tilt = g.mul(slope, y);
        let almost_parallel = g.sub(tilt, x);
        let root = g.un(UnOp::Sqrt, distance);
        for (a, b) in [(wall, scaled), (wall, almost_parallel), (root, y)] {
            let [f, ..] = corner(&mut g, a, b, radius);
            let tape = Tape::new(&g, f);
            let samples = Samples::new(&tape, &tape, &ctx, [I::new(-radius, radius); 3], None);
            let mut pts: Vec<_> = (0..=128)
                .flat_map(|i| {
                    let x = -radius + 2.0 * radius * (i as f64 / 128.0);
                    [x.next_down().max(-radius), x, x.next_up().min(radius)].map(|u| [u, radius / 32.0, 0.0])
                })
                .collect();
            let mut got = Vec::new();
            for _ in 0..2 {
                samples.read(&pts, &mut got);
                if b == scaled {
                    assert!(samples.switched.get() > 0, "the scaled wall must exercise shared switches");
                }
                for ((p, v), expected) in pts.iter().zip(&got).zip(read_by_bounds(&tape, &ctx, &pts)) {
                    assert_eq!(v.to_bits(), expected.to_bits(), "{p:?} at radius {radius}, {v} vs {expected}");
                }
                pts.reverse();
            }
        }
    }
}
