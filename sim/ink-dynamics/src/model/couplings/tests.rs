use super::bounds::{kinked_slip, linear, settle_kinks, times_up, without_refused};
use crate::couple::{Balance, Basis, Line};
use crate::model::inverse::size_of;
use crate::model::{Input, Num, ROUNDING};

#[test]
fn a_bands_product_and_size_hold_at_the_extremes() {
    assert!(times_up(1e-8, 5e-324) > 0.0 && times_up(ROUNDING, 1e-310) > 0.0);
    assert_eq!(times_up(size_of([0.0; 3]), f64::INFINITY), 0.0);
    assert_eq!(times_up(size_of([1e-170, 0.0, 0.0]), f64::INFINITY), f64::INFINITY);
    assert!(times_up(0.0, f64::NAN).is_nan() && times_up(f64::NAN, 0.0).is_nan());
    assert_eq!(size_of([1e-200, 0.0, 0.0]), 1e-200);
    assert_eq!(size_of([-1e-170, 0.0, 0.0]), 1e-170);
    assert_eq!(size_of([1e300, 1e300, 0.0]), 1e300 * 2f64.sqrt());
}

/// A pulley of radius 10 between two spans a 50 N tensioner holds: the slope read and the slip hold the
/// solved tensions' slopes either side.
fn slopes_within_slip(coef: &[(usize, f64)], need: f64) -> (f64, f64, [f64; 2]) {
    let read = [Line { t0: Some(50.0), length: 100.0, held: true, link: false }; 2];
    let eqs = |need: f64| [Balance { joint: "pulley".into(), row: vec![10.0, -10.0], need, noise: 0.0, reach: 10.0, rate: Vec::new(), linked: false }];
    let basis = Basis::of(&eqs(need), read.len());
    let moves = [crate::couple::tension_move(&basis, &read, &[1.0])];
    let reads = [(coef.to_vec(), None, 0, true)];
    let slide = Input { joint: "pulley".into(), frame: std::array::from_fn(|_| Num::C(0.0)), axis: 0, turn: false, rate: Num::C(0.0), partial_t: Num::C(0.0), along: vec![] };
    let (spread, lin) = linear(&reads, vec![Some(slide)], &moves, &read).remove(0);
    let lin = lin.expect("the slide's linear terms");
    let per_need = &lin.per_need;
    let spread: Vec<f64> = vec![spread.iter().map(|s| s[0]).sum()];
    let slopes = crate::couple::tension_slopes(&basis, &eqs(need), &read, &[vec![1.0]]);
    let exact: f64 = coef.iter().map(|&(l, c)| c * slopes.with(&slopes.lifts.iter().map(|l| l.active).collect::<Vec<_>>())[0][l]).sum();
    let held = |need: f64| {
        let t = crate::couple::tensions(&basis, &eqs(need), &read, &|l| format!("span {l}")).expect("taut").0;
        coef.iter().map(|&(l, c)| c * t[l]).sum::<f64>()
    };
    let side = |h: f64| (held(need + h) - held(need)) / h;
    let sides = [side(1.0), side(-1.0)];
    let slip = 2.0 * spread[0];
    for s in sides {
        assert!((s - exact).abs() <= slip + 1e-12, "slope {s} read {exact} within {slip}");
        assert!((s - per_need[0]).abs() <= spread[0] + 1e-12, "slope {s} least-norm {} within {}", per_need[0], spread[0]);
    }
    assert!(sides.iter().any(|s| (s - exact).abs() < 1e-12), "{sides:?} read {exact}");
    (exact, slip, sides)
}

/// A refused set ahead of a stable one and a switching one: emptied in place, the switching set's spread still
/// pairs with its own flag. Dropped, the switching set's spread would pair with the stable set's flag and be left
/// out of the healthy site's friction bound.
#[test]
fn a_refused_lift_keeps_the_switching_lifts_slip_on_its_own_flag() {
    let inf = f64::INFINITY;
    let read = [Line { t0: Some(50.0), length: 100.0, held: true, link: false }; 6];
    let moved = crate::couple::Moved {
        dx: vec![inf, inf, 1.0, -1.0, 1.0, -1.0],
        off: vec![inf, inf, 0.0, 0.0, 0.0, 0.0],
        lifts: vec![(inf, vec![(0, 1.0), (1, 1.0)]), (2.0, vec![(2, 1.0), (3, 1.0)]), (2.0, vec![(4, 1.0), (5, 1.0)])],
    };
    let moves = [without_refused(moved, |l| l < 2)];
    assert_eq!(moves[0].lifts.len(), 3, "the refused set stays in place");
    let reads = [(vec![(2, 10.0), (4, 10.0)], None, 0, true)];
    let (spread, _) = linear(&reads, vec![None], &moves, &read).remove(0);
    assert_eq!(spread.len(), 3);
    assert_eq!(spread[0], [0.0], "the refused set adds nothing");
    assert!(spread[1][0] > 0.0 && spread[2][0] > 0.0 && spread[2][0].is_finite(), "{spread:?}");
    let each: Vec<Vec<(usize, f64)>> = spread.iter().map(|s| vec![(0, s[0])]).collect();
    assert_eq!(kinked_slip(&each, &[false, false, true]), [(0, spread[2][0])]);
    assert_eq!(kinked_slip(&each, &[false, true, false]), [(0, spread[1][0])]);
}

/// A single pass stopping at the first kink missed the second's slip.
#[test]
fn a_kink_one_set_reaches_takes_another_over_too() {
    let band = |kinks: &[bool]| {
        vec![if kinks[1] {
            100.0
        } else if kinks[0] {
            10.0
        } else {
            1.0
        }]
    };
    let kinks_at = |dx: &[f64]| vec![dx[0] >= 1.0, dx[0] >= 5.0];
    assert_eq!(settle_kinks(2, band, kinks_at), [100.0]);
    assert_eq!(settle_kinks(2, band, |_: &[f64]| vec![false, false]), [1.0]);
}

/// The least-norm part's slope (0.01) was neither side's (0.1, -0.08).
#[test]
fn a_tensioners_switch_is_within_the_slip() {
    let (read, slip, sides) = slopes_within_slip(&[(0, 1.0), (1, 0.8)], 0.0);
    assert!((sides[0] - 0.1).abs() < 1e-12 && (sides[1] + 0.08).abs() < 1e-12, "{sides:?}");
    assert!((read + 0.08).abs() < 1e-12 && slip >= 0.18, "{read} {slip}");
    for need in [300.0, -300.0] {
        let (read, _, sides) = slopes_within_slip(&[(0, 1.0), (1, 0.8)], need);
        assert!(sides.iter().all(|s| (s - read).abs() < 1e-12), "{need}: {sides:?} read {read}");
    }
}

#[test]
fn a_pretension_that_nearly_cancels_slips_by_what_it_leaves() {
    let (read, slip, sides) = slopes_within_slip(&[(0, 1.0), (1, -(1.0 - 1e-9))], 0.0);
    assert!((sides[0] - 0.1).abs() < 1e-14 && (sides[1] - (0.1 - 1e-10)).abs() < 1e-14, "{sides:?}");
    assert!((read - (0.1 - 1e-10)).abs() < 1e-15 && slip >= 1e-10, "{read} {slip}");
}
