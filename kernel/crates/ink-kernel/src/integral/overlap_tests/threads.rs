//! A nut on a screw's thread, flank on flank, wherever the pair stands: under the threshold in a few boxes, and
//! never once the nut is pushed into the thread.

use super::*;
use crate::integral::overlap::{about_axis_field, section_tape};
use ink_core::eval::{eval_interval_every, eval_point};

/// std's thread-iso in a part's own frame, its promise the frame's (as a placed part's is).
fn thread(b: &mut B, at: &Frame, d: f64, p: f64) -> NodeId {
    let v = [b.v(Var::X), b.v(Var::Y), b.v(Var::Z)];
    let f = b.thread_iso(v, d, p);
    b.0.subst(f, &[(Var::X, at.0[0]), (Var::Y, at.0[1]), (Var::Z, at.0[2])])
}

/// How a nut stands on its screw: moved `up` the thread and turned with it (so in phase), then pushed `push`
/// further along and leant `lean` degrees about its own x.
#[derive(Clone, Copy, Default)]
struct Seat {
    up: f64,
    push: f64,
    lean: f64,
}

/// An M6 x `pitch` screw 12 long and a nut 2 thick of an M6 x 1 thread with no clearance (a ring of radius 5.5),
/// seated as `seat` says, the pair stood by `r` and `t`; and a box that holds the nut.
fn nut_on_screw(r: [[f64; 3]; 3], t: V3, seat: Seat, pitch: f64) -> (Arc<Tape>, V3, V3) {
    let mut b = B::new();
    let own = times(turn([0.0, 0.0, 1.0], 360.0 * seat.up), turn([1.0, 0.0, 0.0], seat.lean));
    let (nr, rise) = (times(r, own), seat.up + seat.push);
    let nt: V3 = std::array::from_fn(|i| r[i][2] * rise + t[i]);
    let (sf, nf) = (Frame::at(&mut b, r, t), Frame::at(&mut b, nr, nt));
    let (st, ends) = (thread(&mut b, &sf, 6.0, pitch), sf.slab(&mut b, 2, 0.0, 6.0));
    let screw = b.bin(BinOp::Max, st, ends);
    let (nt_, cap, rim) = (thread(&mut b, &nf, 6.0, 1.0), nf.slab(&mut b, 2, 0.0, 1.0), nf.round(&mut b, 5.5));
    let void = b.un(UnOp::Neg, nt_);
    let nut = b.max3(void, cap, rim);
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for corner in 0..8 {
        let p: V3 = std::array::from_fn(|k| if corner >> k & 1 == 0 { [-5.6, -5.6, rise - 1.2][k] } else { [5.6, 5.6, rise + 1.2][k] });
        for i in 0..3 {
            let x = (0..3).map(|k| r[i][k] * p[k]).sum::<f64>() + t[i];
            (lo[i], hi[i]) = (lo[i].min(x), hi[i].max(x));
        }
    }
    (both(&mut b, screw, nut), lo, hi)
}

/// Upright at the origin; turned about z and moved off; and leant over about no axis of the frame.
fn stands() -> [([[f64; 3]; 3], V3); 3] {
    [(UPRIGHT, [0.0; 3]), (turn([0.0, 0.0, 1.0], 37.0), [148.1784, -228.4473, 55.071]), (turn([1.0, 2.0, 3.0], 50.0), [-31.7, 12.3, 250.9])]
}

#[test]
fn a_nut_flush_on_its_thread_is_under_the_threshold_wherever_the_pair_stands() {
    for (n, (r, t)) in stands().into_iter().enumerate() {
        for up in [0.0, 2.3, -3.875] {
            let (tape, lo, hi) = nut_on_screw(r, t, Seat { up, ..Seat::default() }, 1.0);
            let (v, boxes) = asked(&tape, lo, hi);
            assert!(matches!(v, OverlapVolume::CertifiedBelow { .. }) && boxes <= 4096, "stand {n}, {up} up: {v:?} in {boxes} boxes");
        }
    }
}

/// The bound's ground: the field its section is taken of is at most the pair's own at every point, each read at
/// its own coordinates (the point's distance from the threads' axis, its height along it, and that height less
/// the lead's share of its angle about the axis).
#[test]
fn the_field_about_the_axis_is_at_most_the_pairs_at_every_point() {
    // Repeat the tilted placement with a small lean between the axes. Its
    // deviation is large enough to expose a missing Lipschitz correction.
    for (n, ((r, t), lean)) in stands().map(|s| (s, 0.0)).into_iter().chain([(stands()[2], 0.001)]).enumerate() {
        // Pushed 50 um in, so that some of each draw is inside both.
        let (tape, lo, hi) = nut_on_screw(r, t, Seat { up: 2.3, push: 0.05, lean }, 1.0);
        let region: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
        let over = eval_interval_every(&tape, &ctx(), region);
        let (kept, lead, turned) = about_axis_field(&tape, &ctx(), &over, region).expect("a thread's axis");
        let (q, o) = turned.frame;
        assert!((lead.lo - 1.0).abs() < 1e-12 && (lead.hi - 1.0).abs() < 1e-12, "stand {n}: lead {lead:?}");
        // A rotation: its rows unit and square to each other, within what the floats come to.
        for i in 0..3 {
            for j in 0..3 {
                let d: f64 = (0..3).map(|k| q[i][k].mid() * q[j][k].mid()).sum();
                assert!((d - (i == j) as u8 as f64).abs() < 1e-12 && (0..3).all(|k| q[i][k].hi - q[i][k].lo < 1e-12), "stand {n}: rows {i} and {j}");
            }
        }
        let mut draw = draws(0x9E3779B97F4A7C15 ^ n as u64);
        let (mut inside, mut least) = (0, f64::INFINITY);
        for _ in 0..40_000 {
            let x: V3 = std::array::from_fn(|k| draw(lo[k], hi[k]));
            let w: V3 = std::array::from_fn(|j| (0..3).map(|k| q[j][k].mid() * (x[k] - o[k])).sum());
            assert!((0..3).all(|j| turned.region[j].contains(w[j])), "stand {n}: {w:?} out of {:?}", turned.region);
            let (dist, angle) = (w[0].hypot(w[1]), w[1].atan2(w[0]));
            let phase = (w[2] - lead.lo * angle / std::f64::consts::TAU).rem_euclid(lead.lo);
            let (own, about) = (eval_point(&tape, &ctx(), x), eval_point(&kept, &ctx(), [dist, w[2], phase]));
            assert!(about <= own + 1e-9, "stand {n}: {about} over {own} at {x:?}");
            inside += (own < 0.0) as usize;
            least = least.min(own - about);
        }
        // Material was drawn, and the bound is no slack one: it meets the pair's field to the floats' rounding.
        assert!(inside > 0 && (lean != 0.0 || least < 1e-9), "stand {n}: {inside} inside, the nearest {least} under");
    }
}

/// Pushed `s` along the thread (less than the quarter pitch between two teeth at their root), the nut shares
/// with the screw, at each distance from the axis between the thread's minor and major radii and each angle, a
/// height `s` of every tooth in it: `s` times the ring between the radii, `pi (3^2 - 2.4587341^2)`, for each of
/// the 2 pitches of the nut's thickness, whatever the phase its ends cut the thread at. About 18.56 mm^3 a mm.
fn shared(push: f64) -> f64 {
    2.0 * push * std::f64::consts::PI * (9.0 - (3.0 - 0.5412659f64).powi(2))
}

#[test]
fn a_nut_pushed_into_its_thread_is_never_under_what_it_shares_and_its_bounds_hold_that() {
    for (n, (r, t)) in stands().into_iter().enumerate() {
        for push in [1e-6, 1e-4, 1e-2] {
            let (tape, lo, hi) = nut_on_screw(r, t, Seat { up: 2.3, push, ..Seat::default() }, 1.0);
            let true_volume = shared(push);
            // Never under half of what is shared; under 8 times it (a section counts each ring at the box's
            // greatest distance from the axis), with a bound that holds it.
            let (v, boxes) = certify_overlap_volume(&tape, &ctx(), lo, hi, 0.5 * true_volume, BOXES);
            assert!(!matches!(v, OverlapVolume::CertifiedBelow { .. }), "stand {n}, {push} in: {v:?} in {boxes} boxes, of {true_volume}");
            let (v, boxes) = certify_overlap_volume(&tape, &ctx(), lo, hi, 8.0 * true_volume, BOXES);
            let OverlapVolume::CertifiedBelow { upper } = v else { panic!("stand {n}, {push} in: {v:?} in {boxes} boxes, of {true_volume}") };
            assert!(upper >= true_volume * (1.0 - 1e-9), "stand {n}, {push} in: at most {upper}, of {true_volume}");
            // At the tolerance: under it only where what is shared is, and over it shown with a point.
            let (v, boxes) = asked(&tape, lo, hi);
            match v {
                OverlapVolume::CertifiedBelow { upper } => {
                    assert!(true_volume < TOL && upper >= true_volume * (1.0 - 1e-9), "stand {n}, {push} in: under {upper} in {boxes} boxes, of {true_volume}")
                }
                OverlapVolume::Exceeds { lower, upper, witness } => assert!(
                    lower >= TOL && lower <= true_volume * (1.0 + 1e-9) && true_volume * (1.0 - 1e-9) <= upper && witness.is_some(),
                    "stand {n}, {push} in: {v:?}, of {true_volume}"
                ),
                OverlapVolume::Unknown { lower, upper, .. } => {
                    assert!(lower <= true_volume * (1.0 + 1e-9) && true_volume * (1.0 - 1e-9) <= upper, "stand {n}, {push} in: {v:?}, of {true_volume}")
                }
            }
            assert!(push < 5e-4 || matches!(v, OverlapVolume::Exceeds { .. }), "stand {n}, {push} in: {v:?} in {boxes} boxes");
        }
    }
}

#[test]
fn a_nut_of_another_pitch_or_leant_on_its_thread_is_never_under_the_threshold() {
    for (n, (r, t)) in stands().into_iter().enumerate() {
        // An M6 x 1 nut on an M6 x 0.8 screw: no screw turns both.
        let (tape, lo, hi) = nut_on_screw(r, t, Seat::default(), 0.8);
        let (v, boxes) = asked(&tape, lo, hi);
        assert!(matches!(v, OverlapVolume::Exceeds { .. }), "stand {n}, pitches apart: {v:?} in {boxes} boxes");
        // Leant a degree, the nut cuts well into the thread; leant a billionth, by nothing a float holds.
        let (tape, lo, hi) = nut_on_screw(r, t, Seat { lean: 1.0, ..Seat::default() }, 1.0);
        let (v, boxes) = asked(&tape, lo, hi);
        assert!(matches!(v, OverlapVolume::Exceeds { .. }), "stand {n}, leant: {v:?} in {boxes} boxes");
        let (tape, lo, hi) = nut_on_screw(r, t, Seat { lean: 1e-9, ..Seat::default() }, 1.0);
        let (v, boxes) = asked(&tape, lo, hi);
        assert!(matches!(v, OverlapVolume::CertifiedBelow { upper } if upper < 1e-5), "stand {n}, leant a billionth: {v:?} in {boxes} boxes");
    }
}

#[test]
fn a_section_keeps_the_original_promise_away_from_the_query_box() {
    for collapsed in [true, false] {
        let mut b = B::new();
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let (two, one, half) = (b.c(2.0), b.c(1.0), b.c(0.5));
        let screw = b.thread_iso([x, y, z], 6.0, 1.0);
        let field = if collapsed {
            // A literal used both as a scale and as the substituted frame height.
            let r = b.bin(BinOp::Mul, two, x);
            let five = b.c(5.0);
            let value = b.bin(BinOp::Sub, r, five);
            let lip = b.0.lipschitz(value, two);
            b.0.subst(lip, &[(Var::Z, two)])
        } else {
            // The square wins locally at z/2 but exceeds the cap at the transported z.
            let sq = b.un(UnOp::Square, z);
            let capped = b.bin(BinOp::Min, sq, one);
            let level = b.c(0.85);
            let value = b.bin(BinOp::Sub, capped, level);
            let lip = b.0.lipschitz(value, two);
            let scale = b.bin(BinOp::Mul, half, z);
            b.0.subst(lip, &[(Var::Z, scale)])
        };
        let pair = both(&mut b, screw, field);
        let h = if collapsed { 2.0 } else { 1.8 };
        let region = [I::new(-3.0, 3.0), I::new(-3.0, 3.0), I::new(h, h + 0.01)];
        let sub = section_tape(&pair, &ctx(), region).unwrap();
        let over = eval_interval_every(&sub, &ctx(), region);
        let (kept, _, turned) = about_axis_field(&sub, &ctx(), &over, region).unwrap();
        let count = turned.leaves.iter().filter(|leaf| leaf.about.is_some()).count();
        assert_eq!(count, if collapsed { 2 } else { 4 });
        let at = [2.4, 0.0, h];
        let value = eval_point(&pair, &ctx(), at);
        let lower = eval_point(&kept, &ctx(), [at[0], h, h.fract()]);
        assert!(value < 0.0 && lower <= value + 1e-12, "{collapsed}: {lower} vs {value}");
    }
}
