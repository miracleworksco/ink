//! Two parts that touch over a whole face, as std models both, each in a frame of its own: a check to a micron finds
//! they share no more in a few boxes, however the face curves, and finds a few microns more than that for what it is.

use ink::eval::Ctx;
use ink::query::{Proof, Verdict, prove_empty_within};
use ink::tape::Tape;
use std::sync::Arc;

const MICRON: f64 = 1e-3;

/// What `both` holds deeper than a micron between `lo` and `hi`, shown in `boxes` at most.
fn deeper(both: Tape, lo: [f64; 3], hi: [f64; 3], boxes: usize) -> Proof {
    prove_empty_within(&Arc::new(both), None, &Ctx::new(0.0, Vec::new()), lo, hi, None, 0.5 * MICRON, MICRON, boxes)
}

/// [`deeper`], over all of an outline's allowance where the field reads one.
fn allowed(src: &str, lo: [f64; 3], hi: [f64; 3], boxes: usize) -> Proof {
    let both = crate::field(src, "both").1;
    let n = both.params_read().into_iter().max().map_or(0, |k| k as usize + 1);
    let ctx = Ctx { p_spans: ink::eval::ParamSpans::new((0..n as u32).map(|k| (k, (-3e-6, 3e-6)))), ..Ctx::new(0.0, vec![0.0; n]) };
    prove_empty_within(&Arc::new(both), None, &ctx, lo, hi, None, 0.5 * MICRON, MICRON, boxes)
}

fn holds(src: &str, lo: [f64; 3], hi: [f64; 3], boxes: usize) {
    let p = allowed(src, lo, hi, boxes);
    assert!(p.verdict == Verdict::Proven, "{p:?}\n{src}");
}

fn fails(src: &str, lo: [f64; 3], hi: [f64; 3]) {
    let p = allowed(src, lo, hi, 1 << 16);
    assert!(matches!(p.verdict, Verdict::Disproven { .. }), "{p:?}\n{src}");
}

/// An M6 x 1 screw, 8 long, in a plate 5 thick tapped `clear` over the screw's thread all round (std's
/// thread-iso: a tapped thread is the void of the thread less its clearance).
#[test]
fn a_screw_in_a_tapped_hole_clears_it_until_it_cuts_in() {
    let tapped = |clear: f64| {
        format!(
            "(def screw (max (thread-iso 6 1) (- (abs z) 4)))
(def plate (max (box 14 14 5) (neg (- (thread-iso 6 1) {clear}))))
(def both (max screw plate))"
        )
    };
    let (lo, hi) = ([-7.5, -7.5, -3.0], [7.5, 7.5, 3.0]);
    holds(&tapped(0.03), lo, hi, 1 << 12);
    holds(&tapped(0.0), lo, hi, 1 << 12);
    for into in [0.003, 0.01] {
        fails(&tapped(-into), lo, hi);
    }
}

/// A round pin in its bore, a ball in its cup and a cone in its seat, each turned out of the frame it was drawn in, in
/// a hole `clear` larger.
#[test]
fn round_faces_on_one_surface_settle_in_whatever_frame_each_is_written() {
    let turned = |f: &str| format!("(warp {f} (- (* 0.6 (- x 3)) (* 0.8 (- z 5))) y (+ (* 0.8 (- x 3)) (* 0.6 (- z 5))))");
    let spun = |f: &str| format!("(warp {f} (- (* 0.28 x) (* 0.96 y)) (+ (* 0.96 x) (* 0.28 y)) z)");
    for (round, long) in [("(circle-2d 4)", "(- (abs z) 6)"), ("(sphere 7)", "(- (abs z) 5)"), ("(cone-z 3.5 8.5 -5 5)", "(- (abs z) 5)")] {
        let pair = |clear: f64| {
            format!(
                "(def pin (max {round} {long}))\n(def hole (max (- (max (abs x) (abs y)) 12) (- (abs z) 4) (neg (- {round} {clear}))))\n(def spun {})\n(def both (max {} {}))",
                spun("pin"),
                turned("spun"),
                turned("hole")
            )
        };
        let (lo, hi) = ([-12.0, -10.0, -10.0], [18.0, 10.0, 20.0]);
        holds(&pair(0.0), lo, hi, 1 << 12);
        fails(&pair(-0.004), lo, hi);
    }
}

/// Dialight's M8 x 0.75 lamp and its nut, the nut half over and a third round, on the lamp's own thread; and a Hammond
/// 1590C (119.5 x 94, drafted, its lower edge a fillet) flush on a plate.
#[test]
fn a_turned_over_nut_and_a_drafted_fillet_on_a_plate_settle() {
    let led = |push: f64| {
        format!(
            "(def ind (min (max (thread-iso 8 0.75) (slab-z -8 0)) (extrude-z (circle-2d 3.2) -14 -8)))
(def nut-local (subtract (extrude-z (hexagon-2d 10) 0 2.5) (thread-iso 8 0.75)))
(def nut (warp nut-local (+ (* -0.5 x) (* 0.8660254037844386 y)) (+ (* 0.8660254037844386 x) (* 0.5 y)) (- {:?} z)))
(def both (max ind nut))",
            -5.0 - push
        )
    };
    let (lo, hi) = ([-5.5, -5.5, -8.1], [5.5, 5.5, -4.9]);
    holds(&led(0.0), lo, hi, 1 << 17);
    fails(&led(0.15), lo, hi);
    let hammond = |up: f64| {
        format!(
            "(def a 2.25)
(def s (tan (deg->rad a)))
(def out (/ (+ (rounded-rect-2d 119.5 94 5.5) (* s (- 52.5 z))) (sqrt (+ 1 (square s)))))
(def ctrl (max (- z 52.5) (fillet-intersect out (neg z) 2.5 (+ 90 a))))
(def plate (max (- z {up}) (- -8 z) (- (abs x) 70) (- (abs y) 60)))
(def both (max ctrl plate))"
        )
    };
    let (lo, hi) = ([-61.0, -49.0, -2.0], [61.0, 49.0, 1.3]);
    holds(&hammond(0.0), lo, hi, 1 << 15);
    fails(&hammond(0.2), lo, hi);
}

/// Threaded only so far along, as a part says with `select`: what is past the end of it is asked apart, and the
/// shoulder there settles though it lies on its mate's face.
#[test]
fn a_thread_that_ends_at_a_shoulder_settles_against_its_mate() {
    let pair = |push: f64| {
        format!(
            "(def male (max (extrude-z (circle-2d 25.8) -8 0) (select (+ z 0.762) (thread-iso 51.689 0.635) -1e6)))
(def female (max (extrude-z (circle-2d 28) -9 {:?}) (neg (thread-iso 51.689 0.635)) (- z -0.762)))
(def both (max male female))",
            -0.762 + push
        )
    };
    let (lo, hi) = ([-29.0, -29.0, -10.0], [29.0, 29.0, 1.0]);
    holds(&pair(0.0), lo, hi, 1 << 14);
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

/// desktop-cnc's two panel lamps and their nuts were the catalog's only pairs left unsettled. Square to the axes the
/// pair is asked in the lamp's frame, and turned or leant in the assembly it is asked in the world's, where no thread
/// is about z.
#[test]
fn a_nut_on_a_panel_lamps_thread_settles_wherever_the_assembly_stands() {
    let at = [148.1784, -228.4473, 55.071];
    let lean = (0..3).fold(turn([0.0, 0.0, 1.0], 0.0), |m, k| {
        let next = turn(std::array::from_fn(|i| (i == k) as u8 as f64), [17.3, 41.9, 73.1][k]);
        std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|n| next[i][n] * m[n][j]).sum()))
    });
    let stands = [None, Some((turn([0.0, 0.0, 1.0], 37.0), at)), Some((turn([0.0, 1.0, 0.0], 30.0), at)), Some((lean, at))];
    for (n, stand) in stands.into_iter().enumerate() {
        let asked = |push: f64, boxes: usize| {
            let (both, lo, hi) = lamp_and_nut(push, stand);
            deeper(both, lo, hi, boxes)
        };
        let p = asked(0.0, 1 << 18);
        assert!(p.verdict == Verdict::Proven, "stand {n}: {p:?}");
        // Pushed along the thread a flank stands 0.866 of it into its mate, and a point half that in both.
        let p = asked(4e-3, 1 << 16);
        assert!(p.verdict != Verdict::Proven, "stand {n}, 4 um in: {p:?}");
        let p = asked(0.15, 1 << 16);
        assert!(matches!(p.verdict, Verdict::Disproven { .. }), "stand {n}, 0.15 in: {p:?}");
    }
}

/// Turned on a lathe with a sloped groove in its rim, or bored with a recess whose wall is the bore's, a part meets its mate
/// where three faces come together, no two of them opposite: a few boxes round the edge settle it, as they do one of two.
#[test]
fn faces_that_meet_at_a_slant_or_a_corner_settle_in_a_few_boxes() {
    let ring = |o: f64, i: f64, a: f64, b: f64| format!("(extrude-z (subtract (circle-2d {o:?}) (circle-2d {i:?})) {a:?} {b:?})");
    let base = ring(14.0, 7.0, -25.0, 31.0);
    let (lo, hi) = ([-14.1, -14.1, -25.1], [14.1, 14.1, 31.1]);
    let pair = |hub: &str, mate: String| format!("(def hub {hub})\n(def mate {mate})\n(def both (max hub mate))");
    let groove = |to: f64| {
        format!(
            "(subtract {base} (revolve-z (polygon (vec (vec 14 31) (vec 11.5 31) (vec 11.5 27) (vec {to:?} 25.9) (vec {to:?} 13) (vec 11.5 11.9) (vec 11.5 6.8) (vec 14 6.8)))))"
        )
    };
    let recess = format!("(subtract {base} {})", ring(9.5508, 7.0, -30.0, -20.0));
    for to in [10.4, 11.3] {
        holds(&pair(&groove(to), ring(12.5, 11.5, 10.0, 40.0)), lo, hi, 1 << 16);
        fails(&pair(&groove(to), ring(12.5, 11.496, 10.0, 40.0)), lo, hi);
    }
    for up in [0.0, 2e-7] {
        holds(&pair(&recess, ring(9.5, 5.0, -25.0 + up, -20.0 + up)), lo, hi, 1 << 12);
    }
    fails(&pair(&recess, ring(9.5, 5.0, -24.996, -19.996)), lo, hi);
}

/// Two round bars that cross, let into each other by a skin near as deep as the accuracy: it is told from one deeper wherever the
/// search's grid falls on it, the few cells left open at the finest size halved on.
#[test]
fn a_skin_near_the_accuracy_is_settled_wherever_the_grid_falls() {
    let tol = 0.1;
    let bars = |deep: f64, at: f64| {
        let src = format!(
            "(def low (max (- (len2 (- y {at:?}) z) 2) (- (abs x) 5)))
(def over (max (- (len2 (- x {at:?}) (- z {:?})) 2) (- (abs y) 5)))
(def both (max low over))",
            4.0 - 2.0 * deep
        );
        prove_empty_within(&Arc::new(crate::field(&src, "both").1), None, &Ctx::new(0.0, vec![]), [-6.0; 3], [6.0; 3], None, 0.5 * tol, tol, 1 << 20).verdict
    };
    for at in [0.0, 0.013, 0.17, 0.311, 0.49] {
        assert_eq!(bars(0.097, at), Verdict::Proven, "{at}");
        assert!(matches!(bars(0.108, at), Verdict::Disproven { .. }), "{at}: {:?}", bars(0.108, at));
    }
}

/// Side by side, each slab is thinner than the accuracy and all of them are thicker: a way out of one that leads into the next is no way
/// out of them.
#[test]
fn slabs_side_by_side_are_as_deep_as_all_of_them() {
    let row = |wide: f64, apart: f64, turn: f64| {
        let slab = |at: f64| format!("(rotate-z (max (- x {:?}) (- {:?} x)) {turn:?})", at + 0.5 * wide, at - 0.5 * wide);
        format!("(def both (max (min {} {} {}) (max (- y 2) (- -2 y) (- z 2) (- -2 z))))", slab(-apart), slab(0.0), slab(apart))
    };
    let asked = |src: &str, boxes| prove_empty_within(&Arc::new(crate::field(src, "both").1), None, &Ctx::new(0.0, vec![]), [-4.0; 3], [4.0; 3], None, 0.5, 1.0, boxes).verdict;
    for turn in [0.0, 30.0, 45.0] {
        for boxes in [1 << 6, 1 << 10, 1 << 16] {
            // 1.25 deep, and then 0.45 each, a gap between them.
            assert!(asked(&row(0.9, 0.8, turn), boxes) != Verdict::Proven, "{turn}, {boxes}");
        }
        assert_eq!(asked(&row(0.9, 1.0, turn), 1 << 16), Verdict::Proven, "{turn}");
    }
}

/// A shape read by both of two, and so on for forty, is met 2^40 times where each is written out: its faces are still asked at once.
#[test]
fn a_shape_read_by_many_choices_is_asked_at_once() {
    let mut src = "(def f0 (- (abs x) 1))\n".to_string();
    for k in 0..40 {
        src += &format!("(def f{} (min (max f{k} (- y {:?})) (max f{k} (- z {:?}))))\n", k + 1, 1.0 + 0.01 * k as f64, 1.0 + 0.02 * k as f64);
    }
    src += "(def both (max f40 (- (abs (- x 5)) 4)))";
    let p = allowed(&src, [-3.0; 3], [3.0; 3], 1 << 10);
    assert_eq!(p.verdict, Verdict::Proven, "{p:?}");
}
