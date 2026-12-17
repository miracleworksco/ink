use super::*;
use crate::eval::{eval_grads, eval_interval, eval_points};
use crate::graph::Graph;
use crate::tape::BOTH;

#[test]
fn affine_prunes_dominated_smooth_arcs_exactly() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    // Envelope of 16 circles with centres slightly offset around the origin,
    // mimicking neighbouring tangent arcs along a glyph outline.
    let mut terms = Vec::new();
    for k in 0..16 {
        let th = k as f64 * std::f64::consts::TAU / 16.0;
        let (cx, cy, r) = (0.35 * th.cos(), 0.35 * th.sin(), 0.65);
        let cx = g.constant(cx);
        let cy = g.constant(cy);
        let r = g.constant(r);
        let dx = g.sub(x, cx);
        let dy = g.sub(y, cy);
        let dx2 = g.un(UnOp::Square, dx);
        let dy2 = g.un(UnOp::Square, dy);
        let sum = g.add(dx2, dy2);
        let dist = g.un(UnOp::Sqrt, sum);
        terms.push(g.sub(dist, r));
    }
    let root = terms.into_iter().reduce(|a, b| g.max(a, b)).expect("terms");
    let tape = Tape::new(&g, root);
    assert!(tape.affine_eligible());

    let ctx = Ctx::new(0.0, Vec::new());
    let b = [I::new(0.95, 1.05), I::new(-0.05, 0.05), I::new(-1.0, 1.0)];
    let mut ch = vec![BOTH; tape.len()];
    let r = eval_interval(&tape, &ctx, b, Some(&mut ch));
    let sub = tape.simplify(&ch);
    assert!(sub.len() < tape.len() / 2, "expected affine pruning: {} vs {}", sub.len(), tape.len());

    let mut pts = Vec::new();
    for ix in 0..5 {
        for iy in 0..5 {
            let px = b[0].lo + (b[0].hi - b[0].lo) * (ix as f64 / 4.0);
            let py = b[1].lo + (b[1].hi - b[1].lo) * (iy as f64 / 4.0);
            pts.push([px, py, 0.0]);
        }
    }
    let (mut va, mut vb) = (Vec::new(), Vec::new());
    eval_points(&tape, &ctx, &pts, &mut va);
    eval_points(&sub, &ctx, &pts, &mut vb);
    let ga = eval_grads(&tape, &ctx, &pts);
    let gb = eval_grads(&sub, &ctx, &pts);
    for k in 0..pts.len() {
        assert!(r.contains(va[k]), "bound {r:?} missed {}", va[k]);
        assert_eq!(va[k].to_bits(), vb[k].to_bits());
        for j in 0..4 {
            assert!((ga[k][j] - gb[k][j]).abs() <= 1e-12);
        }
    }
}

/// Pad a jump-free expression so it satisfies `Tape::affine_eligible()` without changing its value.
fn pad_for_affine(g: &mut Graph, target: crate::graph::NodeId) -> crate::graph::NodeId {
    let z = g.var(Var::Z);
    let c0 = g.constant(-1e300);
    let mut floor = g.add(z, c0);
    for k in 1..13 {
        let c = g.constant(-1e300 * (1.0 + k as f64 * 0.01));
        let term = g.add(z, c);
        floor = g.max(floor, term);
    }
    g.max(target, floor)
}

#[test]
fn affine_overflow_does_not_drop_infinite_branch() {
    use crate::eval::{ParamSpans, eval_point};

    // 1. Overflow in product scaling: max(0.25 * (x * y), 6e307) over x in [-1e308, 1e308], y in [0, 2].
    // 2. Same expression over x in [-0.8e308, 0.8e308], y in [-0.3, 2.3], where mul's intermediate
    //    g and e are individually finite while bounds() overflows to [-inf, +inf].
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let prod = g.mul(x, y);
    let q = g.constant(0.25);
    let scaled = g.mul(q, prod);
    let c = g.constant(6e307);
    let m = g.max(scaled, c);
    let root = pad_for_affine(&mut g, m);
    let tape = Tape::new(&g, root);
    assert!(tape.affine_eligible());

    let ctx = Ctx::new(0.0, Vec::new());
    for (b, pt) in
        [([I::new(-1e308, 1e308), I::new(0.0, 2.0), I::point(0.0)], [1e308, 2.0, 0.0]), ([I::new(-0.8e308, 0.8e308), I::new(-0.3, 2.3), I::point(0.0)], [0.8e308, 2.3, 0.0])]
    {
        let mut ch = vec![BOTH; tape.len()];
        let bound = eval_interval(&tape, &ctx, b, Some(&mut ch));
        let mut ch_aff = vec![BOTH; tape.len()];
        let mut scratch = vec![I::point(0.0); tape.nslots];
        let bound_aff = eval_interval_affine(&tape, &ctx, b, Some(&mut ch_aff), &mut scratch);
        assert_eq!((bound.lo.to_bits(), bound.hi.to_bits()), (bound_aff.lo.to_bits(), bound_aff.hi.to_bits()));
        assert_eq!(ch, ch_aff);
        let sub = tape.simplify(&ch);
        let full_v = eval_point(&tape, &ctx, pt);
        let sub_v = eval_point(&sub, &ctx, pt);
        assert_eq!(full_v, f64::INFINITY, "expected pointwise +inf at {pt:?}");
        assert!(bound.contains(full_v), "bound {bound:?} missed +inf for box {b:?}");
        assert_eq!(sub_v, full_v, "pruned tape dropped +inf branch for box {b:?}");
    }

    // 3. Add overflow with finite parts: x + p where x in [-1e308, 1e308], p in [-1e308, 1e308].
    let mut g = Graph::new();
    let (x, p) = (g.var(Var::X), g.var(Var::Param(0)));
    let sum = g.add(x, p);
    let q = g.constant(0.25);
    let scaled = g.mul(q, sum);
    let c = g.constant(6e307);
    let m = g.max(scaled, c);
    let root = pad_for_affine(&mut g, m);
    let tape = Tape::new(&g, root);
    assert!(tape.affine_eligible());

    let mut ctx_span = Ctx::new(0.0, vec![1e308]);
    ctx_span.p_spans = ParamSpans::new([(0, (-1e308, 1e308))]);
    let b = [I::new(-1e308, 1e308), I::point(0.0), I::point(0.0)];
    let mut ch = vec![BOTH; tape.len()];
    let bound = eval_interval(&tape, &ctx_span, b, Some(&mut ch));
    let mut ch_aff = vec![BOTH; tape.len()];
    let mut scratch = vec![I::point(0.0); tape.nslots];
    let bound_aff = eval_interval_affine(&tape, &ctx_span, b, Some(&mut ch_aff), &mut scratch);
    assert_eq!((bound.lo.to_bits(), bound.hi.to_bits()), (bound_aff.lo.to_bits(), bound_aff.hi.to_bits()));
    assert_eq!(ch, ch_aff);
    let sub = tape.simplify(&ch);
    let ctx_pt = Ctx::new(0.0, vec![1e308]);
    let pt = [1e308, 0.0, 0.0];
    let full_v = eval_point(&tape, &ctx_pt, pt);
    let sub_v = eval_point(&sub, &ctx_pt, pt);
    assert_eq!(full_v, f64::INFINITY);
    assert!(bound.contains(full_v), "bound {bound:?} missed +inf on add overflow");
    assert_eq!(sub_v, full_v, "pruned tape dropped +inf branch on add overflow");

    // 4. Coord near f64::MAX: max(0.25 * (x + y), 6e307) over [-f64::MAX, f64::MAX].
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let sum = g.add(x, y);
    let q = g.constant(0.25);
    let scaled = g.mul(q, sum);
    let c = g.constant(6e307);
    let m = g.max(scaled, c);
    let root = pad_for_affine(&mut g, m);
    let tape = Tape::new(&g, root);
    assert!(tape.affine_eligible());

    let b = [I::new(-f64::MAX, f64::MAX), I::new(-f64::MAX, f64::MAX), I::point(0.0)];
    let mut ch = vec![BOTH; tape.len()];
    let bound = eval_interval(&tape, &ctx, b, Some(&mut ch));
    let sub = tape.simplify(&ch);
    let pt = [f64::MAX, f64::MAX, 0.0];
    let full_v = eval_point(&tape, &ctx, pt);
    let sub_v = eval_point(&sub, &ctx, pt);
    assert_eq!(full_v, f64::INFINITY);
    assert!(bound.contains(full_v), "bound {bound:?} missed +inf on f64::MAX coord");
    assert_eq!(sub_v, full_v, "pruned tape dropped +inf branch on f64::MAX coord");
}

#[test]
fn affine_randomized_soundness() {
    use crate::eval::ParamSpans;
    use crate::graph::NodeId;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn uf(&mut self, lo: f64, hi: f64) -> f64 {
            let t = ((self.next() >> 11) as f64) / ((1u64 << 53) as f64);
            lo + (hi - lo) * t
        }
    }
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);

    let mut total_tapes = 0usize;
    let mut total_boxes = 0usize;
    let mut pruned_boxes = 0usize;
    let mut overflow_boxes = 0usize;
    let mut ops_seen = [false; 15];

    for case in 0..80usize {
        let huge = case >= 55;
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let t = g.var(Var::T);
        let p0 = g.var(Var::Param(0));
        let mut spatial: Vec<NodeId> = vec![x, y, z];
        let mut pool: Vec<NodeId> = vec![x, y, z, t, p0];
        // Seed with a few constants covering normal, tiny, and near-overflow magnitudes.
        for k in 0..5 {
            let c = if huge && k < 2 {
                let mag = match rng.next() % 5 {
                    0 => 1e154,
                    1 => 1e307,
                    2 => 6e307,
                    3 => 0.25,
                    _ => 2.5,
                };
                if rng.next() & 1 == 0 { mag } else { -mag }
            } else {
                match rng.next() % 5 {
                    0 => 0.25,
                    1 => -0.5,
                    2 => 1.5,
                    3 => 3.0,
                    _ => rng.uf(-2.5, 2.5),
                }
            };
            pool.push(g.constant(c));
        }

        let steps = 45 + (rng.next() % 75) as usize;
        let mut root = x;
        for step in 0..steps {
            // Guarantee every required op appears regularly across the suite.
            let kind = if step < 15 { step } else { (rng.next() % 15) as usize };
            let a = spatial[(rng.next() as usize) % spatial.len()];
            let b = pool[(rng.next() as usize) % pool.len()];
            let b_spatial = spatial[(rng.next() as usize) % spatial.len()];
            let node = match kind {
                0 => {
                    ops_seen[0] = true;
                    g.add(a, b)
                }
                1 => {
                    ops_seen[1] = true;
                    g.sub(a, b)
                }
                2 => {
                    ops_seen[2] = true;
                    // Non-point * non-point multiplication.
                    g.mul(a, b_spatial)
                }
                3 => {
                    ops_seen[3] = true;
                    let d = if rng.next() & 1 == 0 {
                        let c = if rng.next() & 1 == 0 { 2.0 + rng.uf(0.1, 3.0) } else { -2.0 - rng.uf(0.1, 3.0) };
                        g.constant(c)
                    } else {
                        b
                    };
                    g.bin(BinOp::Div, a, d)
                }
                4 => {
                    ops_seen[4] = true;
                    g.un(UnOp::Square, a)
                }
                5 => {
                    ops_seen[5] = true;
                    let arg = if rng.next() & 1 == 0 {
                        let sq = g.un(UnOp::Square, a);
                        let off = g.constant(0.25);
                        g.add(sq, off)
                    } else {
                        a
                    };
                    g.un(UnOp::Sqrt, arg)
                }
                6 => {
                    ops_seen[6] = true;
                    g.un(UnOp::Sin, a)
                }
                7 => {
                    ops_seen[7] = true;
                    g.un(UnOp::Cos, a)
                }
                8 => {
                    ops_seen[8] = true;
                    // Mix correlated (a vs a + small offset) and arbitrary pairs.
                    let rhs = if rng.next().is_multiple_of(3) {
                        let off = g.constant(if rng.next() & 1 == 0 { 0.15 } else { -0.15 });
                        g.add(a, off)
                    } else {
                        b
                    };
                    g.min(a, rhs)
                }
                9 => {
                    ops_seen[9] = true;
                    let rhs = if rng.next().is_multiple_of(3) {
                        let off = g.constant(if rng.next() & 1 == 0 { 0.15 } else { -0.15 });
                        g.add(a, off)
                    } else {
                        b
                    };
                    g.max(a, rhs)
                }
                10 => {
                    ops_seen[10] = true;
                    let rhs = if rng.next().is_multiple_of(2) {
                        let neg_c = g.constant(-0.2);
                        g.min(b, neg_c)
                    } else {
                        b
                    };
                    g.bin(BinOp::Emax, a, rhs)
                }
                11 => {
                    ops_seen[11] = true;
                    // Spatial condition keeps tape jump-free so Select runs in affine.rs.
                    let cond = spatial[(rng.next() as usize) % spatial.len()];
                    g.select(cond, a, b)
                }
                12 => {
                    ops_seen[12] = true;
                    g.un(UnOp::Abs, a)
                }
                13 => {
                    ops_seen[13] = true;
                    g.un(UnOp::Rad, a)
                }
                _ => {
                    ops_seen[14] = true;
                    g.un(UnOp::Deg, a)
                }
            };
            pool.push(node);
            spatial.push(node);
            root = if step == 0 {
                node
            } else {
                match rng.next() % 4 {
                    0 => g.add(root, node),
                    1 => g.min(root, node),
                    2 => g.max(root, node),
                    _ => g.bin(BinOp::Emax, root, node),
                }
            };
        }

        let tape = Tape::new(&g, root);
        if !tape.affine_eligible() {
            continue;
        }
        total_tapes += 1;

        for box_idx in 0..4usize {
            let (b, t_span, p_span) = if huge && box_idx < 3 {
                let scale = match (case + box_idx) % 5 {
                    0 => 1e154,
                    1 => 1e307,
                    2 => 8e307,
                    3 => 1e308,
                    _ => f64::MAX * 0.5,
                };
                let b: [I; 3] = std::array::from_fn(|_| {
                    let lo = rng.uf(-1.0, 0.5) * scale;
                    let hi = lo + rng.uf(0.05, 1.0) * scale;
                    let hi = if hi.is_finite() { hi } else { f64::MAX };
                    I::new(lo.min(hi), lo.max(hi))
                });
                let p_lo = -0.5 * scale;
                let p_hi = 0.5 * scale;
                (b, None, if box_idx == 1 { Some((p_lo, p_hi)) } else { None })
            } else {
                let w = 0.02 * 2f64.powi((rng.next() % 6) as i32);
                let b: [I; 3] = std::array::from_fn(|_| {
                    let c = rng.uf(-2.5, 2.5);
                    I::new(c - w, c + w)
                });
                let t_span = if box_idx == 1 { Some((-0.1, 0.2)) } else { None };
                let p_span = if box_idx == 2 { Some((-0.3, 0.4)) } else { None };
                (b, t_span, p_span)
            };

            let mut ctx = Ctx::new(0.05, vec![0.1]);
            ctx.t_span = t_span;
            if let Some(ps) = p_span {
                ctx.p_spans = ParamSpans::new([(0, ps)]);
            }

            let mut ch = vec![BOTH; tape.len()];
            let bound = eval_interval(&tape, &ctx, b, Some(&mut ch));
            if tape.affine_eligible() && b.iter().all(|i| i.is_finite()) && b.iter().any(|i| i.lo < i.hi) {
                let mut ch_aff = vec![BOTH; tape.len()];
                let mut scratch = vec![I::point(0.0); tape.nslots];
                let bound_aff = eval_interval_affine(&tape, &ctx, b, Some(&mut ch_aff), &mut scratch);
                assert_eq!((bound.lo.to_bits(), bound.hi.to_bits()), (bound_aff.lo.to_bits(), bound_aff.hi.to_bits()));
                assert_eq!(ch, ch_aff);
            }
            let sub = tape.simplify(&ch);
            total_boxes += 1;
            if sub.len() < tape.len() {
                pruned_boxes += 1;
            }
            if !bound.is_finite() {
                overflow_boxes += 1;
            }

            // Build dense sample set: all 8 box corners, midpoint, and 27 interior/random points.
            let mut pts = Vec::with_capacity(36);
            for &x0 in &[b[0].lo, b[0].hi] {
                for &y0 in &[b[1].lo, b[1].hi] {
                    for &z0 in &[b[2].lo, b[2].hi] {
                        pts.push([x0, y0, z0]);
                    }
                }
            }
            pts.push([b[0].mid(), b[1].mid(), b[2].mid()]);
            for _ in 0..27 {
                let tx = rng.uf(0.0, 1.0);
                let ty = rng.uf(0.0, 1.0);
                let tz = rng.uf(0.0, 1.0);
                let px = ((1.0 - tx) * b[0].lo + tx * b[0].hi).clamp(b[0].lo, b[0].hi);
                let py = ((1.0 - ty) * b[1].lo + ty * b[1].hi).clamp(b[1].lo, b[1].hi);
                let pz = ((1.0 - tz) * b[2].lo + tz * b[2].hi).clamp(b[2].lo, b[2].hi);
                if px.is_finite() && py.is_finite() && pz.is_finite() {
                    pts.push([px, py, pz]);
                }
            }

            let t_samples: &[f64] = match t_span {
                Some((lo, hi)) => &[lo, 0.5 * lo + 0.5 * hi, hi],
                None => &[ctx.t],
            };
            let p_samples: &[f64] = match p_span {
                Some((lo, hi)) => &[lo, 0.5 * lo + 0.5 * hi, hi],
                None => &[ctx.params[0]],
            };

            let (mut va, mut vb) = (Vec::new(), Vec::new());
            for &ts in t_samples {
                for &ps in p_samples {
                    let pt_ctx = Ctx::new(ts, vec![ps]);
                    eval_points(&tape, &pt_ctx, &pts, &mut va);
                    eval_points(&sub, &pt_ctx, &pts, &mut vb);
                    for k in 0..pts.len() {
                        assert!(bound.contains(va[k]), "case {case} box {box_idx}: bound {bound:?} missed {} at {:?} (t={ts}, p={ps}, b={b:?})", va[k], pts[k]);
                        assert_eq!(
                            va[k].to_bits(),
                            vb[k].to_bits(),
                            "case {case} box {box_idx}: pruned tape mismatch {} vs {} at {:?} (t={ts}, p={ps}, b={b:?})",
                            va[k],
                            vb[k],
                            pts[k]
                        );
                    }
                }
            }
        }
    }

    assert!(ops_seen.iter().all(|&seen| seen), "missing ops in randomized test: {ops_seen:?}");
    assert!(total_tapes >= 60, "expected >= 60 jump-free affine-range tapes, got {total_tapes}");
    assert!(pruned_boxes > 20, "expected affine pruning on randomized boxes, got {pruned_boxes}/{total_boxes}");
    assert!(overflow_boxes > 10, "expected huge-scale overflows to be exercised, got {overflow_boxes}/{total_boxes}");
}

#[test]
fn affine_eligibility_targets_spatial_minmax_envelopes() {
    // 1. Low spatial min/max count (e.g., constant clamps and `apart`-ordered mins) stays ineligible.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let mut acc = x;
    for k in 0..20 {
        let c = g.constant(k as f64 * 0.1);
        let shifted = g.add(acc, c);
        // `apart`-ordered min(acc, acc + c) and constant-operand max(shifted, 0) do not count.
        acc = g.min(acc, shifted);
        let zero = g.constant(0.0);
        acc = g.max(acc, zero);
    }
    let low = Tape::new(&g, acc);
    assert!(low.len() >= 32 && low.jumps.is_empty());
    assert_eq!(low.spatial_minmax, 0);
    assert!(!low.affine_eligible());

    // 2. Sparse spatial min/max (high op-to-branch ratio, like a select-tree sweep) stays ineligible.
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let mut acc = x;
    for k in 0..14 {
        let mut branch = y;
        for j in 0..20 {
            let c = g.constant(0.01 * (k * 20 + j + 1) as f64);
            let s = g.add(branch, c);
            branch = g.un(UnOp::Sin, s);
        }
        acc = g.min(acc, branch);
    }
    let sparse = Tape::new(&g, acc);
    assert!((32..=3000).contains(&sparse.len()) && sparse.jumps.is_empty());
    assert!(sparse.spatial_minmax >= 12);
    assert!(!sparse.affine_eligible(), "expected sparse tape (n={}, minmax={}) to skip affine", sparse.len(), sparse.spatial_minmax);

    // 3. Dense multi-branch spatial min/max envelope is eligible.
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let mut acc = x;
    for k in 0..14 {
        let c = g.constant(k as f64 * 0.1);
        let term = g.add(y, c);
        acc = g.min(acc, term);
    }
    let dense = Tape::new(&g, acc);
    assert!(dense.affine_eligible(), "expected dense envelope (n={}, minmax={}) to be eligible", dense.len(), dense.spatial_minmax);

    // 4. Point boxes bypass affine cleanly and match plain evaluation.
    let ctx = Ctx::new(0.0, Vec::new());
    let pt = [I::point(0.25), I::point(-0.5), I::point(0.0)];
    let mut ch = vec![BOTH; dense.len()];
    let with_ch = eval_interval(&dense, &ctx, pt, Some(&mut ch));
    let plain = eval_interval(&dense, &ctx, pt, None);
    assert_eq!(with_ch.lo.to_bits(), plain.lo.to_bits());
    assert_eq!(with_ch.hi.to_bits(), plain.hi.to_bits());
}

#[test]
fn affine_slopes_updates_fixed_constants_for_deriv() {
    // Mirrors `(range (diff (hexagon-2d (+ 4 (* 10 x))) x) -4.01 -3.99 box)`:
    // fixed constants (`0.5`, `4.0`, `10.0`, ...) inside a `tape.slopes` cone must
    // still populate `Slopes` during `affine_run`, otherwise `Op::Deriv` intersects
    // with a derivative computed from zero/stale constants.
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let four = g.constant(4.0);
    let ten = g.constant(10.0);
    let half = g.constant(0.5);
    let ten_x = g.mul(ten, x);
    let size = g.add(four, ten_x);
    let h = g.mul(half, size);
    let ax = g.un(UnOp::Abs, x);
    let ay = g.un(UnOp::Abs, y);
    // Dominant face near (10, 0, 0.5): |x| - 0.5 * (4 + 10*x) = -4*x - 2, slope -4.
    let mut field = g.sub(ax, h);
    for k in 1..=14 {
        let ck = g.constant(50.0 + k as f64 * 2.0);
        let scale = g.constant(0.1 * k as f64);
        let sx = g.mul(scale, x);
        let shifted = g.sub(ay, sx);
        let face = g.sub(shifted, ck);
        let face = g.sub(face, h);
        field = g.max(field, face);
    }
    let df = g.derivative(field, Var::X);
    let lo = g.constant(-4.01);
    let hi = g.constant(-3.99);
    let below = g.sub(df, lo);
    let above = g.sub(hi, df);
    let violation = g.min(below, above);

    let ten_c = g.constant(10.0);
    let half_z = g.constant(0.5);
    let bx = g.sub(x, ten_c);
    let bx = g.un(UnOp::Abs, bx);
    let rxy = g.constant(0.01);
    let bx = g.sub(bx, rxy);
    let by = g.sub(ay, rxy);
    let bz = g.sub(z, half_z);
    let bz = g.un(UnOp::Abs, bz);
    let rz = g.constant(0.1);
    let bz = g.sub(bz, rz);
    let bxy = g.max(bx, by);
    let region = g.max(bxy, bz);
    let claim = g.max(region, violation);

    let ctx = Ctx::new(0.0, Vec::new());
    let b = [I::new(9.99, 10.01), I::new(-0.01, 0.01), I::new(0.4, 0.6)];

    let df_tape = Tape::new(&g, df);
    assert!(df_tape.affine_eligible(), "expected derivative tape to be affine-eligible");
    assert!(!df_tape.slopes.is_empty(), "expected Op::Deriv to activate tape.slopes");
    let mut ch = vec![BOTH; df_tape.len()];
    let df_bound = eval_interval(&df_tape, &ctx, b, Some(&mut ch));
    let mut ch_aff = vec![BOTH; df_tape.len()];
    let mut scratch = vec![I::point(0.0); df_tape.nslots];
    let df_aff = eval_interval_affine(&df_tape, &ctx, b, Some(&mut ch_aff), &mut scratch);
    assert_eq!((df_bound.lo.to_bits(), df_bound.hi.to_bits()), (df_aff.lo.to_bits(), df_aff.hi.to_bits()));
    assert_eq!(ch, ch_aff);
    assert!(df_bound.contains(-4.0), "derivative bound {df_bound:?} missed true slope -4.0");
    assert!(df_bound.lo >= -4.01 && df_bound.hi <= -3.99, "derivative bound {df_bound:?} left [-4.01, -3.99]");

    let claim_tape = Tape::new(&g, claim);
    assert!(claim_tape.affine_eligible(), "expected range claim tape to be affine-eligible");
    assert!(!claim_tape.slopes.is_empty(), "expected claim tape to activate tape.slopes");
    let mut ch = vec![BOTH; claim_tape.len()];
    let claim_bound = eval_interval(&claim_tape, &ctx, b, Some(&mut ch));
    let claim_plain = eval_interval(&claim_tape, &ctx, b, None);
    assert!(claim_bound.lo > 0.0, "range claim must hold (got {claim_bound:?}, plain {claim_plain:?})");
    assert!(claim_plain.lo > 0.0, "plain range claim must hold (got {claim_plain:?})");

    // Also verify `Op::Deriv` keeps `Slopes`' finite tightening when the symbolic
    // derivative itself is `0/0` (`I::ENTIRE`) across the box.
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let x2 = g.un(UnOp::Square, x);
    let y2 = g.un(UnOp::Square, y);
    let r2 = g.add(x2, y2);
    let dist = g.un(UnOp::Sqrt, r2);
    let dx = g.derivative(dist, Var::X);
    let root = pad_for_affine(&mut g, dx);
    let tape = Tape::new(&g, root);
    assert!(tape.affine_eligible());
    assert!(!tape.slopes.is_empty());
    let origin_box = [I::new(-0.1, 0.1), I::new(-0.1, 0.1), I::new(-0.1, 0.1)];
    let mut ch = vec![BOTH; tape.len()];
    let bound = eval_interval(&tape, &ctx, origin_box, Some(&mut ch));
    let plain = eval_interval(&tape, &ctx, origin_box, None);
    assert!(bound.is_finite(), "expected Slopes to keep 0/0 derivative finite, got {bound:?}");
    assert!(bound.lo >= -1.0 - 1e-12 && bound.hi <= 1.0 + 1e-12, "expected [-1, 1] bound, got {bound:?}");
    assert!(plain.is_finite());
}
