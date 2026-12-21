use super::cut::facet_cut;
use super::strips::face_reach;
use super::*;
use crate::RegionSel;
use crate::cells::{ALL, Placed};
use crate::report::SurfaceMeasure;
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
        SurfaceMeasure::of("top", "load", None, &took, surface_measure(&shape, None, &ctx, &grid, dims, &cells, split, &region, lo), &grid)
    };
    let area = 64.0 + 24.0 + 2.0 * (6.0 + 4.0) * (3.0 - 0.0945) - 4.0 * 0.0945 + (2.0 * 16.0 + 4.0) * 0.0945;
    let fine = measure(&split);
    assert!((fine.lines - area).abs() < 0.01 * area && (fine.covered - area).abs() < 0.01 * area && fine.shortfall == 0.0, "the split cells' mesh: {fine:?}, the faces {area}");
    let facets = part_surface(&shape, None, &ctx, &grid, lo, hi, &[]);
    let samples = surface_samples(&shape, None, &ctx, &facets);
    let took: Vec<(Facet, f64)> = facets.iter().zip(region.on_surface(&ctx, &facets, &samples, h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| (*f, w.0)).collect();
    let coarse = SurfaceMeasure::of("top", "load", None, &took, surface_measure(&shape, None, &ctx, &grid, dims, &cells, &split, &region, lo), &grid);
    assert!(coarse.covered < 0.6 * area && coarse.shortfall > 0.9 * 64.0 && coarse.shortfall < 1.1 * 64.0, "the grid's mesh: {coarse:?}");
}

#[test]
fn a_feature_s_surface_missed_shows_in_its_patch_however_large_the_region() {
    let grid = Grid::new([0.0; 3], 1.0);
    let side = SPLIT_BLOCK as f64;
    let patch = |k: i64| [k, 0, 0];
    let lines: Vec<([i64; 3], Patch)> = (0..100).map(|k| (patch(k), Patch { lines: 10.0, var: 10.0 * 0.0625, rim: 0.0 })).collect();
    let e = 10f64.sqrt();
    let square = |k: i64| {
        let x = k as f64 * side + 0.4;
        let c = [[x, 0.4, 0.5], [x + e, 0.4, 0.5], [x + e, 0.4 + e, 0.5], [x, 0.4 + e, 0.5]];
        [Facet::new([c[0], c[1], c[2]], None, 0.5).unwrap(), Facet::new([c[0], c[2], c[3]], None, 0.5).unwrap()]
    };
    let took: Vec<(Facet, f64)> = (0..100).filter(|&k| k != 50).flat_map(square).map(|f| (f, 1.0)).collect();
    let m = SurfaceMeasure::of("r", "load", None, &took, lines, &grid);
    assert!((m.covered - 990.0).abs() < 1e-9 && m.lines == 1000.0, "{m:?}");
    assert!(1000.0 - 990.0 < m.uncertainty, "{m:?}");
    assert!((m.shortfall - (10.0 - 3.0 * (3.0 * 0.625f64).sqrt())).abs() < 1e-9, "{m:?}");
    let mut seam: Vec<(Facet, f64)> = (0..100).filter(|&k| k != 50).flat_map(square).map(|f| (f, 1.0)).collect();
    seam.extend(square(51).map(|f| (f, 1.0)));
    let lines: Vec<([i64; 3], Patch)> = (0..100).map(|k| (patch(k), Patch { lines: 10.0, var: 10.0 * 0.0625, rim: 0.0 })).collect();
    let m = SurfaceMeasure::of("r", "load", None, &seam, lines, &grid);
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
    let fc = Facet { at: [2.0 / 3.0, 1e-9 / 3.0, 0.0], normal: [0.0, 0.0, 1.0], area: 0.5e-9, corners, step: 0.5 };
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
    Facet { at, normal, area: 1.0, corners: [at; 3], step: 2.0 * cap }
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
fn a_far_off_face_reaches_as_far_as_one_at_the_origin() {
    let ctx = Ctx::new(0.0, Vec::new());
    let x0 = 1e7;
    let mut g = graph::Graph::new();
    // At x = 1e7 a tolerance scaled by |p| (2^-29) swamps a bracket of 5e-10 along z. Off its
    // surface by d this field's gradient turns by 1e21 d^2 along x: only a surface found to well
    // under 1e-11 reads as the face, so the strip reaches the region's edge at y = 1e-10.
    let (z, c) = (g.var(graph::Var::Z), g.constant(1e-10));
    let d = g.sub(z, c);
    let (x, x0n, b) = (g.var(graph::Var::X), g.constant(x0), g.constant(1e21));
    let dx = g.sub(x, x0n);
    let d2 = g.un(graph::UnOp::Square, d);
    let bend = g.mul(d2, dx);
    let bend = g.mul(b, bend);
    let root = g.add(d, bend);
    let shape = Arc::new(Tape::new(&g, root));
    let (y, end) = (g.var(graph::Var::Y), g.constant(1e-10));
    let past = g.sub(y, end);
    let region = RegionSel::Field(Arc::new(Tape::new(&g, past)));
    let local = crate::octree::Local::new(&shape, &ctx, [x0 - 1.0, -1.0, -1.0], 2.0);
    let s = 2.5e-10;
    let reach = face_reach(&[([x0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], s)], &shape, Some(&local), &ctx, Some(&region), 1e-3);
    assert!((reach[0] - 1e-10).abs() < 2e-12, "{reach:?}");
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
