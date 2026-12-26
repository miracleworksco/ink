use super::super::brick::{B, Brick, brick, cell_of};
use super::super::build::{CellSet, Cells};
use super::super::contour::split_quads;
use super::super::proof::{CROSSED, Part, resolve_untried, sheet, split, ways_along, ways_along_with_origin};
use super::super::report::Ran;
use super::super::search::{finest_length, lattice_points, search};
use super::super::solid::Solid;
use super::super::{Limit, mesh_checked};
use crate::octree::{Cell, Grid, Local};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_points};
use ink_core::graph::{Graph, UnOp, Var};
use ink_core::interval::I;
use ink_core::tape::{Pass, Sheet, Tape};
use std::sync::Arc;

fn first_brick(tape: &Tape, ctx: &Ctx, grid: &Grid) -> Brick {
    brick(&Arc::new(tape.clone()), tape, ctx, grid, Cell { i: [0; 3], size: B }, None, (&Default::default(), usize::MAX), Some(&Ran::default()), false).unwrap()
}

fn cell_0(g: &Graph, f: ink_core::graph::NodeId) -> (Brick, bool) {
    let (tape, ctx) = (Tape::new(g, f), Ctx::new(0.0, vec![]));
    let b = first_brick(&tape, &ctx, &Grid::new([0.0; 3], 1.0));
    let drawn = !b.open.iter().any(|o| o.0 == 0);
    (b, drawn)
}

#[test]
fn a_ray_on_an_index_boundary_still_finds_the_face_it_crosses() {
    let verts = [[-1., 48., -1.], [4., 48., -1.], [-1., 53., -1.], [-1., 48., 4.]];
    let tris = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
    // Strictly inside the tetrahedron. At y = 49, y / 49 rounds to 1 but y * (1 / 49) falls just below.
    let p = [0., 49., 0.];
    let solid = Solid::new_for_queries(&verts, &tris, 49., &[p], 0.).unwrap();
    assert_eq!(solid.inside(&verts, &tris, p), Some(true));
}

#[test]
fn a_cell_is_shown_drawn_over_all_its_vertex_may_reach() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (half, top) = (g.constant(0.5), g.constant(1.2));
    let (dx, dy) = (g.sub(x, half), g.sub(y, half));
    let (ax, ay) = (g.un(UnOp::Abs, dx), g.un(UnOp::Abs, dy));
    let m = g.max(ax, ay);
    let s = g.add(z, m);
    let f = g.sub(s, top);
    let (b, drawn) = cell_0(&g, f);
    let p = b.patches.iter().find(|q| q.0 == [0; 3]).unwrap().2;
    assert!(drawn && p.iter().all(|&v| (-0.5..=1.5).contains(&v)), "{p:?}");
    let mut g = Graph::new();
    let [x, z] = [Var::X, Var::Z].map(|v| g.var(v));
    let (half, at, zero, eight, one) = (g.constant(0.5), g.constant(1.05), g.constant(0.0), g.constant(8.0), g.constant(1.0));
    let (dz, dx) = (g.sub(z, half), g.sub(x, at));
    let past = g.max(dx, zero);
    let k = g.mul(eight, past);
    let k = g.sub(one, k);
    let f = g.mul(dz, k);
    assert!(!cell_0(&g, f).1);
}

#[test]
fn a_crossed_cells_box_holding_a_piece_besides_its_sheet_is_not_shown_drawn() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (q, h) = (g.constant(0.25), g.constant(0.5));
    let plane = g.sub(z, q);
    let (dy, zc) = (g.sub(y, h), g.constant(1.25));
    let dz = g.sub(z, zc);
    let (yy, zz) = (g.un(UnOp::Square, dy), g.un(UnOp::Square, dz));
    let s = g.add(yy, zz);
    let radial = g.un(UnOp::Sqrt, s);
    let dx = g.sub(x, h);
    let ax = g.un(UnOp::Abs, dx);
    let (k, w) = (g.constant(0.25), g.constant(0.05));
    let taper = g.mul(k, ax);
    let r = g.sub(w, taper);
    let cone = g.sub(radial, r);
    let f = g.min(plane, cone);
    assert!(!cell_0(&g, f).1);
}

#[test]
fn a_comparison_that_jumps_past_equality_is_a_seam() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (offset, two, one, k) = (g.constant(0.05), g.constant(2.0), g.constant(1.0), g.constant(0.2));
    let fl = g.un(UnOp::Floor, x);
    let twice = g.mul(two, fl);
    let a = g.add(twice, one);
    let cond = g.sub(a, y);
    let (aa, bb, zz) = (g.un(UnOp::Square, a), g.un(UnOp::Square, y), g.un(UnOp::Square, z));
    let (aa, bb) = (g.mul(k, aa), g.mul(k, bb));
    let (xa, xb) = (g.add(x, aa), g.add(x, bb));
    let (xa, xb) = (g.add(xa, zz), g.add(xb, zz));
    let (left, right) = (g.sub(xa, offset), g.sub(xb, offset));
    let f = g.select(cond, left, right);
    let (tape, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
    let b = first_brick(&tape, &ctx, &Grid::new([-0.25; 3], 0.5));
    let mut v = Vec::new();
    eval_points(&tape, &ctx, &[[-0.2, 0.0, 0.0], [-0.1, 0.0, 0.0], [0.025, 0.0, 0.0], [0.1, 0.0, 0.0]], &mut v);
    assert_eq!(v.iter().map(|v| *v < 0.0).collect::<Vec<_>>(), [true, false, true, false]);
    assert!(b.open.iter().any(|o| o.0 == 0));
}

#[test]
fn a_seams_reach_reads_the_boxs_bounds_once() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (lower, upper) = (g.constant(0.1), g.constant(0.2));
    let xy = g.add(x, y);
    let cond = g.add(xy, z);
    let (a, b) = (g.sub(y, lower), g.sub(y, upper));
    let f = g.select(cond, a, b);
    let (tape, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
    let mut read = 0;
    let (held, seam) = sheet(&tape, &ctx, [-0.5; 3], [0.5; 3], &mut read);
    assert!(seam && matches!(held, Sheet::Thin(t) if (0.1..0.11).contains(&t)), "{held:?}");
    assert!(read <= 11 * tape.work(Pass::Box), "{read} instructions, {} a pass", tape.work(Pass::Box));
}

#[test]
fn a_split_box_is_bounded_once_for_every_direction() {
    let mut g = Graph::new();
    let [x, y] = [Var::X, Var::Y].map(|v| g.var(v));
    let quarter = g.constant(0.25);
    let (nx, top) = (g.un(UnOp::Neg, x), g.sub(y, quarter));
    let f = g.max(nx, top);
    let (tape, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
    let b = Part { b: [I::new(-1.0, 1.0); 3], clamps: Vec::new(), min_gap: 0.5 };
    let ls = ink_core::sign::levels(&tape).to_vec();
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let dirs = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [s, s, 0.0], [s, -s, 0.0]];
    let (mut all, mut alone) = (0, 0);
    let together = split(&tape, &ctx, &b, None, &dirs, ink_core::sign::SPLITS, &ls, &mut all);
    let apart: Vec<i8> = dirs.iter().map(|&d| split(&tape, &ctx, &b, None, &[d], ink_core::sign::SPLITS, &ls, &mut alone)[0]).collect();
    assert_eq!(together, apart);
    assert!(together.iter().any(|&w| w != 0), "{together:?}");
    assert!(5 * all < 3 * alone, "{all} instructions at once, {alone} apart");
}

#[test]
fn a_seams_bound_is_kept_whole() {
    let h = 1e6;
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (lower, switch, upper, half, radius) = (g.constant(0.1 * h), g.constant(0.10000001 * h), g.constant(0.90000003 * h), g.constant(0.5 * h), g.constant(0.45 * h));
    let (b, top) = (g.sub(y, lower), g.sub(y, upper));
    let (dx, dz) = (g.sub(x, half), g.sub(z, half));
    let (ax, az) = (g.un(UnOp::Abs, dx), g.un(UnOp::Abs, dz));
    let radial = g.max(ax, az);
    let radial = g.sub(radial, radius);
    let above = g.sub(switch, y);
    let cond = g.max(radial, above);
    let f = g.select(cond, top, b);
    let (tape, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
    let br = first_brick(&tape, &ctx, &Grid::new([0.0; 3], h));
    let k = br.open.iter().position(|o| o.0 == 0).unwrap();
    let (_, u) = mesh_checked(&Arc::new(tape), &ctx, [0.0; 3], [h; 3], h, Limit::GRID, 0.0).unwrap();
    assert!(br.thin[k] >= 0.800000019 * h && u.thinner_than >= 0.800000019 * h, "{} {}", br.thin[k], u.thinner_than);
}

#[test]
fn a_bricks_samples_run_the_field_of_its_own_box() {
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let (four, k, eight) = (g.constant(4.0), g.constant(8.25), g.constant(8.0));
    let mid = g.constant(4.5);
    let f = g.sub(z, mid);
    let d = g.sub(k, x);
    let b = g.mul(d, eight);
    let b = g.add(b, four);
    let f = g.min(f, b);
    let (tape, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
    let (grid, c) = (Grid::new([0.0; 3], 1.0), Cell { i: [0; 3], size: B });
    let mut ch = vec![ink_core::tape::BOTH; tape.len()];
    eval_interval(&tape, &ctx, grid.cell_box(c), Some(&mut ch));
    let own = tape.simplify(&ch);
    assert!(own.len() < tape.len(), "the branch is dropped over the brick");
    let ran = |t: &Tape| {
        let r = Ran::default();
        let b = brick(&Arc::new(t.clone()), &tape, &ctx, &grid, c, None, (&Default::default(), usize::MAX), Some(&r), false).unwrap();
        (b.patches.len(), r.points.load(std::sync::atomic::Ordering::Relaxed))
    };
    assert_eq!(ran(&tape), ran(&own));
}

#[test]
fn a_walls_face_is_one_sheet_in_a_box_reaching_its_middle() {
    let wall = |w: f64| {
        let mut g = Graph::new();
        let z = g.var(Var::Z);
        let a = g.un(UnOp::Abs, z);
        let w = g.constant(w);
        let f = g.sub(a, w);
        cell_0(&g, f).1
    };
    assert!(wall(0.6));
    assert!(!wall(0.3));
}

#[test]
fn split_quads_breaks_roundoff_ties_by_grid_coords_and_keeps_creases() {
    let ctx = Ctx::new(0.0, vec![]);
    let run = |g: &Graph, f: ink_core::graph::NodeId, verts: &[V3], cells: &[[i64; 3]], quads: Vec<[u32; 4]>| {
        let tape = Arc::new(Tape::new(g, f));
        let local = Local::new(&tape, &ctx, [0.0; 3], 8.0);
        split_quads(&local, verts, cells, quads, 1.0, &|| false).unwrap()
    };

    let flat_verts = [[0.1, 0.1, 0.5], [0.9, 0.2, 0.5], [0.9, 0.9, 0.5], [0.2, 0.9, 0.5]];
    let flat_cells = [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]];
    let tilted = |eps: f64| {
        let mut g = Graph::new();
        let (x, z) = (g.var(Var::X), g.var(Var::Z));
        let (half, k) = (g.constant(0.5), g.constant(eps));
        let dz = g.sub(z, half);
        let tilt = g.mul(k, x);
        let f = g.add(dz, tilt);
        (g, f)
    };
    let (gp, fp) = tilted(1e-14);
    let (gn, fn_) = tilted(-1e-14);
    let tp = run(&gp, fp, &flat_verts, &flat_cells, vec![[0, 1, 2, 3]]);
    let tn = run(&gn, fn_, &flat_verts, &flat_cells, vec![[0, 1, 2, 3]]);
    assert_eq!(tp, vec![[0, 1, 2], [0, 2, 3]]);
    assert_eq!(tp, tn);
    let rot = run(&gp, fp, &flat_verts, &flat_cells, vec![[1, 2, 3, 0]]);
    assert_eq!(rot, vec![[1, 2, 0], [2, 3, 0]]);

    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let d = g.sub(x, y);
    let a = g.un(UnOp::Abs, d);
    let f = g.sub(z, a);
    let crease_verts = [[0.0, 1.0, 1.0], [0.0, 0.0, 0.0], [1.0, 0.0, 1.0], [1.0, 1.0, 0.0]];
    let crease_cells = [[0, 0, 0], [0, 1, 0], [1, 0, 0], [1, 1, 0]];
    let tc = run(&g, f, &crease_verts, &crease_cells, vec![[0, 1, 2, 3]]);
    assert_eq!(tc, vec![[0, 1, 3], [1, 2, 3]]);
}

#[test]
fn split_quads_avoids_concave_folds_while_preserving_acute_creases() {
    let ctx = Ctx::new(0.0, vec![]);
    let run = |g: &Graph, f: ink_core::graph::NodeId, verts: &[V3], cells: &[[i64; 3]], quads: Vec<[u32; 4]>| {
        let tape = Arc::new(Tape::new(g, f));
        let local = Local::new(&tape, &ctx, [-3.0; 3], 8.0);
        split_quads(&local, verts, cells, quads, 0.1, &|| false).unwrap()
    };

    // Concave quad on x = 2.01 at the roof's (y = -0.8, z = 0) re-entrant corner:
    // the exterior diagonal 1-3 has smaller |f(mid)| yet inverts triangle (1, 2, 3).
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let [hx, hy, hz] = [2.01, 1.22, 1.01].map(|c| g.constant(c));
    let [ax, ay, az] = [x, y, z].map(|v| g.un(UnOp::Abs, v));
    let [bx, by, bz] = [(ax, hx), (ay, hy), (az, hz)].map(|(a, h)| g.sub(a, h));
    let bxy = g.max(bx, by);
    let bx3 = g.max(bxy, bz);
    let y0 = g.constant(0.8);
    let yp = g.add(y, y0);
    let k = g.constant(3.0_f64.sqrt());
    let kx = g.mul(k, x);
    let nz = g.neg(z);
    let zkx = g.sub(z, kx);
    let wedge = g.max(nz, zkx);
    let cut = g.neg(wedge);
    let notch = g.min(yp, cut);
    let roof = g.max(bx3, notch);
    let concave = [[2.01, -0.8707, -0.04863], [2.00944, -0.77073, -0.00028], [2.00896, -0.80015, 0.00375], [2.01, -0.8707, 0.05137]];
    let cells = [[0, 0, 0], [0, 1, 0], [0, 1, 1], [0, 0, 1]];
    let tris = run(&g, roof, &concave, &cells, vec![[0, 1, 2, 3]]);
    assert_eq!(tris, vec![[0, 1, 2], [0, 2, 3]]);
    for t in &tris {
        let n = ink_core::v3::normal(t.map(|i| concave[i as usize]));
        assert!(n[0] > 0.0, "expected +x normal, got {n:?}");
    }
    // Rotation invariance on the same concave quad.
    let rot = run(&g, roof, &concave, &cells, vec![[1, 2, 3, 0]]);
    assert_eq!(rot, vec![[1, 2, 0], [2, 3, 0]]);

    // Acute 15-degree wedge crease: must keep splitting along the crease diagonal 1-3.
    let a = 15.0_f64.to_radians();
    let (sa, ca) = a.sin_cos();
    let mut wg = Graph::new();
    let [wx, _, wz] = [Var::X, Var::Y, Var::Z].map(|v| wg.var(v));
    let (csa, cca) = (wg.constant(sa), wg.constant(ca));
    let (z_ca, x_sa) = (wg.mul(wz, cca), wg.mul(wx, csa));
    let plane_b = wg.sub(z_ca, x_sa);
    let neg_z = wg.neg(wz);
    let air = wg.max(neg_z, plane_b);
    let wf = wg.neg(air);
    let wedge_verts = [[0.5, 0.2, 0.0], [0.0, 1.0, 0.0], [0.5 * ca, 0.8, 0.5 * sa], [0.0, 0.0, 0.0]];
    let wtris = run(&wg, wf, &wedge_verts, &cells, vec![[0, 1, 2, 3]]);
    assert_eq!(wtris, vec![[0, 1, 3], [1, 2, 3]]);
}

#[test]
fn a_seam_that_does_not_need_thickness_skips_centre_evaluation_when_slopes_differ() {
    let mut g = Graph::new();
    let [x, y] = [Var::X, Var::Y].map(|v| g.var(v));
    let (half, k) = (g.constant(0.5), g.constant(0.25));
    let cond = g.add(x, y);
    let a = g.sub(y, half);
    let kx = g.mul(k, x);
    let b = g.add(a, kx);
    let f = g.select(cond, a, b);
    let (tape, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
    let bx = [I::new(-0.5, 0.5); 3];
    let mut ch = vec![ink_core::tape::BOTH; tape.len()];
    eval_interval(&tape, &ctx, bx, Some(&mut ch));
    let live = tape.live(&ch);
    let grads = ink_core::eval::eval_interval_grad_live(&tape, &ctx, bx, &ch, &live);
    let sheets = tape.sheets_live(&ch, &grads, live);
    assert!(sheets.switches());
    let mut scratch = ink_core::tape::SheetScratch::default();
    let mut pv = ink_core::tape::PointValues::new(&tape, &ctx, [0.0; 3], &ch, sheets.live());
    let held = sheets.sheet_lazy(&mut pv, [0.5; 3], false, [0.0, 1.0, 0.0], &mut scratch);
    assert_eq!(held, Sheet::Unknown);
    assert_eq!(pv.read, 0, "centre should not be evaluated when slopes differ and thickness is not needed");
    let held_thin = sheets.sheet_lazy(&mut pv, [0.5; 3], true, [0.0, 1.0, 0.0], &mut scratch);
    assert!(matches!(held_thin, Sheet::Thin(_)), "{held_thin:?}");
    assert!(pv.read > 0);
}

#[test]
fn lattice_points_stay_within_box_at_ulp_boundary() {
    let lo = [-1.0 + 2.0f64.powi(-53); 3];
    let hi = [2.0f64.powi(-54); 3];
    assert!(lo[0] + (hi[0] - lo[0]) > hi[0], "naive lo + (hi - lo) overshoots hi by 1 ULP");

    let pts: Vec<V3> = lattice_points(lo, hi).collect();
    assert_eq!(pts.len(), 27);
    for &p in &pts {
        for a in 0..3 {
            assert!(lo[a] <= p[a] && p[a] <= hi[a], "lattice point {p:?} escaped [{lo:?}, {hi:?}] on axis {a}");
        }
    }

    // A select switching strictly above `hi` simplifies away over [lo, hi]; every lattice
    // point must stay inside [lo, hi] so the simplified tape agrees with the full tape.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let cut = g.constant(hi[0].next_up());
    let cond = g.sub(x, cut);
    let (neg, pos) = (g.constant(-1.0), g.constant(1.0));
    let f = g.select(cond, neg, pos);
    let (tape, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
    let bx: [I; 3] = std::array::from_fn(|a| I::new(lo[a], hi[a]));
    let mut ch = vec![ink_core::tape::BOTH; tape.len()];
    eval_interval(&tape, &ctx, bx, Some(&mut ch));
    let focused = tape.simplify(&ch);
    assert!(focused.len() < tape.len());
    let (mut v_full, mut v_focused) = (Vec::new(), Vec::new());
    eval_points(&tape, &ctx, &pts, &mut v_full);
    eval_points(&focused, &ctx, &pts, &mut v_focused);
    assert_eq!(v_full, v_focused);
}

#[test]
fn demand_driven_untried_resolution_reports_a_hidden_feature_beside_a_seam() {
    // Jump seam across x = 0.5 with gap 3.4 > 2h (for h = 1.0): settles the brick at cell (0,0,0),
    // leaving later crossed cells (including adjacent (0,3,1) and distant (7,3,7)) untried.
    // A small sphere in uncrossed cell (0,4,1) sits inside (0,3,1)'s covering range.
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (half, c0, c1) = (g.constant(0.5), g.constant(0.1), g.constant(3.5));
    let cond = g.sub(x, half);
    let (a, b) = (g.sub(y, c0), g.sub(y, c1));
    let seam_plane = g.select(cond, a, b);
    let (sx, sy, sz) = (g.constant(0.5), g.constant(4.2), g.constant(1.5));
    let (dx, dy, dz) = (g.sub(x, sx), g.sub(y, sy), g.sub(z, sz));
    let (dx2, dy2, dz2) = (g.un(UnOp::Square, dx), g.un(UnOp::Square, dy), g.un(UnOp::Square, dz));
    let s = g.add(dx2, dy2);
    let s = g.add(s, dz2);
    let r = g.un(UnOp::Sqrt, s);
    let rad = g.constant(0.15);
    let dot = g.sub(r, rad);
    let f = g.min(seam_plane, dot);
    let (tape, ctx) = (Arc::new(Tape::new(&g, f)), Ctx::new(0.0, vec![]));

    // 1. End-to-end: hidden sphere beside an untried failing seam cell is found, while
    //    unqueried untried cells stay in the unresolved report.
    let (m, u) = mesh_checked(&tape, &ctx, [0.0; 3], [8.0; 3], 1.0, Limit { bricks: usize::MAX, search: 1e6 }, 0.0).unwrap();
    assert!(!m.tris.is_empty());
    assert!(u.material > 0, "hidden sphere beside seam must still be found: {u:?}");
    assert!(u.untried > 0, "unqueried untried cells must remain in unresolved report: {u:?}");
    assert!(u.cells >= u.untried && u.thinner_than >= 2.0, "{u:?}");

    // 2. Direct search check: an untried cell in `cells` is never treated as covering before
    //    resolution, is resolved on demand when queried, and unqueried untried cells stay untouched.
    let grid = Grid::new([0.0; 3], 1.0);
    let make_brick = || brick(&tape, &tape, &ctx, &grid, Cell { i: [0; 3], size: B }, None, (&Default::default(), usize::MAX), Some(&Ran::default()), true).unwrap();
    let br = make_brick();
    let k_adj = (3 * B + B * B) as u16; // cell (0, 3, 1), adjacent to sphere cell (0, 4, 1)
    let k_far = (7 + 3 * B + 7 * B * B) as u16; // cell (7, 3, 7), far from sphere
    assert!(br.untried.iter().any(|&(k, _)| k == k_adj), "expected adjacent seam cell (0,3,1) to start untried");
    assert!(br.untried.iter().any(|&(k, _)| k == k_far), "expected distant cell (7,3,7) to start untried");

    let cells: Cells = br.patches.iter().enumerate().map(|(idx, p)| (p.0, (idx as u32, 1u8))).collect();
    assert!(cells.contains_key(&cell_of(br.i0, k_adj)));
    let mut failing: CellSet = br.open.iter().filter(|o| o.1 & CROSSED != 0).map(|o| cell_of(br.i0, o.0)).collect();
    let mut untried_cells: std::collections::HashMap<[i64; 3], (usize, u16), ink_core::hash::MixHash> = br.untried.iter().map(|&(k, _)| (cell_of(br.i0, k), (0usize, k))).collect();
    let mut bricks = vec![br];
    let ran = Ran::default();
    let (found, _, _, _) = search(&mut bricks, &tape, &ctx, &grid, 1e6, finest_length([0.0; 3], [8.0; 3]), &cells, &mut failing, &mut untried_cells, &ran);
    assert!(found.iter().any(|f| f.0 == [0, 4, 1]), "untried cell must not cover hidden hit before resolution: {found:?}");
    assert!(!untried_cells.contains_key(&cell_of(bricks[0].i0, k_adj)), "queried untried cell should be resolved");
    assert!(failing.contains(&cell_of(bricks[0].i0, k_adj)), "resolved seam cell should be marked failing");
    assert!(untried_cells.contains_key(&cell_of(bricks[0].i0, k_far)), "unqueried untried cell should remain untried");
    assert!(bricks[0].untried.iter().any(|&(k, _)| k == k_far));

    // 3. `resolve_untried` produces identical output regardless of `by_brick` key/cell ordering.
    let mut bricks_asc = vec![make_brick(), make_brick()];
    let mut bricks_rev = vec![make_brick(), make_brick()];
    let ks_asc: Vec<u16> = bricks_asc[0].untried.iter().map(|&(k, _)| k).take(6).collect();
    assert!(ks_asc.len() >= 4);
    let mut ks_rev = ks_asc.clone();
    ks_rev.reverse();
    let mut by_asc = std::collections::HashMap::new();
    by_asc.insert(0usize, ks_asc.clone());
    by_asc.insert(1usize, ks_asc);
    let mut by_rev = std::collections::HashMap::new();
    by_rev.insert(1usize, ks_rev.clone());
    by_rev.insert(0usize, ks_rev);
    let failed_asc = resolve_untried(&mut bricks_asc, &by_asc, &ctx, &grid, &Ran::default());
    let failed_rev = resolve_untried(&mut bricks_rev, &by_rev, &ctx, &grid, &Ran::default());
    assert_eq!(failed_asc, failed_rev);
    for bi in 0..2 {
        assert_eq!(bricks_asc[bi].open, bricks_rev[bi].open);
        assert_eq!(bricks_asc[bi].thin, bricks_rev[bi].thin);
        assert_eq!(bricks_asc[bi].untried, bricks_rev[bi].untried);
    }
}

/// A ring 5 high between radii 5 and 10, and (`disk`) a disk in its bore whose radius is `gap` under the bore's
/// (0: flush, reading the bore's own `r - 5`), turned off the axes: std's `extrude-z` of `circle-2d`, as its
/// `rotate-x` then `rotate-y` turn them.
fn inlay(turn: [f64; 2], gap: f64, disk: bool) -> (Arc<Tape>, Ctx) {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (cx, sx, cy, sy) = (turn[0].cos(), turn[0].sin(), turn[1].cos(), turn[1].sin());
    let lin = |g: &mut Graph, (a, ka): (ink_core::graph::NodeId, f64), (b, kb): (ink_core::graph::NodeId, f64)| {
        let (ka, kb) = (g.constant(ka), g.constant(kb));
        let (a, b) = (g.mul(a, ka), g.mul(b, kb));
        g.add(a, b)
    };
    let (x1, z1) = (lin(&mut g, (x, cy), (z, -sy)), lin(&mut g, (x, sy), (z, cy)));
    let (y2, z2) = (lin(&mut g, (y, cx), (z1, sx)), lin(&mut g, (y, -sx), (z1, cx)));
    let (xx, yy) = (g.un(UnOp::Square, x1), g.un(UnOp::Square, y2));
    let rr = g.add(xx, yy);
    let r = g.un(UnOp::Sqrt, rr);
    let half = g.constant(2.5);
    let dz = g.sub(z2, half);
    let az = g.un(UnOp::Abs, dz);
    let height = g.sub(az, half);
    let cylinder = |g: &mut Graph, radius: f64| {
        let k = g.constant(radius);
        let side = g.sub(r, k);
        g.bin(ink_core::graph::BinOp::Emax, side, height)
    };
    let (outer, bore) = (cylinder(&mut g, 10.0), cylinder(&mut g, 5.0));
    let hole = g.neg(bore);
    let ring = g.max(outer, hole);
    let f = match disk {
        true => {
            let d = cylinder(&mut g, 5.0 - gap);
            g.min(ring, d)
        }
        false => ring,
    };
    (Arc::new(Tape::new(&g, f)), Ctx::new(0.0, vec![]))
}

/// Where `inlay` turns a point of the part.
fn turned(turn: [f64; 2], q: V3) -> V3 {
    let (cx, sx, cy, sy) = (turn[0].cos(), turn[0].sin(), turn[1].cos(), turn[1].sin());
    let (y, z) = (cx * q[1] - sx * q[2], sx * q[1] + cx * q[2]);
    [cy * q[0] + sy * z, y, cy * z - sy * q[0]]
}

const TURN: [f64; 2] = [0.4014257279586958, 0.6457718232379019];

/// As `ink mesh` searches the cells its bounds leave open.
const SEARCHED: Limit = Limit { bricks: usize::MAX, search: 4.5e6 };

/// Its faces and its join are square to no axis: a crossed cell is cut where the value they share is the face's
/// (`proof::split`), a cell beside one where a side of a cut holds outright (`sign::holds_by_cuts`).
#[test]
fn a_flush_join_at_an_angle_leaves_no_cell_undecided() {
    let (lo, hi) = ([-12.0; 3], [12.0; 3]);
    for (disk, volume) in [(false, 375.0 * std::f64::consts::PI), (true, 500.0 * std::f64::consts::PI)] {
        let (t, c) = inlay(TURN, 0.0, disk);
        let (m, u) = mesh_checked(&t, &c, lo, hi, 0.25, SEARCHED, 0.0).unwrap();
        let a = super::super::analyze(&m);
        assert!(u.cells == 0, "disk {disk}: {} cells, {} of them undecided, at {:?}", u.cells, u.undecided, u.at);
        assert!(a.boundary_edges == 0 && a.shells.len() == 1 && (a.volume - volume).abs() < 0.02 * volume, "disk {disk}: {} open, volume {}", a.boundary_edges, a.volume);
    }
}

/// A disk 1e-4 under its bore leaves a slit round it, at the same angle: never taken for the flush join.
#[test]
fn a_hairline_gap_at_an_angle_is_not_a_flush_join() {
    let (flush, gapped) = (inlay(TURN, 0.0, true), inlay(TURN, 1e-4, true));
    let (_, u) = mesh_checked(&gapped.0, &gapped.1, [-12.0; 3], [12.0; 3], 0.25, SEARCHED, 0.0).unwrap();
    assert!(u.cells > 100, "{} cells, {} undecided", u.cells, u.undecided);
    let about = |q: V3, half: f64| {
        let p = turned(TURN, q);
        (p.map(|x| x - half), p.map(|x| x + half))
    };
    for k in 0..8 {
        let (s, co) = (k as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
        // Where the join meets the top face, and at its middle.
        let (lo, hi) = about([5.0 * co, 5.0 * s, 5.0], 0.1);
        let one = |(t, c): &(Arc<Tape>, Ctx)| sheet(t, c, lo, hi, &mut 0).0 == Sheet::One;
        assert!(one(&flush) && !one(&gapped), "at {k}/8 of a turn: flush {}, gapped {}", one(&flush), one(&gapped));
        let (lo, hi) = about([5.0 * co, 5.0 * s, 2.5], 0.1);
        let b: [I; 3] = std::array::from_fn(|a| I::new(lo[a], hi[a]));
        let solid = |(t, c): &(Arc<Tape>, Ctx)| ink_core::sign::solid(t, c, b);
        assert!(solid(&flush) && !solid(&gapped), "at {k}/8 of a turn: flush {}, gapped {}", solid(&flush), solid(&gapped));
        assert!(!ink_core::sign::air(&flush.0, &flush.1, b) && !ink_core::sign::air(&gapped.0, &gapped.1, b));
    }
}

/// Cut where the value they share is 0, a plate or a gap a hair thick at an angle has a face in the part under
/// the cut that a line crosses after the cut's own: two sheets, which no direction shows as one.
#[test]
fn a_plate_or_a_gap_a_hair_thick_at_an_angle_is_two_sheets() {
    let ctx = Ctx::new(0.0, vec![]);
    for gap in [false, true] {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let [kx, ky, kz, hair] = [0.5539736496920533, -0.3907311284892738, 0.7351478631379983, 1e-4].map(|v| g.constant(v));
        let (ax, ay, az) = (g.mul(x, kx), g.mul(y, ky), g.mul(z, kz));
        let s = g.add(ax, ay);
        let w = g.add(s, az);
        let past = g.add(w, hair);
        // The plate: -hair < w < 0. The gap: all but it.
        let f = match gap {
            false => {
                let under = g.neg(past);
                g.max(w, under)
            }
            true => {
                let over = g.neg(w);
                g.min(past, over)
            }
        };
        let tape = Tape::new(&g, f);
        assert!(ink_core::sign::levels(&tape).iter().any(|&(i, c)| c == 0.0 && ink_core::sign::axis(&tape, i as usize).is_none()), "the value they share is a level");
        for at in [[0.0; 3], [0.31, -0.17, -0.32395], [3.0, 1.0, -1.72918]] {
            let (lo, hi) = (at.map(|v| v - 0.1), at.map(|v| v + 0.1));
            let held = sheet(&tape, &ctx, lo, hi, &mut 0).0;
            assert!(held != Sheet::One, "gap {gap} at {at:?}: {held:?}");
            let b: [I; 3] = std::array::from_fn(|a| I::new(lo[a], hi[a]));
            assert!(!ink_core::sign::solid(&tape, &ctx, b) && !ink_core::sign::air(&tape, &ctx, b), "gap {gap} at {at:?}");
        }
    }
}

/// What a direction is said to be is read off the field along lines: on boxes at the faces, rims and joins of
/// rings and inlays at many turns, flush or a hair apart, no line along a direction said to be one sheet
/// changes sign twice or the other way, and none along one said to keep its sign changes at all.
#[test]
fn a_direction_said_to_be_one_sheet_changes_sign_once_along_every_line_sampled() {
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut rand = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let unit = |v: V3| {
        let n = ink_core::v3::norm(v);
        v.map(|x| x / n)
    };
    let (mut said, mut one) = (0, 0);
    for case in 0..48 {
        let turn = [rand() * 3.0, rand() * 6.0];
        let (t, c) = inlay(turn, [0.0, 1e-3][case % 2], case % 3 != 0);
        for _ in 0..6 {
            // On the bore or the rim, at a face or between, a little off.
            let (angle, radius, height) = (rand() * std::f64::consts::TAU, [5.0, 5.0, 10.0, 0.0][(rand() * 4.0) as usize], [0.0, 5.0, 5.0, 2.5][(rand() * 4.0) as usize]);
            let off: V3 = std::array::from_fn(|_| 0.06 * (rand() - 0.5));
            let p = turned(turn, [radius * angle.cos() + off[0], radius * angle.sin() + off[1], height + off[2]]);
            let half = 0.04 + 0.08 * rand();
            let (lo, hi) = (p.map(|x| x - half), p.map(|x| x + half));
            // Up the axis, out from it and round it: a line round the bore can cross it twice.
            let [up, out, round] = [[0.0, 0.0, 1.0], [angle.cos(), angle.sin(), 0.0], [-angle.sin(), angle.cos(), 0.0]].map(|v| unit(turned(turn, v)));
            let mix = |a: V3, b: V3, k: f64| -> V3 { unit(std::array::from_fn(|i| a[i] + k * b[i])) };
            let any = unit([rand() - 0.5, rand() - 0.5, rand() - 0.5]);
            let dirs = [
                up,
                out,
                round,
                mix(up, out, 1.0),
                mix(up, out, -1.0),
                mix(out, up, 0.3),
                mix(round, out, 0.02),
                mix(round, out, -0.02),
                mix(round, up, 0.3),
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                any,
            ];
            let ways = ways_along(&t, &c, lo, hi, &dirs);
            for (d, w) in dirs.iter().zip(ways).filter(|x| x.1 != 0) {
                said += 1;
                one += (w != 2) as usize;
                for _ in 0..12 {
                    let q: V3 = std::array::from_fn(|k| lo[k] + rand() * (hi[k] - lo[k]));
                    // The stretch of the line through q along d that the box holds.
                    let (t0, t1) = (0..3).filter(|&k| d[k] != 0.0).fold((f64::NEG_INFINITY, f64::INFINITY), |(a, b), k| {
                        let (x, y) = ((lo[k] - q[k]) / d[k], (hi[k] - q[k]) / d[k]);
                        (a.max(x.min(y)), b.min(x.max(y)))
                    });
                    let pts: Vec<V3> = (0..=800).map(|j| std::array::from_fn(|k| q[k] + (t0 + (t1 - t0) * j as f64 / 800.0) * d[k])).collect();
                    let mut v = Vec::new();
                    eval_points(&t, &c, &pts, &mut v);
                    // A 0 with material on both sides is material, and one with air on both air.
                    let signs: Vec<bool> = v.iter().filter(|x| x.abs() > 1e-9).map(|&x| x < 0.0).collect();
                    let changes: Vec<bool> = signs.windows(2).filter(|s| s[0] != s[1]).map(|s| s[0]).collect();
                    let held = match w {
                        2 => changes.is_empty(),
                        _ => changes.len() <= 1 && changes.iter().all(|&below_first| below_first == (w == 1)),
                    };
                    assert!(held, "case {case}, turned {turn:?}, box {lo:?} {hi:?}, along {d:?} said {w}: from {q:?} the field changes sign {:?}", changes);
                }
            }
        }
    }
    assert!(said > 200 && one > 50, "{said} directions said, {one} of them one sheet");
}

/// A face at an angle is where a value is read as the face's, and a value is proven as a real number
/// (docs/IR.md, Value rules): ((2^53 + x) - 2^53) - 0.5 x + y is 0.5 x + y, rising along x, while as computed
/// 2^53 + x rounds to an even whole number, so it reads 0.25, -0.25, 1.25 at x = 1.5, 2.5, 3.5 on y = -1.
/// No cut is made where the value's rounding may turn the order two of a mesh's samples are read in along a
/// direction: there the points read to a side of the face are not the points on it. The same face read
/// without the 2^53 is cut. The cell's place is no part of it: far off along z, which the field does not
/// read, the samples are the same and so is the answer.
#[test]
fn a_face_whose_value_rounds_across_a_cell_is_no_cut() {
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, hi) = ([1.5, -2.25, 1.0], [3.5, -0.25, 3.0]);
    let field = |big: Option<f64>| {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let [half, two] = [0.5, 2.0].map(|v| g.constant(v));
        let hx = g.mul(half, x);
        let slope = match big {
            Some(m) => {
                let m = g.constant(m);
                let up = g.add(m, x);
                let back = g.sub(up, m);
                g.sub(back, hx)
            }
            None => hx,
        };
        let s = g.add(slope, y);
        let xy = g.add(x, y);
        let r = g.sub(xy, two);
        let ns = g.neg(s);
        let under = g.min(ns, r);
        let f = g.max(s, under);
        Tape::new(&g, f)
    };
    let (rounded, plain) = (field(Some(9007199254740992.0)), field(None));
    for t in [&rounded, &plain] {
        assert!(ink_core::sign::levels(t).iter().any(|&(i, c)| c == 0.0 && ink_core::sign::axis(t, i as usize).is_none()), "the face's value is a level");
    }
    let dirs = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    // The field reads no z: wherever the cell is along it, the value rounds across the cell all the same.
    for far in [0.0, 17179869184.0, -17179869184.0] {
        let (lo, hi) = ([lo[0], lo[1], lo[2] + far], [hi[0], hi[1], hi[2] + far]);
        let along = |t: &Tape| {
            let pts: Vec<V3> = [1.5, 2.5, 3.5].iter().map(|&x| [x, -1.0, 2.0 + far]).collect();
            let mut v = Vec::new();
            eval_points(t, &ctx, &pts, &mut v);
            v
        };
        assert_eq!(along(&rounded), [0.25, -0.25, 1.25], "two changes of sign as computed");
        assert_eq!(along(&plain), [-0.25, 0.25, 0.75]);
        assert_eq!(ways_along(&plain, &ctx, lo, hi, &dirs), [1, 1], "z {far}");
        assert_eq!(sheet(&plain, &ctx, lo, hi, &mut 0).0, Sheet::One, "z {far}");
        assert_eq!(ways_along(&rounded, &ctx, lo, hi, &dirs), [0, 0], "z {far}");
        assert_eq!(sheet(&rounded, &ctx, lo, hi, &mut 0).0, Sheet::Unknown, "z {far}");
        // Scaling the direction down to 2^-600 must not underflow norm(d) and bypass the gate.
        let tiny_x = [[2f64.powi(-600), 0.0, 0.0]];
        assert_eq!(ways_along(&rounded, &ctx, lo, hi, &tiny_x), [0], "scaled d at z {far}");
        assert_eq!(ways_along(&plain, &ctx, lo, hi, &tiny_x), [1], "scaled plain d at z {far}");
    }
    // Explicit step = 3 with far grid origin (2^54, 2^52, 0): nominal step is 3, while
    // sample coordinate rounding collapses spacing so the oblique cut must be refused.
    let origin = [2f64.powi(54), 2f64.powi(52), 0.0];
    assert_eq!(ways_along_with_origin(&plain, &ctx, lo, hi, 3.0, Some(origin), &dirs), [0, 0], "far origin collapses spacing");

    // Direction d = [2, 2^-1074, 0] with cut value s = x + sqrt(|y|) on [-1, 1]^3:
    // non-outward normalization drops 2^-1074 to 0 and sees slope 1, while along d the
    // slope becomes negative as y -> 0-. Outward interval scaling keeps the 2^-1074
    // component non-zero and refuses the cut.
    let mut sg = Graph::new();
    let (x, y) = (sg.var(Var::X), sg.var(Var::Y));
    let ay = sg.un(UnOp::Abs, y);
    let sy = sg.un(UnOp::Sqrt, ay);
    let cut_s = sg.add(x, sy);
    let ncut = sg.neg(cut_s);
    let two = sg.constant(2.0);
    let xy = sg.add(x, y);
    let r = sg.sub(xy, two);
    let under = sg.min(ncut, r);
    let sf = sg.max(cut_s, under);
    let st = Tape::new(&sg, sf);
    let sub_d = [[2.0, f64::from_bits(1), 0.0]];
    assert_eq!(ways_along_with_origin(&st, &ctx, [-1.0; 3], [1.0; 3], 1.0, None, &sub_d), [0]);
}
