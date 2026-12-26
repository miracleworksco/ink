use super::geometry::Near;
use super::survey::Survey;
use super::*;

fn facets(pts: Vec<(V3, V3, f64)>) -> Surface {
    let largest = pts.iter().map(|p| p.2).fold(0.0, f64::max);
    let pairs = Blocks::new(2.0 * largest, pts.iter().map(|p| p.0));
    let cands = vec![(0..1, [0.0; 3], largest)];
    Surface { pts, pairs, pairs_by_scale: Vec::new(), cands, largest, creases: Mutex::new(Vec::new()) }
}

#[test]
fn a_kept_survey_out_of_place_is_a_miss() {
    let corner = |near: &[u32], close: &[u32]| Some(Corner { crease: Crease::within([0.0; 3], None, [0.0; 3], 1.0), near: near.into(), close: close.into() });
    let back = read_back(vec![(2, corner(&[0, 9], &[9])), (0, None)], 3, 10).expect("in place");
    assert!(back[0].as_ref().is_some_and(Option::is_none) && back[1].is_none() && back[2].as_ref().is_some_and(Option::is_some));
    assert!(read_back(vec![(3, None)], 3, 10).is_none());
    assert!(read_back(vec![(1, None), (1, None)], 3, 10).is_none());
    assert!(read_back(vec![(1, corner(&[10], &[]))], 3, 10).is_none());
    assert!(read_back(vec![(1, corner(&[0], &[10]))], 3, 10).is_none());
    let bad_bounds = Some(Corner { crease: Crease { at: [0.0; 3], along: [1.0, 0.0, 0.0], lo: 1.0, hi: -1.0 }, near: [0][..].into(), close: [0][..].into() });
    assert!(read_back(vec![(1, bad_bounds)], 3, 10).is_none());
    let bad_nan = Some(Corner { crease: Crease { at: [0.0; 3], along: [1.0, 0.0, 0.0], lo: f64::NAN, hi: 0.0 }, near: [0][..].into(), close: [0][..].into() });
    assert!(read_back(vec![(1, bad_nan)], 3, 10).is_none());
}

#[test]
fn a_slot_s_walls_facing_each_other_are_no_corner_and_hide_none_beside_them() {
    let up = [0.0, 1.0, 0.0];
    let mut pts = vec![([0.0, 0.25, 0.0], [1.0, 0.0, 0.0], 1.0)];
    for k in 0..4 {
        let along = 0.25 + 0.5 * k as f64;
        pts.push(([1.0, along, 0.0], [-1.0, 0.0, 0.0], 1.0));
        pts.push(([0.0, along + 0.5, 0.0], [1.0, 0.0, 0.0], 1.0));
    }
    pts.extend([([0.25, 0.0, 0.0], up, 1.0), ([0.75, 0.0, 0.0], up, 1.0)]);
    let (_, turn, x, _) = facets(pts).sharpest(0).expect("the wall's foot is a corner");
    assert!((turn - std::f64::consts::FRAC_PI_2).abs() < 1e-9, "turn {turn}");
    assert!(v3::norm(x) < 1e-9, "the corner at the wall's foot, not {x:?}");
}

#[test]
fn a_drafted_slot_s_walls_are_no_corner_and_hide_none_beside_them() {
    let d = 2f64.to_radians();
    let (left, right) = ([-d.sin(), d.cos(), 0.0], [d.sin(), d.cos(), 0.0]);
    let (nl, nr) = ([d.cos(), d.sin(), 0.0], [-d.cos(), d.sin(), 0.0]);
    let mut pts = vec![(v3::scale(left, 0.25), nl, 1.0)];
    for k in 0..4 {
        let along = 0.25 + 0.5 * k as f64;
        pts.push((v3::add([1.0, 0.0, 0.0], v3::scale(right, along)), nr, 1.0));
        pts.push((v3::scale(left, along + 0.5), nl, 1.0));
    }
    pts.extend([([0.25, 0.0, 0.0], [0.0, 1.0, 0.0], 1.0), ([0.75, 0.0, 0.0], [0.0, 1.0, 0.0], 1.0)]);
    let (_, turn, x, _) = facets(pts).sharpest(0).expect("the wall's foot is a corner");
    assert!((turn - (std::f64::consts::FRAC_PI_2 - d)).abs() < 1e-9, "turn {turn}");
    assert!(v3::norm(x) < 1e-9, "the corner at the wall's foot, not {x:?}");
}

#[test]
fn a_candidate_s_points_paired_from_their_block_s_neighbours_pair_as_each_alone() {
    let mut seed = 7u64;
    let mut r = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let tilt = v3::unit([0.2, 1.0, 0.1]);
    let mut pts: Vec<(V3, V3, f64)> = Vec::new();
    for _ in 0..3000 {
        let (a, b) = (6.0 * r() - 3.0, 6.0 * r() - 3.0);
        // A floor and a wall meeting in a crease, both sampled on a coarse grid so turns tie.
        let (p, n) = if r() < 0.5 { ([a, 0.0, b], tilt) } else { ([0.0, a.abs(), b], [1.0, 0.0, 0.0]) };
        pts.push((p.map(|v| (v * 8.0).round() / 8.0), n, 0.5));
    }
    let cell_of = |p: &(V3, V3, f64)| p.0.map(|v| (v / p.2).floor() as i64);
    pts.sort_by_key(cell_of);
    let mut cands: Vec<(std::ops::Range<usize>, V3, f64)> = Vec::new();
    for i in 0..pts.len() {
        match cands.last_mut() {
            Some(c) if cell_of(&pts[c.0.start]) == cell_of(&pts[i]) => c.0.end = i + 1,
            _ => cands.push((i..i + 1, [0.0; 3], 0.5)),
        }
    }
    let pairs = Blocks::new(1.0, pts.iter().map(|p| p.0));
    let n = cands.len();
    let surface = Surface { pts, pairs, pairs_by_scale: Vec::new(), cands, largest: 0.5, creases: Mutex::new(Vec::new()) };
    let scalar_corner = |i: usize| -> Option<(f64, V3, Option<V3>)> {
        let (p, n, own) = surface.pts[i];
        let far = 4.0 * own * own * (1.0 + 1e-9);
        surface
            .pairs
            .near(p)
            .filter_map(|j| {
                let (q, m, _) = surface.pts[j];
                let d = v3::sub(q, p);
                if v3::dot(d, d) > far {
                    return None;
                }
                let (up, down) = (v3::dot(d, n), -v3::dot(d, m));
                if !(up > 0.0 && down > 0.0) {
                    return None;
                }
                let cos = v3::dot(n, m).clamp(-1.0, 1.0);
                if cos <= -0.99 {
                    return None;
                }
                let s = v3::norm(d);
                let turn = cos.acos();
                if !(up + down >= 0.5 * turn.min(std::f64::consts::FRAC_PI_2).sin() * s && turn > 2.0 * (0.5 * s / (crate::RESOLVED_RADIUS_CELLS * own)).min(1.0).asin()) {
                    return None;
                }
                let mid = v3::scale(v3::add(p, q), 0.5);
                let (rp, rq, det) = (-0.5 * v3::dot(n, d), 0.5 * v3::dot(m, d), 1.0 - cos * cos);
                let x = v3::add(mid, v3::add(v3::scale(n, (rp - cos * rq) / det), v3::scale(m, (rq - cos * rp) / det)));
                Some((turn, if v3::norm(v3::sub(x, mid)) <= s { x } else { mid }, v3::direction(v3::cross(n, m))))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let (mut cornered, mut tied) = (0, 0);
    for c in 0..n {
        let alone: Vec<(usize, f64, V3, Option<V3>)> = surface.cands[c].0.clone().filter_map(|i| scalar_corner(i).map(|(turn, x, along)| (i, turn, x, along))).collect();
        tied += alone.iter().filter(|a| alone.iter().filter(|b| b.1 == a.1).count() > 1).count();
        let bits = |t: Option<(usize, f64, V3, Option<V3>)>| t.map(|(i, turn, x, along)| (i, turn.to_bits(), x.map(f64::to_bits), along.map(|a| a.map(f64::to_bits))));
        let shared = surface.sharpest(c);
        cornered += usize::from(shared.is_some());
        assert_eq!(bits(shared), bits(alone.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))), "candidate {c}");
    }
    assert!(cornered > 20 && tied > 20, "{cornered} candidates cornered, {tied} tied");

    // Adjacent floats right at the distance (`far`) and facing (`up > 0`, `down > 0`) cutoffs;
    // compare every neighbor's prefilter bit (not just the winning corner) against scalar math.
    let own = 0.5_f64;
    let far = 4.0 * own * own * (1.0 + 1e-9);
    let far_d = far.sqrt();
    let tiny = 0.0_f64.next_up();
    let edge_pts = vec![
        ([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], own),
        ([far_d.next_down() * 0.6, far_d.next_down() * 0.8, 0.0], [-1.0, 0.0, 0.0], own),
        ([far_d.next_up() * 0.6, far_d.next_up() * 0.8, 0.0], [-1.0, 0.0, 0.0], own),
        ([0.2, 0.0, 0.0], [-1.0, 0.0, 0.0], own),
        ([0.2, tiny, 0.0], [-1.0, 0.0, 0.0], own),
        ([0.0, 0.2, 0.0], [-1.0, 0.0, 0.0], own),
        ([tiny, 0.2, 0.0], [-1.0, 0.0, 0.0], own),
    ];
    let pairs = Blocks::new(1.0, edge_pts.iter().map(|p| p.0));
    let edge_surface = Surface { pts: edge_pts, pairs, pairs_by_scale: Vec::new(), cands: vec![(0..1, [0.0; 3], own)], largest: own, creases: Mutex::new(Vec::new()) };
    let mut near = Near::default();
    near.fill(edge_surface.pairs.near(edge_surface.pts[0].0).map(|j| (edge_surface.pts[j].0, edge_surface.pts[j].1)));
    let mut facing = Vec::new();
    let got = edge_surface.corner(0, &near, &mut facing, crate::RESOLVED_RADIUS_CELLS);
    let (p0, n0, _) = edge_surface.pts[0];
    let scalar_facing: Vec<bool> = edge_surface
        .pairs
        .near(p0)
        .map(|j| {
            let (q, m, _) = edge_surface.pts[j];
            let d = v3::sub(q, p0);
            v3::dot(d, d) <= far && v3::dot(d, n0) > 0.0 && -v3::dot(d, m) > 0.0
        })
        .collect();
    assert_eq!(facing, scalar_facing, "per-neighbor prefilter bits at cutoff");
    assert!(facing.iter().any(|&b| b) && facing.iter().any(|&b| !b), "cutoff test must exercise both sides");
    let want = {
        let (p, n, own) = edge_surface.pts[0];
        edge_surface
            .pairs
            .near(p)
            .filter_map(|j| {
                let (q, m, _) = edge_surface.pts[j];
                let d = v3::sub(q, p);
                if v3::dot(d, d) > far {
                    return None;
                }
                let (up, down) = (v3::dot(d, n), -v3::dot(d, m));
                if !(up > 0.0 && down > 0.0) {
                    return None;
                }
                let cos = v3::dot(n, m).clamp(-1.0, 1.0);
                if cos <= -0.99 {
                    return None;
                }
                let s = v3::norm(d);
                let turn = cos.acos();
                if !(up + down >= 0.5 * turn.min(std::f64::consts::FRAC_PI_2).sin() * s && turn > 2.0 * (0.5 * s / (crate::RESOLVED_RADIUS_CELLS * own)).min(1.0).asin()) {
                    return None;
                }
                let mid = v3::scale(v3::add(p, q), 0.5);
                let (rp, rq, det) = (-0.5 * v3::dot(n, d), 0.5 * v3::dot(m, d), 1.0 - cos * cos);
                let x = v3::add(mid, v3::add(v3::scale(n, (rp - cos * rq) / det), v3::scale(m, (rq - cos * rp) / det)));
                Some((turn, if v3::norm(v3::sub(x, mid)) <= s { x } else { mid }, v3::direction(v3::cross(n, m))))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let bits3 = |t: Option<(f64, V3, Option<V3>)>| t.map(|(turn, x, along)| (turn.to_bits(), x.map(f64::to_bits), along.map(|a| a.map(f64::to_bits))));
    assert_eq!(bits3(got), bits3(want));
}

#[test]
fn sharpest_bounded_matches_canonical_order_across_scales() {
    let mut state = 0x517C_C1B7_2722_0A95u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 11) as f64 / ((1u64 << 53) as f64)
    };
    let mut pts: Vec<(V3, V3, f64)> = (0..600)
        .map(|k| {
            let own = if k % 3 == 0 { 0.25 } else { 1.0 };
            let p = [next() * 3.0, next() * 3.0, next() * 3.0];
            let raw = [next() * 2.0 - 1.0, next() * 2.0 - 1.0, next() * 2.0 - 1.0];
            let n = v3::direction(raw).unwrap_or([1.0, 0.0, 0.0]);
            (p, n, own)
        })
        .collect();
    pts.sort_by(|a, b| a.0.map(|v| (v / a.2).floor() as i64).cmp(&b.0.map(|v| (v / b.2).floor() as i64)).then(a.2.to_bits().cmp(&b.2.to_bits())));
    let mut cands: Vec<(std::ops::Range<usize>, V3, f64)> = Vec::new();
    for (i, &(p, _, own)) in pts.iter().enumerate() {
        let cell = p.map(|v| (v / own).floor() as i64);
        match cands.last_mut() {
            Some(r) if pts[r.0.start].0.map(|v| (v / r.2).floor() as i64) == cell && r.2.to_bits() == own.to_bits() => r.0.end = i + 1,
            _ => cands.push((i..i + 1, cell.map(|k| (k as f64 + 0.5) * own), own)),
        }
    }
    let pairs = Blocks::new(2.0, pts.iter().map(|p| p.0));
    let fine_bin = (4.0 * 0.25_f64 * 0.25 * (1.0 + 1e-9)).sqrt().next_up();
    let pairs_by_scale = vec![(0.25_f64.to_bits(), Blocks::new(fine_bin, pts.iter().map(|p| p.0)))];
    let n = cands.len();
    let surface = Surface { pts, pairs, pairs_by_scale, cands, largest: 1.0, creases: Mutex::new(Vec::new()) };
    let brute = |i: usize| -> Option<(f64, V3, Option<V3>)> {
        let (p, n, own) = surface.pts[i];
        let far = 4.0 * own * own * (1.0 + 1e-9);
        (0..surface.pts.len())
            .filter_map(|j| {
                let (q, m, _) = surface.pts[j];
                let d = v3::sub(q, p);
                if v3::dot(d, d) > far {
                    return None;
                }
                let (up, down) = (v3::dot(d, n), -v3::dot(d, m));
                if !(up > 0.0 && down > 0.0) {
                    return None;
                }
                let cos = v3::dot(n, m).clamp(-1.0, 1.0);
                if cos <= -0.99 {
                    return None;
                }
                let s = v3::norm(d);
                let turn = cos.acos();
                if !(up + down >= 0.5 * turn.min(std::f64::consts::FRAC_PI_2).sin() * s && turn > 2.0 * (0.5 * s / (crate::RESOLVED_RADIUS_CELLS * own)).min(1.0).asin()) {
                    return None;
                }
                let mid = v3::scale(v3::add(p, q), 0.5);
                let (rp, rq, det) = (-0.5 * v3::dot(n, d), 0.5 * v3::dot(m, d), 1.0 - cos * cos);
                let x = v3::add(mid, v3::add(v3::scale(n, (rp - cos * rq) / det), v3::scale(m, (rq - cos * rp) / det)));
                Some((turn, if v3::norm(v3::sub(x, mid)) <= s { x } else { mid }, v3::direction(v3::cross(n, m))))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let bits = |t: Option<(usize, f64, V3, Option<V3>)>| t.map(|(i, turn, x, along)| (i, turn.to_bits(), x.map(f64::to_bits), along.map(|a| a.map(f64::to_bits))));
    let mut cornered = 0;
    for c in 0..n {
        let want = surface.cands[c].0.clone().filter_map(|i| brute(i).map(|(turn, x, along)| (i, turn, x, along))).max_by(|a, b| a.1.total_cmp(&b.1));
        let got = surface.sharpest(c);
        cornered += usize::from(got.is_some());
        assert_eq!(bits(got), bits(want), "candidate {c}");
    }
    assert!(cornered > 10, "expected corners across scales, got {cornered}");
}

#[test]
fn heights_while_keeps_overflowing_midpoint_brackets_live() {
    use ink_core::graph::{Graph, Var};
    // At x = 1e308, `a[0] + b[0]` overflows to +inf so midpoint(e)[0] is +inf and height
    // evaluates `0.0 * inf = NaN`; bounds must fall back to NaN and match exhaustive heights.
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let tape = Arc::new(Tape::new(&g, z));
    let ctx = Ctx::new(0.0, Vec::new());
    let survey = Survey::plain(tape, &ctx, 0.1, 0.1);
    let at = [([1e308, 0.0, 0.0], [0.0, 0.0, 1.0]), ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0])];
    let full = survey.concave(&at, 0.1, 4);
    let pruned = survey.concave_most(&at, 0.1, 4, 1, 0);
    for (i, (f, p)) in full.iter().zip(&pruned).enumerate() {
        if let Some(p) = p {
            assert_eq!(p.0.to_bits(), f.0.to_bits(), "point {i}");
        }
    }
    // Exhaustive heights_while with a pruning callback must never drop an overflowing line.
    let lines = [([1e308, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], 0.1)];
    let h_full = survey.heights(&lines);
    let mut saw_nan_bound = false;
    let h_while = survey.heights_while(&lines, |b, _| {
        if b[0].0.is_nan() && b[0].1.is_nan() {
            saw_nan_bound = true;
        }
    });
    assert!(saw_nan_bound, "overflowing bracket must emit NaN bounds");
    assert_eq!(h_while[0].to_bits(), h_full[0].to_bits());
}

#[test]
fn a_point_between_a_crease_s_points_is_as_far_from_it_as_from_the_crease() {
    let cell = |p: V3| p.map(|v| (v / 2.0).floor() as i64);
    for along in [[1.0, 0.0, 0.0], [0.6, 0.8, 0.0], [0.48, 0.6, 0.64]] {
        let mut cells: Vec<([i64; 3], Vec<f64>)> = Vec::new();
        for j in 0..20000 {
            let t = 24.0 * j as f64 / 20000.0;
            let k = cell(v3::add(v3::scale(along, t), [0.1; 3]));
            match cells.last_mut() {
                Some(c) if c.0 == k => c.1.push(t),
                _ => cells.push((k, vec![t])),
            }
        }
        let creases: Vec<Crease> = cells
            .iter()
            .enumerate()
            .map(|(n, (k, ts))| {
                let at = v3::add(v3::scale(along, ts[(n * 7919) % ts.len()]), [0.1; 3]);
                Crease::within(at, Some(along), k.map(|v| (v as f64 + 0.5) * 2.0), 2.0)
            })
            .collect();
        for j in 0..400 {
            let t = 4.0 + 12.0 * j as f64 / 400.0;
            let off = v3::scale(v3::direction(v3::cross(along, [0.0, 0.0, 1.0])).unwrap_or([0.0, 1.0, 0.0]), 3.9);
            let p = v3::add(v3::add(v3::scale(along, t), [0.1; 3]), off);
            let d = creases.iter().map(|c| c.distance(p)).fold(f64::INFINITY, f64::min);
            assert!((d - 3.9).abs() < 1e-9, "{along:?} at {t}: {d}");
        }
    }
}

#[test]
fn a_crease_s_piece_ends_with_the_cell_that_found_it() {
    let c = Crease::within([0.3, 1.0, 1.0], Some([1.0, 0.0, 0.0]), [1.0, 1.0, 1.0], 2.0);
    assert!((c.distance([6.0, 1.0, 1.0]) - 4.0).abs() < 1e-12 && (c.distance([-3.0, 1.0, 1.0]) - 3.0).abs() < 1e-12);
    let c = Crease::within([-0.5, 1.0, 1.0], Some([1.0, 0.0, 0.0]), [1.0, 1.0, 1.0], 2.0);
    assert!((c.lo, c.hi) == (0.5, 2.5), "{c:?}");
    let c = Crease::within([3.0, 1.0, 1.0], Some([1.0, 0.0, 0.0]), [1.0, 1.0, 1.0], 2.0);
    assert!((c.lo, c.hi) == (-3.0, -1.0) && (c.distance([3.0, 1.0, 1.0]) - 1.0).abs() < 1e-12, "{c:?}");
    let c = Crease::within([0.3, 5.0, 1.0], Some([1.0, 0.0, 0.0]), [1.0, 1.0, 1.0], 2.0);
    assert!((c.lo, c.hi) == (0.0, 0.0), "{c:?}");
    let r = 6.0;
    let mut most = 0.0f64;
    for i in -4..4 {
        for j in -4..4 {
            let ctr = [2.0 * i as f64 + 1.0, 2.0 * j as f64 + 1.0, 0.0];
            let th = ctr[1].atan2(ctr[0]);
            let at = [r * th.cos(), r * th.sin(), 0.0];
            if (0..2).any(|a| (at[a] - ctr[a]).abs() > 1.0) {
                continue;
            }
            let c = Crease::within(at, Some([-th.sin(), th.cos(), 0.0]), ctr, 2.0);
            for t in [c.lo, c.hi] {
                most = most.max(v3::norm(v3::add(c.at, v3::scale(c.along, t))) - r);
            }
        }
    }
    assert!(most > 0.0 && most < 0.5 * 0.325, "{most}");
}

#[test]
fn load_passes_a_corner_only_within_its_margin_of_its_piece() {
    let crease = Crease::within([0.5, 0.0, 0.0], Some([1.0, 0.0, 0.0]), [0.5, 0.0, 0.0], 1.0);
    assert!((crease.box_gap([0.5, 0.0, 3.0], 0.5) - 2.5).abs() < 1e-9);
    let off = (1.5f64 / 2f64.sqrt()) + 0.5;
    assert!((crease.box_gap([1.0 + off, 0.0, off], 0.5) - 1.5).abs() < 1e-9);
    let corner = about(crease, 2.0, [(0, ([0.5, 0.0, 3.0], 1.0)), (1, ([1.0 + off, 0.0, off], 1.0)), (2, ([0.5, 0.0, 9.0], 1.0))].into_iter());
    assert_eq!((&corner.near[..], &corner.close[..]), (&[0, 1][..], &[1][..]));
    let loads = |loaded: Vec<bool>| Loads { loaded, order: Vec::new(), relevant: Vec::new() };
    assert!(!corner.loaded(&loads(vec![true, false, true])) && corner.loaded(&loads(vec![false, true, false])));
}

#[test]
fn a_box_s_gap_from_a_crease_s_piece_is_exact() {
    let mut seed = 12345u64;
    let mut r = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    for _ in 0..300 {
        let at = [3.0 * r(), 3.0 * r(), 3.0 * r()];
        let along = v3::direction([r(), r(), if r() > 0.5 { 0.0 } else { r() }]).unwrap_or([1.0, 0.0, 0.0]);
        let (a, b) = (2.0 * r(), 2.0 * r());
        let c = Crease { at, along, lo: a.min(b), hi: a.max(b) };
        let (ctr, half) = ([r(), r(), r()], 0.1 + r().abs());
        let at_t = |t: f64| {
            let p = v3::add(c.at, v3::scale(c.along, t));
            (0..3).map(|k| ((p[k] - ctr[k]).abs() - half).max(0.0).powi(2)).sum::<f64>().sqrt()
        };
        let sampled = (0..=20000).map(|j| at_t(c.lo + (c.hi - c.lo) * j as f64 / 20000.0)).fold(f64::INFINITY, f64::min);
        let gap = c.box_gap(ctr, half);
        assert!(gap <= sampled + 1e-12 && sampled - gap <= (c.hi - c.lo) / 20000.0 + 1e-12, "{c:?} {ctr:?} {half}: {gap} {sampled}");
    }
    let p = Crease::within([0.0, 0.0, 3.0], None, [0.0; 3], 1.0);
    assert!((p.box_gap([0.0; 3], 0.5) - 2.5).abs() < 1e-12);
    let c = Crease { at: [-5.0, 0.2, 0.3], along: [1.0, 0.0, 0.0], lo: 0.0, hi: 10.0 };
    assert_eq!(c.box_gap([0.0; 3], 0.5), 0.0);
}

#[test]
fn a_strength_not_above_0_or_not_a_number_takes_load_to_pass_and_a_read_not_a_number_is_unbounded() {
    assert!(over(1.0, f64::NAN).is_infinite() && over(1.0, 0.0).is_infinite() && over(0.0, -1.0).is_infinite());
    assert_eq!(over(2.0, 4.0), 0.5);
    assert!(most([1.0, f64::NAN, 2.0].into_iter()).is_infinite());
    assert_eq!(most([1.0, 3.0, 2.0].into_iter()), 3.0);
    assert_eq!(most(std::iter::empty()), 0.0);
    assert!(used(1.0, 0.0, Some(250.0)).is_infinite() && used(1.0, f64::NAN, Some(250.0)).is_infinite() && used(1.0, 250.0, Some(0.0)).is_infinite());
    assert!(used(f64::NAN, 250.0, Some(250.0)).is_infinite());
    assert_eq!(used(2.0, 4.0, Some(1.0)), 2.0);
    assert_eq!(used(2.0, 1.0, Some(4.0)), 2.0);
    assert_eq!(used(2.0, 4.0, None), 0.5);
    assert_eq!(most_share([(1e-12, 1.0), (0.5, 1.0)].into_iter()), 0.5);
    assert_eq!(most_share([(1e-12, 1.0), (1e-12, 1.0)].into_iter()), 0.0);
}

#[test]
fn a_cell_whose_strain_is_not_a_number_carries_load_and_noise_none() {
    assert!(load_share(f64::NAN, 1.0).is_infinite() && load_share(f64::INFINITY, 1.0).is_infinite());
    assert_eq!(load_share(1.6e-14, 1.0), 0.0);
    assert!(load_share(1.2e-5, 1.0) > 0.0);
    assert_eq!(load_share(0.0, 0.0), 0.0);
}

/// A round counts by its radius in cells, less the larger it is and without a step, over the worst reads known.
#[test]
fn a_round_counts_by_its_radius_in_cells() {
    let times = super::round_under_read;
    let worst = [(0.5, 2.79), (0.65, 2.97), (0.8, 2.23), (1.0, 2.62), (1.2, 2.21), (1.457, 2.03), (1.7, 1.87), (2.0, 1.64), (2.5, 1.47), (3.0, 1.19), (4.0, 1.12), (6.0, 1.03)];
    for (cells, read) in worst {
        assert!(times(cells) > 1.04 * read, "{cells} cells: {} for {read}", times(cells));
    }
    let all: Vec<f64> = (4..=120).map(|k| times(0.05 * f64::from(k))).collect();
    assert!(all.windows(2).all(|w| w[1] < w[0] && w[1] > 0.88 * w[0]) && all[all.len() - 1] < 1.1, "{all:?}");
}
