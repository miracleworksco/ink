mod proofs;
mod sampling;

use super::{Limit, mesh_checked};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_points};
use ink_core::graph::{Graph, UnOp, Var};
use ink_core::tape::Tape;
use std::sync::Arc;

/// A capped cylinder of radius 30 and half-length 20 along z, its frame turned `turn` (radians about x, then y).
pub(super) fn barrel(turn: [f64; 2]) -> (Arc<Tape>, Ctx) {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (cx, sx, cy, sy) = (turn[0].cos(), turn[0].sin(), turn[1].cos(), turn[1].sin());
    let lin = |g: &mut Graph, terms: [(ink_core::graph::NodeId, f64); 3]| {
        let parts = terms.map(|(n, k)| {
            let k = g.constant(k);
            g.mul(n, k)
        });
        let s = g.add(parts[0], parts[1]);
        g.add(s, parts[2])
    };
    // Turned back: p' = Rx(-turn0) Ry(-turn1) p.
    let x1 = lin(&mut g, [(x, cy), (y, 0.0), (z, -sy)]);
    let z1 = lin(&mut g, [(x, sy), (y, 0.0), (z, cy)]);
    let y2 = lin(&mut g, [(x1, 0.0), (y, cx), (z1, sx)]);
    let z2 = lin(&mut g, [(x1, 0.0), (y, -sx), (z1, cx)]);
    let (xx, yy) = (g.un(UnOp::Square, x1), g.un(UnOp::Square, y2));
    let rr = g.add(xx, yy);
    let r = g.un(UnOp::Sqrt, rr);
    let (thirty, twenty) = (g.constant(30.0), g.constant(20.0));
    let side = g.sub(r, thirty);
    let az = g.un(UnOp::Abs, z2);
    let caps = g.sub(az, twenty);
    let f = g.max(side, caps);
    (Arc::new(Tape::new(&g, f)), Ctx::new(0.0, vec![]))
}

/// The most |field| over picked triangles, sampled at 28 points each (barycentric steps of 1/6): a sliver strays
/// most along its long sides' middles, which corners and midpoints alone miss.
fn strays(t: &Tape, c: &Ctx, m: &super::Mesh, pick: impl Fn(&[V3; 3]) -> bool) -> f64 {
    let pts: Vec<V3> = m
        .tris
        .iter()
        .map(|t| t.map(|i| m.verts[i as usize]))
        .filter(|p| pick(p))
        .flat_map(|[a, b, q]| {
            (0..=6).flat_map(move |i| (0..=6 - i).map(move |j| -> V3 { std::array::from_fn(|k| (i as f64 * a[k] + j as f64 * b[k] + (6 - i - j) as f64 * q[k]) / 6.0) }))
        })
        .collect();
    let mut v = Vec::new();
    eval_points(t, c, &pts, &mut v);
    v.iter().fold(0.0f64, |m, x| m.max(x.abs()))
}

/// The side of a barrel: square to the grid, held by slabs grown past their blocks along the axis (`flat::reach`)
/// and read in boxes a few cells across (`flat::finer`), much of it is drawn whole; turned, its straight way runs
/// across the grid, and it is drawn whole read along that line (`flat::slab::turned`). Either way it stays closed
/// and within its stated bound, sampled across every triangle.
#[test]
fn a_barrels_side_leaving_its_blocks_along_their_axis_is_drawn_whole() {
    for (turn, most) in [([0.0, 0.0], 0.65), ([23f64.to_radians(), 37f64.to_radians()], 0.75)] {
        let (t, c) = barrel(turn);
        let (lo, hi) = ([-37.0; 3], [37.0; 3]);
        let within = 0.5 / 30.0;
        let (uniform, _) = mesh_checked(&t, &c, lo, hi, 0.5, Limit::GRID, 0.0).unwrap();
        let (m, u) = super::mesh_whole(&t, &c, lo, hi, 0.5, Limit::GRID, within, Some(&|_| true)).unwrap();
        let a = super::analyze(&m);
        assert!(a.boundary_edges == 0 && a.nonmanifold_edges == 0 && a.shells.len() == 1, "turned {turn:?}: {} open, {} pinched", a.boundary_edges, a.nonmanifold_edges);
        assert!((a.volume - super::analyze(&uniform).volume).abs() < 1e-3 * a.volume, "turned {turn:?}: volume {}", a.volume);
        assert!(u.whole > 0 && u.whole_within > 0.0 && u.whole_within <= 0.5 * within, "turned {turn:?}: {} regions, within {}", u.whole, u.whole_within);
        // The side away from its caps: in the barrel's own frame, |z'| under 19.
        let (cx, sx, cy, sy) = (turn[0].cos(), turn[0].sin(), turn[1].cos(), turn[1].sin());
        let along = |p: V3| {
            let z1 = sy * p[0] + cy * p[2];
            -sx * p[1] + cx * z1
        };
        let side = |p: &[V3; 3]| p.iter().all(|q| along(*q).abs() < 19.0);
        let (n, n0) =
            (m.tris.iter().filter(|t| side(&t.map(|i| m.verts[i as usize]))).count(), uniform.tris.iter().filter(|t| side(&t.map(|i| uniform.verts[i as usize]))).count());
        assert!((n as f64) <= most * n0 as f64, "turned {turn:?}: {n} triangles on the side, uniform {n0}");
        let (s, s0) = (strays(&t, &c, &m, side), strays(&t, &c, &uniform, side));
        assert!(s <= s0.max(u.whole_within) + 1e-9, "turned {turn:?}: the side strays {s}, stated {}, uniform {s0}", u.whole_within);
    }
}

/// A cube turned 40° about y: its four turned faces leave nearly every block through its faces along the axis, so
/// they are drawn whole only by slabs grown past their blocks (`flat::reach`) and joined along it (`flat::regions`).
#[test]
fn a_turned_cubes_faces_are_drawn_whole_across_their_blocks() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (co, si) = (40f64.to_radians().cos(), 40f64.to_radians().sin());
    let (kc, ks) = (g.constant(co), g.constant(si));
    let (xc, zs, xs, zc) = (g.mul(x, kc), g.mul(z, ks), g.mul(x, ks), g.mul(z, kc));
    let (x1, z1) = (g.add(xc, zs), g.sub(zc, xs));
    let [ax, ay, az] = [x1, y, z1].map(|v| g.un(UnOp::Abs, v));
    let m = g.max(ax, ay);
    let m = g.max(m, az);
    let twenty = g.constant(20.0);
    let f = g.sub(m, twenty);
    let (t, c) = (Arc::new(Tape::new(&g, f)), Ctx::new(0.0, vec![]));
    let (lo, hi) = ([-29.0, -21.0, -29.0], [29.0, 21.0, 29.0]);
    let within = 0.5 / 8.0;
    let (uniform, _) = mesh_checked(&t, &c, lo, hi, 0.5, Limit::GRID, 0.0).unwrap();
    let (m, u) = super::mesh_whole(&t, &c, lo, hi, 0.5, Limit::GRID, within, Some(&|_| true)).unwrap();
    let (a, a0) = (super::analyze(&m), super::analyze(&uniform));
    assert!(a.boundary_edges == 0 && a.nonmanifold_edges == 0 && a.shells.len() == 1, "{} open, {} pinched", a.boundary_edges, a.nonmanifold_edges);
    assert!((a.volume - 64000.0).abs() < 1e-3 * 64000.0 && (a.volume - a0.volume).abs() < 1e-3 * a.volume, "volume {}, uniform {}", a.volume, a0.volume);
    assert!(u.whole > 0 && u.whole_within <= 0.5 * within, "{} regions, within {}", u.whole, u.whole_within);
    // The turned faces, 8 away from their edges (the blocks along an edge hold two faces).
    let turned = |p: &[V3; 3]| {
        p.iter().all(|q| {
            let (x1, z1) = ((co * q[0] + si * q[2]).abs(), (co * q[2] - si * q[0]).abs());
            q[1].abs() < 12.0 && x1.min(z1) < 12.0 && x1.max(z1) > 19.9
        })
    };
    let count = |m: &super::Mesh| m.tris.iter().filter(|t| turned(&t.map(|i| m.verts[i as usize]))).count();
    let (n, n0) = (count(&m), count(&uniform));
    assert!(n * 20 < n0, "{n} triangles on the turned faces, uniform {n0}");
    let (st, s0) = (strays(&t, &c, &m, turned), strays(&t, &c, &uniform, turned));
    assert!(st <= s0.max(u.whole_within) + 1e-9, "the turned faces stray {st}, stated {}, uniform {s0}", u.whole_within);
}

#[test]
fn two_arcs_between_the_same_patches_keep_the_saddle_open() {
    // Smooth connected solid xy + z² + (x² + y²)²/4 < 0.1. Only two
    // opposite corners of the central z=0 face are inside, as is its
    // centre. Both adjacent cells join both arcs into a single loop,
    // with z=0 on a brick boundary.
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let [xx, yy, zz] = [x, y, z].map(|v| g.mul(v, v));
    let r2 = g.add(xx, yy);
    let r4 = g.mul(r2, r2);
    let quarter = g.constant(0.25);
    let cap = g.mul(quarter, r4);
    let xy = g.mul(x, y);
    let saddle = g.add(xy, zz);
    let field = g.add(saddle, cap);
    let level = g.constant(0.1);
    let f = g.sub(field, level);
    let tape = Arc::new(Tape::new(&g, f));
    let m = super::mesh(&tape, &Ctx::new(0.0, vec![]), [-2.5, -2.5, -7.0], [2.5, 2.5, 7.0], 1.0);
    let a = super::analyze(&m);
    assert_eq!((a.boundary_edges, a.nonmanifold_edges, a.shells.len()), (0, 0, 1));
    assert!(a.volume > 0.0);
    assert!(super::crossing(&m.verts, &m.tris, 1.0).is_empty());
}

#[test]
fn a_shared_corner_does_not_excuse_a_crossing_on_the_opposite_edge() {
    let verts = [[0.0; 3], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.5, 0.5, -1.0], [0.5, 0.5, 1.0]];
    let tris = [[0, 1, 2], [3, 0, 4]];
    assert_eq!(super::crossing(&verts, &tris, 1.0), [0, 1]);
}
