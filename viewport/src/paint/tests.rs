use super::*;

/// Steps written as made, each its place.
struct Code(Vec<Step>);

impl Code {
    fn at(&mut self, op: u32, a: u32, b: u32, c: u32, v: f64) -> u32 {
        self.0.push(Step { op, a, b, c, v });
        self.0.len() as u32 - 1
    }
    fn k(&mut self, v: f64) -> u32 {
        self.at(0, 0, 0, 0, v)
    }
    fn ball(&mut self, p: [u32; 3], c: [f64; 3], r: f64) -> u32 {
        let d = [0, 1, 2].map(|i| {
            let k = self.k(c[i]);
            let d = self.at(16, p[i], k, 0, 0.0);
            self.at(8, d, 0, 0, 0.0)
        });
        let s = self.at(15, d[0], d[1], 0, 0.0);
        let s = self.at(15, s, d[2], 0, 0.0);
        let l = self.at(7, s, 0, 0, 0.0);
        let r = self.k(r);
        self.at(16, l, r, 0, 0.0)
    }
}

/// Two balls, at the origin and at x = 10, each its colour and metal,
/// `paint`'s way (std.ink: the nearer's); on the first a label, a
/// polygon's half-planes, its own colour. And the balls'
/// union.
fn two_balls(t: bool, sides: u32) -> (Changing, [i32; 6], Vec<Step>) {
    let mut c = Code(Vec::new());
    let p = [c.at(1, 0, 0, 0, 0.0), c.at(2, 0, 0, 0, 0.0), c.at(if t { 4 } else { 3 }, 0, 0, 0, 0.0)];
    let a = c.ball(p, [0.0; 3], 1.0);
    let b = c.ball(p, [10.0, 0.0, 0.0], 1.0);
    let mut label = u32::MAX;
    for i in 0..sides {
        let w = i as f64 * std::f64::consts::TAU / f64::from(sides);
        let (kx, ky, k0) = (c.k(w.cos()), c.k(w.sin()), c.k(-0.4));
        let (x, y) = (c.at(17, p[0], kx, 0, 0.0), c.at(17, p[1], ky, 0, 0.0));
        let h = c.at(15, x, y, 0, 0.0);
        let h = c.at(15, h, k0, 0, 0.0);
        label = if label == u32::MAX { h } else { c.at(20, label, h, 0, 0.0) };
    }
    let (blue, white, red) = (c.k(0.25), c.k(0.75), c.k(0.5));
    let first = c.at(24, label, blue, white, 0.0);
    let cond = c.at(16, b, a, 0, 0.0);
    let colour = c.at(24, cond, red, first, 0.0);
    let (m0, m1) = (c.k(0.9), c.k(0.1));
    let metal = c.at(24, cond, m0, m1, 0.0);
    let mut shape = c.0.clone();
    shape.push(Step { op: 19, a, b, c: 0, v: 0.0 });
    (Changing::new(c.0), [colour as i32, -1, -1, metal as i32, -1, -1], shape)
}

#[test]
fn a_split_paint_gives_the_whole_paints_numbers() {
    let (f, roots, shape) = two_balls(false, 12);
    let (lo, hi) = ([-1.5f32, -1.5, -1.5], [11.5f32, 1.5, 1.5]);
    let p = paints(vec![Some((f.clone(), roots, lo, hi, shape))]).pop().unwrap().unwrap();
    let cells = p.cells.as_ref().expect("split");
    assert!(cells.leaves.len() > 2, "{cells:?}");
    assert!(cells.leaves.iter().any(|(l, _)| l.paint_steps() == 0), "some cell's paint is a constant");
    assert!(cells.leaves.iter().map(|(l, _)| l.paint_steps()).max() < Some(f.paint_steps()), "every cell's paint shorter");
    let mut s = 0x9e3779b9u32;
    let mut r = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        s as f64 / u32::MAX as f64
    };
    for _ in 0..20000 {
        let q = [lo[0] as f64 + 13.0 * r(), -1.5 + 3.0 * r(), -1.5 + 3.0 * r()].map(|v| v as f32 as f64);
        let (leaf, lr) = &cells.leaves[leaf_of(cells, q) as usize];
        let (whole, part) = (f.values(0.0, q), leaf.values(0.0, q));
        for c in 0..6 {
            if roots[c] >= 0 {
                assert_eq!(whole[roots[c] as usize], part[lr[c] as usize], "channel {c} at {q:?}");
            }
        }
    }
}

#[test]
fn a_share_keeps_its_own_paint_cells_with_the_same_colours() {
    let (f, roots, shape) = two_balls(false, 12);
    let (lo, hi) = ([-1.5f32; 3], [11.5f32, 1.5, 1.5]);
    let cache = BodyCache::new();
    let source = (f, roots, lo, hi, shape);
    let make = |to| paints_kept(vec![Some(source.clone())], Some((&cache, 1)), to, |_| false).0.pop().unwrap().unwrap();
    let (full, share) = (make(Detail::Full), make(Detail::Shared));
    assert!(!Arc::ptr_eq(full.cells.as_ref().unwrap(), share.cells.as_ref().unwrap()));
    assert!(Arc::ptr_eq(share.cells.as_ref().unwrap(), make(Detail::Shared).cells.as_ref().unwrap()));
    assert_exact_parity(&share, lo, hi, 100);
    // A first picture's: the same colours too, but never kept, for the model it stands for is cut in full.
    let empty = BodyCache::new();
    let (first, keys) = paints_kept(vec![Some(source.clone())], Some((&empty, 1)), Detail::First, |_| false);
    assert!(keys == [None] && first[0].as_ref().unwrap().cells.is_some());
    assert_exact_parity(first[0].as_ref().unwrap(), lo, hi, 100);
}

#[test]
fn a_clear_part_gets_the_same_preview_paint_even_if_a_solid_copy_comes_first() {
    // A large label that needs more than the ordinary preview budget.
    let (f, roots, shape) = two_balls(false, 192);
    let (lo, hi) = ([-1.5f32; 3], [11.5f32, 1.5, 1.5]);
    let source = (f, roots, lo, hi, shape);
    let empty = BodyCache::new();
    let pair = |clear: Option<usize>| {
        let (p, keys) = paints_kept(vec![Some(source.clone()); 2], Some((&empty, 1)), Detail::First, |i| Some(i) == clear);
        assert_eq!(keys, [None, None]);
        let [a, b] = [0, 1].map(|i| p[i].as_ref().unwrap());
        assert_exact_parity(a, lo, hi, 100);
        let cells = a.cells.as_ref().unwrap();
        assert!(Arc::ptr_eq(cells, b.cells.as_ref().unwrap()));
        cells.clone()
    };
    let clear = pair(Some(0));
    assert_eq!(clear.nodes, pair(Some(1)).nodes);
    assert!(clear.nodes.len() > pair(None).nodes.len());
}

#[test]
fn alike_paints_share_their_cells_and_a_timed_paint_is_whole() {
    let (f, roots, shape) = two_balls(false, 12);
    let (lo, hi) = ([-1.5f32; 3], [11.5f32, 1.5, 1.5]);
    let ps = paints(vec![Some((f.clone(), roots, lo, hi, shape.clone())), None, Some((f, roots, lo, hi, shape))]);
    let (a, b) = (ps[0].as_ref().unwrap(), ps[2].as_ref().unwrap());
    assert!(Arc::ptr_eq(a.cells.as_ref().unwrap(), b.cells.as_ref().unwrap()));
    let (f, roots, shape) = two_balls(true, 12);
    assert!(paints(vec![Some((f, roots, lo, hi, shape))])[0].as_ref().unwrap().cells.is_none());
}

#[test]
fn distinct_shapes_in_same_box_do_not_share_paint_cells() {
    let (f, roots, shape_a) = two_balls(false, 12);
    // Build a second shape whose surface sits only around x = 10 while keeping the exact same
    // paint formula, roots, and bounding box: its surface-pruned kd-tree must not alias `shape_a`.
    let mut c = Code(Vec::new());
    let (x, y, z) = (c.at(1, 0, 0, 0, 0.0), c.at(2, 0, 0, 0, 0.0), c.at(3, 0, 0, 0, 0.0));
    let k10 = c.k(10.0);
    let dx = c.at(16, x, k10, 0, 0.0);
    let (x2, y2, z2) = (c.at(8, dx, 0, 0, 0.0), c.at(8, y, 0, 0, 0.0), c.at(8, z, 0, 0, 0.0));
    let xy = c.at(15, x2, y2, 0, 0.0);
    let r2 = c.at(15, xy, z2, 0, 0.0);
    let r = c.at(7, r2, 0, 0, 0.0);
    let one = c.k(1.0);
    let _ = c.at(16, r, one, 0, 0.0);
    let shape_b = c.0;
    let (lo, hi) = ([-1.5f32; 3], [11.5f32, 1.5, 1.5]);
    let ps = paints(vec![Some((f.clone(), roots, lo, hi, shape_a)), Some((f, roots, lo, hi, shape_b))]);
    let (ca, cb) = (ps[0].as_ref().unwrap().cells.as_ref().unwrap(), ps[1].as_ref().unwrap().cells.as_ref().unwrap());
    assert!(!Arc::ptr_eq(ca, cb), "distinct shapes in the same box must not share surface-pruned paint trees");
    assert_ne!(ca.nodes, cb.nodes);
}

#[test]
fn sign_only_min_max_prunes_decided_branches() {
    // select(min(max(x, y - 5), x + 2), 0.25, 0.75) over x in [-1, 1], y in [-1, 1]:
    // - y - 5 is strictly negative ([-6, -4]), so inside max(..., ...) < 0 it drops.
    // - x + 2 is strictly positive ([1, 3]), so inside min(..., ...) < 0 it drops,
    //   even though its interval overlaps x ([-1, 1]) and value-based min cannot decide it.
    let mut c = Code(Vec::new());
    let x = c.at(1, 0, 0, 0, 0.0);
    let y = c.at(2, 0, 0, 0, 0.0);
    let five = c.k(5.0);
    let neg_branch = c.at(16, y, five, 0, 0.0);
    let mx = c.at(20, x, neg_branch, 0, 0.0);
    let two = c.k(2.0);
    let pos_branch = c.at(15, x, two, 0, 0.0);
    let mn = c.at(19, mx, pos_branch, 0, 0.0);
    let a = c.k(0.25);
    let b = c.k(0.75);
    let out = c.at(24, mn, a, b, 0.0);
    let roots = [out as i32, -1, -1, -1, -1, -1];
    let (pruned, pr, _) = prune(&c.0, &roots, [-1.0; 3], [1.0; 3], has_polar(&c.0));
    assert!(!pruned.iter().any(|s| s.op == 19 || s.op == 20 || s.op == 2), "expected sign-only min/max and dead y branch to be pruned: {pruned:?}");
    let whole = Changing::new(c.0);
    let part = Changing::new(pruned);
    for ix in -10..=10 {
        for iy in -10..=10 {
            let q = [ix as f64 * 0.1, iy as f64 * 0.1, 0.0];
            assert_eq!(whole.values(0.0, q)[out as usize], part.values(0.0, q)[pr[0] as usize]);
        }
    }
}

fn assert_exact_parity(paint: &Paint, lo: [f32; 3], hi: [f32; 3], random_samples: usize) {
    let cells = paint.cells.as_ref().expect("paint cells");
    let check_point = |q: [f64; 3]| {
        assert_shader_parity(paint, q.map(|x| x as f32));
        let (leaf, lr) = &cells.leaves[leaf_of(cells, q) as usize];
        let (whole, part) = (paint.f.values(0.0, q), leaf.values(0.0, q));
        for c in 0..6 {
            if paint.roots[c] >= 0 {
                let w = whole[paint.roots[c] as usize];
                let p = part[lr[c] as usize];
                assert_eq!(w.to_bits(), p.to_bits(), "channel {c} mismatch at {q:?}: whole={w:?}, leaf={p:?}");
            }
        }
    };
    // 11x11x11 uniform 3D grid across the box (1,331 deterministic points including corners/faces/center).
    for ix in 0..=10 {
        let fx = ix as f64 / 10.0;
        let x = (lo[0] as f64 + (hi[0] as f64 - lo[0] as f64) * fx) as f32 as f64;
        for iy in 0..=10 {
            let fy = iy as f64 / 10.0;
            let y = (lo[1] as f64 + (hi[1] as f64 - lo[1] as f64) * fy) as f32 as f64;
            for iz in 0..=10 {
                let fz = iz as f64 / 10.0;
                let z = (lo[2] as f64 + (hi[2] as f64 - lo[2] as f64) * fz) as f32 as f64;
                check_point([x, y, z]);
            }
        }
    }
    let mut s = 0x9e3779b9u32;
    let mut next_f64 = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        s as f64 / u32::MAX as f64
    };
    for _ in 0..random_samples {
        let q = [0, 1, 2].map(|k| (lo[k] as f64 + (hi[k] as f64 - lo[k] as f64) * next_f64()) as f32 as f64);
        check_point(q);
    }
}

#[test]
fn spill_ink_and_wide_paint_stop_without_splitting_and_preserve_exact_color() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let opts = crate::ink_open::Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() };
    for name in ["spill.ink", "wide-paint.ink"] {
        let opened = crate::ink_open::open(&base.join(name), &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
        let painted: Vec<_> = opened.shapes.parts.iter().filter(|p| p.paint.is_some()).collect();
        assert_eq!(painted.len(), 1, "{name}: expected 1 painted body");
        let part = painted[0];
        let paint = part.paint.as_ref().unwrap();
        let cells = paint.cells.as_ref().expect("unprunable large paint still builds 1-leaf Cells");
        assert_eq!(cells.nodes.len(), 1, "{name}: unprunable paint must not split into extra nodes");
        assert_eq!(cells.leaves.len(), 1, "{name}: unprunable paint must fold to 1 leaf");
        let (rebuilt, built) = split(&paint.f, &paint.roots, part.lo, part.hi, &part.formula.code, Detail::Full, false);
        assert_eq!(built, 1, "{name}: provably unprunable paint must build exactly 1 cell, got {built}");
        assert_eq!(rebuilt.unwrap().nodes.len(), 1);
        assert_exact_parity(paint, part.lo, part.hi, 3_000);
    }
}

#[test]
fn finite_error_unsimplifiable_paint_stops_early_and_preserves_exact_color() {
    // Build a >MOST-step paint whose arithmetic stays strictly inside [-PI, PI] (finite error
    // everywhere, so `can_ever_prune` returns true), yet whose `select` condition is the
    // difference of two opposite-order sums of the same sines: interval arithmetic always
    // straddles 0 on every non-empty sub-box, so no spatial cut ever simplifies either child.
    let mut c = Code(Vec::new());
    let p = [c.at(1, 0, 0, 0, 0.0), c.at(2, 0, 0, 0, 0.0), c.at(3, 0, 0, 0, 0.0)];
    let _surf = c.ball(p, [0.0; 3], 4.0);
    let shape = c.0.clone();
    let mut terms = Vec::with_capacity(160);
    for i in 0..160 {
        // |x * k + phi| <= 4.5 * 0.12 + 2.0 = 2.54 < PI, so sin error is strictly finite.
        let k = c.k(0.04 + i as f64 * 0.0005);
        let phi = c.k((i as f64 / 160.0) * 2.0 - 1.0);
        let t0 = c.at(17, p[0], k, 0, 0.0);
        let t1 = c.at(15, t0, phi, 0, 0.0);
        terms.push(c.at(11, t1, 0, 0, 0.0));
    }
    let mut sum_fwd = terms[0];
    for &t in &terms[1..] {
        sum_fwd = c.at(15, sum_fwd, t, 0, 0.0);
    }
    let mut sum_rev = *terms.last().unwrap();
    for &t in terms[..terms.len() - 1].iter().rev() {
        sum_rev = c.at(15, sum_rev, t, 0, 0.0);
    }
    let cond = c.at(16, sum_fwd, sum_rev, 0, 0.0);
    let red = c.k(0.9);
    let blue = c.k(0.1);
    let colour = c.at(24, cond, red, blue, 0.0);
    let f = Changing::new(c.0);
    assert!(f.paint_steps() > MOST, "test formula should exceed MOST ({MOST}), got {}", f.paint_steps());
    let roots = [colour as i32, -1, -1, -1, -1, -1];
    let (lo, hi) = ([-4.5f32; 3], [4.5f32; 3]);
    let (cells, built) = split(&f, &roots, lo, hi, &shape, Detail::Full, false);
    let cells = cells.expect("cells");
    assert!(built <= (1 << STALL), "unsimplifiable branch should stop at stall limit, built {built} cells");
    assert_eq!(cells.nodes.len(), 1, "unsimplifiable branch should fold back to 1 leaf");
    assert_eq!(cells.leaves.len(), 1);
    let paint = Paint { f, roots, cells: Some(Arc::new(cells)) };
    assert_exact_parity(&paint, lo, hi, 2_000);
}

#[test]
fn sincos_domain_crossing_pi_still_splits_while_strictly_outside_pi_stops() {
    // Build select(sin(x) - 0.5, branch_a, branch_b) with enough steps (> LEAF_STEPS) to split.
    let build = |lo_x: f32, hi_x: f32| {
        let mut c = Code(Vec::new());
        let p = [c.at(1, 0, 0, 0, 0.0), c.at(2, 0, 0, 0, 0.0), c.at(3, 0, 0, 0, 0.0)];
        let center_x = 0.5 * (lo_x as f64 + hi_x as f64);
        let shape_root = c.ball(p, [center_x, 0.0, 0.0], 2.0);
        let _ = shape_root;
        let shape = c.0.clone();
        // Extra ops on branch_a and branch_b so the paint exceeds LEAF_STEPS.
        let mut a = p[1];
        let mut b = p[2];
        for i in 0..16 {
            let k = c.k(0.05 * (i + 1) as f64);
            a = c.at(15, a, k, 0, 0.0);
            b = c.at(16, b, k, 0, 0.0);
        }
        let sx = c.at(11, p[0], 0, 0, 0.0);
        let half = c.k(0.5);
        let cond = c.at(16, sx, half, 0, 0.0);
        let out = c.at(24, cond, a, b, 0.0);
        let f = Changing::new(c.0);
        let roots = [out as i32, -1, -1, -1, -1, -1];
        let (lo, hi) = ([lo_x, -2.5, -2.5], [hi_x, 2.5, 2.5]);
        let paint = paints(vec![Some((f, roots, lo, hi, shape))]).pop().unwrap().unwrap();
        (paint, lo, hi)
    };
    // Case 1: [-5, 5] has mag > PI at root, yet overlaps [-PI, PI] so sub-boxes MUST split & simplify.
    let (crossing, lo1, hi1) = build(-5.0, 5.0);
    let cells1 = crossing.cells.as_ref().expect("crossing cells");
    assert!(cells1.leaves.len() > 1, "box overlapping [-PI, PI] must still split and simplify: {cells1:?}");
    assert_exact_parity(&crossing, lo1, hi1, 5_000);

    // Case 2: [4, 12] is strictly > PI everywhere, so sin(x) error is +inf on every sub-box.
    let (outside, lo2, hi2) = build(4.0, 12.0);
    let cells2 = outside.cells.as_ref().expect("outside cells");
    assert_eq!(cells2.nodes.len(), 1, "box strictly outside [-PI, PI] must not split");
    assert_eq!(cells2.leaves.len(), 1);
    assert_exact_parity(&outside, lo2, hi2, 5_000);
}

#[test]
fn painted_models_match_whole_paint_at_every_sample_point() {
    // 1. Multi-color / multi-channel real .ink model with repeated painted parts.
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let opts = crate::ink_open::Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() };
    let opened = crate::ink_open::open(&base.join("repeats/board.ink"), &opts).expect("open repeats/board.ink");
    let mut split_bodies = 0;
    for part in &opened.shapes.parts {
        if let Some(paint) = &part.paint
            && paint.cells.is_some()
        {
            split_bodies += 1;
            assert!(paint.cells.as_ref().unwrap().leaves.len() > 1, "board.ink paint should split into multiple leaves");
            assert_exact_parity(paint, part.lo, part.hi, 4_000);
        }
    }
    assert!(split_bodies > 0, "repeats/board.ink: expected at least one split painted body");

    // 2. Centered-logo box whose label straddles the origin planes x=0, y=0, z=0:
    //    forces consecutive unproductive splits along all 3 axes before shedding the label.
    let mut c = Code(Vec::new());
    let p = [c.at(1, 0, 0, 0, 0.0), c.at(2, 0, 0, 0, 0.0), c.at(3, 0, 0, 0, 0.0)];
    let _box_shape = c.ball(p, [0.0; 3], 10.0);
    let shape = c.0.clone();
    let mut label = u32::MAX;
    for i in 0..16 {
        let w = i as f64 * std::f64::consts::TAU / 16.0;
        let (kx, ky, k0) = (c.k(w.cos()), c.k(w.sin()), c.k(-0.5));
        let (x, y) = (c.at(17, p[0], kx, 0, 0.0), c.at(17, p[1], ky, 0, 0.0));
        let h = c.at(15, x, y, 0, 0.0);
        let h = c.at(15, h, k0, 0, 0.0);
        label = if label == u32::MAX { h } else { c.at(20, label, h, 0, 0.0) };
    }
    let (r_logo, r_base, b_logo, b_base) = (c.k(0.95), c.k(0.15), c.k(0.1), c.k(0.85));
    let red = c.at(24, label, r_logo, r_base, 0.0);
    let blue = c.at(24, label, b_logo, b_base, 0.0);
    let f = Changing::new(c.0);
    let roots = [red as i32, -1, blue as i32, -1, -1, -1];
    let (lo, hi) = ([-10.5f32; 3], [10.5f32; 3]);
    let paint = paints(vec![Some((f, roots, lo, hi, shape))]).pop().unwrap().unwrap();
    let cells = paint.cells.as_ref().expect("centered-logo cells");
    assert!(cells.leaves.len() > 2, "centered logo must still split past origin seams");
    assert!(cells.leaves.iter().any(|(l, _)| l.paint_steps() == 0), "away from centered logo, paint must prune to constant");
    assert_exact_parity(&paint, lo, hi, 5_000);
}

fn leaf_of(c: &Cells, p: [f64; 3]) -> u32 {
    let mut n = 0;
    loop {
        match c.nodes[n] {
            Node::Leaf(l) => return l,
            Node::Split { axis, at, left } => n = left as usize + usize::from(p[axis as usize] as f32 >= at),
        }
    }
}

fn assert_shader_parity(paint: &Paint, p: [f32; 3]) {
    let cells = paint.cells.as_ref().unwrap();
    let (leaf, roots) = &cells.leaves[leaf_of(cells, p.map(f64::from)) as usize];
    let whole = crate::interp::test_values(&paint.f, 0.0, p);
    let part = crate::interp::test_values(leaf, 0.0, p);
    for (&a, &b) in paint.roots.iter().zip(roots) {
        if a >= 0 {
            assert_eq!(whole[a as usize].to_bits(), part[b as usize].to_bits(), "at {p:?}: whole {:?}, leaf {:?}", whole[a as usize], part[b as usize]);
        }
    }
}

fn single_channel(mut c: Code, mut out: u32, lo: [f32; 3], hi: [f32; 3]) -> Paint {
    for _ in 0..LEAF_STEPS {
        out = c.at(6, out, 0, 0, 0.0);
    }
    let shape = vec![Step { op: 0, a: 0, b: 0, c: 0, v: 0.0 }];
    paints(vec![Some((Changing::new(c.0), [out as i32, -1, -1, -1, -1, -1], lo, hi, shape))]).pop().unwrap().unwrap()
}

#[test]
fn pruning_a_coordinate_keeps_shader_rounding() {
    let mut c = Code(Vec::new());
    let x = c.at(1, 0, 0, 0, 0.0);
    let one = c.k(1.0);
    let big = c.k(1e8);
    let half = c.k(0.5);
    let v = c.at(19, x, one, 0, 0.0);
    let sum = c.at(15, v, big, 0, 0.0);
    let diff = c.at(16, sum, big, 0, 0.0);
    let cond = c.at(16, diff, half, 0, 0.0);
    let out = c.at(24, cond, one, half, 0.0);
    // min(x, 1) becomes 1. In f32 the sum loses that 1; in f64 it survives.
    let paint = single_channel(c, out, [2.0; 3], [3.0; 3]);
    assert_shader_parity(&paint, [2.5; 3]);
}

#[test]
fn polar_paint_keeps_the_original_trigonometry() {
    let mut c = Code(Vec::new());
    let x = c.at(1, 0, 0, 0, 0.0);
    let y = c.at(2, 0, 0, 0, 0.0);
    let xx = c.at(8, x, 0, 0, 0.0);
    let yy = c.at(8, y, 0, 0, 0.0);
    let rr = c.at(15, xx, yy, 0, 0.0);
    let radius = c.at(7, rr, 0, 0, 0.0);
    let theta = c.at(21, y, x, 0, 0.0);
    let sector = c.at(14, theta, 0, 0, 0.0);
    let angle = c.at(16, theta, sector, 0, 0.0);
    let cos = c.at(12, angle, 0, 0, 0.0);
    let u = c.at(17, radius, cos, 0, 0.0);
    let cond = c.at(16, u, x, 0, 0.0);
    let red = c.k(1.0);
    let blue = c.k(0.25);
    let out = c.at(24, cond, red, blue, 0.0);
    // In sector zero, r*cos(theta) and x can differ by an ulp across a color boundary.
    let paint = single_channel(c, out, [1.0, 0.1, 0.0], [2.0, 1.0, 1.0]);
    for i in 1..=10 {
        for j in 1..=10 {
            assert_shader_parity(&paint, [1.0 + i as f32 * 0.1, j as f32 * 0.1, 0.0]);
        }
    }
}

#[test]
fn negative_max_operand_matters_when_its_peer_overflows() {
    let mut c = Code(Vec::new());
    let x = c.at(1, 0, 0, 0, 0.0);
    let xx = c.at(8, x, 0, 0, 0.0);
    let zero = c.k(0.0);
    let inf_times_zero = c.at(17, xx, zero, 0, 0.0);
    let neg = c.k(-1.0);
    let one = c.k(1.0);
    let min = c.at(19, one, inf_times_zero, 0, 0.0);
    let max = c.at(20, neg, inf_times_zero, 0, 0.0);
    let out = c.at(24, max, neg, zero, 0.0);
    let y = c.at(2, 0, 0, 0, 0.0);
    let nested = c.at(20, y, min, 0, 0.0);
    let other = c.at(24, nested, one, zero, 0.0);
    // max(-1, NaN) is negative but max(-1, min(1, NaN)) is positive.
    // Keep y variable over the box so that only the inner min could drop.
    for root in [out, other] {
        let paint = single_channel(Code(c.0.clone()), root, [1e20, -1.0, 0.0], [2e20, 1.0, 1.0]);
        assert_shader_parity(&paint, [1.5e20, -1.0, 0.0]);
    }
}

#[test]
fn sign_only_rewrites_can_expose_identical_select_arms() {
    let mut c = Code(Vec::new());
    let x = c.at(1, 0, 0, 0, 0.0);
    let t = c.at(13, x, 0, 0, 0.0);
    let one = c.k(1.0);
    let a = c.at(19, x, one, 0, 0.0);
    let same = c.at(24, t, a, x, 0.0);
    let inner = c.at(24, t, same, t, 0.0);
    let out = c.at(24, inner, x, one, 0.0);
    let roots = [out as i32, -1, -1, -1, -1, -1];
    let parent = prune_shared(&Arc::new(c.0), &roots, [-2.0; 3], [2.0; 3], false, true);
    let child = prune_shared(&parent.code, &parent.roots, [0.0; 3], [1.0; 3], false, true);
    assert!(parent.prunable || !child.changed, "a parent declared terminal can still lose a select");
}

#[test]
fn tiny_periodic_prunes_cannot_restart_the_entire_split_budget() {
    let mut c = Code(Vec::new());
    let x = c.at(1, 0, 0, 0, 0.0);
    let diff = c.at(16, x, x, 0, 0.0);
    let mut out = x;
    for _ in 0..MOST {
        out = c.at(6, out, 0, 0, 0.0);
    }
    // The interval for x-x shrinks with the cell width. One select falls away
    // everywhere every nine cuts, while the expensive part never shrinks.
    for depth in [27, 18, 9] {
        let threshold = c.k(3.0 * 2.0_f64.powi(-depth));
        let cond = c.at(16, diff, threshold, 0, 0.0);
        out = c.at(24, cond, out, threshold, 0.0);
    }
    let f = Changing::new(c.0);
    let shape = [Step { op: 0, a: 0, b: 0, c: 0, v: 0.0 }];
    let roots = [out as i32, -1, -1, -1, -1, -1];
    let (cells, built) = split(&f, &roots, [-1.0; 3], [1.0; 3], &shape, Detail::Full, false);
    assert!(built <= 1 << STALL, "built {built} cells for a single leaf");
    assert_eq!(cells.unwrap().nodes.len(), 1);
}

#[test]
fn zero_ties_preserve_the_side_of_the_atan2_cut() {
    for (op, zero, lo, hi) in [(19, -0.0, 0.0, 1.0), (20, 0.0, -1.0, 0.0), (19, 0.0, -1.0, 0.0), (20, -0.0, 0.0, 1.0)] {
        let mut c = Code(Vec::new());
        let x = c.at(1, 0, 0, 0, 0.0);
        let z = c.k(zero);
        let m = c.at(op, x, z, 0, 0.0);
        let neg = c.at(2, 0, 0, 0, 0.0);
        let angle = c.at(21, m, neg, 0, 0.0);
        let roots = [angle as i32, -1, -1, -1, -1, -1];
        let (pruned, lr, _) = prune(&c.0, &roots, [lo, -1.0, 0.0], [hi, -1.0, 0.0], false);
        let p = [(-zero) as f32, -1.0, 0.0];
        let whole = crate::interp::test_values(&Changing::new(c.0), 0.0, p);
        let part = crate::interp::test_values(&Changing::new(pruned), 0.0, p);
        assert_eq!(whole[angle as usize].to_bits(), part[lr[0] as usize].to_bits());
    }
}
