use super::*;
use ink_core::graph::{Graph, NodeId, Var};

/// Slabs across `n`: each from one place along it to another, joined where they overlap.
fn slabs(n: V3, of: &[(f64, f64)], scale: f64) -> Arc<Tape> {
    let mut g = Graph::new();
    let mut u: Option<NodeId> = None;
    for (v, w) in [Var::X, Var::Y, Var::Z].into_iter().zip(n).filter(|x| x.1 != 0.0) {
        let (v, w) = (g.var(v), g.constant(w));
        let t = g.mul(v, w);
        u = Some(u.map_or(t, |s| g.add(s, t)));
    }
    let u = u.expect("a direction");
    let mut all: Option<NodeId> = None;
    for &(lo, hi) in of {
        let (lo, hi) = (g.constant(lo), g.constant(hi));
        let (a, b) = (g.sub(lo, u), g.sub(u, hi));
        let slab = g.max(a, b);
        all = Some(all.map_or(slab, |s| g.min(s, slab)));
    }
    let k = g.constant(scale);
    let root = all.expect("a slab");
    let root = g.mul(k, root);
    Arc::new(Tape::new(&g, root))
}

/// The pieces of the cell of side `h` about `ctr`, by the samples that hold material, and its gap.
fn cell(shape: &Arc<Tape>, ctr: V3, h: f64) -> (Vec<u64>, Option<Arc<Gap>>) {
    let ctx = Ctx::new(0.0, vec![]);
    let around = Around { shape, local: None, ctx: &ctx, ctr, size: h };
    let pts: Vec<V3> = (0..64).map(|i| sample_box(ctr, h, i).map(|x| x.mid())).collect();
    let occ = crate::occupancy::occupied_parts(shape, &ctx, &pts, h);
    let material = occ.iter().enumerate().filter(|(_, o)| o.0 > 0.0).fold(0u64, |m, (i, _)| m | 1 << i);
    let at: Vec<Option<V3>> = pts.iter().zip(&occ).map(|(p, o)| (o.0 > 0.0).then(|| v3::add(*p, o.1))).collect();
    around.pieces(material, &at)
}

const DIRS: [V3; 4] = [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0], [0.3, 0.5, 0.81]];

/// Cells about a gap `w` wide across `n`, off its middle by thirds of a sample.
fn across(n: V3, w: f64, h: f64) -> impl Iterator<Item = V3> {
    let s = h / K as f64;
    let off = [0.0, 0.37, 0.71];
    (0..27).map(move |j| std::array::from_fn(|a| n[a] * 0.5 * w + s * off[[j % 3, j / 3 % 3, j / 9][a]]))
}

/// A gap is parted on the cells its hint names however it lies, and one a sample holds both sides of is
/// told, with its width.
#[test]
fn a_gap_is_parted_or_told_however_it_lies() {
    let w = 3.813;
    for n in DIRS.map(v3::unit) {
        let shape = slabs(n, &[(-10.0, 0.0), (w, w + 10.0)], 1.0);
        // Under `parting_cell`'s eighth: cells split no more.
        let whole = crate::parting_cell(w, 1e-3);
        for h in [whole, 0.5 * whole] {
            for ctr in across(n, w, h) {
                let (pieces, gap) = cell(&shape, ctr, h);
                assert!(gap.as_ref().is_none_or(|g| g.bridge.is_none()), "cells of {h} mm glue a {w} mm gap across {n:?} at {ctr:?}");
                for p in &pieces {
                    let side = |i: usize| v3::dot(n, sample_box(ctr, h, i).map(|x| x.mid())) > 0.5 * w;
                    let of: Vec<bool> = (0..64).filter(|i| p >> i & 1 == 1).map(side).collect();
                    assert!(of.iter().all(|s| *s == of[0]), "a piece on both sides of the gap across {n:?} at {ctr:?}");
                }
            }
        }
        let h = 2.5 * K as f64 * w;
        let told: Vec<(f64, V3)> = across(n, w, h).filter_map(|ctr| cell(&shape, ctr, h).1?.bridge).collect();
        assert!(!told.is_empty(), "samples of {} mm hold both sides of a {w} mm gap across {n:?}", h / K as f64);
        for (width, at) in told {
            assert!((width - w).abs() < 0.01 * h && (v3::dot(n, at) - 0.5 * w).abs() < 0.01 * h, "{width} at {at:?} across {n:?}");
        }
    }
}

#[test]
fn a_cut_as_fine_as_a_hair_is_told_and_a_seam_is_joined() {
    for n in DIRS.map(v3::unit) {
        for (w, joined) in [(1e-6, false), (1e-3, false), (0.0, true), (-1e-6, true), (-0.1, true)] {
            let shape = slabs(n, &[(-10.0, 0.05), (0.05 + w, 10.0)], 1.0);
            let (pieces, gap) = cell(&shape, [0.0; 3], 1.0);
            assert_eq!(gap.is_none_or(|g| g.bridge.is_none()) && pieces.len() == 1, joined, "{w} mm across {n:?}");
        }
    }
}

/// One slab ends where the other begins a little to the side: their samples touch at an edge alone.
#[test]
fn material_past_a_corner_is_apart() {
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let mut at = |v: NodeId, c: f64, up: bool| {
        let c = g.constant(c);
        if up { g.sub(v, c) } else { g.sub(c, v) }
    };
    let (a, b, c) = (at(x, 0.1, true), at(z, 0.1, true), at(x, 0.2, false));
    let beam = g.max(a, b);
    let root = g.min(beam, c);
    let shape = Arc::new(Tape::new(&g, root));
    let (pieces, gap) = cell(&shape, [0.5, 0.0, 0.5], 1.0);
    assert!(gap.is_some(), "the beam's corner lies beside the cell");
    // The beam's corner in the cell, a tenth across, and the wall: two pieces or a sample that holds both.
    assert!(pieces.len() > 1 || gap.unwrap().bridge.is_some(), "{pieces:x?}");
}

#[test]
fn a_gap_is_found_whatever_the_fields_scale() {
    let n = v3::unit([1.0, 1.0, 0.0]);
    let told = |scale: f64| cell(&slabs(n, &[(-10.0, -0.04), (0.04, 10.0)], scale), [0.0; 3], 4.0).1.and_then(|g| g.bridge).expect("a gap");
    let (one, huge) = (told(1.0), told(1.5e308));
    assert!((one.0 - 0.08).abs() < 1e-3 && (huge.0 - one.0).abs() < 1e-3, "{one:?}, {huge:?}");
}

/// A face a hair past the samples' plane fills the next ones with a film no point is found in: it goes with its own
/// side, and joins it neither to a wall a sample past it nor, cut loose, to nothing.
#[test]
fn a_film_past_a_plane_goes_with_the_face_it_lies_on() {
    for film in [1e-8, 1e-7, 1e-5] {
        let shape = slabs([1.0, 0.0, 0.0], &[(-10.0, film), (0.25, 10.0)], 1.0);
        let (mut pieces, gap) = cell(&shape, [0.0; 3], 1.0);
        pieces.sort_unstable();
        // Samples 0 and 1 along x are the slab, 2 its film, 3 the wall.
        assert_eq!(pieces, [0x7777_7777_7777_7777, 0x8888_8888_8888_8888], "a film of {film} mm");
        assert!(gap.is_some_and(|g| g.bridge.is_none()));
    }
}

/// Two blocks that share an edge alone, on the samples' planes and off them, are apart, whatever way happens to pass
/// through the edge, or told; two that overlap by a hair there, or meet by a strip of their faces, are one.
#[test]
fn blocks_that_share_an_edge_alone_are_not_joined() {
    let (x, z) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    for turn in [0.0f64, 0.3, 1.1] {
        let (c, s) = (turn.cos(), turn.sin());
        let (u, w) = (v3::add(v3::scale(x, c), v3::scale(z, s)), v3::sub(v3::scale(z, c), v3::scale(x, s)));
        for (e, g) in [(0.0, 0.0), (0.05, 0.0), (0.05, 0.05), (0.03, 0.11), (0.125, 0.0)] {
            let corner = |lap: f64| {
                let mut graph = Graph::new();
                let (x, z) = (graph.var(Var::X), graph.var(Var::Z));
                let mut face = |n: V3, d: f64, way: f64| {
                    let (a, b, d) = (graph.constant(way * n[0]), graph.constant(way * n[2]), graph.constant(way * d));
                    let (a, b) = (graph.mul(a, x), graph.mul(b, z));
                    let ab = graph.add(a, b);
                    graph.sub(ab, d)
                };
                let (a1, a2, b1, b2) = (face(u, e + lap, 1.0), face(w, g, 1.0), face(u, e, -1.0), face(w, g, -1.0));
                let (a, b) = (graph.max(a1, a2), graph.max(b1, b2));
                let root = graph.min(a, b);
                Arc::new(Tape::new(&graph, root))
            };
            let (pieces, gap) = cell(&corner(0.0), [0.0; 3], 1.0);
            assert!(gap.is_some_and(|g| g.bridge.is_some() || pieces.len() > 1), "an edge at {e}, {g}, turned {turn}: {pieces:x?}");
            let (pieces, gap) = cell(&corner(0.2), [0.0; 3], 1.0);
            assert!(gap.is_none_or(|g| g.bridge.is_none()) && pieces.len() == 1, "faces that meet at {e}, {g}, turned {turn}: {pieces:x?}");
        }
    }
}
