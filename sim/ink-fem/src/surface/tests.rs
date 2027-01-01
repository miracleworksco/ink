use super::cut::facet_cut;
use super::*;
use crate::RegionSel;
use crate::cells::{ALL, Placed};
use crate::report::{Coverage, SurfaceMeasure};
use ink_core::graph;

struct Whole([i64; 3], u8);
impl Placed for Whole {
    fn idx(&self) -> [i64; 3] {
        self.0
    }
    fn level(&self) -> u8 {
        self.1
    }
    fn sub(&self) -> [u16; 3] {
        [0; 3]
    }
    fn mask(&self) -> u64 {
        ALL
    }
}

#[test]
fn a_region_s_surface_is_meshed_at_its_cells_and_checked_by_lines() {
    let mut g = graph::Graph::new();
    let xyz = [graph::Var::X, graph::Var::Y, graph::Var::Z].map(|v| g.var(v));
    let mut cuboid = |c: V3, half: V3| {
        let sides: Vec<graph::NodeId> = (0..3)
            .flat_map(|a| {
                let (lo, hi) = (g.constant(c[a] - half[a]), g.constant(c[a] + half[a]));
                [g.sub(xyz[a], hi), g.sub(lo, xyz[a])]
            })
            .collect();
        sides[1..].iter().fold(sides[0], |m, s| g.max(m, *s))
    };
    let (block, sheet) = (cuboid([2.0, 0.0, 0.0], [2.0, 3.0, 3.0]), cuboid([10.0, 0.0, 0.0945], [10.0, 2.0, 0.0945]));
    let part = g.min(block, sheet);
    let shape = Arc::new(Tape::new(&g, part));
    let (z, at) = (g.var(graph::Var::Z), g.constant(0.0945));
    let above = g.sub(at, z);
    let region = RegionSel::Field(Arc::new(Tape::new(&g, above)));
    let ctx = Ctx::new(0.0, Vec::new());
    let h: f64 = 0.5;
    let (lo, hi): (V3, V3) = ([-0.5, -3.5, -3.5], [20.5, 3.5, 3.5]);
    let first: [i64; 3] = std::array::from_fn(|a| (lo[a] / h).floor() as i64 - 1);
    let dims: [i64; 3] = std::array::from_fn(|a| (hi[a] / h).ceil() as i64 + 1 - first[a]);
    let origin: V3 = std::array::from_fn(|a| first[a] as f64 * h);
    let (grid, _) = root_for(origin, std::array::from_fn(|a| origin[a] + dims[a] as f64 * h), h, 1);
    let index = |p: V3| -> [i64; 3] { std::array::from_fn(|a| ((p[a] - grid.origin[a]) / h).floor() as i64) };
    let cells: Vec<Whole> = (0..dims[0] * dims[1] * dims[2])
        .map(|k| [k % dims[0], k / dims[0] % dims[1], k / (dims[0] * dims[1])])
        .filter(|&i| eval_interval(&shape, &ctx, grid.cell_box(Cell { i, size: 1 }), None).lo < 0.0)
        .map(|i| Whole(i, 0))
        .collect();
    let sheet_cells: Vec<Whole> = cells.iter().filter(|c| grid.pos(c.0)[0] >= 4.0 && grid.pos(c.0)[2].abs() < 0.25).map(|c| Whole(c.0, 3)).collect();
    let split = split_cells(&sheet_cells, dims);
    assert!(!split.is_empty() && index([10.0, 0.0, 0.1]) == split[split.binary_search_by(|c| c.0.cmp(&index([10.0, 0.0, 0.1]))).unwrap()].0);
    let measure = |split: &[([i64; 3], u8)]| {
        let facets = part_surface(&shape, None, &ctx, &grid, lo, hi, split);
        let samples = surface_samples(&shape, None, &ctx, &facets);
        let took: Vec<(Facet, f64)> = facets.iter().zip(region.on_surface(&ctx, &facets, &samples, h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| (*f, w.0)).collect();
        SurfaceMeasure::of("top", "load", None, &Coverage::facets(&grid, &took), surface_measure(&shape, None, &ctx, &grid, dims, &cells, split, &region))
    };
    let area = 64.0 + 24.0 + 2.0 * (6.0 + 4.0) * (3.0 - 0.0945) - 4.0 * 0.0945 + (2.0 * 16.0 + 4.0) * 0.0945;
    let fine = measure(&split);
    assert!((fine.lines - area).abs() < 0.01 * area && (fine.covered - area).abs() < 0.01 * area && fine.shortfall == 0.0, "the split cells' mesh: {fine:?}, the faces {area}");
    let facets = part_surface(&shape, None, &ctx, &grid, lo, hi, &[]);
    let samples = surface_samples(&shape, None, &ctx, &facets);
    let took: Vec<(Facet, f64)> = facets.iter().zip(region.on_surface(&ctx, &facets, &samples, h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| (*f, w.0)).collect();
    let coarse = SurfaceMeasure::of("top", "load", None, &Coverage::facets(&grid, &took), surface_measure(&shape, None, &ctx, &grid, dims, &cells, &split, &region));
    assert!(coarse.covered < 0.6 * area && coarse.shortfall > 0.9 * 64.0 && coarse.shortfall < 1.1 * 64.0, "the grid's mesh: {coarse:?}");
}

#[test]
fn a_feature_s_surface_missed_shows_in_its_patch_however_large_the_region() {
    let grid = Grid::new([0.0; 3], 1.0);
    let side = SPLIT_BLOCK as f64;
    let patch = |k: i64| [k, 0, 0];
    let lines: Vec<([i64; 3], Patch)> = (0..100).map(|k| (patch(k), Patch { lines: [0.0, 0.0, 10.0], var: [0.0, 0.0, 10.0 * 0.0625], rim: [0.0; 3] })).collect();
    let e = 10f64.sqrt();
    let square = |k: i64| {
        let x = k as f64 * side + 0.4;
        let c = [[x, 0.4, 0.5], [x + e, 0.4, 0.5], [x + e, 0.4 + e, 0.5], [x, 0.4 + e, 0.5]];
        [Facet::new([c[0], c[1], c[2]], None, 0.5).unwrap(), Facet::new([c[0], c[2], c[3]], None, 0.5).unwrap()]
    };
    let took: Vec<(Facet, f64)> = (0..100).filter(|&k| k != 50).flat_map(square).map(|f| (f, 1.0)).collect();
    let m = SurfaceMeasure::of("r", "load", None, &Coverage::facets(&grid, &took), lines);
    assert!((m.covered - 990.0).abs() < 1e-9 && m.lines == 1000.0, "{m:?}");
    assert!(1000.0 - 990.0 < m.uncertainty, "{m:?}");
    assert!((m.shortfall - (10.0 - 3.0 * (3.0 * 0.625f64).sqrt())).abs() < 1e-9, "{m:?}");
    let mut seam: Vec<(Facet, f64)> = (0..100).filter(|&k| k != 50).flat_map(square).map(|f| (f, 1.0)).collect();
    seam.extend(square(51).map(|f| (f, 1.0)));
    let lines: Vec<([i64; 3], Patch)> = (0..100).map(|k| (patch(k), Patch { lines: [0.0, 0.0, 10.0], var: [0.0, 0.0, 10.0 * 0.0625], rim: [0.0; 3] })).collect();
    let m = SurfaceMeasure::of("r", "load", None, &Coverage::facets(&grid, &seam), lines);
    assert!(m.shortfall == 0.0, "{m:?}");
}

#[test]
fn facet_in_cells_preserves_flat_facets_on_non_binary_grid_planes_and_refined_cells() {
    let origin = [-20.8, -20.8, -0.8];
    let h = 0.8;
    for z in [0.0, 0.8, 1.6, 4.0, 4.8, 28.0] {
        let fc = Facet::new([[0.0, 0.0, z], [1.1, 0.2, z], [0.3, 1.3, z]], Some([0.0, 0.0, 1.0]), 0.4).unwrap();
        let pieces = facet_in_cells(&fc, origin, h, &|_| Some(h));
        let area: f64 = pieces.iter().map(|p| p.area).sum();
        assert!((area - fc.area).abs() < 1e-13 * fc.area, "z={z}: clipped area {area} vs {}", fc.area);
    }
    for x in [0.0, 0.8, 1.6, 4.0, 4.8] {
        let fc = Facet::new([[x, -0.2, 0.1], [x, 1.1, 0.2], [x, 0.3, 1.4]], Some([1.0, 0.0, 0.0]), 0.4).unwrap();
        let pieces = facet_in_cells(&fc, origin, h, &|_| Some(h));
        let area: f64 = pieces.iter().map(|p| p.area).sum();
        assert!((area - fc.area).abs() < 1e-13 * fc.area, "x={x}: clipped area {area} vs {}", fc.area);

        let leaf = |p: V3| -> Option<f64> {
            if p[1] > 0.4 && p[2] > 0.4 {
                Some(h * 0.25)
            } else if p[1] > 0.4 {
                Some(h * 0.5)
            } else {
                Some(h)
            }
        };
        let refined = facet_in_cells(&fc, origin, h, &leaf);
        let ref_area: f64 = refined.iter().map(|p| p.area).sum();
        assert!((ref_area - fc.area).abs() < 1e-13 * fc.area, "x={x} refined area {ref_area} vs {}", fc.area);
        assert!(refined.len() > pieces.len(), "x={x}: expected multilevel refinement to split further ({} vs {})", refined.len(), pieces.len());
        for part in &refined {
            let side = leaf(part.at).unwrap();
            for a in 0..3 {
                let lo = part.corners.iter().map(|p| p[a]).fold(f64::INFINITY, f64::min);
                let hi = part.corners.iter().map(|p| p[a]).fold(f64::NEG_INFINITY, f64::max);
                assert!(hi - lo <= side + 1e-12, "x={x} axis={a}: piece span {} exceeds leaf side {side}", hi - lo);
            }
        }
    }
}

#[test]
fn facet_cut_handles_overflow_non_finite_and_non_affine_interior_strips() {
    let fc = Facet::new([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], Some([0.0, 0.0, 1.0]), 0.5).unwrap();

    let huge = |p: V3| 1e308 * (1.0 - 2.0 * p[0] - p[1]);
    let (mut within, mut without) = (Vec::new(), Vec::new());
    facet_cut(&fc, &huge, None, CUT_DEPTH, &mut within, &mut without);
    let a_in: f64 = within.iter().map(|p| p.area).sum();
    let a_out: f64 = without.iter().map(|p| p.area).sum();
    assert!((a_in - 0.5 * fc.area).abs() < 1e-12, "huge within area {a_in} vs {}", 0.5 * fc.area);
    assert!((a_out - 0.5 * fc.area).abs() < 1e-12, "huge without area {a_out} vs {}", 0.5 * fc.area);

    let inf_field = |p: V3| {
        if p[0] == 0.0 && p[1] == 0.0 {
            f64::INFINITY
        } else if p[0] == 1.0 {
            f64::NEG_INFINITY
        } else {
            0.5 - p[0]
        }
    };
    let (mut wi, mut wo) = (Vec::new(), Vec::new());
    facet_cut(&fc, &inf_field, None, CUT_DEPTH, &mut wi, &mut wo);
    let wi_area: f64 = wi.iter().map(|p| p.area).sum();
    let wo_area: f64 = wo.iter().map(|p| p.area).sum();
    assert!((wi_area - 0.125).abs() < 1e-6, "non-finite within area {wi_area} vs 0.125");
    assert!((wo_area - 0.375).abs() < 1e-6, "non-finite without area {wo_area} vs 0.375");

    let ctx = Ctx::new(0.0, Vec::new());
    let mut g = graph::Graph::new();
    let x = g.var(graph::Var::X);
    let c15 = g.constant(0.15);
    let c25 = g.constant(0.25);
    let d1 = g.sub(x, c15);
    let d2 = g.sub(x, c25);
    let strip = g.mul(d1, d2);
    let cap = g.constant(0.01);
    let capped = g.min(cap, strip);
    for (label, root) in [("uncapped", strip), ("capped", capped)] {
        let rt = Tape::new(&g, root);
        let (mut w_in, mut w_out) = (Vec::new(), Vec::new());
        facet_cut_tape(&fc, &rt, &ctx, &|p| p, CUT_DEPTH, &mut w_in, &mut w_out);
        let area_in: f64 = w_in.iter().map(|p| p.area).sum();
        let area_out: f64 = w_out.iter().map(|p| p.area).sum();
        assert!((area_in - 0.08).abs() < 1e-6, "{label} strip area {area_in} vs 0.08");
        assert!((area_in + area_out - fc.area).abs() < 1e-12, "{label} total area {} vs {}", area_in + area_out, fc.area);
    }
}

#[test]
fn carry_point_avoids_cancellation_on_skinny_positive_area_triangle() {
    let corners = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1e-9, 0.0]];
    let fc = Facet { at: [2.0 / 3.0, 1e-9 / 3.0, 0.0], normal: [0.0, 0.0, 1.0], area: 0.5e-9, corners, rise: [0.0; 6], step: 0.5 };
    let on = [[0.0, 0.0, 0.1], [1.0, 0.0, 0.2], [1.0, 1e-9, 0.5]];
    let got_mid = carry_point(&fc, &on, fc.at);
    let want_mid = [2.0 / 3.0, 1e-9 / 3.0, (0.1 + 0.2 + 0.5) / 3.0];
    for a in 0..3 {
        assert!((got_mid[a] - want_mid[a]).abs() < 1e-12, "centroid axis {a}: {} vs {}", got_mid[a], want_mid[a]);
    }
    let x = [0.75, 0.5e-9, 0.0];
    let got = carry_point(&fc, &on, x);
    let want = [0.75, 0.5e-9, 0.25 * 0.1 + 0.25 * 0.2 + 0.5 * 0.5];
    for a in 0..3 {
        assert!((got[a] - want[a]).abs() < 1e-12, "interior axis {a}: {} vs {}", got[a], want[a]);
    }
}

fn point_facet(at: V3, normal: V3, cap: f64) -> Facet {
    Facet { at, normal, area: 1.0, corners: [at; 3], rise: [0.0; 6], step: 2.0 * cap }
}

#[test]
fn a_surface_sample_takes_the_nearest_crossing_not_one_past_an_air_gap() {
    // (x - 1/8)(x - 5/8)(x - 7/8)(2 - x) crosses at 1/8, 5/8 and 7/8 on [0, 1]; false position jumps to 7/8.
    let mut g = graph::Graph::new();
    let x = g.var(graph::Var::X);
    let factors: Vec<graph::NodeId> = [(0.125, 1.0), (0.625, 1.0), (0.875, 1.0), (2.0, -1.0)]
        .map(|(r, sign)| {
            let r = g.constant(r);
            if sign > 0.0 { g.sub(x, r) } else { g.sub(r, x) }
        })
        .to_vec();
    let root = factors[1..].iter().fold(factors[0], |m, f| g.mul(m, *f));
    let samples = surface_samples(&Tape::new(&g, root), None, &Ctx::new(0.0, Vec::new()), &[point_facet([0.0; 3], [1.0, 0.0, 0.0], 1.0)]);
    assert!(samples.iter().all(|p| (p[0] - 0.125).abs() < 1e-12), "{samples:?}");
}

#[test]
fn a_surface_sample_a_rounding_off_its_face_stays_there_whatever_lies_behind() {
    // Behind the face at 7/8 the part is 1/4 thick, then air back to 1/8, then the part again.
    let mut g = graph::Graph::new();
    let x = g.var(graph::Var::X);
    let far = [0.125, 0.625, 0.875].map(|c| {
        let c = g.constant(c);
        g.sub(x, c)
    });
    let behind = g.mul(far[0], far[1]);
    let root = g.mul(behind, far[2]);
    for off in [1e-15, 1e-12, 1e-3] {
        let samples = surface_samples(&Tape::new(&g, root), None, &Ctx::new(0.0, Vec::new()), &[point_facet([0.875 + off, 0.0, 0.0], [1.0, 0.0, 0.0], 0.85)]);
        assert!(samples.iter().all(|p| (p[0] - 0.875).abs() < 1e-14), "{samples:?}");
    }
}

#[test]
fn two_points_that_skip_each_other_end_the_split_and_leave_no_hole() {
    // Edge 0-1 runs through 3, and 3-2 through 0: each brings the other's triangle back. Ribs thinner than a cell did so.
    let tris = [[0, 1, 2], [1, 0, 3], [0, 2, 3], [3, 2, 4]];
    let along = [([0, 1], (3, 1)), ([2, 3], (0, 1))].into_iter().collect();
    let rim = |tris: &[[u32; 3]]| {
        let mut net = std::collections::BTreeMap::new();
        for (a, b) in tris.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]) {
            *net.entry([a.min(b), a.max(b)]).or_insert(0) += if a < b { 1 } else { -1 };
        }
        net.retain(|_, n| *n != 0);
        net
    };
    assert_eq!(rim(&super::conform::split(&tris, &along)), rim(&tris));
}

#[test]
fn a_far_off_point_finds_its_surface_as_finely_as_one_at_the_origin() {
    // At x = 1e7 a tolerance scaled by |p| (2^-29) swamps a bracket of 1e-6 along z.
    let ctx = Ctx::new(0.0, Vec::new());
    let x0 = 1e7;
    let mut g = graph::Graph::new();
    let c = 3e-7;
    let (z, at) = (g.var(graph::Var::Z), g.constant(c));
    let flat = g.sub(z, at);
    let samples = surface_samples(&Tape::new(&g, flat), None, &ctx, &[point_facet([x0, 0.0, 0.0], [0.0, 0.0, 1.0], 1e-6)]);
    assert!(samples.iter().all(|p| (p[2] - c).abs() <= 4.0 * f64::EPSILON * 1e-6), "{samples:?}");
}

#[test]
fn facets_on_a_round_part_stand_for_all_of_it_at_the_origin_and_far_off() {
    let ctx = Ctx::new(0.0, Vec::new());
    for far in [0.0, 1e6, 1e7] {
        let mut g = graph::Graph::new();
        let [x, y, z] = [graph::Var::X, graph::Var::Y, graph::Var::Z].map(|a| g.var(a));
        let at = [far + 0.13, 0.21, -0.07];
        let [cx, cy, cz, r, tall] = [at[0], at[1], at[2], 2.5, 2.0].map(|v| g.constant(v));
        let [u, v, w] = [g.sub(x, cx), g.sub(y, cy), g.sub(z, cz)];
        let [u2, v2, w2] = [u, v, w].map(|a| g.un(graph::UnOp::Square, a));
        let flat = g.add(u2, v2);
        let (rho, solid) = (g.un(graph::UnOp::Sqrt, flat), g.add(flat, w2));
        let off = g.un(graph::UnOp::Sqrt, solid);
        let (wall, high, ball) = (g.sub(rho, r), g.un(graph::UnOp::Abs, w), g.sub(off, r));
        let end = g.sub(high, tall);
        let pin = g.max(wall, end);
        // Facets up to 0.7 of the radius long: flat, they come 2% short of the ball.
        for (name, root, area) in [("pin", pin, 5.0 * std::f64::consts::PI * (4.0 + 2.5)), ("ball", ball, 25.0 * std::f64::consts::PI)] {
            let shape = Arc::new(Tape::new(&g, root));
            let facets = conforming_facets(&shape, None, &ctx, at.map(|x| x - 3.0), at.map(|x| x + 3.0), 2.0);
            let found: f64 = facets.iter().map(|f| f.area).sum();
            assert!((found / area - 1.0).abs() < 1e-3, "a {name} {far} mm off: {found} of {area} mm2");
        }
    }
}

#[test]
fn region_share_mvt_enclosure_matches_quadtree_on_curved_and_discontinuous_regions() {
    let ctx = Ctx::new(0.0, Vec::new());
    let tie = 1e-9;
    // Exact curved cylinder region from ansys-vm108: r_i^2 - (x^2 + y^2) <= 0 outside bore.
    let mut g = graph::Graph::new();
    let (x, y) = (g.var(graph::Var::X), g.var(graph::Var::Y));
    let (x2, y2) = (g.un(graph::UnOp::Square, x), g.un(graph::UnOp::Square, y));
    let r2 = g.add(x2, y2);
    let c = g.constant(6095.999999);
    let cyl_expr = g.sub(c, r2);
    let cyl = Tape::new(&g, cyl_expr);

    // Triangle lying strictly outside the bore (r in [79, 80] > sqrt(6096) ~ 78.077), tilted across axes.
    let tri_in = [[79.0, 0.0, 0.0], [79.5, 1.0, 0.5], [78.8, 1.2, 1.0]];
    let (s_in, _) = region_share(&cyl, &ctx, tri_in, 0.0, tie);
    assert!((s_in - 1.0).abs() < 1e-12, "curved triangle inside region: {s_in}");

    // Triangle lying strictly inside the bore (r in [76, 77] < 78.077): completely outside region.
    let tri_out = [[76.0, 0.0, 0.0], [76.5, 1.0, 0.5], [76.2, 1.2, 1.0]];
    let (s_out, _) = region_share(&cyl, &ctx, tri_out, 0.0, tie);
    assert_eq!(s_out, 0.0, "curved triangle outside region: {s_out}");

    // Triangle straddling the bore boundary r = 78.07688...: compare with depth-8 uniform subdivision.
    let tri_cut = [[77.5, 0.0, 0.0], [78.6, 0.0, 0.0], [78.0, 1.0, 0.0]];
    let (s_cut, _) = region_share(&cyl, &ctx, tri_cut, 0.0, tie);
    let mut ref_in = 0usize;
    let n = 1usize << 8;
    for i in 0..n {
        for j in 0..(n - i) {
            let u = (i as f64 + 1.0 / 3.0) / n as f64;
            let v = (j as f64 + 1.0 / 3.0) / n as f64;
            let w = 1.0 - u - v;
            let p: V3 = std::array::from_fn(|a| w * tri_cut[0][a] + u * tri_cut[1][a] + v * tri_cut[2][a]);
            if 6095.999999 - (p[0] * p[0] + p[1] * p[1]) <= tie {
                ref_in += 1;
            }
            if i + j + 1 < n {
                let u2 = (i as f64 + 2.0 / 3.0) / n as f64;
                let v2 = (j as f64 + 2.0 / 3.0) / n as f64;
                let w2 = 1.0 - u2 - v2;
                let p2: V3 = std::array::from_fn(|a| w2 * tri_cut[0][a] + u2 * tri_cut[1][a] + v2 * tri_cut[2][a]);
                if 6095.999999 - (p2[0] * p2[0] + p2[1] * p2[1]) <= tie {
                    ref_in += 1;
                }
            }
        }
    }
    let ref_share = ref_in as f64 / (n * n) as f64;
    assert!((s_cut - ref_share).abs() < 2e-3, "curved cut share {s_cut} vs ref {ref_share}");

    // Discontinuous sign step via `select`: MVT gradient must not misclassify a jump at x = 0.5.
    let mut g2 = graph::Graph::new();
    let x = g2.var(graph::Var::X);
    let half = g2.constant(0.5);
    let cond = g2.sub(x, half);
    let neg = g2.constant(-1.0);
    let pos = g2.constant(1.0);
    let step_expr = g2.select(cond, neg, pos);
    let step = Tape::new(&g2, step_expr);
    let tri_step = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let (s_step, _) = region_share(&step, &ctx, tri_step, 0.0, tie);
    // For x in [0, 1], y in [0, 1 - x]: area with x <= 0.5 is 1 - 0.5^2 = 0.75 of the triangle.
    assert!((s_step - 0.75).abs() < 1e-3, "discontinuous select share {s_step} vs 0.75");
}

#[test]
fn lines_see_all_of_a_grazed_wall_and_a_hundredth_missing_from_it() {
    let ctx = Ctx::new(0.0, Vec::new());
    let grid = Grid::new([-1.0, -1.0, -5.0], 1.0);
    let dims = [12, 12, 10];
    let cells: Vec<Whole> = (0..1440).map(|k| Whole([k % 12, k / 12 % 12, k / 144], 0)).collect();
    // A quarter of a 10 mm bore: its lines graze it at both ends. Its projected area is 20 a mm of height.
    let read = |centre: f64, clearance: f64, z0: f64, z1: f64| {
        let mut g = graph::Graph::new();
        let [x, y, z] = [graph::Var::X, graph::Var::Y, graph::Var::Z].map(|a| g.var(a));
        let [c, r, held, z0, z1] = [centre, 10.0, 10.0 + clearance, z0, z1].map(|v| g.constant(v));
        let (u, v) = (g.sub(x, c), g.sub(y, c));
        let (u2, v2) = (g.un(graph::UnOp::Square, u), g.un(graph::UnOp::Square, v));
        let sum = g.add(u2, v2);
        let rho = g.un(graph::UnOp::Sqrt, sum);
        let bore = g.sub(r, rho);
        let cuts = [g.sub(rho, held), g.neg(u), g.neg(v), g.sub(z0, z), g.sub(z, z1)];
        let mask = cuts[1..].iter().fold(cuts[0], |a, &b| g.max(a, b));
        let region = RegionSel::Field(Arc::new(Tape::new(&g, mask)));
        SurfaceMeasure::of("bore", "load", None, &Coverage::default(), surface_measure(&Tape::new(&g, bore), None, &ctx, &grid, dims, &cells, &[], &region))
    };
    for (centre, clearance) in [(0.0, 1e-6), (0.123, 1e-3), (-0.216, 1.6e-3)] {
        let m = read(centre, clearance, -4.0, 4.0);
        assert!((m.lines - 160.0).abs() <= m.uncertainty && m.uncertainty + (m.lines - 160.0).abs() < 1.6, "{clearance} at {centre}: {m:?}");
        assert!(read(centre, -clearance, -4.0, 4.0).lines == 0.0);
        let strip = read(centre, clearance, 0.23, 0.33);
        assert!((strip.lines - 2.0).abs() <= strip.uncertainty && strip.uncertainty < 0.2, "{strip:?}");
    }
}

#[test]
fn lines_measure_rims_at_any_slope_lands_narrower_than_their_spacing_and_sharp_edges() {
    let ctx = Ctx::new(0.0, Vec::new());
    let grid = Grid::new([-6.0; 3], 1.0);
    let dims = [12; 3];
    let cells: Vec<Whole> = (0..1728).map(|k| Whole([k % 12, k / 12 % 12, k / 144], 0)).collect();
    // The top of a 7 x 7 x 5 block, turned about z and tilted: all of it, or a strip of it at a slope.
    let read = |(turn, tilt): (f64, f64), slope: f64, strip: Option<[f64; 2]>| {
        let mut g = graph::Graph::new();
        let xyz = [graph::Var::X, graph::Var::Y, graph::Var::Z].map(|a| g.var(a));
        let (c, s, ct, st) = (turn.cos(), turn.sin(), tilt.cos(), tilt.sin());
        let up = [st * c, st * s, ct];
        let mut along = |n: V3, off: f64| {
            let off = g.constant(-off);
            (0..3).fold(off, |sum, a| {
                let k = g.constant(n[a]);
                let term = g.mul(k, xyz[a]);
                g.add(sum, term)
            })
        };
        let flat = [[ct * c, ct * s, -st], [-s, c, 0.0]];
        let [p, q, w] = [along(flat[0], 0.13), along(flat[1], 0.21), along(up, 0.07)];
        let sloped = [slope.cos(), slope.sin()];
        let [l, m] = [[sloped[0], sloped[1]], [-sloped[1], sloped[0]]].map(|k| along(std::array::from_fn(|a| k[0] * flat[0][a] + k[1] * flat[1][a]), 0.17));
        let mut within = |v: graph::NodeId, half: f64| {
            let (v, half) = (g.un(graph::UnOp::Abs, v), g.constant(half));
            g.sub(v, half)
        };
        let sides = [within(p, 3.5), within(q, 3.5), within(w, 2.5)];
        let cuts = strip.map(|[length, width]| [within(l, 0.5 * length), within(m, 0.5 * width)]);
        let part = sides[1..].iter().fold(sides[0], |a, &b| g.max(a, b));
        let top = g.constant(2.499999);
        let above = g.sub(top, w);
        let mask = cuts.into_iter().flatten().fold(above, |a, b| g.max(a, b));
        let region = RegionSel::Field(Arc::new(Tape::new(&g, mask)));
        let m = SurfaceMeasure::of("top", "load", None, &Coverage::default(), surface_measure(&Tape::new(&g, part), None, &ctx, &grid, dims, &cells, &[], &region));
        (m, strip.map_or(49.0, |[l, w]| l * w) * up.iter().map(|n| n.abs()).sum::<f64>())
    };
    let sixteenth = (1.0f64 / 16.0).atan();
    for (turns, slope, strip, right_to, stated) in [
        ((0.0, 0.0), sixteenth, Some([6.0, 0.2]), 0.002, 0.01),
        ((0.0, 0.0), std::f64::consts::FRAC_PI_2 - sixteenth, Some([6.0, 0.05]), 0.005, 0.03),
        ((0.0, 0.0), 0.31, Some([5.0, 0.01]), 0.02, 0.15),
        ((0.4, 0.3), 0.7, Some([6.0, 0.1]), 0.002, 0.03),
        ((0.3, 0.2), 0.5, Some([0.1, 0.1]), 0.01, 0.05),
        ((0.785, 0.6), 0.0, None, 0.0005, 0.2),
        ((0.13, 0.4), 0.0, None, 0.0005, 0.2),
    ] {
        let (m, exact) = read(turns, slope, strip);
        let off = (m.lines / exact - 1.0).abs();
        assert!(off < right_to && off * exact <= m.uncertainty && m.uncertainty < stated * exact, "{turns:?} {slope} {strip:?}: {exact} mm2, {m:?}");
    }
}

#[test]
fn lines_count_both_sides_of_a_crown_beside_a_patch_border() {
    let ctx = Ctx::new(0.0, Vec::new());
    let grid = Grid::new([-6.0; 3], 1.0);
    let cells: Vec<Whole> = (0..1728).map(|k| Whole([k % 12, k / 12 % 12, k / 144], 0)).collect();
    // Half of a 3 mm bore, or from `start` past its crown on one side. Lines across the crown cross it
    // twice, and a patch ends at x = 2: narrow strips of one crossing hold narrower ones of two.
    for (centre, start) in [(2.3, 3.0), (2.02, 3.0), (1.6, 3.0), (2.3, 0.45), (2.15, 0.4)] {
        let mut g = graph::Graph::new();
        let [x, y, z] = [graph::Var::X, graph::Var::Y, graph::Var::Z].map(|a| g.var(a));
        let [cx, cy, r, held, half, start_x] = [centre, 0.1, 3.0, 3.000001, 2.0, start].map(|v| g.constant(v));
        let (u, v) = (g.sub(x, cx), g.sub(y, cy));
        let (u2, v2) = (g.un(graph::UnOp::Square, u), g.un(graph::UnOp::Square, v));
        let sum = g.add(u2, v2);
        let (rho, tall) = (g.un(graph::UnOp::Sqrt, sum), g.un(graph::UnOp::Abs, z));
        let bore = g.sub(r, rho);
        let cuts = [g.sub(rho, held), g.neg(v), g.sub(tall, half), g.sub(u, start_x)];
        let mask = cuts[1..].iter().fold(cuts[0], |a, &b| g.max(a, b));
        let region = RegionSel::Field(Arc::new(Tape::new(&g, mask)));
        let m = SurfaceMeasure::of("half", "load", None, &Coverage::default(), surface_measure(&Tape::new(&g, bore), None, &ctx, &grid, [12; 3], &cells, &[], &region));
        // Along x: 3 mm of depth on one side, and from the start's to the crown's on the other. Along y: the width.
        let exact = 4.0 * (3.0 + (3.0 - (9.0 - start * start).sqrt()) + 3.0 + start);
        assert!((m.lines - exact).abs() < 0.003, "{centre} from {start}: {exact} mm2, {m:?}");
    }
}

#[test]
fn coverage_on_one_axis_never_stands_in_for_a_loss_on_another() {
    let grid = Grid::new([0.0; 3], 1.0);
    let lines = || vec![([0, 0, 0], Patch { lines: [0.0, 1.0, 0.0], var: [0.0, 1e-4, 0.0], rim: [0.0; 3] })];
    let facet = |normal: V3| Facet::new([[0.5, 1.0, 0.5], [2.5, 1.0, 0.5], [0.5, 1.0, 1.5]], Some(normal), 0.5).unwrap();
    let read = |took: &[(Facet, f64)]| SurfaceMeasure::of("r", "load", None, &Coverage::facets(&grid, took), lines());
    let whole = read(&[(facet([0.0, 1.0, 0.0]), 1.0)]);
    assert!(whole.shortfall == 0.0 && whole.excess == 0.0, "{whole:?}");
    // Turned halfway to z, its projections still sum to all of it.
    let halfway = Facet::new([[0.5, 1.0, 0.5], [0.5, 0.5, 1.0], [2.5, 1.0, 0.5]], None, 0.5).unwrap();
    let turned = read(&[(halfway, 1.0)]);
    assert!(turned.covered == whole.covered && turned.shortfall > 0.4 && turned.excess > 0.4, "{turned:?}");
    // Load taken away is load missed.
    let taken = read(&[(facet([0.0, 1.0, 0.0]), 1.0), (facet([0.0, 1.0, 0.0]), -0.3)]);
    assert!((taken.covered - 0.7).abs() < 1e-12 && taken.shortfall > 0.2, "{taken:?}");
}

#[test]
fn lines_count_a_face_on_a_cells_own_side_and_no_faces_of_a_seam_a_rounding_wide() {
    let ctx = Ctx::new(0.0, Vec::new());
    let grid = Grid::new([0.0; 3], 1.0);
    let cells: Vec<Whole> = (0..64).map(|k| Whole([k % 4, k / 4 % 4, k / 16], 0)).collect();
    let mut g = graph::Graph::new();
    let everywhere = g.constant(-1.0);
    let region = RegionSel::Field(Arc::new(Tape::new(&g, everywhere)));
    let read =
        |g: &graph::Graph, part| surface_measure(&Tape::new(g, part), None, &ctx, &grid, [4; 3], &cells, &[], &region).iter().map(|p| p.1.lines.iter().sum::<f64>()).sum::<f64>();
    let x = g.var(graph::Var::X);
    // The part ends where the last cells do, or a rounding past them.
    for end in [4.0, 4.0f64.next_up()] {
        let end = g.constant(end);
        let part = g.sub(x, end);
        assert!((read(&g, part) - 16.0).abs() < 1e-3, "{}", read(&g, part));
    }
    // Two parts drawn flush, and as near as leaves them a face each.
    for (gap, area) in [(0.0, 0.0), (1e-15, 0.0), (1e-10, 0.0), (1e-7, 32.0), (1e-3, 32.0)] {
        let (a, b) = (g.constant(1.37), g.constant(1.37 + gap));
        let (left, right) = (g.sub(x, a), g.sub(b, x));
        let part = g.min(left, right);
        assert!((read(&g, part) - area).abs() < 1e-3, "{gap}: {} of {area}", read(&g, part));
    }
}

#[test]
fn lines_find_the_foot_of_a_tilted_step_and_close_strips_on_it() {
    let ctx = Ctx::new(0.0, Vec::new());
    let grid = Grid::new([-2.0; 3], 1.0);
    let cells: Vec<Whole> = (0..64).map(|k| Whole([k % 4, k / 4 % 4, k / 16], 0)).collect();
    let mut g = graph::Graph::new();
    let (x, z) = (g.var(graph::Var::X), g.var(graph::Var::Z));
    let [off, height, zero, eps, end] = [0.21, 0.35, 0.0, 1e-6, 1.0].map(|v| g.constant(v));
    // Along x, z-x falls, jumps up at x+z = off, then falls again.
    let (along, up) = (g.add(x, z), g.sub(z, x));
    let u = g.sub(along, off);
    let step = g.select(u, height, zero);
    let part = g.sub(up, step);
    let shape = Tape::new(&g, part);
    let wall = g.un(graph::UnOp::Abs, up);
    let wall = g.sub(wall, eps);
    let (left, right) = (g.sub(eps, u), g.sub(u, end));
    let full = g.max(left, right);
    let mut bands = end;
    for i in 0..7 {
        let [at, half] = [0.06 + i as f64 * 0.15, 0.02].map(|v| g.constant(v));
        let offset = g.sub(u, at);
        let dist = g.un(graph::UnOp::Abs, offset);
        let strip = g.sub(dist, half);
        bands = g.min(bands, strip);
    }
    // The two projections of each strip each take half its width in u, over 4 mm in y.
    for (mask, width) in [(full, 1.0 - 1e-6), (bands, 7.0 * 0.04)] {
        let mask = g.max(wall, mask);
        let region = RegionSel::Field(Arc::new(Tape::new(&g, mask)));
        let lines = surface_measure(&shape, None, &ctx, &grid, [4; 3], &cells, &[], &region);
        let m = SurfaceMeasure::of("foot", "convection", None, &Coverage::default(), lines);
        assert!((m.lines - 4.0 * width).abs() <= m.uncertainty, "{m:?}");
    }
}

#[test]
fn a_flush_join_at_a_line_midpoint_has_no_surface_but_a_gap_has_two_sides() {
    let ctx = Ctx::new(0.0, Vec::new());
    let grid = Grid::new([0.0; 3], 1.0);
    let cells: Vec<Whole> = (0..64).map(|k| Whole([k % 4, k / 4 % 4, k / 16], 0)).collect();
    let mut g = graph::Graph::new();
    let all = g.constant(-1.0);
    let region = RegionSel::Field(Arc::new(Tape::new(&g, all)));
    let x = g.var(graph::Var::X);
    for (gap, want) in [(0.0, 0.0), (1e-10, 0.0), (1e-7, 32.0)] {
        let [a, b] = [1.5 - 0.5 * gap, 1.5 + 0.5 * gap].map(|v| g.constant(v));
        let (left, right) = (g.sub(x, a), g.sub(b, x));
        let part = g.min(left, right);
        let lines = surface_measure(&Tape::new(&g, part), None, &ctx, &grid, [4; 3], &cells, &[], &region);
        let area: f64 = lines.iter().map(|(_, p)| p.lines[0]).sum();
        assert!((area - want).abs() < 1e-3, "gap {gap}, area {area}");
    }
}

#[test]
fn a_piece_of_a_facet_looks_the_way_the_wall_over_it_does() {
    // 40 degrees of a 2 mm shaft, 1 mm tall, in two facets, and its first 10 degrees.
    let at = |deg: f64, z: f64| [2.0 * deg.to_radians().cos(), 2.0 * deg.to_radians().sin(), z];
    let look = |p: V3| [0.5 * p[0], 0.5 * p[1], 0.0];
    let [a, b, c, d] = [at(0.0, 0.0), at(40.0, 0.0), at(40.0, 1.0), at(0.0, 1.0)];
    let mut seen = [0.0; 3];
    for corners in [[a, b, c], [a, c, d]] {
        let f = Facet::under(corners, corners.map(look), 1.0).unwrap();
        let face = f.face().unwrap();
        // The chord's own share of those degrees.
        let end = 2.0 * 10f64.to_radians().sin();
        for (p, w) in f.clipped([-9.0; 3], [9.0, end, 9.0]).iter().flat_map(six_points) {
            assert!((face.over(p)[0].hypot(face.over(p)[1]) - 2.0).abs() < 0.005);
            seen = v3::add(seen, v3::scale(face.look(p), w));
        }
    }
    // By the facets' own way it would be 0.36, four times too much.
    let (across, along) = (seen[1] / seen[0], 5f64.to_radians().tan());
    assert!((across - along).abs() < 0.03, "{across} of {along}");
}
