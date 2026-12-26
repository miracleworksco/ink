//! A motion written in pieces, at the moments they join: a clamp's end, a stop, a start. Where the pieces meet smoothly
//! the join is settled as any other moment is; where the acceleration jumps there, both its sides are judged.

use super::{asserts_at, claims, every_claim_at, model};
use ink_lang::claims::Status;

const QUINTIC: &str = "(fn quintic (u) (* u u u (+ 10 (* u (- (* 6 u) 15)))))
    (def out (quintic (clamp (/ t 0.9s) 0 1))) (def back (quintic (clamp (/ (- t 1s) 0.9s) 0 1)))";

/// 2 kg on a slide along `axis`, its force falling with speed to nothing at `free` mm/s.
fn slide(axis: &str, stall: &str, free: &str, defs: &str, drive: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body cart (shape (box 80 80 80)) (attr mass 2kg))
        (fn available (w) (* {stall}N (max 0 (- 1 (/ (abs w) {free}mm/s)))))
        {defs}
        (assembly (axis (s 0))
          (instance c cart (at) (slide {axis} s) (effort-limits (neg (available (+ 0mm/s (diff s t)))) (available (+ 0mm/s (diff s t))))))
        (assembly root (instance a (axis {drive})))"#
    )
}

/// A motor turning a pulley that pulls a 2 kg carriage by a belt's run: its effort is a solve, read at moments alone.
fn belt(stall: &str, defs: &str, drive: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body pulley (shape (cylinder-z 10 6)) (attr material "aluminum-6061"))
        (body cart (shape (box 80 80 80)) (attr mass 2kg))
        (fn available (w) (* {stall}N*mm (max 0 (- 1 (/ (abs w) 1500rpm)))))
        {defs}
        (assembly (axis (a 0deg))
          (instance p pulley (at) (turn z a) (effort-limits (neg (available (+ 0deg/s (diff a t)))) (available (+ 0deg/s (diff a t)))))
          (instance i pulley (at (move 500 0 0)) (turn z a))
          (instance c cart (at (move 50 -10 0)) (slide x (* 10 (/ a 1rad))))
          (relate p c (belt-span (vec (vec 0 -10 0) (vec (+ 50 (* 10 (/ a 1rad))) -10 0)) 40N 0.95))
          (relate c i (belt-span (vec (vec (+ 50 (* 10 (/ a 1rad))) -10 0) (vec 500 -10 0)) 40N 0.95))
          (relate i p (belt-span (vec (vec 500 10 0) (vec 0 10 0)) 40N 0.95)))
        (assembly root (instance x (axis {drive})))"#
    )
}

fn loose(src: &str) -> Vec<(f64, f64)> {
    let c = asserts_at(src, &[]).into_iter().find(|a| a.name.starts_with("effort-limits:")).unwrap().check;
    c.motion.map_or_else(Vec::new, |m| m.motion.loose)
}

#[test]
fn a_smooth_start_and_stop_settles_at_its_joins() {
    let there_and_back = "(* 300 (- out back))";
    for axis in ["x", "z"] {
        let src = slide(axis, "120", "1000", QUINTIC, there_and_back);
        let c = claims(&src);
        assert!(c[0].1 == Status::Holds && c[0].3.contains("at every moment of the span"), "along {axis}: {:?} loose, {c:?}", loose(&src));
        assert_eq!(claims(&slide(axis, "5", "1000", QUINTIC, there_and_back))[0].1, Status::Fails, "along {axis}, too weak");
    }
    let turned = "(* 1rad (/ (* 300 (- out back)) 10))";
    let src = belt("400", QUINTIC, turned);
    let c = claims(&src);
    assert!(c[0].1 == Status::Holds && loose(&src).is_empty(), "by a belt: {:?} loose, {c:?}", loose(&src));
    assert_eq!(claims(&belt("30", QUINTIC, turned))[0].1, Status::Fails, "by a belt, too weak");
}

/// 2 kg at 500 mm/s2 is 1 N, and at the join it moves at 500 mm/s, where half the stall force is left. Speeding up to
/// the join and then coasting, the least margin is on the join's near side; coasting and then slowing, on its far side.
#[test]
fn an_acceleration_that_jumps_at_a_join_is_judged_on_both_sides() {
    let speeding = "(+ (* 250mm/s2 (square (min t 1s))) (* 500mm/s (max 0s (- t 1s))))";
    let slowing = "(- (* 500mm/s t) (* 250mm/s2 (square (max 0s (- t 1s)))))";
    for (side, drive) in [("near", speeding), ("far", slowing)] {
        let of = |stall: &str| claims(&slide("x", stall, "1000", "", drive)).remove(0);
        // 0.0001 N short at the join itself, and clear of it within 0.1 ms either way.
        let short = of("1.9998");
        assert_ne!(short.1, Status::Holds, "its {side} side is over the limit: {short:?}");
        assert_eq!(of("1.99").1, Status::Fails, "{side}");
        let c = of("2.02");
        assert!(c.1 == Status::Holds && c.3.contains("at every moment of the span"), "its {side} side is under the limit: {c:?}");
        // The bound over the step the join is in keeps both sides: the 1 N of one and the nothing of the other.
        let m = model(&slide("x", "3", "1000", "", drive));
        let (e, mass) = m.effort_bound(0, (1f64.next_down(), 1f64.next_up())).unwrap();
        assert!(e.lo.min(-e.hi) <= -1.0 + mass && e.contains(0.0), "{side}: {e:?}");
    }
}

/// The drive is switched at the moment its load stops speeding up: 1 N is asked of the first limit, nothing of the second.
#[test]
fn a_limit_and_an_acceleration_that_jump_together_are_judged_on_both_sides() {
    let of = |first: &str, then: &str| {
        let src = slide("x", "1", "1e9", "", "(+ (* 250mm/s2 (square (min t 1s))) (* 500mm/s (max 0s (- t 1s))))");
        let (from, to) = (src.find("(effort-limits").unwrap(), src.find("))\n        (assembly root").unwrap());
        let limit = format!("(* 1N (select (- t 1s) {first} {then}))");
        claims(&format!("{}(effort-limits (neg {limit}) {limit}){}", &src[..from], &src[to..])).remove(0)
    };
    assert_ne!(of("0.9", "3").1, Status::Holds, "short of the 1 N before the join");
    let c = of("3", "2");
    assert_eq!(c.1, Status::Holds, "{c:?}");
}

/// What lasts 0.1 ms of 2 s falls between two of any steps the span is cut in: the acceleration's burst, the load's, a
/// belt's pretension's and efficiency's, and those of the point a load acts at and the frame a claim is in. Written with a
/// branch, each flip is found and the burst read; written steep, it is not said to hold.
#[test]
fn a_burst_shorter_than_the_finest_step_is_not_held() {
    let axis = |drive: &str, tight: &str, e: &str, limit: &str, more: &str| {
        let src = format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
            (body pulley (shape (cylinder-z 10 6)) (attr material "aluminum-6061")) (body cart (shape (box 80 80 80)) (attr mass 2kg))
            (assembly (axis (s 0mm))
              (instance p pulley (at) (turn z (* 1rad (/ s 10mm))) (effort-limits -{limit}N*mm {limit}N*mm))
              (instance i pulley (at (move 500 0 0)) (turn z (* 1rad (/ s 10mm))))
              (instance c cart (at (move 50 -10 0)) (slide x s))
              (relate p c (belt-span (vec (vec 0 -10 0) (vec (+ 50 s) -10 0)) {tight} {e}))
              (relate c i (belt-span (vec (vec (+ 50 s) -10 0) (vec 500 -10 0)) {tight} {e}))
              (relate i p (belt-span (vec (vec 500 10 0) (vec 0 10 0)) {tight} {e})))
            (assembly root (instance x (axis {drive}))) {more}"#
        );
        let asked = if more.contains("(require r") { "r" } else { "effort-limits:root/x/p" };
        every_claim_at(&src, &[]).into_iter().find(|c| c.0 == asked).unwrap()
    };
    let mv = "(* 11mm/s t)";
    let shove = "(+ (* 11mm/s t) (* 20000mm/s2 (- (square (max 0s (- t 1.00001s))) (square (max 0s (- t 1.00011s))))))";
    let c = axis(shove, "40N", "0.95", "50", "");
    assert_eq!(c.1, Status::Fails, "20 m/s2 on 2 kg at 10 mm, 844 N mm against 50: {c:?}");
    let branch = "(select (- t 1.00001s) 0 (select (- t 1.00011s) 1 0))";
    let steep = "(exp (neg (square (/ (- t 1.00006s) 0.00003s))))";
    // Rising to its peak and gone, and there at once and falling: what is just beside each flip is read.
    let ramp = "(/ (- t 1.00001s) 0.0001s)";
    let rises = format!("(select (- t 1.00001s) 0 (select (- t 1.00011s) {ramp} 0))");
    let falls = format!("(select (- t 1.00001s) 0 (select (- t 1.00011s) (- 1 {ramp}) 0))");
    let estimated = format!("(estimate-when {branch} (- t 3s) \"past what was measured\")");
    for (pulse, fails) in [(branch, true), (&rises, true), (&falls, true), (&estimated, true), (steep, false)] {
        let cases = [
            ("load", axis(mv, "40N", "0.95", "50", &format!("(load f root/x/c (force (* 60N {pulse}) 0N 0N))"))),
            ("pretension", axis(mv, &format!("(* 1N (+ 40 (* 400 {pulse})))"), "0.95", "1e6", "(require r (value (nth (tension root/x/p root/x/c) 0) < 100N))")),
            ("efficiency", axis(mv, "40N", &format!("(- 0.95 (* 0.9 {pulse}))"), "50", "(load f root/x/c (force -3N 0N 0N))")),
            ("reaction", axis(mv, "40N", "0.95", "1e6", &format!("(load f root/x/c (force 0N 0N (* 400N {pulse}))) (require r (value (abs (nth (reaction root/x/c) 2)) < 100N))"))),
            (
                "load's point",
                axis(
                    mv,
                    "40N",
                    "0.95",
                    "1e6",
                    &format!("(load f root/x/c (force 0N 5N 0N) (at (move (* 900 {pulse}) 0 0))) (require r (value (abs (nth (reaction root/x/c (at)) 5)) < 1500N*mm))"),
                ),
            ),
            (
                "claim's frame",
                axis(
                    mv,
                    "40N",
                    "0.95",
                    "1e6",
                    &format!("(load f root/x/c (force 0N 60N 0N)) (require r (value (abs (nth (reaction root/x/c (at (rot-z (* 90deg {pulse})))) 0)) < 20N))"),
                ),
            ),
        ];
        for (what, c) in cases {
            assert!(if fails { c.1 == Status::Fails } else { c.1 != Status::Holds }, "a burst of the {what}, {pulse}: {c:?}");
        }
    }
}

/// A drag of the speed's own sign, on moves that start and stop at rest: the sign flips where the drag is nothing, and
/// rounding flips it over many moments beside a smooth stop. Neither is a burst, and the reaction settles in few steps.
#[test]
fn a_drag_whose_sign_flips_at_rest_settles() {
    for drive in ["(trapezoid-position t 400mm/s2 100mm/s 50mm)", "(* 50mm (let ((u (clamp (/ t 1s) 0 1))) (* u u u (+ 10 (* u (- (* 6 u) 15))))))"] {
        let v = "(/ (+ 0mm/s (diff s t)) 100mm/s)";
        let src = format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s) (body cart (shape (box 80 80 80)) (attr mass 2kg))
            (assembly (axis (s 0mm)) (instance c cart (at) (slide x s) (effort-limits -50N 50N)) (load drag c (force (* -3N {v} (abs {v})) 0N 0N)))
            (assembly root (instance a (axis {drive})))"#
        );
        let c = claims(&src).remove(0);
        assert_eq!(c.1, Status::Holds, "{drive}: {c:?}");
        let steps = model(&src).steps((0.0, 2.0)).ends.len();
        assert!(steps < 400, "{drive}: {steps} steps");
    }
}

/// 1000 N at 10 mm rising through 0.1 ms and gone, once in 2 s: (10000^2 / 3 x 0.0001 / 2)^0.5 = 40.8 N mm. Its rise is
/// a line, and its middle's square alone would give 35.4.
#[test]
fn an_rms_is_of_the_line_between_moments() {
    let rises = "(select (- t 1.00001s) 0 (select (- t 1.00011s) (/ (- t 1.00001s) 0.0001s) 0))";
    let src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 2s) (body wheel (shape (cylinder-z 10 6)) (attr mass 1g))
        (assembly (a (q 0deg)) (instance w wheel (at) (turn z q) (effort-limits -1e6N*mm 1e6N*mm)))
        (assembly root (instance x (a (* 10deg (/ t 1s))))) (load f root/x/w (torque 0 0 (* 10000N*mm {rises})))"#
    );
    let rms = model(&src).rms(0, (0.0, 2.0)).unwrap().0;
    super::near(rms, (1e8 / 3.0 * 1e-4 / 2.0f64).sqrt(), 1e-3, "N mm");
    let steep = src.replace(rises, "(exp (neg (square (/ (- t 1.00006s) 0.00003s))))");
    assert!(model(&steep).rms(0, (0.0, 2.0)).is_err(), "a step the effort is not followed in");
}

/// A cart that gains 1 kg a second, weighed once, would be held at its first moment's 19.62 N.
#[test]
fn a_mass_that_changes_with_t_is_refused() {
    for mass in ["(attr mass (* 1kg (+ 2 (/ t 1s))))", "(attr density (* 1g/cm3 (+ 1 (/ t 1s))))"] {
        let src = format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s) (body cart (shape (box 80 80 80)) {mass})
            (assembly (axis (s 0mm)) (instance c cart (at) (slide z s) (effort-limits -50N 50N))) (assembly root (instance a (axis (* 10mm/s t))))"#
        );
        let c = claims(&src).remove(0);
        assert!(c.1 == Status::Unknown && c.2.contains("whose mass changes"), "{c:?}");
    }
    // A belt of a published 2 g on a path its tensioner draws out: its density changes with its shape, and its mass does not.
    let band = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (def P (lambda (c) (path-loop (vec (path-arc (vec 0 0 0) (vec 0 0 1) 10 (vec 0 -1 0) pi) (path-line (vec 0 10 0) (vec (neg c) 10 0))
            (path-arc (vec (neg c) 0 0) (vec 0 0 1) 10 (vec 0 1 0) pi) (path-line (vec (neg c) -10 0) (vec 0 -10 0))) (vec 0 0 1))))
        (body hub (shape (cylinder-z 10 6)) (attr density 1g/cm3))
        (body (band (a 0deg) (c 100)) (shape (path-sweep (max (- (abs x) 0.5) (- (abs y) 3)) (P c))) (attr mass 2g)
          (attr carried (carried (max (- (abs y) 0.5) (- (abs z) 3)) (P c) (path-length (P c)) (* 10 (/ a 1rad)))))
        (assembly (drive (a 0deg) (c 100)) (instance p hub (at) (turn z a) (effort-limits -100N*mm 100N*mm)) (instance b (band a c)))
        (assembly root (instance d (drive (* 90deg (/ t 1s)) (+ 100 (/ t 1s)))))"#;
    let m = super::reacting(band, &[], true).unwrap_or_else(|e| panic!("{}", e.message));
    assert!(m.carried.len() == 1 && m.deforming.is_empty(), "{:?} {:?}", m.carried, m.deforming);
}

/// A jump of a hundredth of a load is no small thing where a like load stands against it: 1000 N each way on a belt, one of
/// them 9 N less for 20 ms, is 95 N mm on a motor limited to 50. Nor is 9 mm of a load's point on an arm of 1 m.
#[test]
fn a_jump_small_beside_its_load_is_still_read() {
    let dip = "(select (- t 0.6s) 0 (select (- t 0.62s) 1 0))";
    let cart = |load: &str, claim: &str| {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 2s) (body cart (shape (box 80 80 80)) (attr mass 2kg))
            (assembly (axis (s 0mm)) (instance c cart (at) (slide x s) (effort-limits -5N 5N))) (assembly root (instance a (axis (* 11mm/s t))))
            {load} {claim}"#
        );
        every_claim_at(&src, &[])
    };
    let apart = cart(&format!("(load f root/a/c (force 1000N 0N 0N)) (load g root/a/c (force (* -1000N (- 1 (* 0.009 {dip}))) 0N 0N))"), "");
    assert_eq!(apart[0].1, Status::Fails, "{apart:?}");
    let point = cart(&format!("(load f root/a/c (force 100N 0N 0N) (at (move 1000 (* 9 {dip}) 0)))"), "(require r (value (abs (nth (reaction root/a/c (at)) 5)) < 500N*mm))");
    assert_eq!(point.iter().find(|c| c.0 == "r").unwrap().1, Status::Fails, "{point:?}");
}

/// A limit that flips as the span ends makes the last step one t cannot halve: the RMS is still of the curve.
#[test]
fn an_rms_is_found_where_a_limit_flips_at_the_spans_end() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 0.75s) (body cart (shape (box 80 80 80)) (attr mass 2kg))
        (assembly (axis (s 0mm)) (instance c cart (at) (slide x s) (effort-limits -100N (select (- t 0.75s) 100N 0N))))
        (assembly root (instance a (axis (trapezoid-position t 400mm/s2 100mm/s 50mm))))"#;
    let rms = model(src).rms(0, (0.0, 0.75)).unwrap().0;
    super::near(rms, 0.8 * (0.5f64 / 0.75).sqrt(), 2e-3, "0.8 N through two quarters of a second, N");
}
