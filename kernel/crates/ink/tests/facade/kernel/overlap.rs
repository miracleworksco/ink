//! A screw's thread in a tapped hole, as std models both: the volume they share against the overlap tolerance.

use ink::eval::Ctx;
use ink::query::{OverlapVolume, certify_overlap_volume};
use ink::tape::Tape;
use std::sync::Arc;

/// An M6 x 1 screw, 8 long, in a plate 5 thick tapped `clear` over the screw's thread all round (std's
/// thread-iso: a tapped thread is the void of the thread less its clearance).
fn tapped(clear: f64, boxes: usize) -> (OverlapVolume, usize) {
    let src = format!(
        "(def screw (max (thread-iso 6 1) (- (abs z) 4)))
(def plate (max (box 14 14 5) (neg (- (thread-iso 6 1) {clear}))))
(def both (max screw plate))"
    );
    let (_, both) = crate::field(&src, "both");
    certify_overlap_volume(&Arc::new(both), &Ctx::new(0.0, Vec::new()), [-7.5, -7.5, -3.0], [7.5, 7.5, 3.0], 1e-3, boxes)
}

#[test]
fn a_screw_in_a_tapped_hole_is_under_the_threshold_with_clearance_and_never_when_it_cuts_in() {
    // 0.03 clear, about what DeskCam's 1/4-20 camera screw has in the camera's tap (0.0326).
    let (v, boxes) = tapped(0.03, 1 << 16);
    assert!(matches!(v, OverlapVolume::CertifiedBelow { .. }), "{v:?} in {boxes} boxes");

    // 10 um into the plate over its whole thread (about 1 mm^3), and 0.2 um (about 0.03): each shown over the
    // threshold, with a point inside both.
    for into in [0.01, 2e-4] {
        let (v, boxes) = tapped(-into, 1 << 16);
        let OverlapVolume::Exceeds { lower, witness: Some(p), .. } = v else { panic!("{into} into the plate: {v:?} in {boxes} boxes") };
        assert!(lower >= 1e-3 && p.iter().all(|x| x.abs() < 7.5), "{lower} at {p:?}");
    }

    // Flank on flank, no clearance, identical thread frame: exact emptiness checks now prove
    // zero overlap volume cleanly (`upper == 0.0`).
    let (v, boxes) = tapped(0.0, 1 << 12);
    assert_eq!(v, OverlapVolume::CertifiedBelow { upper: 0.0 }, "{v:?} in {boxes} boxes");
}

#[test]
fn phase_rotated_mating_thread_and_drafted_fillet_on_flat_plate_are_certified() {
    // 1. Dialight-style M8x0.75 indicator (thread + rear insulator) with zero-clearance mating nut
    // placed in exact relative coords matching `(rot-x 180) (along-thread -5 0.75)` (`placed_relative`).
    let led_src = r#"
(def ind (min (max (thread-iso 8 0.75) (slab-z -8 0)) (extrude-z (circle-2d 3.2) -14 -8)))
(def nut-local (subtract (extrude-z (hexagon-2d 10) 0 2.5) (thread-iso 8 0.75)))
(def nut (warp nut-local (+ (* -0.5 x) (* 0.8660254037844386 y)) (+ (* 0.8660254037844386 x) (* 0.5 y)) (- -5 z)))
(def both (max ind nut))
"#;
    let (_, led_both) = crate::field(led_src, "both");
    let (v_led, n_led) = certify_overlap_volume(&Arc::new(led_both), &Ctx::new(0.0, Vec::new()), [-5.5, -5.5, -8.1], [5.5, 5.5, -4.9], 1e-3, 1 << 14);

    // 2. Real Hammond 1590C dimensions (119.5 x 94, corner r=5.5, bottom fillet r=2.5, 2.25° draft) flush on z <= 0.
    let box_src = r#"
(def a 2.25)
(def s (tan (deg->rad a)))
(def out (/ (+ (rounded-rect-2d 119.5 94 5.5) (* s (- 52.5 z))) (sqrt (+ 1 (square s)))))
(def ctrl (max (- z 52.5) (fillet-intersect out (neg z) 2.5 (+ 90 a))))
(def plate (max z (- -8 z) (- (abs x) 70) (- (abs y) 60)))
(def both (max ctrl plate))
"#;
    let (_, box_both) = crate::field(box_src, "both");
    let (v_corner, n_corner) = certify_overlap_volume(&Arc::new(box_both.clone()), &Ctx::new(0.0, Vec::new()), [50.0, 38.0, -0.2], [62.0, 50.0, 0.2], 1e-3, 1 << 12);
    assert!(matches!(v_corner, OverlapVolume::CertifiedBelow { .. }) && n_corner <= 16, "Fillet corner: {v_corner:?} in {n_corner}");
    let (v_full, n_full) = certify_overlap_volume(&Arc::new(box_both), &Ctx::new(0.0, Vec::new()), [-61.0, -49.0, -2.0], [61.0, 49.0, 1.3], 1e-3, 1 << 16);
    assert!(matches!(v_led, OverlapVolume::CertifiedBelow { .. }), "LED thread failed: {v_led:?} in {n_led} boxes");
    assert!(matches!(v_full, OverlapVolume::CertifiedBelow { .. }), "Fillet full failed: {v_full:?} in {n_full} boxes");
    assert!(n_full <= 32, "nonlinear elimination should certify full enclosure quickly, took {n_full} boxes");

    // Negative check 1: phase-rotated mating thread shifted off pitch (0.15 mm axial clash) must Exceeds.
    let led_clash_src = r#"
(def ind (min (max (thread-iso 8 0.75) (slab-z -8 0)) (extrude-z (circle-2d 3.2) -14 -8)))
(def nut-local (subtract (extrude-z (hexagon-2d 10) 0 2.5) (thread-iso 8 0.75)))
(def nut (warp nut-local (+ (* -0.5 x) (* 0.8660254037844386 y)) (+ (* 0.8660254037844386 x) (* 0.5 y)) (- -5.15 z)))
(def both (max ind nut))
"#;
    let (_, led_clash) = crate::field(led_clash_src, "both");
    let (v_lc, _) = certify_overlap_volume(&Arc::new(led_clash), &Ctx::new(0.0, Vec::new()), [-5.5, -5.5, -8.1], [5.5, 5.5, -4.9], 1e-3, 1 << 14);
    assert!(matches!(v_lc, OverlapVolume::Exceeds { witness: Some(_), .. }), "misaligned rotated thread must Exceeds: {v_lc:?}");

    // Negative check 2: Hammond 1590C pushed 0.2 mm into the flat plate must Exceeds.
    let box_clash_src = r#"
(def a 2.25)
(def s (tan (deg->rad a)))
(def out (/ (+ (rounded-rect-2d 119.5 94 5.5) (* s (- 52.5 z))) (sqrt (+ 1 (square s)))))
(def ctrl (max (- z 52.5) (fillet-intersect out (neg z) 2.5 (+ 90 a))))
(def plate (max (- z 0.2) (- -8 z) (- (abs x) 70) (- (abs y) 60)))
(def both (max ctrl plate))
"#;
    let (_, box_clash) = crate::field(box_clash_src, "both");
    let (v_bc, _) = certify_overlap_volume(&Arc::new(box_clash), &Ctx::new(0.0, Vec::new()), [-61.0, -49.0, -2.0], [61.0, 49.0, 1.3], 1e-3, 1 << 14);
    assert!(matches!(v_bc, OverlapVolume::Exceeds { witness: Some(_), .. }), "penetrating filleted enclosure must Exceeds: {v_bc:?}");
}

/// A turn about the unit axis `u` by `deg`, as the floats come to.
fn turn(u: [f64; 3], deg: f64) -> [[f64; 3]; 3] {
    let n = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
    let u = u.map(|x| x / n);
    let (s, c) = deg.to_radians().sin_cos();
    std::array::from_fn(|i| std::array::from_fn(|j| c * (i == j) as u8 as f64 + (1.0 - c) * u[i] * u[j] + s * [[0.0, -u[2], u[1]], [u[2], 0.0, -u[0]], [-u[1], u[0], 0.0]][i][j]))
}

/// The field `name` stood by the rotation `r` and the move `t`: read at its own coordinates R^T (x - t), each a sum
/// of all three terms, as an assembly check writes a part that stands square to no axis.
fn stood(name: &str, r: [[f64; 3]; 3], t: [f64; 3]) -> String {
    let own = |i: usize| format!("(+ (+ (* {:?} (- x {:?})) (* {:?} (- y {:?}))) (* {:?} (- z {:?})))", r[0][i], t[0], r[1][i], t[1], r[2][i], t[2]);
    format!("(warp {name} {} {} {})", own(0), own(1), own(2))
}

/// Dialight 607-1312-110F (an M7 x 0.75 panel lamp: bezel, threaded barrel, collar, header and two terminals) and
/// its chamfered nut, as the catalog models both, the nut turned onto the barrel's thread behind a 5 mm panel,
/// `(at (rot-x 180) (along-thread -5 0.75))` on the lamp's thread frame, and pushed `push` further along it. The
/// pair stands by `r` and `t`: with none, it is written in the lamp's own frame, as a check asks of a lamp that
/// stands square to the axes. With the pair, the box a check asks of (the lamp's own, about the nut, stood too).
fn lamp_and_nut(push: f64, stand: Option<([[f64; 3]; 3], [f64; 3])>) -> (Tape, [f64; 3], [f64; 3]) {
    const PARTS: &str = r#"
(def bezel (subtract (min (extrude-z (circle-2d 4.065) 0 0.75) (cone-z 4.065 2.1 0.65 2.5)) (extrude-z (circle-2d 2.03) 2.28 2.65)))
(def barrel (max (thread-iso 7 0.75) (slab-z -8.12 0.14)))
(def collar (extrude-z (circle-2d 3) -9.8 -7.84))
(def header (extrude-z (circle-2d 2.825) -12.3 -9.68))
(def terminals (min (move (extrude-z (rect-2d 0.4 0.4) -16.38 -12.1) 0 1.25 0) (move (extrude-z (rect-2d 0.4 0.4) -16.38 -12.1) 0 -1.25 0)))
(def lamp (min (min (tag bezel bezel) (tag thread barrel)) (tag collar collar) (tag header header) (tag terminals terminals)))
(def r (/ 7.5 (sqrt 3)))
(def nut (subtract (max (extrude-z (hexagon-2d 7.5) 0 2)
                        (min (cone-z 3.75 (+ r 0.08) 0 0.25) (extrude-z (circle-2d (+ r 0.08)) 0.19 1.81) (cone-z (+ r 0.08) 3.75 1.75 2)))
                   (tag thread (thread-iso 7 0.75))))
"#;
    let (lo, hi) = ([-4.90281250000001, -4.902812499999982, -7.949687500000039], [4.902812500000067, 4.902812500000039, -4.97999999999999]);
    // The nut's own frame in the lamp's: half over about x, then a third of a turn about z, 5 down the thread.
    let (nr, nt) = ([[-0.5, 0.8660254037844386, 0.0], [0.8660254037844386, 0.5, 0.0], [0.0, 0.0, -1.0]], [0.0, 0.0, -5.0 - push]);
    let Some((r, t)) = stand else {
        let src = format!("{PARTS}(def both (max lamp (warp nut (+ (* -0.5 x) (* 0.8660254037844386 y)) (+ (* 0.8660254037844386 x) (* 0.5 y)) (+ {:?} (neg z)))))", nt[2]);
        return (crate::field(&src, "both").1, lo, hi);
    };
    let at = |p: [f64; 3]| -> [f64; 3] { std::array::from_fn(|i| (0..3).map(|k| r[i][k] * p[k]).sum::<f64>() + t[i]) };
    let both: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| r[i][k] * nr[k][j]).sum()));
    let src = format!("{PARTS}(def both (max {} {}))", stood("lamp", r, t), stood("nut", both, at(nt)));
    let (mut wlo, mut whi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for corner in 0..8 {
        let p = at(std::array::from_fn(|k| if corner >> k & 1 == 0 { lo[k] } else { hi[k] }));
        for i in 0..3 {
            (wlo[i], whi[i]) = (wlo[i].min(p[i]), whi[i].max(p[i]));
        }
    }
    (crate::field(&src, "both").1, wlo, whi)
}

/// desktop-cnc's two panel lamps and their nuts were the catalog's only pairs left unsettled: no answer after
/// 66 thousand boxes, at most 0.075 mm^3. Square to the axes the pair is asked in the lamp's frame, and turned
/// or leant in the assembly it is asked in the world's, where no thread is about z.
#[test]
fn a_nut_on_a_panel_lamps_thread_is_under_the_threshold_wherever_the_assembly_stands() {
    let at = [148.1784, -228.4473, 55.071];
    let lean = (0..3).fold(turn([0.0, 0.0, 1.0], 0.0), |m, k| {
        let next = turn(std::array::from_fn(|i| (i == k) as u8 as f64), [17.3, 41.9, 73.1][k]);
        std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|n| next[i][n] * m[n][j]).sum()))
    });
    let stands = [None, Some((turn([0.0, 0.0, 1.0], 37.0), at)), Some((turn([0.0, 1.0, 0.0], 30.0), at)), Some((lean, at))];
    for (n, stand) in stands.into_iter().enumerate() {
        let certify = |push: f64, boxes: usize| {
            let (both, lo, hi) = lamp_and_nut(push, stand);
            certify_overlap_volume(&Arc::new(both), &Ctx::new(0.0, Vec::new()), lo, hi, 1e-3, boxes)
        };
        let (v, boxes) = certify(0.0, 1 << 16);
        assert!(matches!(v, OverlapVolume::CertifiedBelow { .. }) && boxes <= 2048, "stand {n}: {v:?} in {boxes} boxes");
        // 1 um further down the thread a flank's side shares about 0.02 mm^3 with its mate, and 0.15 mm far
        // more: never under the threshold, and the second shown over it.
        let (v, boxes) = certify(1e-3, 1 << 14);
        assert!(!matches!(v, OverlapVolume::CertifiedBelow { .. }), "stand {n}, 1 um in: {v:?} in {boxes} boxes");
        let (v, boxes) = certify(0.15, 1 << 14);
        assert!(matches!(v, OverlapVolume::Exceeds { witness: Some(_), .. }), "stand {n}, 0.15 in: {v:?} in {boxes} boxes");
    }
}
