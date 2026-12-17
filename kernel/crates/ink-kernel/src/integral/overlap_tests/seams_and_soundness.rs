use super::{BOXES, Frame, TOL, both, bounds, ctx, turn};
use crate::integral::overlap::{OverlapVolume, axis_plane_cut, certify_overlap_volume, floor_split_branches, polar_section, proven_empty, strip_satisfied_conjuncts, weak_axes};
use crate::test_fields::B;
use ink_core::eval::{Ctx, ParamSpans, eval_interval, eval_point};
use ink_core::graph::{BinOp, NodeId, UnOp, Var};
use ink_core::interval::I;
use std::sync::Arc;

#[test]
fn what_is_not_a_number_is_never_under_a_threshold() {
    let mut b = B::new();
    let f = Frame::upright(&mut b);
    let (left, right) = (f.block(&mut b, [-2.0, -1.0, -1.0], [5e-4, 1.0, 1.0]), f.block(&mut b, [0.0, -1.0, -1.0], [2.0, 1.0, 1.0]));
    let tape = both(&mut b, left, right);
    let (lo, hi) = ([-4.0; 3], [4.0; 3]);
    let open = |v: OverlapVolume| matches!(v, OverlapVolume::Unknown { lower: 0.0, .. });
    // A region with an end that is no number, that has no end, or whose ends are out of order.
    for (k, bad) in [(0, f64::NAN), (1, f64::INFINITY), (2, f64::NEG_INFINITY)] {
        for end in 0..2 {
            let (mut l, mut h) = (lo, hi);
            if end == 0 {
                l[k] = bad
            } else {
                h[k] = bad
            }
            let (v, _) = certify_overlap_volume(&tape, &ctx(), l, h, TOL, BOXES);
            assert!(open(v) && bounds(v).1 == f64::INFINITY, "{l:?}..{h:?}: {v:?}");
        }
    }
    let (v, _) = certify_overlap_volume(&tape, &ctx(), hi, lo, TOL, BOXES);
    assert!(open(v), "{v:?}");
    // A threshold nothing is under.
    for threshold in [f64::NAN, 0.0, -0.0, -1.0, f64::NEG_INFINITY] {
        let (v, _) = certify_overlap_volume(&tape, &ctx(), lo, hi, threshold, BOXES);
        assert!(open(v), "{threshold}: {v:?}");
    }
    // One everything bounded is under, and one this is at least.
    let (v, _) = certify_overlap_volume(&tape, &ctx(), lo, hi, f64::INFINITY, BOXES);
    assert!(matches!(v, OverlapVolume::CertifiedBelow { upper } if upper >= 2e-3), "{v:?}");
    let (v, _) = certify_overlap_volume(&tape, &ctx(), lo, hi, f64::MIN_POSITIVE, BOXES);
    assert!(matches!(v, OverlapVolume::Exceeds { lower, .. } if lower > 0.0), "{v:?}");

    // Fields that are no number, or have no bound, where the overlap is: each still holds the 0.002 mm^3.
    let spoils: [(&str, fn(&mut B) -> NodeId); 4] = [
        // -1 / y^2: under every value of the overlap's field, and without bound at y = 0.
        ("-1 / y^2", |b| {
            let (y, one) = (b.v(Var::Y), b.c(-1.0));
            let yy = b.bin(BinOp::Mul, y, y);
            b.bin(BinOp::Div, one, yy)
        }),
        // ln |z| - 9: under them too, and without bound at z = 0.
        ("ln |z| - 9", |b| {
            let (z, nine) = (b.v(Var::Z), b.c(9.0));
            let az = b.un(UnOp::Abs, z);
            let ln = b.un(UnOp::Ln, az);
            b.bin(BinOp::Sub, ln, nine)
        }),
        // -sqrt(y) - 1: no number where y is under 0, and under them where it is one.
        ("-sqrt(y) - 1", |b| {
            let (y, one) = (b.v(Var::Y), b.c(1.0));
            let root = b.un(UnOp::Sqrt, y);
            let neg = b.un(UnOp::Neg, root);
            b.bin(BinOp::Sub, neg, one)
        }),
        // -1e308 (x^2 + 1) (y^2 + 1): past the largest float over most of the region.
        ("overflowing", |b| {
            let (x, y, one, big) = (b.v(Var::X), b.v(Var::Y), b.c(1.0), b.c(-1e308));
            let (xx, yy) = (b.bin(BinOp::Mul, x, x), b.bin(BinOp::Mul, y, y));
            let (xx, yy) = (b.bin(BinOp::Add, xx, one), b.bin(BinOp::Add, yy, one));
            let w = b.bin(BinOp::Mul, xx, yy);
            b.bin(BinOp::Mul, w, big)
        }),
    ];
    for (name, spoil) in spoils {
        let mut b = B::new();
        let f = Frame::upright(&mut b);
        let (left, right) = (f.block(&mut b, [-2.0, -1.0, -1.0], [5e-4, 1.0, 1.0]), f.block(&mut b, [0.0, -1.0, -1.0], [2.0, 1.0, 1.0]));
        let g = spoil(&mut b);
        let both_blocks = b.bin(BinOp::Max, left, right);
        let spoiled = b.bin(BinOp::Max, both_blocks, g);
        let tape = Arc::new(b.tape(spoiled));
        let (v, _) = certify_overlap_volume(&tape, &ctx(), lo, hi, TOL, 1 << 12);
        assert!(!matches!(v, OverlapVolume::CertifiedBelow { .. }), "{name}: {v:?}");
        let (lower, upper) = bounds(v);
        // Where the field is no number nothing is inside: the material that is one is at most the 0.002.
        assert!(lower <= 2e-3 && (name == "-sqrt(y) - 1" || upper >= 2e-3), "{name}: 0.002 is outside {lower}..{upper}");
    }
}

#[test]
fn nan_param_and_reversed_spans_are_never_misclassified() {
    // 1. max(p - 1, -2) with p = NaN: scalar rules give defined(NaN - 1) = 0, so max(0, -2) = 0
    // (strict overlap volume is 0). Fixed-slot evaluation must recover NaN rather than reading
    // `-inf` from `I::ENTIRE.lo` and falsely claiming `Exceeds` with a bogus witness.
    let mut b = B::new();
    let p = b.v(Var::Param(0));
    let one = b.c(1.0);
    let m2 = b.c(-2.0);
    let sub = b.bin(BinOp::Sub, p, one);
    let f = b.bin(BinOp::Max, sub, m2);
    let tape = Arc::new(b.tape(f));
    let nan_ctx = Ctx::new(0.0, vec![f64::NAN]);
    let (v, _) = certify_overlap_volume(&tape, &nan_ctx, [0.0; 3], [1.0; 3], 0.5, BOXES);
    assert!(matches!(v, OverlapVolume::Unknown { .. }), "NaN param must return Unknown, never false Exceeds: {v:?}");

    // 1b. max(atan2(p, x) - 2, -2) with p = NaN on [1,2]x[0,1]x[0,1]: spatial atan2 also returns Unknown.
    let mut ba = B::new();
    let pa = ba.v(Var::Param(0));
    let xa = ba.v(Var::X);
    let two = ba.c(2.0);
    let m2a = ba.c(-2.0);
    let ang = ba.bin(BinOp::Atan2, pa, xa);
    let shift = ba.bin(BinOp::Sub, ang, two);
    let fa = ba.bin(BinOp::Max, shift, m2a);
    let tape_a = Arc::new(ba.tape(fa));
    let (va, _) = certify_overlap_volume(&tape_a, &nan_ctx, [1.0, 0.0, 0.0], [2.0, 1.0, 1.0], 0.5, BOXES);
    assert!(matches!(va, OverlapVolume::Unknown { .. }), "NaN param inside spatial atan2 must return Unknown, never false Exceeds: {va:?}");

    // 2. Reversed t_span (1.0, -1.0) on max(t - 0.5, -2) must return Unknown, never CertifiedBelow.
    let mut bt = B::new();
    let t = bt.v(Var::T);
    let half = bt.c(0.5);
    let m2t = bt.c(-2.0);
    let dt = bt.bin(BinOp::Sub, t, half);
    let ft = bt.bin(BinOp::Max, dt, m2t);
    let tape_t = Arc::new(bt.tape(ft));
    let rev_t = Ctx { t_span: Some((1.0, -1.0)), ..Ctx::new(0.0, vec![]) };
    let (vt, _) = certify_overlap_volume(&tape_t, &rev_t, [0.0; 3], [1.0; 3], 0.5, BOXES);
    assert!(matches!(vt, OverlapVolume::Unknown { .. }), "reversed t_span must return Unknown: {vt:?}");

    // 3. Reversed p_span (1.0, -1.0) must also return Unknown, never CertifiedBelow.
    let rev_p = Ctx { p_spans: ParamSpans::new([(0, (1.0, -1.0))]), ..Ctx::new(0.0, vec![0.0]) };
    let (vp, _) = certify_overlap_volume(&tape, &rev_p, [0.0; 3], [1.0; 3], 0.5, BOXES);
    assert!(matches!(vp, OverlapVolume::Unknown { .. }), "reversed p_span must return Unknown: {vp:?}");

    // 4. Zero-width axis combined with an overflowing axis must yield upper == 0.0, never NaN.
    let (vz, _) = certify_overlap_volume(&tape_t, &rev_t, [0.0, -1e308, 0.0], [0.0, 1e308, 1.0], 0.5, BOXES);
    assert!(matches!(vz, OverlapVolume::Unknown { upper, .. } if upper == 0.0 && !upper.is_nan()), "zero-width x overflowing box must not yield NaN upper: {vz:?}");
}

#[test]
fn dnf_opposed_certifies_flanged_union_flush_fit() {
    // A flanged bearing (union of barrel cylinder r=5 in z in [-5,5] and flange cylinder r=8 in z in [5,7])
    // seated flush into a bored plate (bore r=5, plate z in [-5,5]). Because the bearing is a Min (Or),
    // single-conjunction `needed` is 0; DNF `opposed` bounds both clauses (barrel-in-bore + flange-on-face).
    let mut b = B::new();
    let f = Frame::at(&mut b, turn([1.0, 2.0, 3.0], 29.0), [11.0, -7.0, 5.0]);
    let barrel = f.shaft(&mut b, 5.0, -5.0, 5.0, BinOp::Max);
    let flange = f.shaft(&mut b, 8.0, 5.0, 7.0, BinOp::Max);
    let bearing = b.bin(BinOp::Min, barrel, flange);
    let plate = f.sleeve(&mut b, 5.0, 12.0, -5.0, 5.0);
    let both = b.bin(BinOp::Max, bearing, plate);
    let tape = Arc::new(b.tape(both));
    let (v, boxes) = certify_overlap_volume(&tape, &ctx(), [-5.0, -25.0, -12.0], [28.0, 10.0, 22.0], TOL, BOXES);
    assert!(matches!(v, OverlapVolume::CertifiedBelow { upper } if upper < TOL), "flanged union flush fit should certify below {TOL}: {v:?} ({boxes} boxes)");
    assert!(boxes <= 4096, "expected DNF opposed to settle flanged union quickly, took {boxes} boxes");
}

#[test]
fn voronoi_select_seam_with_long_z_separation_avoids_needles() {
    // Two cylinders placed by nearest-copy Select (as in mk5n-at-nearest) at x = +-20, z in [0, 10],
    // tested against a block in z in [20, 40] (10 mm clear along Z). Previously, NaN XY smear from the
    // Voronoi bisector x = 0 starved Z into 42,000:1 needles and failed to certify.
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let c20 = b.c(20.0);
    let cm20 = b.c(-20.0);
    let dx0 = b.bin(BinOp::Sub, x, cm20);
    let dx1 = b.bin(BinOp::Sub, x, c20);
    let d0 = b.bin(BinOp::Mul, dx0, dx0);
    let d1 = b.bin(BinOp::Mul, dx1, dx1);
    let cond = b.bin(BinOp::Sub, d0, d1);
    let dx = b.0.select(cond, dx0, dx1);
    let dx2 = b.bin(BinOp::Mul, dx, dx);
    let y2 = b.bin(BinOp::Mul, y, y);
    let r2 = b.bin(BinOp::Add, dx2, y2);
    let rad = b.un(UnOp::Sqrt, r2);
    let r5 = b.c(5.0);
    let cyl_xy = b.bin(BinOp::Sub, rad, r5);
    let z_a = b.slab(z, 5.0, 5.0);
    let part_a = b.bin(BinOp::Max, cyl_xy, z_a);
    let f = Frame::upright(&mut b);
    let part_b = f.block(&mut b, [-30.0, -10.0, 20.0], [30.0, 10.0, 40.0]);
    let both = b.bin(BinOp::Max, part_a, part_b);
    let tape = Arc::new(b.tape(both));
    let (v, boxes) = certify_overlap_volume(&tape, &ctx(), [-30.0, -10.0, 0.0], [30.0, 10.0, 40.0], TOL, BOXES);
    assert_eq!(v, OverlapVolume::CertifiedBelow { upper: 0.0 }, "separated Select seam must certify 0: {v:?} ({boxes} boxes)");
    assert!(boxes <= 256, "needle-free split + Select case pruning should settle quickly, took {boxes} boxes");
}

#[test]
fn select_with_unread_z_axis_does_not_waste_z_splits() {
    // A 2D Select expression reading only X and Y, with a Z-independent barrier, tested over a huge Z span.
    let mut b = B::new();
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let c5 = b.c(5.0);
    let cm5 = b.c(-5.0);
    let dx0 = b.bin(BinOp::Sub, x, cm5);
    let dx1 = b.bin(BinOp::Sub, x, c5);
    let s = b.0.select(x, dx0, dx1);
    let abs_s = b.un(UnOp::Abs, s);
    let c1 = b.c(1.0);
    let c2 = b.c(2.0);
    let a = b.bin(BinOp::Sub, abs_s, c1);
    let bar = b.bin(BinOp::Sub, c2, y); // y >= 2
    let y_hi = b.bin(BinOp::Sub, y, c1); // y <= 1
    let part_a = b.bin(BinOp::Max, a, y_hi);
    let both = b.bin(BinOp::Max, part_a, bar);
    let tape = Arc::new(b.tape(both));
    let (v, boxes) = certify_overlap_volume(&tape, &ctx(), [-10.0, -10.0, -1000.0], [10.0, 10.0, 1000.0], TOL, 128);
    assert_eq!(v, OverlapVolume::CertifiedBelow { upper: 0.0 }, "unread Z axis must settle cleanly: {v:?} ({boxes} boxes)");
    assert!(boxes <= 64, "unread Z axis should not waste budget, took {boxes} boxes");
}

#[test]
fn round_flat_supporting_plane_certifies_tangent_cylinder_and_catches_real_cut() {
    // Convex cylinder `sqrt(x^2 + z^2) - 5` flush tangent to `z <= -5` (scaled flat face `0.5 * (z + 5)`),
    // plus a negative check where the cylinder cuts 0.5 mm into the slab.
    let mut b = B::new();
    let (x, z) = (b.v(Var::X), b.v(Var::Z));
    let x2 = b.un(UnOp::Square, x);
    let z2 = b.un(UnOp::Square, z);
    let r2 = b.bin(BinOp::Add, x2, z2);
    let r = b.un(UnOp::Sqrt, r2);
    let c5 = b.c(5.0);
    let cyl = b.bin(BinOp::Sub, r, c5);
    let half = b.c(0.5);
    let z_plus_5 = b.bin(BinOp::Add, z, c5);
    let flush_slab = b.bin(BinOp::Mul, half, z_plus_5);
    let both = b.bin(BinOp::Max, cyl, flush_slab);
    let flush_tape = Arc::new(b.tape(both));
    let (v_flush, boxes_flush) = certify_overlap_volume(&flush_tape, &ctx(), [-6.0, -5.0, -6.0], [6.0, 5.0, 0.0], TOL, 128);
    assert!(matches!(v_flush, OverlapVolume::CertifiedBelow { .. }), "tangent cylinder vs scaled plane must certify: {v_flush:?} ({boxes_flush} boxes)");
    assert!(boxes_flush <= 8, "Cauchy-Schwarz supporting plane should certify in a few boxes, took {boxes_flush}");

    // Negative test: cylinder shifted down by 0.5 mm into `z <= -5` has real overlap >> 1e-3 mm^3.
    let mut b2 = B::new();
    let (x, z) = (b2.v(Var::X), b2.v(Var::Z));
    let c05 = b2.c(0.5);
    let zp = b2.bin(BinOp::Add, z, c05);
    let x2 = b2.un(UnOp::Square, x);
    let zp2 = b2.un(UnOp::Square, zp);
    let r2 = b2.bin(BinOp::Add, x2, zp2);
    let r = b2.un(UnOp::Sqrt, r2);
    let c5 = b2.c(5.0);
    let cyl = b2.bin(BinOp::Sub, r, c5);
    let slab = b2.bin(BinOp::Add, z, c5);
    let cut_both = b2.bin(BinOp::Max, cyl, slab);
    let cut_tape = Arc::new(b2.tape(cut_both));
    let (v_cut, _) = certify_overlap_volume(&cut_tape, &ctx(), [-6.0, -5.0, -6.0], [6.0, 5.0, 0.0], TOL, 4096);
    assert!(matches!(v_cut, OverlapVolume::Exceeds { witness: Some(_), .. }), "penetrating cylinder must Exceeds: {v_cut:?}");
}

#[test]
fn multi_select_union_branch_decomposition_clears_separated_and_catches_overlap() {
    // Union of 5 independent Voronoi-Select pairs (> MAX_CASE_CONDITIONS = 3) separated from a
    // second block, plus a negative test where one child actually overlaps the block.
    let build = |y_shift: f64| {
        let mut b = B::new();
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let mut union: Option<NodeId> = None;
        for g in 0..5 {
            let offset = (g as f64 - 2.0) * 10.0;
            let c_lo = b.c(offset - 2.0);
            let c_hi = b.c(offset + 2.0);
            let dx0 = b.bin(BinOp::Sub, x, c_lo);
            let dx1 = b.bin(BinOp::Sub, x, c_hi);
            let d0 = b.un(UnOp::Square, dx0);
            let d1 = b.un(UnOp::Square, dx1);
            let cond = b.bin(BinOp::Sub, d0, d1);
            let dx = b.0.select(cond, dx0, dx1);
            let dx2 = b.un(UnOp::Square, dx);
            let y2 = b.un(UnOp::Square, y);
            let r2 = b.bin(BinOp::Add, dx2, y2);
            let r = b.un(UnOp::Sqrt, r2);
            let c1 = b.c(1.0);
            let cyl_xy = b.bin(BinOp::Sub, r, c1);
            let z_slab = b.slab(z, 0.0, 2.0);
            let cyl = b.bin(BinOp::Max, cyl_xy, z_slab);
            union = Some(match union {
                None => cyl,
                Some(prev) => b.bin(BinOp::Min, prev, cyl),
            });
        }
        let f = Frame::upright(&mut b);
        let blk = f.block(&mut b, [-30.0, y_shift, -3.0], [30.0, y_shift + 4.0, 3.0]);
        let both = b.bin(BinOp::Max, union.unwrap(), blk);
        Arc::new(b.tape(both))
    };
    // Separated by 2 mm along Y (cylinders at |y| <= 1, block at y in [3, 7]).
    let clear_tape = build(3.0);
    let (v_clear, boxes_clear) = certify_overlap_volume(&clear_tape, &ctx(), [-30.0, -2.0, -3.0], [30.0, 7.0, 3.0], TOL, 4096);
    assert_eq!(v_clear, OverlapVolume::CertifiedBelow { upper: 0.0 }, "5-Select separated union must certify 0: {v_clear:?} ({boxes_clear} boxes)");

    // Overlapping along Y (block at y in [0.2, 4.2] cuts 0.8 mm into all cylinders).
    let clash_tape = build(0.2);
    let (v_clash, _) = certify_overlap_volume(&clash_tape, &ctx(), [-30.0, -2.0, -3.0], [30.0, 5.0, 3.0], TOL, 4096);
    assert!(matches!(v_clash, OverlapVolume::Exceeds { witness: Some(_), .. }), "5-Select overlapping union must Exceeds: {v_clash:?}");
}

#[test]
fn row_error_underflow_and_polar_section_edge_cases_stay_sound() {
    // 1. Row derivative error `(d.hi - d.lo) * reach` underflowing in plain
    // f64 before multiplying by `S = 2^900` must never produce a false `CertifiedBelow`.
    let s_big = 2.0_f64.powi(900);
    let c_a = 2.0_f64.powi(-179);
    let delta = 2.0_f64.powi(-182);
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let k1 = b.c(2.0_f64.powi(-900));
    let k2 = b.c(2.0_f64.powi(-955));
    let kx1 = b.bin(BinOp::Mul, k1, x);
    let kx2 = b.bin(BinOp::Mul, k2, x);
    let row0_a = b.bin(BinOp::Add, y, kx1);
    let row0 = b.bin(BinOp::Sub, row0_a, kx2);
    let kz_c = b.c(2.0_f64.powi(-100));
    let kz = b.bin(BinOp::Mul, kz_c, z);
    let zero = b.c(0.0);
    let row1 = b.bin(BinOp::Max, kz, zero);
    let r0s = b.un(UnOp::Square, row0);
    let r1s = b.un(UnOp::Square, row1);
    let sum_sq = b.bin(BinOp::Add, r0s, r1s);
    let hyp = b.un(UnOp::Sqrt, sum_sq);
    let s_node = b.c(s_big);
    let scaled = b.bin(BinOp::Mul, s_node, hyp);
    let a_node = b.c(c_a);
    let f1 = b.bin(BinOp::Sub, scaled, a_node);
    let apd = b.c(c_a + delta);
    let sy = b.bin(BinOp::Mul, s_node, y);
    let t1 = b.bin(BinOp::Sub, apd, x);
    let f2 = b.bin(BinOp::Sub, t1, sy);
    let both = b.bin(BinOp::Max, f1, f2);
    let tape = Arc::new(b.tape(both));
    let (hx, hy, hz) = (2.0_f64.powi(-125), 2.0_f64.powi(-1025), 2.0_f64.powi(200));
    let (v, _) = certify_overlap_volume(&tape, &ctx(), [-hx, -hy, -hz], [hx, hy, hz], 2.0_f64.powi(-1012), 16);
    assert!(!matches!(v, OverlapVolume::CertifiedBelow { .. }), "scaled row-error underflow must never return false CertifiedBelow: {v:?}");

    // 2. Parameter-only `fixed` expression `((p + 1) - p) - 0.5` with `p = 2^53`
    // evaluates to `-0.5` in `f64` (not `+0.5` in reals) and must keep `fixed` semantics across `polar_section`.
    let mut g = B::new();
    let (x, y, z) = (g.v(Var::X), g.v(Var::Y), g.v(Var::Z));
    let p = g.v(Var::Param(0));
    let one = g.c(1.0);
    let half = g.c(0.5);
    let p1 = g.bin(BinOp::Add, p, one);
    let diff = g.bin(BinOp::Sub, p1, p);
    let fixed_neg = g.bin(BinOp::Sub, diff, half); // -0.5 in f64 for p = 2^53
    let ang = g.bin(BinOp::Atan2, y, x);
    let r2 = {
        let x2 = g.un(UnOp::Square, x);
        let y2 = g.un(UnOp::Square, y);
        g.bin(BinOp::Add, x2, y2)
    };
    let rad = g.un(UnOp::Sqrt, r2);
    let c10 = g.c(10.0);
    let neg_geom = g.bin(BinOp::Sub, rad, c10); // < -7 on x in [1, 3], triggers polar rewrite
    let combined = g.bin(BinOp::Add, neg_geom, ang);
    let root_p = g.bin(BinOp::Max, combined, fixed_neg); // value == -0.5 everywhere on x in [1, 3]
    let tape_p = g.tape(root_p);
    let ctx_p = Ctx::new(0.0, vec![2.0_f64.powi(53)]);
    let sec_box = [I::new(1.0, 3.0), I::point(0.0), I::new(0.0, 1.0)];
    let sec_p = polar_section(&tape_p, &ctx_p, sec_box);
    // Confirm the polar rewrite actually replaced `sqrt(x^2)` and `atan2(0, x)` while keeping `fixed_neg == -0.5`.
    assert!(sec_p.ssa.iter().all(|ins| !matches!(ins.op, ink_core::tape::Op::Un(UnOp::Sqrt))), "polar_section should rewrite sqrt(x^2)");
    assert_eq!(eval_point(&sec_p, &ctx_p, [2.0, 0.0, 0.5]), -0.5);
    let iv_p = eval_interval(&sec_p, &ctx_p, sec_box, None);
    assert!(iv_p.all_inside() && iv_p.lo == -0.5 && iv_p.hi == -0.5, "fixed param f64 expression must stay -0.5 after polar_section: {iv_p:?}");
    let _ = z;

    // 3. Subnormal `b = -a = 2^-1074` with `x = 0.25` underflows `b*x` to 0.0
    // so scalar `atan2(b*x, a*x) == 0.0 != atan2(b, a) == 3*pi/4`; `polar_section` must leave subnormals unrewritten.
    let mut g2 = B::new();
    let (x, y) = (g2.v(Var::X), g2.v(Var::Y));
    let tiny = f64::from_bits(1);
    let ct = g2.c(tiny);
    let cmt = g2.c(-tiny);
    let ux = g2.bin(BinOp::Mul, cmt, x);
    let uy = g2.bin(BinOp::Mul, ct, y);
    let u = g2.bin(BinOp::Add, ux, uy);
    let vx = g2.bin(BinOp::Mul, ct, x);
    let vy = g2.bin(BinOp::Mul, ct, y);
    let v_arg = g2.bin(BinOp::Add, vx, vy);
    let ang2 = g2.bin(BinOp::Atan2, v_arg, u);
    let tape2 = g2.tape(ang2);
    let sec2_box = [I::new(0.2, 0.3), I::point(0.0), I::new(0.0, 1.0)];
    let sec2 = polar_section(&tape2, &ctx(), sec2_box);
    assert_eq!(eval_point(&sec2, &ctx(), [0.25, 0.0, 0.0]), 0.0, "subnormal atan2(b*x, a*x) must keep scalar 0.0 after polar_section");
    let iv2 = eval_interval(&sec2, &ctx(), [I::point(0.25), I::point(0.0), I::point(0.0)], None);
    assert!(iv2.contains(0.0), "subnormal atan2 interval must contain 0.0 (not rewritten to 3*pi/4): {iv2:?}");
}

#[test]
fn rotated_coaxial_rounds_certifies_flush_and_catches_real_overlap() {
    // Coaxial shaft vs bore with a tiny non-singleton Z slope (`1e-15 * z^2` gives `d[z] =
    // [-2e-15, +2e-15]`, exercising the widened `64 * EPSILON * scale` tolerance in `Terms::linear`).
    let build_coaxial = |shaft_r: f64| {
        let mut b = B::new();
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let c1 = b.c(0.6);
        let c2 = b.c(0.8);
        let eps = b.c(1e-15);
        let z2 = b.un(UnOp::Square, z);
        let ez2 = b.bin(BinOp::Mul, eps, z2);
        let u = {
            let cx = b.bin(BinOp::Mul, c1, x);
            let sy = b.bin(BinOp::Mul, c2, y);
            let s1 = b.bin(BinOp::Add, cx, sy);
            b.bin(BinOp::Add, s1, ez2)
        };
        let v = {
            let cm2 = b.c(-0.8);
            let sx = b.bin(BinOp::Mul, cm2, x);
            let cy = b.bin(BinOp::Mul, c1, y);
            b.bin(BinOp::Add, sx, cy)
        };
        let r = {
            let u2 = b.un(UnOp::Square, u);
            let v2 = b.un(UnOp::Square, v);
            let s = b.bin(BinOp::Add, u2, v2);
            b.un(UnOp::Sqrt, s)
        };
        let sr = b.c(shaft_r);
        let br = b.c(5.0);
        let shaft = b.bin(BinOp::Sub, r, sr);
        let bore = b.bin(BinOp::Sub, br, r); // negative outside R=5
        let half = b.c(1.0);
        let az = b.un(UnOp::Abs, z);
        let slab = b.bin(BinOp::Sub, az, half);
        let s_body = b.bin(BinOp::Max, shaft, slab);
        let b_body = b.bin(BinOp::Max, bore, slab);
        let both = b.bin(BinOp::Max, s_body, b_body);
        Arc::new(b.tape(both))
    };

    let (v_flush, boxes_flush) = certify_overlap_volume(&build_coaxial(5.0), &ctx(), [-6.0, -6.0, -2.0], [6.0, 6.0, 2.0], TOL, 4096);
    assert!(
        matches!(v_flush, OverlapVolume::CertifiedBelow { upper } if upper < TOL),
        "rotated flush coaxial shaft/bore should certify below {TOL}: {v_flush:?} ({boxes_flush} boxes)"
    );
    assert!(boxes_flush <= 1024, "expected widened linear tolerance + doubled denom_lo to settle quickly, took {boxes_flush} boxes");

    // Negative soundness: 0.02 mm radial interference on z in [-1, 1] (analytic volume = pi*(5.02^2 - 5^2)*2 = 1.25915 mm^3).
    let analytic_vol = std::f64::consts::PI * (5.02_f64 * 5.02 - 25.0) * 2.0;
    let (v_clash, _) = certify_overlap_volume(&build_coaxial(5.02), &ctx(), [-6.0, -6.0, -2.0], [6.0, 6.0, 2.0], TOL, 4096);
    assert!(
        matches!(v_clash, OverlapVolume::Exceeds { lower, upper, .. } if lower >= TOL && lower <= analytic_vol && analytic_vol <= upper),
        "real coaxial interference must exceed {TOL} and enclose analytic vol {analytic_vol}: {v_clash:?}"
    );

    // Eccentric tangent rounds: solid `sqrt(x^2 + y^2) - 5` vs bore `4.5 - sqrt((x - 0.5)^2 + y^2)`
    // (internally tangent at (5, 0)). On [4.9, 5.1] x [-0.1, 0.1] x [-0.5, 0.5],
    // `|L_s(c)|^2 - |L_b(c)|^2 = 25 - 20.25 = +4.75 > var > 0`, directly exercising `diff_lo > 0`.
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let r_s = {
        let x2 = b.un(UnOp::Square, x);
        let y2 = b.un(UnOp::Square, y);
        let s = b.bin(BinOp::Add, x2, y2);
        b.un(UnOp::Sqrt, s)
    };
    let r_b = {
        let c05 = b.c(0.5);
        let dx = b.bin(BinOp::Sub, x, c05);
        let dx2 = b.un(UnOp::Square, dx);
        let y2 = b.un(UnOp::Square, y);
        let s = b.bin(BinOp::Add, dx2, y2);
        b.un(UnOp::Sqrt, s)
    };
    let c5 = b.c(5.0);
    let c45 = b.c(4.5);
    let solid = b.bin(BinOp::Sub, r_s, c5);
    let bore = b.bin(BinOp::Sub, c45, r_b);
    let root = b.bin(BinOp::Max, solid, bore);
    let ecc_tape = Arc::new(b.tape(root));
    let _ = z;
    let (v_ecc, boxes_ecc) = certify_overlap_volume(&ecc_tape, &ctx(), [4.9, -0.1, -0.5], [5.1, 0.1, 0.5], TOL, 512);
    assert!(
        matches!(v_ecc, OverlapVolume::CertifiedBelow { upper } if upper < TOL),
        "eccentric tangent rounds (diff_lo > 0) should certify below {TOL}: {v_ecc:?} ({boxes_ecc} boxes)"
    );
    assert!(boxes_ecc <= 32, "expected positive diff_lo round bound to certify in a few boxes, took {boxes_ecc}");
}

#[test]
fn floor_split_certifies_clear_tooth_seam_and_catches_real_seam_overlap() {
    // Periodic tooth wave `y - (0.2 + 0.5 * (x - floor(x))) <= 0` vs opposing plane `y >= y_min`:
    // across `x = 1.0`, `floor(x)` jumps `0 -> 1` so plain interval gradients are `[-inf, +inf]`.
    let build = |y_min: f64| {
        let mut b = B::new();
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let fl = b.un(UnOp::Floor, x);
        let frac = b.bin(BinOp::Sub, x, fl);
        let half = b.c(0.5);
        let scaled = b.bin(BinOp::Mul, half, frac);
        let c02 = b.c(0.2);
        let crest = b.bin(BinOp::Add, c02, scaled); // in [0.2, 0.7)
        let tooth = b.bin(BinOp::Sub, y, crest);
        let c_ymin = b.c(y_min);
        let block = b.bin(BinOp::Sub, c_ymin, y); // inside where y >= y_min
        let cz = b.c(0.5);
        let az = b.un(UnOp::Abs, z);
        let slab = b.bin(BinOp::Sub, az, cz);
        let m1 = b.bin(BinOp::Max, tooth, block);
        let both = b.bin(BinOp::Max, m1, slab);
        Arc::new(b.tape(both))
    };

    // Clear: tooth peaks at 0.70, block starts at y = 0.72.
    let (v_clear, boxes_clear) = certify_overlap_volume(&build(0.72), &ctx(), [0.5, 0.0, -1.0], [1.5, 1.0, 1.0], TOL, 4096);
    assert!(matches!(v_clear, OverlapVolume::CertifiedBelow { upper } if upper < TOL), "clear periodic tooth seam should certify below {TOL}: {v_clear:?} ({boxes_clear} boxes)");

    // Real overlap straddling `x = 1.0`: on [0.5, 1.0), crest - 0.15 averages 0.425 (area 0.2125);
    // on [1.0, 1.5], crest - 0.15 averages 0.175 (area 0.0875); total 2D area 0.30 * dz 1.0 = 0.30 mm^3.
    let analytic_tooth = 0.30;
    let (v_clash, _) = certify_overlap_volume(&build(0.15), &ctx(), [0.5, 0.0, -1.0], [1.5, 1.0, 1.0], TOL, 4096);
    assert!(
        matches!(v_clash, OverlapVolume::Exceeds { lower, upper, .. } if lower >= TOL && lower <= analytic_tooth && analytic_tooth <= upper),
        "real overlap straddling floor seam must exceed {TOL} and enclose analytic vol {analytic_tooth}: {v_clash:?}"
    );

    // Zero-seam positive-volume fixture: `arg(x) = min(x, 0.0)` so `floor(min(x, 0))` is `-1` for
    // `x < 0` and `0` identically for the entire positive-volume region `x in [0, 0.5]` (where `arg == 0.0`,
    // right on the seam `k1 = 0.0`). Material exists ONLY where `floor(min(x, 0)) == 0`:
    // `-0.5 - floor(min(x, 0))` is `+0.5` for `x < 0` and `-0.5` for `x >= 0` -> exact volume = 0.5.
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let zero = b.c(0.0);
    let arg = b.bin(BinOp::Min, x, zero);
    let fl = b.un(UnOp::Floor, arg); // -1 on x < 0, 0 on x >= 0
    let cm05 = b.c(-0.5);
    let inside_on_zero = b.bin(BinOp::Sub, cm05, fl); // +0.5 on x < 0, -0.5 on x >= 0
    let c05 = b.c(0.5);
    let ay = b.un(UnOp::Abs, y);
    let sy = b.bin(BinOp::Sub, ay, c05);
    let az = b.un(UnOp::Abs, z);
    let sz = b.bin(BinOp::Sub, az, c05);
    let m1 = b.bin(BinOp::Max, inside_on_zero, sy);
    let root = b.bin(BinOp::Max, m1, sz);
    let zero_seam_tape = Arc::new(b.tape(root));
    let seam_box = [I::new(-0.5, 0.5), I::new(-0.5, 0.5), I::new(-0.5, 0.5)];
    assert!(!proven_empty(&zero_seam_tape, &ctx(), seam_box), "positive-volume zero floor seam must never be proven empty");
    let up_branches = floor_split_branches(&zero_seam_tape, &ctx(), seam_box, true).expect("zero-seam floor should split into branches");
    assert!(!up_branches.is_empty(), "upper floor split must retain the k1 == 0.0 seam branch");
    let (v_seam, _) = certify_overlap_volume(&zero_seam_tape, &ctx(), [-0.5, -0.5, -0.5], [0.5, 0.5, 0.5], 0.25, 4096);
    assert!(
        match v_seam {
            OverlapVolume::CertifiedBelow { .. } => false,
            OverlapVolume::Exceeds { lower, upper, .. } | OverlapVolume::Unknown { lower, upper, .. } => lower <= 0.5 && 0.5 <= upper,
        },
        "zero-seam floor volume 0.5 must never certify below 0.25 and must enclose 0.5: {v_seam:?}"
    );
}

#[test]
fn axis_plane_cut_and_strip_conjuncts_on_tilted_periodic_extrusion() {
    // Rotated 2D periodic extrusion with `1e-7` tilt on Z and `|z| - 4.5` end-caps, testing
    // `axis_plane_cut` (`|u| - c` unwrapping), `strip_satisfied_conjuncts`, and `weak_axes`.
    let build = |y_min: f64, z_half: f64| {
        let mut b = B::new();
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let tilt = b.c(1e-7);
        let tz = b.bin(BinOp::Mul, tilt, z);
        let u = b.bin(BinOp::Add, x, tz);
        let fl = b.un(UnOp::Floor, u);
        let frac = b.bin(BinOp::Sub, u, fl);
        let c04 = b.c(0.4);
        let crest = b.bin(BinOp::Mul, c04, frac); // in [0, 0.4)
        let prof = b.bin(BinOp::Sub, y, crest);
        let c_zh = b.c(z_half);
        let az = b.un(UnOp::Abs, z);
        let cap = b.bin(BinOp::Sub, az, c_zh);
        let belt = b.bin(BinOp::Max, prof, cap);
        let c_ymin = b.c(y_min);
        let wall = b.bin(BinOp::Sub, c_ymin, y);
        let root = b.bin(BinOp::Max, belt, wall);
        Arc::new(b.tape(root))
    };

    let clear_tape = build(0.42, 4.5);
    let root_box = [I::new(0.5, 1.5), I::new(0.5, 1.0), I::new(-20.0, 20.0)];
    let cut = axis_plane_cut(&clear_tape, &ctx(), root_box);
    assert!(matches!(cut, Some((2, lo, hi)) if (lo.abs() - 4.5).abs() < 1e-3 && (hi.abs() - 4.5).abs() < 1e-3), "axis_plane_cut should isolate |z| = 4.5 end-cap: {cut:?}");

    let inner_box = [I::new(0.5, 1.5), I::new(0.0, 1.0), I::new(-4.0, 4.0)];
    let stripped = strip_satisfied_conjuncts(&clear_tape, &ctx(), inner_box).expect("strip_satisfied_conjuncts should drop |z| - 4.5 on z in [-4, 4]");
    assert_eq!(weak_axes(&stripped), [false, false, true], "after stripping |z| - 4.5, Z (1e-7 tilt) must be flagged as weak axis");

    let (v_clear, boxes_clear) = certify_overlap_volume(&clear_tape, &ctx(), [0.5, 0.0, -20.0], [1.5, 1.0, 20.0], TOL, 4096);
    assert!(
        matches!(v_clear, OverlapVolume::CertifiedBelow { upper } if upper < TOL),
        "clear tilted periodic extrusion should certify below {TOL}: {v_clear:?} ({boxes_clear} boxes)"
    );
    assert!(boxes_clear <= 2048, "expected axis_plane_cut + strip_satisfied_conjuncts + weak_axes to avoid Z splits, took {boxes_clear} boxes");

    // Analytic volume: on [0.5, 1.0), crest - 0.1 averages 0.2 (area 0.10); on [1.0, 1.25], crest <= 0.1 (area 0);
    // on [1.25, 1.5], crest - 0.1 averages 0.05 (area 0.0125) -> 0.1125 * 9.0 = 1.0125 mm^3 (1e-7 tilt changes by < 1e-6).
    let analytic_vol = 0.1125 * 9.0;
    let (v_clash, _) = certify_overlap_volume(&build(0.1, 4.5), &ctx(), [0.5, 0.0, -20.0], [1.5, 1.0, 20.0], TOL, 4096);
    assert!(
        matches!(v_clash, OverlapVolume::Exceeds { lower, upper, .. } if lower >= TOL && lower <= analytic_vol && analytic_vol <= upper),
        "real overlap in tilted periodic extrusion must exceed {TOL} and enclose analytic vol {analytic_vol}: {v_clash:?}"
    );
}

#[test]
fn nan_conjunct_strip_and_floor_split_soundness() {
    // 1. NaN-absorbing `max(select(x, NaN, 1), -1)`: on x < 0, `f64::max(NaN, -1) = -1 < 0`
    // (inside volume = 1.0 on [-1, 1] x [0, 1] x [0, 1]). Stripping `-1` would leave `NaN` (outside).
    let mut b1 = B::new();
    let x = b1.v(Var::X);
    let c_nan = b1.c(f64::NAN);
    let c1 = b1.c(1.0);
    let cm1 = b1.c(-1.0);
    let sel = b1.0.select(x, c_nan, c1);
    let root1 = b1.bin(BinOp::Max, sel, cm1);
    let t1 = Arc::new(b1.tape(root1));
    let box1 = [I::new(-1.0, 1.0), I::new(0.0, 1.0), I::new(0.0, 1.0)];
    assert!(strip_satisfied_conjuncts(&t1, &ctx(), box1).is_none(), "must not strip numeric conjunct when a retained term can be NaN");
    let (v1, _) = certify_overlap_volume(&t1, &ctx(), [-1.0, 0.0, 0.0], [1.0, 1.0, 1.0], 0.5, 512);
    assert!(!matches!(v1, OverlapVolume::CertifiedBelow { .. }), "max(select(x, NaN, 1), -1) has volume 1.0 and must not certify below 0.5: {v1:?}");

    // 2A. Upper floor split with NaN masked by finite interval `-exp(-exp(abs(select(y, NaN, 0))))`:
    // using only `Neg`/`Abs`/`Exp`/`Floor` (never `Add`/`Sub`, which map NaN to 0 via `defined`),
    // on y < 0 the floor argument is NaN, `floor(NaN) = NaN`, and `max(NaN, -0.25) = -0.25 < 0`
    // (true inside volume = 0.5 on [0, 1] x [-0.5, 0.5] x [0, 1]). On y >= 0, `arg = -exp(-1) ~= -0.368`,
    // `floor(arg) = -1`, and `max(-1, 1) = +1 > 0` (outside), while `over[arg] = [-0.368, 0.0]` is
    // finite, `over[floor(arg)] = [-1, 0]` straddles 0, and `over[root2] = [-0.25, 1.0]`.
    let mut b2 = B::new();
    let y = b2.v(Var::Y);
    let c_nan = b2.c(f64::NAN);
    let c0 = b2.c(0.0);
    let u = b2.0.select(y, c_nan, c0);
    let au = b2.un(UnOp::Abs, u);
    let e1 = b2.un(UnOp::Exp, au);
    let ne1 = b2.un(UnOp::Neg, e1);
    let e2 = b2.un(UnOp::Exp, ne1);
    let arg = b2.un(UnOp::Neg, e2);
    let fl = b2.un(UnOp::Floor, arg);
    let cm025 = b2.c(-0.25);
    let c1 = b2.c(1.0);
    let side_guard = b2.0.select(y, cm025, c1);
    let root2 = b2.bin(BinOp::Max, fl, side_guard);
    let t2 = Arc::new(b2.tape(root2));
    let box2 = [I::new(0.0, 1.0), I::new(-0.5, 0.5), I::new(0.0, 1.0)];
    assert!(eval_point(&t2, &ctx(), [0.5, -0.25, 0.5]) < 0.0, "NaN side must evaluate strictly negative (-0.25)");
    assert!(eval_point(&t2, &ctx(), [0.5, 0.25, 0.5]) > 0.0, "finite side must evaluate strictly positive (+1.0)");
    assert!(floor_split_branches(&t2, &ctx(), box2, true).is_none(), "must not floor-split when argument can be NaN despite finite interval");
    assert!(!proven_empty(&t2, &ctx(), box2), "proven_empty must not drop box with NaN-absorbed negative max");
    let (v2, _) = certify_overlap_volume(&t2, &ctx(), [0.0, -0.5, 0.0], [1.0, 0.5, 1.0], 0.25, 512);
    assert!(!matches!(v2, OverlapVolume::CertifiedBelow { .. }), "NaN floor argument with outer max(-0.25) has volume 0.5: {v2:?}");

    // 2B. Lower floor split with NaN root: `select(x - 1, floor(x) - 0.5, NaN)` on x in [0.5, 1.5]
    // is negative ONLY for x < 1 (true volume = 0.5), never for x >= 1 where root is NaN.
    let mut b3 = B::new();
    let x = b3.v(Var::X);
    let c1 = b3.c(1.0);
    let cond = b3.bin(BinOp::Sub, x, c1);
    let fl = b3.un(UnOp::Floor, x);
    let c05 = b3.c(0.5);
    let lo_arm = b3.bin(BinOp::Sub, fl, c05);
    let c_nan = b3.c(f64::NAN);
    let root3 = b3.0.select(cond, lo_arm, c_nan);
    let t3 = Arc::new(b3.tape(root3));
    let box3 = [I::new(0.5, 1.5), I::new(0.0, 1.0), I::new(0.0, 1.0)];
    assert!(floor_split_branches(&t3, &ctx(), box3, false).is_none(), "must not lower-floor-split when root can be NaN");
    let (v3, _) = certify_overlap_volume(&t3, &ctx(), [0.5, 0.0, 0.0], [1.5, 1.0, 1.0], 0.75, 512);
    assert!(!matches!(v3, OverlapVolume::Exceeds { .. }), "select(x - 1, floor(x) - 0.5, NaN) has volume 0.5 and must never exceed 0.75: {v3:?}");

    // 2C. CornerReach exclusion: `C = CornerReach(floor(x), -1e308, 1e308, -1)` evaluates to +inf at
    // points while its interval bound is 1e308. Both conjunct stripping and floor splitting must decline.
    let mut b4 = B::new();
    let x = b4.v(Var::X);
    let fl_x = b4.un(UnOp::Floor, x);
    let cm_big = b4.c(-1e308);
    let c_big = b4.c(1e308);
    let cm1 = b4.c(-1.0);
    let cr = b4.0.corner_reach(fl_x, cm_big, c_big, cm1);
    let c_15 = b4.c(1.5e308);
    let cr_sub = b4.bin(BinOp::Sub, cr, c_15);
    let c_0375 = b4.c(0.375);
    let x_sub = b4.bin(BinOp::Sub, x, c_0375);
    let root4 = b4.bin(BinOp::Max, cr_sub, x_sub);
    let t4 = Arc::new(b4.tape(root4));
    let box4 = [I::new(0.25, 0.5), I::new(0.0, 1.0), I::new(0.0, 1.0)];
    assert!(eval_point(&t4, &ctx(), [0.3, 0.5, 0.5]) > 0.0, "CornerReach strip fixture must evaluate outside (+inf)");
    assert!(strip_satisfied_conjuncts(&t4, &ctx(), box4).is_none(), "must not strip conjuncts when tape contains CornerReach");

    let mut b5 = B::new();
    let x = b5.v(Var::X);
    let fl_x = b5.un(UnOp::Floor, x);
    let cm_big = b5.c(-1e308);
    let c_big = b5.c(1e308);
    let cm1 = b5.c(-1.0);
    let cr = b5.0.corner_reach(fl_x, cm_big, c_big, cm1);
    let cr_zero = b5.bin(BinOp::Sub, cr, c_big);
    let c_0375 = b5.c(0.375);
    let x_sub = b5.bin(BinOp::Sub, x, c_0375);
    let a5 = b5.bin(BinOp::Add, cr_zero, x_sub);
    let fl5 = b5.un(UnOp::Floor, a5);
    let root5 = b5.un(UnOp::Neg, fl5);
    let t5 = Arc::new(b5.tape(root5));
    assert!(eval_point(&t5, &ctx(), [0.3, 0.5, 0.5]) < 0.0, "CornerReach floor fixture must evaluate inside (-inf)");
    assert!(floor_split_branches(&t5, &ctx(), box4, true).is_none(), "must not floor-split when tape contains CornerReach");
}
