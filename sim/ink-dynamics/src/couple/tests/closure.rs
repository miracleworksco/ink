use super::eq;
use crate::couple::{Balance, Basis, Line};
use crate::exact::Exact;

/// A link's balance reading its force through cos of an angle: either side of 90 degrees it reads it, and between two
/// evaluations either side the closure has turned over. Evaluations on one side, or two links' balances that keep their
/// sense, have not; nor has a belt's line beside them, whose share is taken out.
#[test]
fn a_closure_that_turns_over_between_two_evaluations_may_have_folded() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let closure = |eqs: &[Balance], lines: &[Line]| Basis::of(eqs, lines.len()).closure(eqs, lines, 0.0);
    let one = |c: f64| closure(&[Balance { reach: 1.0, ..eq(vec![c], 0.0) }], &[link]);
    assert!(one(0.5).may_fold_before(&one(-0.5)) && one(1e-3).may_fold_before(&one(-1e-3)));
    assert!(!one(0.5).may_fold_before(&one(0.3)) && !one(-0.9).may_fold_before(&one(-1e-3)));
    let two = |angle: f64| closure(&[eq(vec![1.0, 0.0], 0.0), Balance { reach: 1.0, ..eq(vec![angle.cos(), angle.sin()], 0.0) }], &[link; 2]);
    assert!(!two(0.5).may_fold_before(&two(0.6)), "two lines 0.5 rad apart, then 0.6");
    assert!(two(0.05).may_fold_before(&two(-0.05)), "two lines through the pose they are one line at");
    // Their least singular value is sqrt 2 sin(angle / 2), and from one angle to another they move by 2 sin(half the change).
    assert!(two(0.05).may_fold_before(&two(0.4)) && !two(0.05).may_fold_before(&two(0.2)), "a step is held to how far the closure stands from folding");
    let belt = Line { t0: Some(40.0), length: 100.0, held: false, link: false };
    let beside = |c: f64| closure(&[eq(vec![10.0, -10.0, 0.0], 0.0), eq(vec![3.0, -3.0, c], 0.0)], &[belt, belt, link]);
    assert!(!beside(0.5).may_fold_before(&beside(0.4)) && beside(0.5).may_fold_before(&beside(-0.5)));
    let none = closure(&[eq(vec![10.0, -10.0], 0.0)], &[belt; 2]);
    assert!(!none.may_fold_before(&none), "no link, no closure");
}

/// A balance reading its link through cos q, the link's angle q(t) = pi / 2 - 100 (t - 0.00045) (t - 0.00055): the closure
/// turns over at 0.45 ms and back at 0.55 ms. A 1 ms Dormand-Prince step evaluates it at 0.3 and 0.8 ms, either side of
/// both: each reads 3.75e-6 and 8.75e-6 of its reach, past what a moment refuses, and they differ by less than they stand
/// from 0 together. Their rates over t (falling at 0.3 ms, rising at 0.8 ms) carry the dip between them, wherever in the
/// gap it falls, and a closure whose coefficient the balance's own size is divided out of shows none of it.
#[test]
fn a_closure_that_turns_over_and_back_between_two_evaluations_may_have_folded() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let at = |q: &dyn Fn(f64) -> (f64, f64), t: f64| {
        let (q, dq) = q(t);
        let eqs = [Balance { reach: 1.0, rate: vec![-q.sin() * dq], ..eq(vec![q.cos()], 0.0) }];
        Basis::of(&eqs, 1).closure(&eqs, &[link], t)
    };
    let dips = |from: f64, to: f64| move |t: f64| (std::f64::consts::FRAC_PI_2 - 100.0 * (t - from) * (t - to), -100.0 * (2.0 * t - from - to));
    let through = dips(0.00045, 0.00055);
    let (before, after) = (through(0.0003).0.cos(), through(0.0008).0.cos());
    assert!((before - 3.75e-6).abs() < 1e-12 && (after - 8.75e-6).abs() < 1e-12 && through(0.0005).0.cos() < 0.0, "{before} {after}");
    assert!(at(&through, 0.0003).may_fold_before(&at(&through, 0.0008)), "both crossings between 0.3 and 0.8 ms");
    // Every pair of a 1 ms step's evaluations (0, 0.2, 0.3, 0.8, 8/9 and 1 ms) but that one keeps to one side.
    for (a, b) in [(0.0, 0.0002), (0.0002, 0.0003), (0.0008, 0.008 / 9.0), (0.008 / 9.0, 0.001)] {
        assert!(!at(&through, a).may_fold_before(&at(&through, b)), "{a} to {b}");
    }
    // Off the gap's middle: crossings at 0.31 and 0.33 ms, and at 0.76 and 0.79 ms.
    for (from, to) in [(0.00031, 0.00033), (0.00076, 0.00079), (0.000301, 0.000302)] {
        let q = dips(from, to);
        assert!(q(0.0003).0.cos() > 0.0 && q(0.0008).0.cos() > 0.0 && q(0.5 * (from + to)).0.cos() < 0.0);
        assert!(at(&q, 0.0003).may_fold_before(&at(&q, 0.0008)), "crossings at {from} and {to}");
    }
    // A dip that stops short of turning over, by more than a moment refuses, is no fold: q stays 1e-3 rad short.
    let short = |t: f64| (std::f64::consts::FRAC_PI_2 - 1e-3 - 100.0 * (t - 0.0005) * (t - 0.0005), -200.0 * (t - 0.0005));
    assert!(!at(&short, 0.0003).may_fold_before(&at(&short, 0.0008)), "a dip to 1e-3 of the reach");
    // One that comes within what a moment refuses is: at 0.5 ms it reads 1e-7 of its reach.
    let grazes = |t: f64| (std::f64::consts::FRAC_PI_2 - 1e-7 - 100.0 * (t - 0.0005) * (t - 0.0005), -200.0 * (t - 0.0005));
    assert!(at(&grazes, 0.0003).may_fold_before(&at(&grazes, 0.0008)), "a dip to 1e-7 of the reach");
}

/// Balances [1, d, d] and [0, 1, -1], each over a reach of 1, the first line a link beside a belt's two spans, and
/// d = 0.01 s (1 - s) from one evaluation (s = 0) to the next (s = 1). At both d is 0: the belt's tension is free along
/// [0, 1, 1], the link is fixed, and both singular values are 1 or more. Between them what is free is along
/// [-2 d, 1, 1], which reaches the link, and the two singular values never fall under 1: held to its rank alone the
/// step was taken. What is free at one end is held to stay so on the way, which d's rate there says it does not.
#[test]
fn a_free_tension_that_turns_toward_a_link_between_two_evaluations_may_have_folded() {
    let (link, span) = (Line { t0: Some(0.0), length: 1.0, held: false, link: true }, Line { t0: Some(40.0), length: 100.0, held: false, link: false });
    let lines = [link, span, span];
    let balances = |d: f64, rate: f64| [Balance { rate: vec![0.0, rate, rate], ..eq(vec![1.0, d, d], 0.0) }, Balance { rate: vec![0.0; 3], ..eq(vec![0.0, 1.0, -1.0], 0.0) }];
    let at = |d: f64, rate: f64, t: f64| Basis::of(&balances(d, rate), 3).closure(&balances(d, rate), &lines, t);
    let (from, to) = (at(0.0, 0.01, 0.0), at(0.0, -0.01, 1.0));
    assert!(from.is_fixed() && to.is_fixed() && from.kept_total() == 2 && to.kept_total() == 2, "the link is fixed at both evaluations");
    // Midway d is 0.0025: both singular values past 1, and the link in 3.5e-3 of what is free.
    let midway = balances(0.0025, 0.0);
    let rows: Vec<Vec<f64>> = midway.iter().map(|e| e.row.clone()).collect();
    assert!(crate::couple::closure::held(&rows, 2) >= 1.0, "{}", crate::couple::closure::held(&rows, 2));
    assert!(crate::couple::undetermined(&Basis::of(&midway, 3), &lines, &|l| format!("line {l}")).is_some_and(|(free, _)| free == [0]));
    assert!(from.may_fold_before(&to), "the belt's free tension reaches the link between the two");
    // The same two evaluations with d at rest, and with the link's own coefficient moving, keep what is free clear of it.
    assert!(!at(0.0, 0.0, 0.0).may_fold_before(&at(0.0, 0.0, 1.0)));
    let moving = |c: f64, t: f64| {
        let eqs = [Balance { reach: 1.0, rate: vec![-0.2, 0.0, 0.0], ..eq(vec![c, 0.0, 0.0], 0.0) }, eq(vec![0.0, 1.0, -1.0], 0.0)];
        Basis::of(&eqs, 3).closure(&eqs, &lines, t)
    };
    assert!(!moving(0.9, 0.0).may_fold_before(&moving(0.7, 1.0)));
    // A free tension already turned toward the link at an evaluation is no closure to step from.
    assert!(at(0.0025, 0.0, 0.0).may_fold_before(&at(0.0025, 0.0, 1.0)));
}

/// Balances [1, 1 + d, -1 + d] and [0, 1, -1] over reaches of 1, the first line a link beside a belt's two spans. d is
/// none at two evaluations 3 s apart and rises at 2^-41 a second from the first and falls so to the second, so both
/// control points between read d = 2^-41: midway d is 0.75 * 2^-41, what is free is along [-2 d, 1, 1], and the
/// link has 4.8e-13 of it, where a moment refuses a link past 1.4e-14 (LOOSE). Both singular values stay past 0.66. Each
/// control point's reading of what is free at the ends, [0, 1, 1], is 2^-41 of its terms, and held to FLOAT of them
/// (2^-40) it passed as none: the step was taken. Held to what turns the link's share past LOOSE, it is not.
#[test]
fn a_free_tension_that_turns_toward_a_link_by_less_than_a_balance_rounds_at_may_have_folded() {
    let (link, span) = (Line { t0: Some(0.0), length: 1.0, held: false, link: true }, Line { t0: Some(40.0), length: 100.0, held: false, link: false });
    let lines = [link, span, span];
    let d = 2f64.powi(-41);
    let balances =
        |d: f64, rate: f64| [Balance { rate: vec![0.0, rate, rate], ..eq(vec![1.0, 1.0 + d, -1.0 + d], 0.0) }, Balance { rate: vec![0.0; 3], ..eq(vec![0.0, 1.0, -1.0], 0.0) }];
    let at = |rate: f64, t: f64| Basis::of(&balances(0.0, rate), 3).closure(&balances(0.0, rate), &lines, t);
    let (from, to) = (at(d, 0.0), at(-d, 3.0));
    assert!(from.is_fixed() && to.is_fixed() && from.kept_total() == 2 && to.kept_total() == 2 && from.free_vectors().len() == 1, "the link is fixed at both evaluations");
    // Midway: both singular values past 0.66, and the link in sqrt 2 * 0.75 * 2^-41 of what is free.
    let midway = balances(0.75 * d, 0.0);
    let basis = Basis::of(&midway, 3);
    let share = 2f64.sqrt() * 0.75 * d;
    assert!(share > 30.0 * crate::couple::LOOSE && (basis.loose[0] - share).abs() < 1e-2 * share, "the link's share midway, {share}: {}", basis.loose[0]);
    assert!(crate::couple::closure::held(&midway.iter().map(|e| e.row.clone()).collect::<Vec<_>>(), 2) > 0.66);
    assert!(crate::couple::undetermined(&basis, &lines, &|l| format!("line {l}")).is_some_and(|(free, _)| free == [0]));
    // What a control point between reads of what is free at the ends: within FLOAT of its terms.
    let free = from.free_vectors();
    let terms: Vec<(f64, f64)> = [1.0, 1.0 + d, -1.0 + d].into_iter().zip(free[0].iter().copied()).collect();
    let (read, size) = (crate::exact::sum_of_products(&terms).abs(), terms.iter().map(|(a, x)| (a * x).abs()).sum::<f64>());
    assert!(read > 0.0 && read <= crate::model::FLOAT * size, "{read} of {size}");
    assert!(from.may_fold_before(&to), "the belt's free tension reaches the link between the two");
    // The same two evaluations with d at rest keep what is free clear of the link, and so does one that moves the
    // link's own coefficient alone.
    assert!(!at(0.0, 0.0).may_fold_before(&at(0.0, 3.0)));
    let own = |c: f64, t: f64| {
        let eqs = [Balance { reach: 1.0, rate: vec![-0.1, 0.0, 0.0], ..eq(vec![c, 1.0, -1.0], 0.0) }, eq(vec![0.0, 1.0, -1.0], 0.0)];
        Basis::of(&eqs, 3).closure(&eqs, &lines, t)
    };
    assert!(!own(1.0, 0.0).may_fold_before(&own(0.9, 1.0)));
}

/// Balances [2e-6, 0] and [0, 1], each over a reach of 1 and at rest: each reads its own link, through 2e-6 of its
/// reach and through all of it, and a moment, which reads each over its own size, keeps both directions outright.
/// The curve between two evaluations was held over the reaches, 2e-6 from losing rank against 1.41e-5 asked of it,
/// so every step was refused, however short. It is held as a moment reads it: each balance over its own size, and
/// each one's size against its reach apart.
#[test]
fn balances_of_sizes_far_apart_that_fix_their_links_have_not_folded() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let at = |rows: [[f64; 2]; 2], rates: [[f64; 2]; 2], t: f64| {
        let eqs = [0, 1].map(|e| Balance { reach: 1.0, rate: rates[e].to_vec(), ..eq(rows[e].to_vec(), 0.0) });
        Basis::of(&eqs, 2).closure(&eqs, &[link; 2], t)
    };
    let still = |t: f64| at([[2e-6, 0.0], [0.0, 1.0]], [[0.0; 2]; 2], t);
    assert_eq!(Basis::of(&[eq(vec![2e-6, 0.0], 0.0), eq(vec![0.0, 1.0], 0.0)], 2).sigma, [1.0, 1.0]);
    for dt in [1.0, 1e-3, 1e-9] {
        assert!(!still(0.0).may_fold_before(&still(dt)), "at rest over {dt} s");
    }
    // Growing, or turning a little, it keeps both: 2e-6 to 3e-6, and its line through 0.1 rad.
    assert!(!at([[2e-6, 0.0], [0.0, 1.0]], [[1e-6, 0.0], [0.0; 2]], 0.0).may_fold_before(&at([[3e-6, 0.0], [0.0, 1.0]], [[1e-6, 0.0], [0.0; 2]], 1.0)));
    let turned = |a: f64, t: f64| at([[2e-6 * a.cos(), 2e-6 * a.sin()], [0.0, 1.0]], [[-2e-7 * a.sin(), 2e-7 * a.cos()], [0.0; 2]], t);
    assert!(!turned(0.0, 0.0).may_fold_before(&turned(0.1, 1.0)));
    // The larger balance moving by a thousandth of itself, 500 times what the smaller reads, loses nothing either.
    assert!(!still(0.0).may_fold_before(&at([[2e-6, 0.0], [1e-3, 1.0]], [[0.0; 2]; 2], 1.0)));
    // What does fold still does. The small balance through nothing between two evaluations: 2e-6 at both, falling
    // at 2e-6 a second from the first and rising so to the second, 0.5e-6 of its reach midway.
    assert!(at([[2e-6, 0.0], [0.0, 1.0]], [[-2e-6, 0.0], [0.0; 2]], 0.0).may_fold_before(&at([[2e-6, 0.0], [0.0, 1.0]], [[2e-6, 0.0], [0.0; 2]], 3.0)));
    // Its line turned over, or onto the other's.
    assert!(still(0.0).may_fold_before(&at([[-2e-6, 0.0], [0.0, 1.0]], [[0.0; 2]; 2], 1.0)));
    assert!(still(0.0).may_fold_before(&at([[2e-9, 2e-6], [0.0, 1.0]], [[0.0; 2]; 2], 1.0)));
    // And a direction a moment drops between two evaluations, whatever its balance's size: [d, 1, -1] at 2e-6 of
    // its reach beside [0, 1, -1], d from 3.2e-5 through 2.3e-5 and back.
    let span = Line { t0: Some(40.0), length: 100.0, held: false, link: false };
    let dips = |d: f64, rate: f64, t: f64| {
        let eqs =
            [Balance { reach: 1.0, rate: vec![2e-6 * rate, 0.0, 0.0], ..eq(vec![2e-6 * d, 2e-6, -2e-6], 0.0) }, Balance { rate: vec![0.0; 3], ..eq(vec![0.0, 1.0, -1.0], 0.0) }];
        Basis::of(&eqs, 3).closure(&eqs, &[link, span, span], t)
    };
    assert!(dips(3.2e-5, -1.2e-5, 0.0).may_fold_before(&dips(3.2e-5, 1.2e-5, 3.0)));
    assert!(!dips(3.2e-4, -1.2e-4, 0.0).may_fold_before(&dips(3.2e-4, 1.2e-4, 3.0)) && !dips(3.2e-5, 0.0, 0.0).may_fold_before(&dips(3.2e-5, 0.0, 3.0)));
}

/// Balances [d, 1, -1] and [0, 1, -1] over reaches of 1, the first line a link beside a belt's two spans. d is 3.2e-5
/// at two evaluations 3 s apart, falling at 1.2e-5 a second from the first and rising so to the second: the curve
/// between them has d's control points at [3.2e-5, 2e-5, 2e-5, 3.2e-5], and d midway is 2.3e-5. A moment reads the
/// balances each over its own size and keeps the second direction where they fix it through more than 1e-5 of the
/// first: d / 2 against 1.41e-5. So the link is fixed at both evaluations (1.6e-5) and left free midway (1.15e-5).
/// The curve, over the balances' reaches, keeps its second singular value at 1.6e-5 or more throughout, the belt's
/// free tension is read by none of its control points, and held past DEAD alone the step was taken. It is held to
/// what a moment keeps.
#[test]
fn a_direction_a_moment_drops_between_two_evaluations_may_have_folded() {
    let (link, span) = (Line { t0: Some(0.0), length: 1.0, held: false, link: true }, Line { t0: Some(40.0), length: 100.0, held: false, link: false });
    let lines = [link, span, span];
    let balances = |d: f64, rate: f64| [Balance { rate: vec![rate, 0.0, 0.0], ..eq(vec![d, 1.0, -1.0], 0.0) }, Balance { rate: vec![0.0; 3], ..eq(vec![0.0, 1.0, -1.0], 0.0) }];
    let at = |d: f64, rate: f64, t: f64| Basis::of(&balances(d, rate), 3).closure(&balances(d, rate), &lines, t);
    let (from, to) = (at(3.2e-5, -1.2e-5, 0.0), at(3.2e-5, 1.2e-5, 3.0));
    assert!(from.is_fixed() && to.is_fixed() && from.kept_total() == 2 && to.kept_total() == 2 && from.free_vectors().len() == 1, "the link is fixed at both evaluations");
    // Midway a moment keeps one direction, and the link is in what it leaves free.
    let midway = balances(2.3e-5, 0.0);
    let basis = Basis::of(&midway, 3);
    let least = basis.sigma.iter().filter(|s| **s < 1.0).fold(0.0f64, |m, s| m.max(*s));
    assert!(basis.kept() == 1 && (least - 1.15e-5).abs() < 1e-8 && (basis.small - 1.4142e-5).abs() < 1e-8, "{:?} against {}", basis.sigma, basis.small);
    assert!(crate::couple::undetermined(&basis, &lines, &|l| format!("line {l}")).is_some_and(|(free, _)| free == [0]));
    // The curve there is 16 times DEAD from losing rank, and no control point reads what is free at the ends.
    let held = crate::couple::closure::held(&midway.iter().map(|e| e.row.clone()).collect::<Vec<_>>(), 2);
    assert!((held - 2.3e-5 / 2f64.sqrt()).abs() < 1e-8 && held > 16.0 * crate::couple::DEAD, "{held}");
    let free = from.free_vectors();
    assert!([3.2e-5, 2e-5].iter().all(|d| d * free[0][0] + free[0][1] - free[0][2] == 0.0), "{:?}", free);
    assert!(from.may_fold_before(&to), "a moment drops the link's direction between the two");
    // Ten times as far from it all the way, and with d at rest, the direction is kept.
    assert!(!at(3.2e-4, -1.2e-4, 0.0).may_fold_before(&at(3.2e-4, 1.2e-4, 3.0)) && !at(3.2e-5, 0.0, 0.0).may_fold_before(&at(3.2e-5, 0.0, 3.0)));
}

/// Balances [1, 0, 1], [0, 1, 0] and [0, s, s d] over reaches of 1, each line a link, the third balance one no
/// link acts on. d is 2^-14 at two evaluations 3 s apart, falling at 2^-13 a second from the first and rising so
/// to the second: the curve between them has d's control points at [2^-14, -2^-14, -2^-14, 2^-14], and d passes
/// through nothing twice on the way, where the third balance reads its lines as the second does and one direction
/// is lost. At s = 1 the step is refused: the third balance moves by 2^-13 of its size, more than the 3.1e-5 its
/// direction is kept through. At s = 2^-530 it was taken: how far the balance moves, squared as a length, is
/// 2^-1086, lost under the least float before it was read over the balance's size, squared. A balance is read
/// over its own size at any size, so how far it moves is read over that first.
#[test]
fn a_balance_far_under_the_least_floats_root_that_loses_its_direction_between_two_evaluations_may_have_folded() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let d = 2f64.powi(-14);
    let balances = |s: f64, d: f64, rate: f64| {
        [
            Balance { reach: 1.0, rate: vec![0.0; 3], ..eq(vec![1.0, 0.0, 1.0], 0.0) },
            Balance { reach: 1.0, rate: vec![0.0; 3], ..eq(vec![0.0, 1.0, 0.0], 0.0) },
            Balance { reach: 1.0, linked: false, rate: vec![0.0, 0.0, s * rate], ..eq(vec![0.0, s, s * d], 0.0) },
        ]
    };
    let at = |s: f64, rate: f64, t: f64| Basis::of(&balances(s, d, rate), 3).closure(&balances(s, d, rate), &[link; 3], t);
    for s in [1.0, 2f64.powi(-530), 2f64.powi(-1000), 2f64.powi(500)] {
        let (from, to) = (at(s, -2.0 * d, 0.0), at(s, 2.0 * d, 3.0));
        assert!(from.is_fixed() && to.is_fixed() && from.kept_total() == 3 && to.kept_total() == 3, "all three directions are kept at both evaluations, at {s}");
        assert_eq!(Basis::of(&balances(s, 0.0, 0.0), 3).kept(), 2, "and two where d is nothing, at {s}");
        assert!(from.may_fold_before(&to), "d passes through nothing twice between the two, at {s}");
        // At rest, and dipping to 13/16 of itself, the third direction is kept all the way.
        assert!(!at(s, 0.0, 0.0).may_fold_before(&at(s, 0.0, 3.0)), "at rest, at {s}");
        assert!(!at(s, -0.25 * d, 0.0).may_fold_before(&at(s, 0.25 * d, 3.0)), "a dip to 13/16 of d, at {s}");
    }
}

/// Balances [1, 0, 1] and [0, s d, s] over reaches of 1, the first line a link beside two spans, the second balance
/// one no link acts on. d is nothing at two evaluations 3 s apart, rising at 2^-14 a second from the first and
/// falling so to the second: the curve between them has d's control points at [0, 2^-14, 2^-14, 0]. At both
/// evaluations the second line is all that is free; midway d is 0.75 * 2^-14, what is free is along [d, 1, -d],
/// and the link has 4.58e-5 of it. Both directions are kept throughout. At s = 1 the step is refused: the control
/// points between read what is free at the ends through 2^-14 of the second balance. At s = 2^-530 it was taken:
/// what they read of it, s 2^-14, was squared before it was read over the balance's size, and 2^-1088 is under the
/// least float, so the balance passed as reading none of it. What a balance reads is read over its size first.
#[test]
fn a_free_tension_a_balance_far_under_the_least_floats_root_turns_toward_a_link_may_have_folded() {
    let (link, span) = (Line { t0: Some(0.0), length: 1.0, held: false, link: true }, Line { t0: Some(40.0), length: 100.0, held: false, link: false });
    let lines = [link, span, span];
    let d = 2f64.powi(-14);
    let balances = |s: f64, d: f64, rate: f64| {
        [
            Balance { reach: 1.0, rate: vec![0.0; 3], ..eq(vec![1.0, 0.0, 1.0], 0.0) },
            Balance { reach: 1.0, linked: false, rate: vec![0.0, s * rate, 0.0], ..eq(vec![0.0, s * d, s], 0.0) },
        ]
    };
    let at = |s: f64, rate: f64, t: f64| Basis::of(&balances(s, 0.0, rate), 3).closure(&balances(s, 0.0, rate), &lines, t);
    for s in [1.0, 2f64.powi(-530), 2f64.powi(-1000), 2f64.powi(500)] {
        let (from, to) = (at(s, d, 0.0), at(s, -d, 3.0));
        assert!(
            from.is_fixed() && to.is_fixed() && from.kept_total() == 2 && to.kept_total() == 2 && from.free_vectors() == [[0.0, 1.0, 0.0]],
            "the link is fixed at both evaluations, at {s}"
        );
        // Midway: both directions kept, and the link in 0.75 * 2^-14 of what is free.
        let midway = balances(s, 0.75 * d, 0.0);
        let basis = Basis::of(&midway, 3);
        assert!(basis.kept() == 2 && (basis.loose[0] - 0.75 * d).abs() < 1e-12, "the link's share midway, at {s}: {}", basis.loose[0]);
        assert!(crate::couple::undetermined(&basis, &lines, &|l| format!("line {l}")).is_some_and(|(free, _)| free == [0]));
        assert!(from.may_fold_before(&to), "what is free reaches the link between the two, at {s}");
        // The same two evaluations with d at rest keep what is free clear of the link.
        assert!(!at(s, 0.0, 0.0).may_fold_before(&at(s, 0.0, 3.0)), "at rest, at {s}");
    }
}

fn linked_scalar(x: f64, rate: f64, reach: f64, t: f64) -> crate::couple::Closure {
    let link = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }];
    let rows = [Balance { reach, rate: vec![rate], ..eq(vec![x], 0.0) }];
    Basis::of(&rows, 1).closure(&rows, &link, t)
}

#[test]
fn rounding_at_subdivision_keeps_a_dead_point_crossing() {
    let reach = 1.01;
    let threshold = crate::couple::DEAD * reach;
    let u = threshold.next_up() - threshold;
    // Relative to the rounded threshold, the controls in ulps are [1, 0, -3, 7]. Their midpoint is -1/8.
    let from = linked_scalar(threshold + u, -u, reach, 0.0);
    let to = linked_scalar(threshold + 7.0 * u, 10.0 * u, reach, 3.0);
    assert!(from.may_fold_before(&to));
    assert!(!linked_scalar(threshold + u, 0.0, reach, 0.0).may_fold_before(&linked_scalar(threshold + 7.0 * u, 0.0, reach, 3.0)));
}

#[test]
fn rounding_a_subnormal_duration_keeps_both_tangents() {
    let q = f64::from_bits(1);
    // The endpoint controls are 2q and both inner controls are -2q.
    let at = |rate, t| linked_scalar(2.0 * q, rate, 2.0 * q, t);
    assert!(!at(0.0, 0.0).may_fold_before(&at(0.0, q)));
    assert!(!at(-4.0, 0.0).may_fold_before(&at(4.0, q)), "a dip to q stays clear");
    assert!(at(-12.0, 0.0).may_fold_before(&at(12.0, q)));
}

#[test]
fn reference_svd_rounding_cannot_hide_a_midpoint_rank_drop() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let (p, x) = (1.025390625, 1.0253906250000002e-5_f64);
    let ulp = x.next_up() - x;
    let at = |x: f64, rate: f64, t| {
        let rows: Vec<_> = (0..23).flat_map(|_| [1.0, -1.0]).map(|sign| Balance { rate: vec![0.0, sign * rate], ..eq(vec![p, sign * x], 0.0) }).collect();
        Basis::of(&rows, 2).closure(&rows, &links, t)
    };
    let start = at(x, -2.0 * ulp, 0.0);
    let end = at(x, 2.0 * ulp, 3.0);
    assert_eq!((start.kept_total(), end.kept_total()), (2, 2));
    // Both inner controls are x - 2 ulps. The singular-value ratio midway is exactly (x - 1.5 ulps) / p.
    let halfway = &Exact::of(x) - &Exact::of(1.5 * ulp);
    assert!(!(&Exact::of(crate::couple::KEPT) * &Exact::of(p)).at_most(&halfway));
    assert_eq!(at(halfway.float(), 0.0, 1.5).kept_total(), 1);
    assert!(start.may_fold_before(&end));
    let clear = x * 1.001;
    assert!(!at(clear, -2.0 * ulp, 0.0).may_fold_before(&at(clear, 2.0 * ulp, 3.0)));
}

#[test]
fn subdivision_preserves_a_subnormal_rows_rank_drop() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 3];
    let at = |q: f64, rate: f64, t| {
        let rows = [
            eq(vec![1.0, 0.0, 1.0], 0.0),
            eq(vec![0.0, 1.0, 0.0], 0.0),
            Balance { reach: 1.0, linked: false, rate: vec![0.0, 0.0, rate * q], ..eq(vec![0.0, 65536.0 * q, 2.0 * q], 0.0) },
        ];
        Basis::of(&rows, 3).closure(&rows, &links, t)
    };
    // z has controls [2, 1, 1, 2] times q. Midway its true value is 1.25q, below the rank cutoff.
    for q in [1.0, f64::from_bits(1)] {
        let start = at(q, -1.0, 0.0);
        assert_eq!(start.kept_total(), 3);
        assert!(!at(q, 0.0, 0.0).may_fold_before(&at(q, 0.0, 3.0)));
        assert!(start.may_fold_before(&at(q, 1.0, 3.0)), "midpoint rank drop at q={q:e}");
    }
}

#[test]
fn a_linked_row_keeps_its_reach_threshold_in_subdivision_units() {
    let link = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }];
    for q in [f64::from_bits(1), 1.0, 2f64.powi(1000)] {
        let at = |rate: f64, t| {
            let rows = [Balance { reach: 1_500_000.0 * q, rate: vec![rate * q], ..eq(vec![2.0 * q], 0.0) }];
            Basis::of(&rows, 1).closure(&rows, &link, t)
        };
        // The threshold is 1.5q. The row reads 2q at rest and dips to 1.25q on the moving step.
        assert!(!at(0.0, 0.0).may_fold_before(&at(0.0, 3.0)), "above the threshold at {q:e}");
        assert!(at(-1.0, 0.0).may_fold_before(&at(1.0, 3.0)), "below the threshold midway at {q:e}");
    }
}

#[test]
fn a_row_with_an_overflowing_norm_can_cross_a_fixed_row() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let (h, d) = (3.0 * 2f64.powi(1022), 2f64.powi(1012));
    let at = |rate, t| {
        let rows = [eq(vec![1.0, 1.0], 0.0), Balance { reach: 1.0, rate: vec![0.0, rate], ..eq(vec![h, h + d], 0.0) }];
        Basis::of(&rows, 2).closure(&rows, &links, t)
    };
    let start = at(-2.0 * d, 0.0);
    assert_eq!(start.kept_total(), 2);
    assert!(!at(0.0, 0.0).may_fold_before(&at(0.0, 3.0)));
    assert!(start.may_fold_before(&at(2.0 * d, 3.0)), "the moving row crosses [h, h] twice");
}
