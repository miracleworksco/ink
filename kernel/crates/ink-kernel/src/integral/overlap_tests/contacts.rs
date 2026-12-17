use super::{BOXES, Frame, TOL, UPRIGHT, asked, both, bounds, counted, ctx, draws, over, times, turn, under};
use crate::integral::overlap::{OverlapVolume, SWEEP_FIRST, certify_overlap_volume};
use crate::test_fields::B;
use ink_core::V3;
use ink_core::eval::{Ctx, ParamSpans};
use ink_core::graph::{BinOp, NodeId, UnOp, Var};
use std::f64::consts::PI;
use std::sync::Arc;

#[test]
fn two_blocks_flush_on_a_face_share_nothing() {
    let mut b = B::new();
    let f = Frame::upright(&mut b);
    let (left, right) = (f.block(&mut b, [-2.0, -1.0, -1.0], [0.0, 1.0, 1.0]), f.block(&mut b, [0.0, -1.0, -1.0], [2.0, 1.0, 1.0]));
    let tape = both(&mut b, left, right);
    assert_eq!(under(&tape, [-3.0; 3], [3.0; 3], 0.0, 1), 0.0);
}

#[test]
fn two_blocks_a_rounding_into_each_other_share_under_the_threshold() {
    // 1e-12 deep over a face of 2 by 2: 4e-12 mm^3, and 4e-9 at 1e-9 deep.
    for depth in [1e-12, 1e-9] {
        let mut b = B::new();
        let f = Frame::upright(&mut b);
        let (left, right) = (f.block(&mut b, [-2.0, -1.0, -1.0], [depth, 1.0, 1.0]), f.block(&mut b, [0.0, -1.0, -1.0], [2.0, 1.0, 1.0]));
        let tape = both(&mut b, left, right);
        let upper = under(&tape, [-3.0; 3], [3.0; 3], 4.0 * depth, 1);
        // Settled in the first box: the depth across the whole region's section (6 by 6), not the blocks' own.
        assert!(upper <= 36.01 * depth, "{upper} for {depth} deep");
    }
}

#[test]
fn two_blocks_flush_on_a_face_at_any_angle_share_under_the_threshold() {
    // Each placed by its own turn and move, so the two faces' slopes are each other's negatives only to rounding.
    for (axis, deg) in [([1.0, 2.0, 3.0], 37.0), ([0.3, -1.0, 0.2], 161.5), ([0.0, 0.0, 1.0], 45.0)] {
        let r = turn(axis, deg);
        let mut b = B::new();
        let (fa, fb) = (Frame::at(&mut b, r, [5.0, -3.0, 2.0]), Frame::at(&mut b, r, [5.0, -3.0, 2.0]));
        let (left, right) = (fa.block(&mut b, [-2.0, -1.0, -1.0], [0.0, 1.0, 1.0]), fb.block(&mut b, [0.0, -1.0, -1.0], [2.0, 1.0, 1.0]));
        let tape = both(&mut b, left, right);
        let upper = under(&tape, [1.0, -7.0, -2.0], [9.0, 1.0, 6.0], 0.0, 4096);
        assert!(upper < 1e-9, "{upper} at {deg} degrees about {axis:?}");
    }
}

#[test]
fn a_shaft_flush_in_its_bore_shares_under_the_threshold() {
    // The same radius to the bit, as a catalog's 3 mm shaft in a 3 mm bore: no clearance and no interference.
    for join in [BinOp::Max, BinOp::Emax] {
        let mut b = B::new();
        let f = Frame::upright(&mut b);
        let (shaft, sleeve) = (f.shaft(&mut b, 1.5, -4.0, 4.0, join), f.sleeve(&mut b, 1.5, 3.0, -1.25, 1.25));
        let tape = both(&mut b, shaft, sleeve);
        let upper = under(&tape, [-3.2, -3.2, -1.5], [3.2, 3.2, 1.5], 0.0, 2048);
        assert!(upper < 1e-9, "{upper}");
    }
}

#[test]
fn a_shaft_flush_in_its_bore_on_any_axis_shares_under_the_threshold() {
    // Along an axis no coordinate follows, and the sleeve turned about it from the shaft (a rotor in its bearing):
    // the two round terms' rows differ, and only their squares' sums agree, to rounding.
    for (axis, deg, spin) in [([1.0, 2.0, 3.0], 37.0, 0.0), ([1.0, 2.0, 3.0], 37.0, 71.0), ([-0.4, 0.1, 1.0], 123.0, 200.0), ([1.0, 0.0, 0.0], 90.0, 15.0)] {
        let r = turn(axis, deg);
        let t = [31.2, -4.7, 54.0];
        let mut b = B::new();
        let (fs, fb) = (Frame::at(&mut b, r, t), Frame::at(&mut b, times(r, turn([0.0, 0.0, 1.0], spin)), t));
        let (shaft, sleeve) = (fs.shaft(&mut b, 1.5, -4.0, 4.0, BinOp::Max), fb.sleeve(&mut b, 1.5, 3.0, -1.25, 1.25));
        let tape = both(&mut b, shaft, sleeve);
        let (lo, hi): (V3, V3) = (std::array::from_fn(|k| t[k] - 3.5), std::array::from_fn(|k| t[k] + 3.5));
        let upper = under(&tape, lo, hi, 0.0, 8192);
        assert!(upper < 1e-9, "{upper} at {deg} degrees about {axis:?}, turned {spin}");
    }
}

/// DeskCam Tilt-1's motor shaft in its MR63ZZ bearing, as the two fields narrow to at their contact (the
/// smart camera mount's `root/motor/rotor` and `root/shaft-bearing` at t = 0): a shaft
/// of radius 1.5 about the line y = 0, z = 54 along x, in a bore of the same radius whose mouth is chamfered by
/// 0.1 at x = 29.55 and 32.05. The whole pair is 1565 and 220 operations; its contact is these.
#[test]
fn the_deskcam_rotor_in_its_bearing_shares_under_the_threshold() {
    let mut b = B::new();
    // Each part's z along the world's -x, as the file's (rot-y -90) places both.
    let r = [[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
    let (rotor, bearing) = (Frame::at(&mut b, r, [33.6, 0.0, 54.0]), Frame::at(&mut b, r, [30.8, 0.0, 54.0]));
    let shaft = rotor.shaft(&mut b, 1.5, -0.5, 9.5, BinOp::Max);
    let ring = bearing.sleeve(&mut b, 1.5, 3.0, -1.25, 1.25);
    // The bore's chamfer: metal only where 0.1 past each face along z plus the distance into the bore is over 0.
    let (bore, ends) = (bearing.round(&mut b, 1.5), bearing.slab(&mut b, 2, 0.0, 1.25));
    let (into, tenth, slope) = (b.un(UnOp::Neg, bore), b.c(0.1), b.c(std::f64::consts::FRAC_1_SQRT_2));
    let sum = b.bin(BinOp::Add, ends, tenth);
    let sum = b.bin(BinOp::Add, sum, into);
    let chamfer = b.bin(BinOp::Mul, sum, slope);
    let ring = b.bin(BinOp::Max, ring, chamfer);
    let tape = both(&mut b, shaft, ring);
    // The overlap query region: where the two parts' bounds meet, grown by 0.02.
    let upper = under(&tape, [29.53, -1.52, 52.48], [32.07, 1.52, 55.52], 0.0, 2048);
    assert!(upper < 1e-9, "{upper}");
}

#[test]
fn a_cone_flush_in_its_seat_and_a_ball_flush_in_its_socket_share_under_the_threshold() {
    // A countersunk head in its countersink (90 degrees across) and a ball in a socket of its own radius, each
    // on a tilted frame, the seat turned about the axis from what sits in it.
    let (r, t) = (turn([1.0, 2.0, 3.0], 37.0), [12.0, -7.0, 3.0]);
    let (lo, hi): (V3, V3) = (std::array::from_fn(|k| t[k] - 6.5), std::array::from_fn(|k| t[k] + 6.5));

    let mut b = B::new();
    let (fh, fs) = (Frame::at(&mut b, r, t), Frame::at(&mut b, times(r, turn([0.0, 0.0, 1.0], 71.0)), t));
    let (cone, top) = (fh.cone(&mut b, 3.0, 45.0), fh.slab(&mut b, 2, 0.0, 1.5));
    let head = b.bin(BinOp::Max, cone, top);
    let (sink, plate) = (fs.cone(&mut b, 3.0, 45.0), fs.block(&mut b, [-6.0, -6.0, -1.5], [6.0, 6.0, 1.5]));
    let void = b.un(UnOp::Neg, sink);
    let seat = b.bin(BinOp::Max, plate, void);
    let tape = both(&mut b, head, seat);
    under(&tape, lo, hi, 0.0, 16384);
    let (v, boxes) = certify_overlap_volume(&tape, &ctx(), lo, hi, 1e-9, BOXES);
    assert!(matches!(v, OverlapVolume::CertifiedBelow { .. }), "a cone in its seat, to 1e-9: {v:?} in {boxes} boxes");

    let mut b = B::new();
    let (fb, fs) = (Frame::at(&mut b, r, t), Frame::at(&mut b, times(r, turn([0.0, 1.0, 0.0], 71.0)), t));
    let (ball, socket, block) = (fb.ball(&mut b, 4.0), fs.ball(&mut b, 4.0), fs.block(&mut b, [-6.0, -6.0, -6.0], [6.0, 6.0, 0.0]));
    let void = b.un(UnOp::Neg, socket);
    let seat = b.bin(BinOp::Max, block, void);
    let tape = both(&mut b, ball, seat);
    under(&tape, lo, hi, 0.0, 16384);
    let (v, boxes) = certify_overlap_volume(&tape, &ctx(), lo, hi, 1e-9, BOXES);
    assert!(matches!(v, OverlapVolume::CertifiedBelow { .. }), "a ball in its socket, to 1e-9: {v:?} in {boxes} boxes");
}

/// Two faces' bound against a count that is proven too: boxes at a contact, flush, apart or into each other by
/// up to 10 um, on any axis. No box's bounds may leave out what its cubes prove it holds, or hold what they
/// prove it does not.
#[test]
fn a_boxs_bounds_at_a_contact_hold_what_its_cubes_prove() {
    let mut draw = draws(0x9e3779b97f4a7c15);
    let (mut tight, mut cases) = (0, 0);
    for case in 0..240 {
        let r = turn([draw(-1.0, 1.0), draw(-1.0, 1.0), draw(0.2, 1.0)], draw(0.0, 360.0));
        let spin = turn([0.0, 0.0, 1.0], draw(0.0, 360.0));
        let t = [draw(-20.0, 20.0), draw(-20.0, 20.0), draw(-20.0, 20.0)];
        // Into each other by `by`: under 0, apart.
        let by = [0.0, draw(-1e-2, 1e-2), draw(0.0, 1e-2), draw(0.0, 1e-3)][case % 4];
        let mut b = B::new();
        let (fa, fb) = (Frame::at(&mut b, r, t), Frame::at(&mut b, times(r, spin), t));
        // A point of the contact, in the first part's frame.
        let (pair, on) = match case % 3 {
            0 => {
                let (shaft, sleeve) = (fa.shaft(&mut b, 1.5 + by, -4.0, 4.0, BinOp::Max), fb.sleeve(&mut b, 1.5, 3.0, -4.0, 4.0));
                let a = draw(0.0, 2.0 * PI);
                ((shaft, sleeve), [1.5 * a.cos(), 1.5 * a.sin(), draw(-1.0, 1.0)])
            }
            1 => {
                let (ball, socket) = (fa.ball(&mut b, 4.0 + by), fb.ball(&mut b, 4.0));
                let (a, z) = (draw(0.0, 2.0 * PI), draw(-0.9, 0.9));
                let w = 4.0 * (1.0 - z * z).sqrt();
                ((ball, b.un(UnOp::Neg, socket)), [w * a.cos(), w * a.sin(), 4.0 * z])
            }
            _ => {
                let (left, right) = (fa.block(&mut b, [-2.0, -2.0, -2.0], [by, 2.0, 2.0]), fa.block(&mut b, [0.0, -2.0, -2.0], [2.0, 2.0, 2.0]));
                ((left, right), [0.0, draw(-1.0, 1.0), draw(-1.0, 1.0)])
            }
        };
        let tape = both(&mut b, pair.0, pair.1);
        // The point in the world, and a box about it a few times the overlap's depth across.
        let at: V3 = std::array::from_fn(|i| t[i] + (0..3).map(|j| r[i][j] * on[j]).sum::<f64>());
        let half = [draw(0.004, 0.05), draw(0.004, 0.05), draw(0.004, 0.05)];
        let off = [draw(-0.5, 0.5), draw(-0.5, 0.5), draw(-0.5, 0.5)];
        let (lo, hi): (V3, V3) = (std::array::from_fn(|k| at[k] + half[k] * (off[k] - 1.0)), std::array::from_fn(|k| at[k] + half[k] * (off[k] + 1.0)));
        let (least, most) = counted(&tape, lo, hi, 20);
        for boxes in [1, 64] {
            let (v, _) = certify_overlap_volume(&tape, &ctx(), lo, hi, f64::MIN_POSITIVE, boxes);
            let (lower, upper) = bounds(v);
            assert!(lower <= most && least <= upper, "case {case}, {boxes} boxes, {by} deep: {lower}..{upper} against the proven {least}..{most}");
            if by <= 0.0 && boxes == 1 {
                cases += 1;
                tight += (upper <= 1e-6 * (hi[0] - lo[0]) * (hi[1] - lo[1]) * (hi[2] - lo[2])) as usize;
            }
        }
    }
    // Flush or apart, a box of the contact alone holds next to nothing, in one box.
    assert!(cases >= 60 && 10 * tight >= 9 * cases, "{tight} of {cases} flush boxes bounded in one");
}

#[test]
fn a_screw_in_its_clearance_hole_shares_nothing() {
    // A 1/4-20 screw's major diameter (6.35) in a hole 0.0326 clear of it all round, as DeskCam's camera screw
    // stands in the camera's tap, on a tilted axis.
    let r = turn([0.0, 1.0, 0.0], 90.0);
    let mut b = B::new();
    let f = Frame::at(&mut b, r, [27.3, 0.0, 68.2]);
    let (screw, plate) = (f.shaft(&mut b, 3.175, -9.5, 0.0, BinOp::Max), f.sleeve(&mut b, 3.2076, 8.0, -9.0, -1.0));
    let tape = both(&mut b, screw, plate);
    assert_eq!(under(&tape, [18.0, -8.5, 59.5], [28.5, 8.5, 76.9], 0.0, 4096), 0.0);
}

#[test]
fn two_blocks_into_each_other_by_a_thresholds_worth_are_never_under_it() {
    // A face of 2 by 2: 0.5 um deep is 0.002 mm^3, 2.5 um is 0.01, and 0.25 um is the threshold itself.
    for (depth, truth) in [(5e-4, 2e-3), (2.5e-3, 1e-2), (2.5e-4, 1e-3), (0.5, 2.0)] {
        for turned in [false, true] {
            let r = if turned { turn([1.0, 2.0, 3.0], 37.0) } else { UPRIGHT };
            let mut b = B::new();
            let f = Frame::at(&mut b, r, [0.0; 3]);
            let (left, right) = (f.block(&mut b, [-2.0, -1.0, -1.0], [depth, 1.0, 1.0]), f.block(&mut b, [0.0, -1.0, -1.0], [2.0, 1.0, 1.0]));
            let tape = both(&mut b, left, right);
            // The turned blocks' own corners cut the lattice's boxes: what they hold is bounded, not measured.
            over(&tape, [-4.0; 3], [4.0; 3], truth, !turned && truth > TOL);
        }
    }
}

#[test]
fn two_balls_lens_of_a_thresholds_worth_is_never_under_it() {
    // Two balls of radius 5 whose centres are 10 - d apart share a lens of two caps d / 2 high.
    for (d, settled) in [(0.016, false), (0.036, false), (0.2, true)] {
        let cap = 0.5 * d;
        let truth = 2.0 * PI * cap * cap * (15.0 - cap) / 3.0;
        assert!(truth > TOL);
        let mut b = B::new();
        let ball = |b: &mut B, cx: f64| Frame::at(b, UPRIGHT, [cx, 0.0, 0.0]).ball(b, 5.0);
        let (left, right) = (ball(&mut b, -5.0 + 0.5 * d), ball(&mut b, 5.0 - 0.5 * d));
        let tape = both(&mut b, left, right);
        over(&tape, [-1.0, -2.0, -2.0], [1.0, 2.0, 2.0], truth, settled);
    }
}

#[test]
fn a_press_fits_ring_is_never_under_the_threshold() {
    // A shaft over its bore's radius by 25 um (a press fit), 5 um and 1 um, over a length of 2.5: the ring between
    // them. The same on a tilted axis.
    for (over_by, settled) in [(0.025, true), (0.005, true), (0.001, false)] {
        let truth = PI * ((1.5 + over_by) * (1.5 + over_by) - 1.5 * 1.5) * 2.5;
        assert!(truth > TOL);
        for r in [UPRIGHT, turn([1.0, 2.0, 3.0], 37.0)] {
            let mut b = B::new();
            let f = Frame::at(&mut b, r, [0.0; 3]);
            let (shaft, sleeve) = (f.shaft(&mut b, 1.5 + over_by, -4.0, 4.0, BinOp::Max), f.sleeve(&mut b, 1.5, 3.0, -1.25, 1.25));
            let tape = both(&mut b, shaft, sleeve);
            over(&tape, [-3.5; 3], [3.5; 3], truth, settled && r == UPRIGHT);
        }
    }
}

#[test]
fn a_ring_thinner_than_the_threshold_is_bounded_from_above_by_no_less_than_it_holds() {
    // 0.03 um over a length of 2.5: 0.0007 mm^3, under the threshold and over nothing.
    let over_by = 3e-5;
    let truth = PI * ((1.5 + over_by) * (1.5 + over_by) - 1.5 * 1.5) * 2.5;
    let mut b = B::new();
    let f = Frame::upright(&mut b);
    let (shaft, sleeve) = (f.shaft(&mut b, 1.5 + over_by, -4.0, 4.0, BinOp::Max), f.sleeve(&mut b, 1.5, 3.0, -1.25, 1.25));
    let tape = both(&mut b, shaft, sleeve);
    let (v, _) = asked(&tape, [-3.5; 3], [3.5; 3]);
    let (lower, upper) = bounds(v);
    assert!(lower <= truth && truth <= upper, "{truth} is outside {lower}..{upper}: {v:?}");
    assert!(!matches!(v, OverlapVolume::Exceeds { .. }), "{v:?}");
}

#[test]
fn fields_that_are_no_distances_are_never_under_a_threshold_they_hold() {
    // The blocks 0.5 um into each other (0.002 mm^3), each field's sign kept and its size not: scaled far up and
    // far down, cubed, and weighed by a factor that changes across the box. Only the sign says what is inside.
    let warps: [(&str, fn(&mut B, NodeId) -> NodeId); 5] = [
        ("a millionth", |b, f| {
            let k = b.c(1e-6);
            b.bin(BinOp::Mul, f, k)
        }),
        ("a million times", |b, f| {
            let k = b.c(1e6);
            b.bin(BinOp::Mul, f, k)
        }),
        ("cubed", |b, f| {
            let sq = b.bin(BinOp::Mul, f, f);
            b.bin(BinOp::Mul, sq, f)
        }),
        ("by 1 + 50 y^2", |b, f| {
            let y = b.v(Var::Y);
            let (yy, k, one) = (b.bin(BinOp::Mul, y, y), b.c(50.0), b.c(1.0));
            let w = b.bin(BinOp::Mul, yy, k);
            let w = b.bin(BinOp::Add, w, one);
            b.bin(BinOp::Mul, f, w)
        }),
        ("by e^(3 z)", |b, f| {
            let (z, k) = (b.v(Var::Z), b.c(3.0));
            let kz = b.bin(BinOp::Mul, z, k);
            let w = b.un(UnOp::Exp, kz);
            b.bin(BinOp::Mul, f, w)
        }),
    ];
    for (name, warp) in warps {
        for which in 0..3 {
            let mut b = B::new();
            let f = Frame::upright(&mut b);
            let (left, right) = (f.block(&mut b, [-2.0, -1.0, -1.0], [5e-4, 1.0, 1.0]), f.block(&mut b, [0.0, -1.0, -1.0], [2.0, 1.0, 1.0]));
            let left = if which != 1 { warp(&mut b, left) } else { left };
            let right = if which != 0 { warp(&mut b, right) } else { right };
            let tape = both(&mut b, left, right);
            let (v, _) = asked(&tape, [-4.0; 3], [4.0; 3]);
            assert!(!matches!(v, OverlapVolume::CertifiedBelow { .. }), "{name} ({which}): {v:?}");
            let (lower, upper) = bounds(v);
            assert!(lower <= 2e-3 && 2e-3 <= upper, "{name} ({which}): 0.002 is outside {lower}..{upper}");
        }
    }
}

#[test]
fn a_bore_and_a_shaft_given_as_squares_are_bounded_and_never_said_to_overlap() {
    // x^2 + y^2 - r^2 and its negative: flush, with no root for a round term. No answer need be had; none is wrong.
    let mut b = B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (xx, yy, rr) = (b.bin(BinOp::Mul, x, x), b.bin(BinOp::Mul, y, y), b.c(2.25));
    let sum = b.bin(BinOp::Add, xx, yy);
    let shaft = b.bin(BinOp::Sub, sum, rr);
    let bore = b.un(UnOp::Neg, shaft);
    let ends = b.slab(z, 0.0, 1.0);
    let sleeve = b.bin(BinOp::Max, bore, ends);
    let tape = both(&mut b, shaft, sleeve);
    let (v, _) = asked(&tape, [-2.0; 3], [2.0; 3]);
    assert!(!matches!(v, OverlapVolume::Exceeds { .. }) && bounds(v).0 == 0.0, "{v:?}");
}

#[test]
fn a_search_out_of_boxes_gives_bounds_and_no_answer() {
    // A shaft flush in its bore on a tilted axis, and two balls' lens of 0.002 mm^3, with boxes for neither: what
    // was bounded is given, about the truth, and nothing is said of the threshold.
    let cap: f64 = 0.008;
    let lens = 2.0 * PI * cap * cap * (15.0 - cap) / 3.0;
    let mut b = B::new();
    let f = Frame::at(&mut b, turn([1.0, 2.0, 3.0], 37.0), [0.0; 3]);
    let (shaft, sleeve) = (f.shaft(&mut b, 1.5, -4.0, 4.0, BinOp::Max), f.sleeve(&mut b, 1.5, 3.0, -1.25, 1.25));
    let flush = both(&mut b, shaft, sleeve);
    let ball = |b: &mut B, cx: f64| Frame::at(b, UPRIGHT, [cx, 0.0, 0.0]).ball(b, 5.0);
    let (left, right) = (ball(&mut b, -5.0 + cap), ball(&mut b, 5.0 - cap));
    let lens_tape = both(&mut b, left, right);
    for (tape, truth) in [(&flush, 0.0), (&lens_tape, lens)] {
        for boxes in [0, 1, 2, 9, 64] {
            let (v, tested) = certify_overlap_volume(tape, &ctx(), [-3.5; 3], [3.5; 3], TOL, boxes);
            let OverlapVolume::Unknown { lower, upper, .. } = v else { panic!("{boxes} boxes: {v:?}") };
            assert!(lower <= truth && truth <= upper && upper <= 343.0001, "{boxes} boxes: {lower}..{upper}");
            assert!(tested <= boxes.max(1) + 512, "{tested} boxes tested of {boxes}");
        }
    }
}

#[test]
fn a_volume_over_a_span_is_not_answered() {
    // A block that moves with a ranged input, flush at one end of its span and 1 deep at the other.
    let mut b = B::new();
    let (x, p) = (b.v(Var::X), b.v(Var::Param(0)));
    let moved = b.bin(BinOp::Sub, x, p);
    let left = b.slab(moved, -1.0, 1.0);
    let right = b.slab(x, 1.0, 1.0);
    let (y, z) = (b.v(Var::Y), b.v(Var::Z));
    let (sy, sz) = (b.slab(y, 0.0, 1.0), b.slab(z, 0.0, 1.0));
    let sides = b.bin(BinOp::Max, sy, sz);
    let pair = b.bin(BinOp::Max, left, right);
    let f = b.bin(BinOp::Max, pair, sides);
    let tape = Arc::new(b.tape(f));
    let ranged = Ctx { p_spans: ParamSpans::new([(0, (0.0, 1.0))]), ..Ctx::new(0.0, vec![0.0]) };
    let (v, _) = certify_overlap_volume(&tape, &ranged, [-3.0; 3], [3.0; 3], TOL, BOXES);
    assert!(matches!(v, OverlapVolume::Unknown { lower: 0.0, upper, .. } if upper >= 4.0), "{v:?}");
    // At one value of it, it is answered: flush at 0, and 4 mm^3 at 1.
    let (v, _) = certify_overlap_volume(&tape, &Ctx::new(0.0, vec![0.0]), [-3.0; 3], [3.0; 3], TOL, BOXES);
    assert_eq!(v, OverlapVolume::CertifiedBelow { upper: 0.0 });
    let (v, _) = certify_overlap_volume(&tape, &Ctx::new(0.0, vec![1.0]), [-3.0; 3], [3.0; 3], TOL, BOXES);
    assert!(matches!(v, OverlapVolume::Exceeds { lower, .. } if lower > 3.99), "{v:?}");
}

#[test]
fn a_shaft_in_a_housing_of_many_bodies_is_bounded_through_the_sweeps() {
    // A shaft through a housing of twelve bodies about it, each bored in a frame of its own (as a swerve module's
    // parts each cut their own bore): long enough a search that the open boxes are swept as it goes. Clear of it,
    // it is under the threshold; pressed into it, a ring of known volume, it is never under it, and the bounds hold
    // the ring whatever the sweeps took out.
    let (r, t) = (turn([1.0, 2.0, 3.0], 51.0), [31.2, -4.7, 54.0]);
    let (lo, hi): (V3, V3) = (std::array::from_fn(|k| t[k] - 13.0), std::array::from_fn(|k| t[k] + 13.0));
    let tape = |shaft_r: f64| {
        let mut b = B::new();
        let shaft = Frame::at(&mut b, r, t).shaft(&mut b, shaft_r, -12.0, 12.0, BinOp::Max);
        let mut housing = None;
        for i in 0..12 {
            let f = Frame::at(&mut b, times(r, turn([0.0, 0.0, 1.0], 30.0 * i as f64)), t);
            let block = f.block(&mut b, [-1.0, -8.0, -6.0], [9.0, 8.0, 6.0]);
            let bore = f.round(&mut b, 4.0);
            let hole = b.un(UnOp::Neg, bore);
            let body = b.bin(BinOp::Max, block, hole);
            housing = Some(housing.map_or(body, |h| b.bin(BinOp::Min, h, body)));
        }
        both(&mut b, shaft, housing.unwrap())
    };
    for gap in [0.02, 1e-3, 1e-4] {
        let (v, boxes) = asked(&tape(4.0 - gap), lo, hi);
        assert!(boxes > SWEEP_FIRST, "{gap}: settled in {boxes} boxes, before any sweep");
        assert!(matches!(v, OverlapVolume::CertifiedBelow { .. }), "{gap} clear: {v:?} in {boxes} boxes");
    }
    for press in [1e-4, 1e-3] {
        // The ring the shaft's surplus radius cuts into the twelve-high bore.
        let ring = PI * (2.0 * 4.0 * press + press * press) * 12.0;
        over(&tape(4.0 + press), lo, hi, ring, false);
    }
}
