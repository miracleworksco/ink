use super::follow::{EVERYWHERE, MOST};
use super::near::{GENTLE, Near, Region};
use super::walk::{beyond, box_of, clear_past, plane_at, region_at, segment_in_material, touched};
use super::*;
use crate::cells::K;
use crate::eval::eval_points;
use crate::occupancy::region_faces_from_tangent;
use ink_core::v3;
use std::collections::HashMap;

mod followed;
mod scaling;

#[test]
fn clear_past_bounds_the_field_at_its_centre_not_its_rounded_value() {
    // f = ((2^52 + (u - k)) - 2^52) - h: floats round u's offset, so f's value and its
    // slopes disagree; clear_past must bound f(c) by the real-number interval.
    use ink_core::graph::{Graph, Var};
    let ctx = Ctx::new(0.0, Vec::new());
    let unit = [interval::I::new(0.0, 1.0); 3];
    let (p, tol) = ([0.6, 0.8, 0.0, 0.7], 1.0 / 512.0);
    let q = beyond(&unit, p, tol).expect("a part past the plane");
    for rounded in [true, false] {
        let mut g = Graph::new();
        let [x, y] = [Var::X, Var::Y].map(|v| g.var(v));
        let (a, b) = (g.constant(0.6), g.constant(0.8));
        let (ax, by) = (g.mul(a, x), g.mul(b, y));
        let u = g.add(ax, by);
        let f = if rounded {
            let (m, k, h) = (g.constant(2f64.powi(52)), g.constant(0.234375), g.constant(0.515625));
            let v = g.sub(u, k);
            let s = g.add(m, v);
            let s = g.sub(s, m);
            g.sub(s, h)
        } else {
            let k = g.constant(0.7);
            g.sub(u, k)
        };
        let tape = Tape::new(&g, f);
        let mut at = Vec::new();
        eval_points(&tape, &ctx, &[[0.0, 0.8875, 0.5]], &mut at);
        assert_eq!(at[0] < 0.0, rounded, "{at:?}");
        assert_eq!(clear_past(&tape, &ctx, &q, p, tol), !rounded, "rounded {rounded}");
    }
}

#[test]
fn a_box_grazed_on_its_edge_is_settled_only_where_its_material_cannot_lie_apart() {
    use ink_core::graph::{Graph, UnOp, Var};
    let ctx = Ctx::new(0.0, Vec::new());
    let unit = [interval::I::new(0.0, 1.0); 3];
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let (a, b) = (g.constant(2f64.powi(-32)), g.constant(2f64.powi(-33)));
    let (l, r) = (g.sub(x, a), g.sub(b, x));
    let slab = g.max(l, r);
    let k = g.constant(0.3);
    let s = g.add(x, k);
    let s = g.un(UnOp::Square, s);
    let s = g.un(UnOp::Sqrt, s);
    let face = g.sub(s, k);
    for (f, settled) in [(slab, false), (face, true)] {
        let tape = Tape::new(&g, f);
        let r = eval_interval(&tape, &ctx, unit, None);
        assert!(r.lo < 0.0 && r.lo >= -1e-9 * (r.hi - r.lo), "{r:?}");
        assert_eq!(touched(&tape, &tape, None, &EVERYWHERE, &ctx, &unit, r), settled, "settled {settled}");
    }
    let tape = Tape::new(&g, face);
    assert!(touched(&tape, &tape, None, &EVERYWHERE, &ctx, &unit, interval::I::new(-1e-12, 1.0)));
    assert!(!touched(&tape, &tape, None, &EVERYWHERE, &ctx, &unit, interval::I::new(-1.0, f64::INFINITY)));
}

#[test]
fn a_box_is_not_settled_by_a_slope_that_stops_at_its_face() {
    use ink_core::graph::{Graph, Var};
    let ctx = Ctx::new(0.0, Vec::new());
    let unit = [interval::I::new(0.0, 1.0); 3];
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let (a, b, one, zero) = (g.constant(2f64.powi(-32)), g.constant(2f64.powi(-33)), g.constant(1.0), g.constant(0.0));
    let (l, r) = (g.sub(x, a), g.sub(b, x));
    let slab = g.max(l, r);
    let leap = g.select(x, one, l);
    let held = g.max(zero, slab);
    for (f, settled) in [(leap, false), (held, false), (l, true)] {
        let tape = Tape::new(&g, f);
        let r = eval_interval(&tape, &ctx, unit, None);
        assert!(r.lo <= 0.0 && r.lo >= -1e-9 * (r.hi - r.lo), "{r:?}");
        assert_eq!(touched(&tape, &tape, None, &EVERYWHERE, &ctx, &unit, r), settled, "settled {settled}");
    }
    let full = std::sync::Arc::new(Tape::new(&g, leap));
    let cell_box = [interval::I::new(0.0, 4.0); 3];
    let mut ch = vec![ink_core::tape::BOTH; full.len()];
    eval_interval(&full, &ctx, cell_box, Some(&mut ch));
    let local = std::sync::Arc::new(full.simplify(&ch));
    let r = eval_interval(&local, &ctx, unit, None);
    assert!(touched(&local, &local, None, &EVERYWHERE, &ctx, &unit, r));
    assert!(!touched(&local, &full, None, &cell_box, &ctx, &unit, r));
    let none = |_: [i64; 3]| 0u64;
    let lat = Lattice { o: [0.0; 3], s: 1.0, cell: &none, shape: &full, local: None, planes: Planes::new() };
    let missed = missed_in_cell(&local, &ctx, [0, 0, 0], [2.0, 2.0, 2.0], cell_box, 4.0, &lat, false);
    assert!(!missed.found.is_empty(), "cell-simplified tape must not drop the detached slab at x = 0");

    let grid = crate::octree::Grid::new([0.3; 3], 0.3);
    let cell5 = grid.cell_box(crate::octree::Cell { i: [5, 5, 5], size: 1 });
    let ctr5 = crate::occupancy::center(&grid, [5, 5, 5]);
    let lat5_o = crate::occupancy::center(&grid, [0; 3]).map(|v| v - 0.5 * 0.3);
    let lat5_s = 0.3 / 4.0;
    assert!(ctr5[0] - 0.5 * 0.3 < cell5[0].lo && lat5_o[0] + 20.0 * lat5_s < cell5[0].lo);
    let mut g2 = Graph::new();
    let x2 = g2.var(Var::X);
    let (x0, eps, one2) = (g2.constant(1.8), g2.constant(2f64.powi(-53)), g2.constant(1.0));
    let t = g2.sub(x2, x0);
    let shifted = g2.add(t, eps);
    let air_leap = g2.select(t, one2, shifted);
    let full2 = std::sync::Arc::new(Tape::new(&g2, air_leap));
    let mut ch2 = vec![ink_core::tape::BOTH; full2.len()];
    eval_interval(&full2, &ctx, cell5, Some(&mut ch2));
    let local2 = std::sync::Arc::new(full2.simplify(&ch2));
    let bx20: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(lat5_o[a] + 20.0 * lat5_s, lat5_o[a] + 21.0 * lat5_s));
    assert!(eval_interval(&local2, &ctx, bx20, None).lo < 0.0, "local tape invents material in 1-ULP overshoot");
    let lat5 = Lattice { o: lat5_o, s: lat5_s, cell: &none, shape: &full2, local: None, planes: Planes::new() };
    let nb5 = Near::of(&lat5, [5, 5, 5], cell5, &local2, false, false, [0; 3], true);
    assert_eq!(nb5.whole(&lat5, &local2, &ctx, [20, 20, 20]), Some(false));
    assert!(missed_in_cell(&local2, &ctx, [5, 5, 5], ctr5, cell5, 0.3, &lat5, false).found.is_empty());

    let far_grid = crate::octree::Grid::new([29_999_991.3, 0.0, 0.0], 0.3);
    let far_cell = far_grid.cell_box(crate::octree::Cell { i: [3, 0, 0], size: 1 });
    let far_ctr = crate::occupancy::center(&far_grid, [3, 0, 0]);
    let far_o = crate::occupancy::center(&far_grid, [0; 3]).map(|v| v - 0.5 * 0.3);
    let far_s = 0.3 / 4.0;
    assert!((far_o[0] + 12.0 * far_s - far_cell[0].lo).abs() > 1e-9 * far_s);
    let mut g3 = Graph::new();
    let x3 = g3.var(Var::X);
    let cut3 = g3.constant(far_cell[0].lo + 0.01);
    let slab3 = g3.sub(x3, cut3);
    let full3 = std::sync::Arc::new(Tape::new(&g3, slab3));
    let lat3 = Lattice { o: far_o, s: far_s, cell: &none, shape: &full3, local: None, planes: Planes::new() };
    assert!(!missed_in_cell(&full3, &ctx, [3, 0, 0], far_ctr, far_cell, 0.3, &lat3, false).found.is_empty());

    let tiny_grid = crate::octree::Grid::new([29_999_991.3; 3], 1e-7);
    let tiny_cell = tiny_grid.cell_box(crate::octree::Cell { i: [0, 0, 0], size: 1 });
    let tiny_ctr = crate::occupancy::center(&tiny_grid, [0, 0, 0]);
    let tiny_o = tiny_ctr.map(|v| v - 0.5 * 1e-7);
    let tiny_s = 1e-7 / 4.0;
    let ulp_x = |n: usize| (0..n).fold(tiny_cell[0].lo, |v, _| v.next_up());
    let (xa, xb) = (ulp_x(4), ulp_x(5));
    assert!(xb == xa.next_up() && ((xa + xb) * 0.5 == xa || (xa + xb) * 0.5 == xb));
    let mut g4 = Graph::new();
    let x4 = g4.var(Var::X);
    let (ca, cb, scale, one4) = (g4.constant(xa), g4.constant(xb), g4.constant(8.0 / ((xb - xa) * (xb - xa))), g4.constant(1.0));
    let (dx1, dx2) = (g4.sub(x4, ca), g4.sub(x4, cb));
    let prod = g4.mul(dx1, dx2);
    let scaled = g4.mul(scale, prod);
    let dip = g4.add(one4, scaled);
    let full4 = std::sync::Arc::new(Tape::new(&g4, dip));
    let lat4 = Lattice { o: tiny_o, s: tiny_s, cell: &none, shape: &full4, local: None, planes: Planes::new() };
    assert!(!missed_in_cell(&full4, &ctx, [0, 0, 0], tiny_ctr, tiny_cell, 1e-7, &lat4, false).found.is_empty());

    let probe_grid = crate::octree::Grid::new([29_999_991.3, 0.0, 0.0], 0.003);
    let probe_cell = probe_grid.cell_box(crate::octree::Cell { i: [0, 0, 0], size: 1 });
    let probe_o = crate::occupancy::center(&probe_grid, [0, 0, 0]).map(|v| v - 0.5 * 0.003);
    let probe_s = 0.003 / 4.0;
    let lat_p = Lattice { o: probe_o, s: probe_s, cell: &none, shape: &full4, local: None, planes: Planes::new() };
    let nb_p = Near::of(&lat_p, [0, 0, 0], probe_cell, &full4, false, false, [0; 3], true);
    let up = [2, 1, 1];
    let sb = nb_p.sample_box(&lat_p, up);
    let p = (sb[0].lo + 1e-6 * probe_s).max(sb[0].lo.next_up()).min(sb[0].hi);
    assert!(p > sb[0].lo && p <= sb[0].hi);
    let mut probe_b = sb;
    probe_b[0] = interval::I::new(p, p);
    assert_eq!(box_of(&lat_p, &nb_p, &probe_b), Ok(up));

    let u28 = 2f64.powi(-28);
    let h5 = 5.0 * u28;
    let g5_grid = crate::octree::Grid::new([29_999_991.3, 0.0, 0.0], h5);
    let cell5u = g5_grid.cell_box(crate::octree::Cell { i: [1, 0, 0], size: 1 });
    let ctr5u = crate::occupancy::center(&g5_grid, [1, 0, 0]);
    let lat5u_o = crate::occupancy::center(&g5_grid, [0; 3]).map(|v| v - 0.5 * h5);
    let lat5u_s = h5 / 4.0;
    let x_plane = (ctr5u[0] + 0.5 * h5 * 0.25).clamp(cell5u[0].lo, cell5u[0].hi);
    let mut g5 = Graph::new();
    let [gx, gy, gz] = [Var::X, Var::Y, Var::Z].map(|v| g5.var(v));
    let (cx, cy, cz, hw) = (g5.constant(x_plane), g5.constant(ctr5u[1]), g5.constant(ctr5u[2]), g5.constant(0.25 * u28));
    let (sx, sy, sz) = (g5.sub(gx, cx), g5.sub(gy, cy), g5.sub(gz, cz));
    let dx = g5.un(ink_core::graph::UnOp::Abs, sx);
    let dy = g5.un(ink_core::graph::UnOp::Abs, sy);
    let dz = g5.un(ink_core::graph::UnOp::Abs, sz);
    let dxy = g5.max(dx, dy);
    let dxyz = g5.max(dxy, dz);
    let box5 = g5.sub(dxyz, hw);
    let full5 = std::sync::Arc::new(Tape::new(&g5, box5));
    let lat5u = Lattice { o: lat5u_o, s: lat5u_s, cell: &none, shape: &full5, local: None, planes: Planes::new() };
    assert!(!missed_in_cell(&full5, &ctx, [1, 0, 0], ctr5u, cell5u, h5, &lat5u, false).found.is_empty());
}

#[test]
fn the_part_past_a_plane_keeps_every_point_rounding_would_lose() {
    use ink_core::graph::{Graph, Var};
    let ctx = Ctx::new(0.0, Vec::new());
    let big = 2f64.powi(52) + 26.0;
    let u = (7.0f64 / 32.0).sqrt();
    let b = [interval::I::new(0.0, 1.0), interval::I::point(big), interval::I::new(0.0, 1.0)];
    let (p, tol) = ([0.625, u, 0.625, 8425463406411645.0 / 4.0], 1.0 / 512.0);
    let x0: V3 = [0.36, big, 1.0];
    let q = beyond(&b, p, tol).expect("a part past the plane");
    assert!((0..3).all(|a| q[a].contains(x0[a])), "{q:?}");
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (k, c, yy, h, m) = (g.constant(0.625), g.constant(u), g.constant(big), g.constant(0.5625), g.constant(-1.0));
    let (kx, kz) = (g.mul(k, x), g.mul(k, z));
    let dy = g.sub(y, yy);
    let cy = g.mul(c, dy);
    let s = g.add(kx, cy);
    let s = g.add(s, kz);
    let face = g.sub(s, h);
    let cut = g.constant(0.375);
    let at = g.sub(x, cut);
    let field = g.select(at, m, face);
    let tape = Tape::new(&g, field);
    let mut v = Vec::new();
    eval_points(&tape, &ctx, &[x0], &mut v);
    assert!(v[0] <= 0.0, "{v:?}");
    assert!(!clear_past(&tape, &ctx, &q, p, tol));
    let near = [b[0], interval::I::point(0.0), b[2]];
    let p = [p[0], p[1], p[2], p[3] - u * big];
    let q = beyond(&near, p, tol).expect("a part past the plane");
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (k, c, h) = (g.constant(0.625), g.constant(u), g.constant(0.5625));
    let (kx, cy, kz) = (g.mul(k, x), g.mul(c, y), g.mul(k, z));
    let s = g.add(kx, cy);
    let s = g.add(s, kz);
    let face = g.sub(s, h);
    let tape = Tape::new(&g, face);
    assert!(eval_interval(&tape, &ctx, q, None).lo <= 0.0 && clear_past(&tape, &ctx, &q, p, tol), "{q:?}");
    let inf = [interval::I::new(0.0, f64::INFINITY), interval::I::new(0.0, 1.0), interval::I::new(0.0, 1.0)];
    assert_eq!(beyond(&inf, [1.0, 0.0, 0.0, 1.0], 0.0), Some(inf));
}

#[test]
fn a_turned_plane_places_its_whole_box_and_nothing_beside_it() {
    let c = (22.5f64).to_radians();
    let k = 1.0 / 3f64.sqrt();
    let region = |n: V3| Region { planes: vec![[n[0], n[1], n[2], 2.0]], any: false, tangent: None, trusted: true, band: GENTLE, whole: true };
    let cases: [(V3, &[(V3, bool)]); 2] = [
        (
            [c.cos(), c.sin(), 0.0],
            &[
                ([-0.49, 0.49, 0.0], true),
                ([0.499, -0.499, 0.499], true),
                ([-1.5 * c.cos(), -1.5 * c.sin(), 0.3], true),
                ([0.0, 0.9, 0.0], false),
                ([0.0, 0.0, 0.6], false),
                ([2.5 * c.cos(), 2.5 * c.sin(), 0.0], false),
            ],
        ),
        (
            [k, k, k],
            &[
                ([-0.499, -0.499, 0.499], true),
                ([0.499, -0.499, -0.499], true),
                ([-2.0 * k, -2.0 * k, -2.0 * k], true),
                ([0.6, -0.6, 0.0], false),
                ([3.0 * k, 3.0 * k, 3.0 * k], false),
            ],
        ),
    ];
    for (n, xs) in cases {
        for &(x, placed) in xs {
            assert_eq!(region(n).places([0.0; 3], x, 1.0), placed, "normal {n:?}, point {x:?}");
        }
    }
    let across = |n: V3, v: V3| v3::sub(v, v3::scale(n, v3::dot(v, n))).iter().all(|a| a.abs() <= 0.5);
    assert!(!across([c.cos(), c.sin(), 0.0], [-0.49, 0.49, 0.0]) && !across([k, k, k], [-0.499, -0.499, 0.499]));
}

#[test]
fn a_line_across_a_flush_seam_is_in_material_and_one_across_a_slit_is_not() {
    use ink_core::graph::{Graph, UnOp, Var};
    let s = 0.0625;
    for (param, at) in [(true, 40.0), (false, 0.0)] {
        for gap in [0.0, 0.01 * s] {
            let mut g = Graph::new();
            let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
            let l = if param { g.var(Var::Param(0)) } else { g.constant(at) };
            let slab = |g: &mut Graph, lo: f64, hi: f64| {
                let (lo, hi) = (g.constant(lo), g.constant(hi));
                let (lo, hi) = (g.add(l, lo), g.add(l, hi));
                let (a, b) = (g.sub(x, hi), g.sub(lo, x));
                let one = g.constant(1.0);
                let (ay, az) = (g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
                let (cy, cz) = (g.sub(ay, one), g.sub(az, one));
                let m = g.max(a, b);
                let m = g.max(m, cy);
                g.max(m, cz)
            };
            let (left, right) = (slab(&mut g, -1.0, 0.0), slab(&mut g, gap, 1.0));
            let part = g.min(left, right);
            let tape = Tape::new(&g, part);
            let ctx = Ctx::new(0.0, if param { vec![at] } else { Vec::new() });
            let (a, b) = ([at - 0.43 * s, 0.17 * s, 0.0], [at + 0.61 * s, -0.29 * s, 0.13 * s]);
            assert_eq!(segment_in_material(&tape, &ctx, a, b, 1e-9 * s), gap == 0.0, "param {param}, gap {gap}");
            let k = g.constant(1e-12);
            let scaled = g.mul(k, part);
            let tape = Tape::new(&g, scaled);
            assert_eq!(segment_in_material(&tape, &ctx, a, b, 1e-9 * s), gap == 0.0, "scaled: param {param}, gap {gap}");
        }
    }
}

#[test]
fn a_scaled_field_cannot_hide_a_solid_layer_at_a_cut() {
    use ink_core::graph::{Graph, Var};
    let ctx = Ctx::new(0.0, vec![]);
    let b = [interval::I::new(-1.0, 1.0); 3];
    for scale in [1.0, 1e-16] {
        let mut g = Graph::new();
        let z = g.var(Var::Z);
        let k = g.constant(scale);
        let u = g.mul(k, z);
        let h = g.constant(0.25 * scale);
        let top = g.sub(u, h);
        let bottom = g.neg(u);
        let f = g.max(top, bottom);
        let t = Tape::new(&g, f);
        let r = crate::eval::eval_interval_sign(&t, &ctx, b);
        assert!(!walk::flush_mouth_air(&t, &t, None, &b, &ctx, &b, r), "0 < z < 0.25 is solid at scale {scale}");
    }
}

#[test]
fn a_slice_partly_on_a_solid_face_is_not_a_flush_mouth() {
    use ink_core::graph::{Graph, Var};
    let ctx = Ctx::new(0.0, vec![]);
    let b = [interval::I::new(-1.0, 1.0), interval::I::new(-1.0, 1.0), interval::I::point(0.0)];
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let z = g.var(Var::Z);
    let f = g.max(x, z);
    let t = Tape::new(&g, f);
    let r = crate::eval::eval_interval_sign(&t, &ctx, b);
    assert!(!walk::flush_mouth_air(&t, &t, None, &b, &ctx, &b, r));
}
