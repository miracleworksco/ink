use super::{sig, sig_down, sig_up};

#[test]
fn three_grids_moving_apart_give_no_grid_error_but_within_their_noise() {
    use super::grid_error;
    assert_eq!(grid_error(7.736e-4, 3.262e-4, Some(1.022e-4), 1e-11), (f64::INFINITY, "three grids moving apart"));
    assert_eq!(grid_error(1.0 + 3e-9, 1.0 + 2e-9, Some(1.0 + 1e-9), 1e-8).1, "three grids alike within what the solves resolve");
}

#[test]
#[ignore]
fn swinging_wider_refuses_a_limit_far_past_it() {
    let e = super::grid_error(1.7321785392548188e-3, 1.7364988796356353e-3, Some(1.7360779735187686e-3), 5.6146797108218886e-8).0;
    assert!(e < 1.0 - 1.7321785392548188e-3, "{e}");
}

#[test]
fn three_grids_swinging_wider_give_no_grid_error() {
    assert_eq!(super::grid_error(140.0, 99.0, Some(100.0), 1e-6), (f64::INFINITY, "three grids swinging wider"));
    assert_eq!(super::grid_error(0.082630, 0.082596, Some(0.082629), 1e-10).1, "three grids oscillating");
}

#[test]
fn a_value_against_an_enclosed_threshold_says_what_it_is_before_why_its_bounds_leave_it_open() {
    use super::{asking::threshold_note, deciding::BOUNDS_ACROSS, shape::AT_ONE_VALUE};
    let enclosed = "the value checked is the expression minus its enclosed threshold, against zero";
    assert_eq!(threshold_note(None), Some(enclosed));
    assert_eq!(threshold_note(Some(BOUNDS_ACROSS)), Some(enclosed), "the general note gives way to what the value is");
    assert_eq!(threshold_note(Some(AT_ONE_VALUE)), Some(AT_ONE_VALUE), "an answer's own note stands, as before");
}

fn grids(values: [f64; 3], read: Option<crate::ext::ReadError>, band: Option<(f64, f64)>) -> Vec<crate::ext::Measured> {
    resolved(values, read, band, 0.0)
}

fn resolved(values: [f64; 3], read: Option<crate::ext::ReadError>, band: Option<(f64, f64)>, share: f64) -> Vec<crate::ext::Measured> {
    resolved_at(values, read, band, share, [1.0, 2.0, 4.0])
}

fn resolved_at(values: [f64; 3], read: Option<crate::ext::ReadError>, band: Option<(f64, f64)>, share: f64, base: [f64; 3]) -> Vec<crate::ext::Measured> {
    let most = values.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    values
        .iter()
        .zip(base)
        .map(|(&v, h)| crate::ext::Measured {
            value: Ok(v),
            at: None,
            res: Some(h),
            finest: None,
            warnings: vec![],
            excluded: vec![],
            unseen: None,
            unseen_finer: false,
            resolves: share * most,
            unbounded: Some(crate::ext::NOT_CLASSIFIED.to_string()),
            extent: None,
            widely: None,
            clear: [None, None, None],
            round: None,
            read_error: read,
            proven: false,
            setup: None,
            held: None,
            band: band.map(|(low, high)| crate::ext::Band { low, high, parts: vec![], basis: String::new(), narrows: vec![] }),
        })
        .collect()
}

#[test]
fn growth_under_a_reads_error_or_a_band_is_not_noise() {
    let read = crate::ext::ReadError { below: Some(0.1), above: Some(0.04), proven: false, how: "" };
    let g = grids([107.0, 103.0, 100.0], Some(read), None);
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 1.0).unwrap().0, f64::INFINITY);
    let g = grids([312.0, 304.0, 300.0], None, Some((307.0, 317.0)));
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap().0, f64::INFINITY);
}

#[test]
fn a_three_is_refused_for_its_cells_alone_and_judged_by_its_values_alone() {
    let split = |values: [f64; 3], finest: [f64; 3]| {
        let mut g = grids(values, None, None);
        g.iter_mut().zip(finest).for_each(|(m, f)| m.finest = Some(f));
        super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0)
    };
    // The coarsest of 1, 2 and 4 mm split to 2 mm: no three, however alike their values.
    assert!(split([5.0, 5.0, 5.0], [1.0, 2.0, 2.0]).is_err_and(|why| why.contains("cells of 1, 2, 2 mm")));
    assert!(split([5.0, 5.0, 5.0], [1.0, 1.0, 4.0]).is_err());
    // Cells each at least twice the last are a three, and its values moving apart are no refusal of it: they give no grid error.
    assert_eq!(split([7.736e-4, 3.262e-4, 1.022e-4], [0.5, 1.0, 2.0]), Ok((f64::INFINITY, "three grids moving apart")));
}

#[test]
fn trial_upper_limits_cannot_establish_grid_convergence() {
    // 100, 120, 200 would give an error of 25. The last grid could be
    // 125 instead, in which case the last change grew from 5 to 20.
    for (xs, i) in [([100., 120., 200.], 2), ([125., 130., 150.], 0), ([140., 160., 220.], 1)] {
        let mut g = resolved(xs, None, None, 0.0);
        assert!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap().0.is_finite());
        g[i].band = Some(crate::Band::search_limit(100., xs[i], "trial displacement".into()));
        assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap().0, f64::INFINITY);
    }
}

#[test]
fn three_grids_converging_keep_roaches_factor_on_their_last_change() {
    let g = resolved([0.1860121, 0.1860232, 0.1860565], None, None, 0.0);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert!(how == "three grids converging" && (e - 1.25 * 1.11e-5).abs() < 1e-10, "{e} {how}");
}

#[test]
fn grids_close_but_not_in_order_are_given_three_times_the_larger_change_where_nothing_can_grow_without_bound() {
    let mut g = grids([7.349483341, 7.353622606, 7.353158818], None, None);
    g.iter_mut().for_each(|m| m.unbounded = None);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert!((e - 3.0 * 0.004139265).abs() < 1e-6 && how == "three grids close, not in order", "{e} {how}");
    let mut g = grids([0.4708, 0.4631, 0.4602], None, None);
    g.iter_mut().for_each(|m| m.unbounded = None);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert!((e - 3.0 * 0.0077).abs() < 1e-9 && how == "three grids close, not in order", "{e} {how}");
    let mut g = grids([7.736e-4, 3.262e-4, 1.022e-4], None, None);
    g.iter_mut().for_each(|m| m.unbounded = Some("the load 'tip' is applied over less than a cell".into()));
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap(), (f64::INFINITY, "three grids moving apart"));
    let mut g = grids([7.349483341, 7.353622606, 7.353158818], None, None);
    g[1].unbounded = None;
    g[2].unbounded = None;
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap().0, f64::INFINITY);
}

#[test]
fn differences_within_the_noise_are_not_an_order() {
    let g = resolved([10.0 + 3.6e-15 + 1.6e-14, 10.0 + 1.6e-14, 10.0], None, None, 3.2e-5);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 1.0).unwrap();
    assert_eq!(how, "three grids alike within what the solves resolve", "{e}");
    let g = resolved([10.0 + 0.02 + 1e-6, 10.0 + 0.02, 10.0], None, None, 3.2e-5);
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 1.0).unwrap().1, "three grids, one difference within what the solves resolve");
}

#[test]
fn grids_alike_within_what_their_solve_resolves_are_not_moving_apart() {
    let g = grids([7.1875, 7.18749935, 7.18749875], None, None);
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap().1, "three grids moving apart");
    let g = resolved([7.1875, 7.18749935, 7.18749875], None, None, 3.2e-5);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert!((e - 3.2e-5 * 7.1875).abs() < 1e-12 && how != "three grids moving apart", "{e} {how}");
    let g = resolved([7.736e-4, 3.262e-4, 1.022e-4], None, None, 3.2e-5);
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap().0, f64::INFINITY);
    let mut g = grids([1000.0007736, 1000.0003262, 1000.0001022], None, None);
    g.iter_mut().for_each(|m| m.resolves = 3.2e-5 * 7.736e-4);
    assert_eq!(super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap().0, f64::INFINITY);
}

#[test]
fn a_difference_within_what_the_solves_resolve_is_no_evidence_of_a_trend() {
    use super::grid_error;
    let floor = 3.2e-5 * 0.06285;
    assert_eq!(grid_error(0.06285, 0.0627808, Some(0.0627800), floor), (3.0 * (0.06285 - 0.0627808_f64).abs(), "three grids, one difference within what the solves resolve"));
    assert_eq!(grid_error(107.0, 103.0, Some(100.0), 3.2e-5 * 107.0).0, f64::INFINITY);
}

#[test]
fn an_infinite_value_has_no_grid_error_where_grids_agree_and_any_where_not() {
    use super::{Cmp, Comparison, Status, grid_error, point_status, widened};
    let inf = f64::INFINITY;
    assert_eq!(grid_error(inf, inf, Some(inf), 0.0).0, 0.0);
    assert_eq!(grid_error(inf, inf, None, 0.0).0, 0.0);
    assert_eq!(grid_error(inf, 2000.0, Some(inf), 0.0).0, inf);
    assert_eq!(grid_error(1500.0, inf, Some(inf), 0.0).0, inf);
    assert_eq!(widened(inf, 0.0), (inf, inf));
    assert_eq!(widened(inf, inf), (-inf, inf));
    assert_eq!(widened(5.0, inf), (-inf, inf));
    let gt = Comparison::exact(Cmp::Gt, 3.0);
    let lt = Comparison::exact(Cmp::Lt, 10.0);
    assert_eq!((point_status(gt, widened(inf, 0.0).0), point_status(lt, widened(inf, 0.0).1)), (Status::Holds, Status::Fails));
    assert_eq!((point_status(gt, widened(inf, inf).0), point_status(gt, widened(inf, inf).1)), (Status::Fails, Status::Holds));
}

#[test]
fn a_read_error_widens_a_finite_value_and_leaves_an_infinite_one() {
    use super::{GridError, ReadError, spread};
    let (inf, both) = (f64::INFINITY, GridError::either_way);
    let read = Some(ReadError { below: Some(0.5), above: Some(0.1), proven: false, how: "" });
    assert_eq!(spread(inf, both(0.4), read), (inf, inf));
    assert_eq!(spread(-inf, both(0.4), read), (-inf, -inf));
    assert_eq!(spread(20.0, both(1.0), read), (9.0, 23.0));
    let proven = Some(ReadError { below: None, above: Some(0.0), proven: true, how: "" });
    assert_eq!(spread(20.0, both(1.0), proven), (19.0, 21.0));
    assert_eq!(spread(20.0, GridError { under: 1.0, over: inf }, proven), (19.0, inf));
}

#[test]
fn non_uniform_refinement_ratios_read_through_a_generalized_richardson() {
    // Uneven ratios (each ≥ 2) are kept and read by the generalized formula
    //   e32 / e21 = r1^p * (r2^p - 1) / (r1^p - 1),
    // with error = 1.25 * |d1| / (r1^p - 1) (floored at 1.25 * |d1|). The uniform-ratio
    // formula could falsely Hold `< 4.9` on 0.25/0.5/2 mm cells with limit 5; the generalized
    // formula widens the upper edge to about 5.16 and leaves it Unknown there.
    let split = |values: [f64; 3], finest: [f64; 3]| {
        let mut g = grids(values, None, None);
        g.iter_mut().zip(finest).for_each(|(m, f)| m.finest = Some(f));
        super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0)
    };
    // Non-uniform ratios 2:4 on [4.36, 4.20, 3.75]. e21 = 0.16, e32 = 0.45, ratio 2.8125.
    // At p ≈ 0.3219: 2^p = 1.25 and r1^p - 1 = 0.25, so true error = 1.25 * 0.16 / 0.25 = 0.80.
    // The outward-rounded Taylor enclosure of expm1 lets the reported bound sit a few parts in 1e4
    // above the exact value — still a sound upper bound on the true GCI.
    let (e, how) = split([4.36, 4.20, 3.75], [0.25, 0.5, 2.0]).unwrap();
    assert!(how == "three grids converging" && (0.80..0.80 * 1.001).contains(&e), "{e} {how}");
    // Ratios 4:2 on the same values. e21 = 0.16, e32 = 0.45, ratio 2.8125, log_4(2) = 0.5 (floor).
    // At p ≈ 1.846: 4^p ≈ 12.92, so 1/(r1^p - 1) ≈ 0.0837 < 1, the formula floors to 1.25 * |d1|.
    let (e, how) = split([4.36, 4.20, 3.75], [0.25, 1.0, 2.0]).unwrap();
    assert!((e - 1.25 * 0.16).abs() < 1e-9 && how == "three grids converging", "{e} {how}");
    // Ratios 2:2 on the same values: ratio 2.8125, p = log_2(2.8125) ≈ 1.4917, 2^p - 1 ≈ 1.8125.
    // 1/(2^p - 1) ≈ 0.552 < 1, so the formula floors to 1.25 * |d1|.
    let (e, how) = split([4.36, 4.20, 3.75], [0.5, 1.0, 2.0]).unwrap();
    assert!((e - 1.25 * (4.36_f64 - 4.20).abs()).abs() < 1e-12 && how == "three grids converging", "{e} {how}");
    // A triple whose coarsest grid is too coarse for the data: ratio e32/e21 ≤ log_r1(r2) means no
    // Richardson p > 0 fits, so the grids are read as "too close for the coarsest grid's refinement".
    // Values 7.95, 8.0, 8.1 on cells 0.25, 0.5, 2 (ratios 2:4, log_r1(r2) = 2): ratio e32/e21 = 2.0,
    // right at the floor — refused.
    let (e, how) = split([7.9, 8.0, 8.2], [0.25, 0.5, 2.0]).unwrap();
    assert_eq!(e, f64::INFINITY, "{how}");
    assert_eq!(how, "three grids too close for the coarsest grid's refinement");
}

#[test]
fn generalized_richardson_runs_on_omitted_contribution_values() {
    // Where the measured value excludes a singular contribution (e.g. a point load), the ladder's
    // `excluded_error` re-runs the three-grid rule on the omitted values. Previously the exclusion
    // path assumed uniform ratios and could under-estimate; the generalized rule runs through the
    // actual ratios instead.
    let mut g = grids([3.0, 3.0, 3.0], None, None);
    for ((m, f), ex_val) in g.iter_mut().zip([0.25, 0.5, 2.0]).zip([4.36, 4.20, 3.75]) {
        m.finest = Some(f);
        m.excluded = vec![crate::ext::Excluded {
            possible: false,
            key: "tip",
            value: ex_val,
            at: None,
            what: "load 'tip' at a point".into(),
            decide: "add a landing for 'tip'".into(),
            singular: false,
        }];
    }
    // Ratios 2:4 on the omitted values: the generalized formula gives ≈ 0.80, not uniform-ratio 0.20.
    // (The outward Taylor enclosure may sit a few parts in 1e4 above 0.80 — still a sound upper bound.)
    let refs: [&_; 3] = [&g[0], &g[1], &g[2]];
    let ladder = super::Ladder::of(refs, 2.0, || Some((0.0_f64, "a dial's own rule")), || None).unwrap();
    let (e, _) = ladder.excluded_error("tip");
    assert!((0.80..0.80 * 1.001).contains(&e), "excluded error on uneven ratios: {e}");
}

#[test]
fn halving_a_cell_size_is_refused_at_f64_underflow() {
    use super::halvable;
    assert!(halvable(1.0));
    assert!(halvable(1e-100));
    assert!(halvable(4.0 * f64::MIN_POSITIVE));
    // The smallest positive f64 is a subnormal; halving it underflows to zero, which must not be
    // sent to the package as a cell size (comparability can accept [0, h, 2h], and the retry
    // would then pass 0 to the solve).
    assert!(!halvable(f64::from_bits(1)), "smallest subnormal halves to zero");
    // A subnormal whose halving rounds instead of underflowing is also refused: `half * 2 != h`.
    assert!(!halvable(f64::from_bits(3)), "subnormal 3*ulp halves inexactly");
    assert!(!halvable(0.0));
    assert!(!halvable(-1.0));
    assert!(!halvable(f64::NAN));
    assert!(!halvable(f64::INFINITY));
}

#[test]
fn sol_r4_blocker_1_same_sign_triple_goes_to_richardson_even_when_fine_difference_is_larger() {
    // Cells [1, 4, 8] (r1 = 4, r2 = 2), values [4, 3.734375, 3.576171875]
    // follow an exact Richardson power law with limit 5. Here |d1| = 0.265625 > |d2| = 0.158203125,
    // yet d2/d1 = 0.596 > log_r1(r2) = 0.5, so a positive-order p fits. The old `|d1| < |d2|` gate
    // skipped the generalized solver and fell into "three grids moving apart" with a direct
    // 3·max fallback at 0.797 that would falsely Hold `< 4.9`, well below the true GCI upper of 5.25.
    let (e, how) = super::grid_error_at(4.0, 3.734375, Some(3.576171875), 4.0, Some(2.0), 1e-11);
    assert_eq!(how, "three grids converging", "{e}");
    // GCI = 1.25 · |d1| / (4^p − 1), p = log_2(1.25). 4^p − 1 = 1.5625 − 1 = 0.5625 wait — the fit
    // actually yields 2^p = 1.125, so 4^p − 1 = 1.265625 − 1 = 0.265625, and GCI = 1.25 · 0.265625
    // / 0.265625 = 1.25 exactly. Any lower bound `lo ≤ p` gives GCI ≥ 1.25 (outward-rounded, so
    // the Taylor enclosure of expm1 widens it a few parts in 1e4 above 1.25 — still sound).
    assert!((1.25..1.25 * 1.001).contains(&e), "{e}");
    // The upper bound 4 + GCI = 5.25 covers the true limit 5, so `< 4.9` is Unknown (not Hold).
    assert!(4.0 + e > 4.9, "{e}");
}

#[test]
fn sol_r4_blocker_2_richardson_near_asymptote_stays_infinity_through_grids_error() {
    // Ratios 2:4, values [4, 3, 1 − 2^-30] have a positive-order fit with
    // limit > 3e9. The 1e-9 asymptote slack returns None, and the old "close, not in order"
    // fallback widened INFINITY into 3·max ≈ 6, falsely allowing `< 11` to Hold while the true
    // bound is unbounded. The fix excludes "too close for the coarsest grid's refinement" from
    // the fallback's matches.
    let (e, how) = super::grid_error_at(4.0, 3.0, Some(1.0 - 2.0_f64.powi(-30)), 2.0, Some(4.0), 1e-11);
    assert_eq!(e, f64::INFINITY);
    assert_eq!(how, "three grids too close for the coarsest grid's refinement");
    // Through grids_error with no `unbounded` on any grid (which activates the widening path).
    let mut g = resolved_at([4.0, 3.0, 1.0 - 2.0_f64.powi(-30)], None, None, 0.0, [0.5, 1.0, 2.0]);
    g.iter_mut().zip([0.25, 0.5, 2.0]).for_each(|(m, f)| m.finest = Some(f));
    g.iter_mut().for_each(|m| m.unbounded = None);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert_eq!(e, f64::INFINITY, "{how}");
    assert_eq!(how, "three grids too close for the coarsest grid's refinement");
}

#[test]
fn sol_r4_blocker_3_conservative_ratio_envelope_covers_base_and_finest() {
    // The metric's error follows base cells [1, 2, 4] (r1_base = r2_base = 2)
    // while a remote thin feature splits grid 0 to 0.5 mm, pushing finest = [0.5, 2, 4]. Values
    // [4, 3.875, 3.734375] have an exact Richardson fit with limit 5 on the base ratios. Using
    // finest-only ratios (r1 = 4, r2 = 2) collapsed the GCI to 0.156 so `< 4.5` would falsely Hold.
    // The conservative envelope r1_eff = min(2, 4) = 2 and r2_eff = max(2, 2) = 2 restores a GCI
    // near 1.25, covering the true limit.
    let mut g = resolved_at([4.0, 3.875, 3.734375], None, None, 0.0, [1.0, 2.0, 4.0]);
    g.iter_mut().zip([0.5, 2.0, 4.0]).for_each(|(m, f)| m.finest = Some(f));
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert_eq!(how, "three grids converging", "{e}");
    assert!((1.25..1.25 * 1.001).contains(&e), "{e}");
    assert!(4.0 + e > 4.5, "{e}");
    // Verify uneven 2:4 finest case stays bounded: base [0.5, 1, 2] + finest [0.25, 0.5, 2] gives r1_eff = 2
    // (min of 2, 2), r2_eff = 4 (max of 2, 4), GCI = 0.80 on d1 = 0.16, ratio = 2.8125.
    let mut g = resolved_at([4.36, 4.20, 3.75], None, None, 0.0, [0.5, 1.0, 2.0]);
    g.iter_mut().zip([0.25, 0.5, 2.0]).for_each(|(m, f)| m.finest = Some(f));
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert_eq!(how, "three grids converging", "{e}");
    assert!((0.80..0.80 * 1.001).contains(&e), "{e}");
}

#[test]
fn sol_r4_blocker_4_richardson_order_is_overflow_and_nan_safe() {
    // The verified lower bound on the order, from a pre-divided `ratio = |d2| / |d1|`.
    let richardson_order = |r1, r2, ratio| {
        use ink_core::interval::I;
        super::convergence::richardson_order_bounds(r1, r2, I::point(1.0), I::point(ratio)).map(|(p, _)| p)
    };
    let inf = f64::INFINITY;
    let nan = f64::NAN;
    // Non-finite ratios/inputs are refused outright rather than propagating into the bisection.
    assert_eq!(richardson_order(inf, 2.0, 4.0), None);
    assert_eq!(richardson_order(2.0, inf, 4.0), None);
    assert_eq!(richardson_order(2.0, 2.0, inf), None);
    assert_eq!(richardson_order(nan, 2.0, 4.0), None);
    assert_eq!(richardson_order(2.0, nan, 4.0), None);
    assert_eq!(richardson_order(2.0, 2.0, nan), None);
    assert_eq!(richardson_order(2.0, 2.0, -1.0), None);
    // A huge ratio is still a valid positive-order fit — the log-space `log_f` keeps `p·ln r1`
    // out of `exp` so nothing overflows. For r1=r2=2, true p = log_2(ratio).
    let p = richardson_order(2.0, 2.0, 1e300).expect("positive p for huge ratio");
    let expected = 1e300_f64.log2();
    assert!(p.is_finite() && p > 0.0 && (p - expected).abs() / expected < 1e-6, "{p} vs {expected}");
    // The returned p is a verified lower bound, so expm1(p·ln r1) ≤ the true r1^p − 1, which means
    // GCI = 1.25·|d1|/expm1(p·ln r1) is an upper bound on the true GCI (conservative outward).
    // For r1=r2=2, ratio=4 (true p = 2, r1^p − 1 = 3), the lower-bound p gives a GCI ≥ 1.25|d1|/3.
    let p = richardson_order(2.0, 2.0, 4.0).expect("positive p for ratio 4");
    let denom = (p * 2f64.ln()).exp_m1();
    assert!(p > 0.0 && p <= 2.0 && denom > 0.0 && denom <= 3.0, "p={p} denom={denom}");
    // A GCI computed from this p is an outward-conservative upper bound on the true GCI = 0.1 / 3.
    let gci = 1.25 * 0.1 * (1.0 / denom).max(1.0);
    assert!(gci >= 1.25 * 0.1 / 3.0, "gci={gci}");
}

#[test]
fn sol_r5_blocker_1_same_sign_detection_survives_f64_underflow() {
    // For s = 2^-600 (a normal f64), the triple [0, -s, -17s/8] has
    // d1 = s > 0 and d2 = 9s/8 > 0 (same sign, exact Richardson power law with p = log_2(1.125)).
    // The old `d1 * d2 > 0.0` test computed s · 9s/8 = 9/8 · 2^-1200 which underflows to 0.0,
    // so Richardson was skipped and the triple fell through to "three grids moving apart" with a
    // 3·max fallback. `same_sign` tests each operand's sign in isolation, so no product underflows.
    let s = 2f64.powi(-600);
    let (e, how) = super::grid_error_at(0.0, -s, Some(-17.0 * s / 8.0), 2.0, Some(2.0), 0.0);
    assert_eq!(how, "three grids converging", "{e}");
    // GCI at p = log_2(1.125) = 1.25·s / (2^p − 1) = 1.25·s / 0.125 = 10·s. Upper bound ≥ 10·s.
    assert!(e >= 10.0 * s, "{e}");
    assert!(e.is_finite(), "{e}");
}

#[test]
fn sol_r5_blocker_2_rejected_fit_on_non_uniform_finest_stays_infinite() {
    // Base cells [1, 2, 4] + finest cells [0.25, 1, 2] with values
    // [4, 3.734375, 3.576171875]. d1 = 0.265625, d2 = 0.158203125 (same sign). The conservative
    // envelope gives r1_eff = min(2, 4) = 2 and r2_eff = max(2, 2) = 2, so richardson_order on
    // ratio 0.595 < floor 1 returns None → "three grids moving apart". The true limit on the
    // finest ladder [0.25, 1, 2] is 5, so a 3·max widening to 0.797 would falsely pass `< 4.9`.
    // The non-uniform finest ratios (1/0.25 = 4 ≠ 2) now block the widening: stays INFINITY.
    let mut g = resolved_at([4.0, 3.734375, 3.576171875], None, None, 0.0, [1.0, 2.0, 4.0]);
    g.iter_mut().zip([0.25, 1.0, 2.0]).for_each(|(m, f)| m.finest = Some(f));
    g.iter_mut().for_each(|m| m.unbounded = None);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert_eq!(e, f64::INFINITY, "{how}");
    assert_eq!(how, "three grids moving apart");
    // Control: swap to a uniform finest ladder [0.5, 1, 2] and the widening does fire, as before.
    let mut g = resolved_at([4.0, 3.734375, 3.576171875], None, None, 0.0, [1.0, 2.0, 4.0]);
    g.iter_mut().zip([0.5, 1.0, 2.0]).for_each(|(m, f)| m.finest = Some(f));
    g.iter_mut().for_each(|m| m.unbounded = None);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert_eq!(how, "three grids close, not in order", "{e}");
    assert!(e.is_finite(), "{e}");
}

#[test]
fn sol_r5_blocker_4_gci_lower_bound_is_outward_rounded() {
    // With r1 = r2 = 2, d1 = 1, d2 = 1 + 2^-20, 2^p = 1 + 2^-20, so
    // 2^p − 1 = 2^-20 exactly and the exact GCI = 1.25 / 2^-20 = 1,310,720 (exactly a power of 2
    // times 1.25). The old scalar bisection advanced `lo` past the true root by a few ulps and
    // reported GCI ≈ 1,310,719.9988 (strictly below the truth). With outward-rounded interval
    // arithmetic in log-space, `lo` is a verified lower bound on true `p` and the computed GCI
    // is a strict upper bound on the true GCI.
    let eps = 2.0_f64.powi(-20);
    let (e, how) = super::grid_error_at(2.0 + eps, 1.0 + eps, Some(0.0), 2.0, Some(2.0), 0.0);
    assert_eq!(how, "three grids converging", "{e}");
    assert!(e >= 1_310_720.0, "{e}");
    // The excess is tiny (a few parts in 10^8 from the interval widening):
    assert!(e < 1_310_720.0 * (1.0 + 1e-6), "{e}");
}

#[test]
fn sol_r6_slightly_uneven_finest_ladder_stays_infinite_and_difference_subtracts_outward() {
    // R4.2: base [2, 4, 8], finest [1, 2 + 2^-30, 4 + 2^-29], readings [2, 1, 2^-32] must not
    // enter the 3·max fallback via a loose 1e-9 ratio tolerance.
    let eps = 2.0_f64.powi(-30);
    let mut g = resolved_at([2.0, 1.0, 2.0_f64.powi(-32)], None, None, 0.0, [2.0, 4.0, 8.0]);
    g.iter_mut().zip([1.0, 2.0 + eps, 4.0 + 2.0 * eps]).for_each(|(m, f)| m.finest = Some(f));
    g.iter_mut().for_each(|m| m.unbounded = None);
    let (e, how) = super::grids_error(&g.iter().collect::<Vec<_>>(), 2.0).unwrap();
    assert_eq!(e, f64::INFINITY, "{how}");

    // R4.4: uniform 2x ratios, zero noise, u = 2^-52, readings [u/2, 1 + 3u, 4].
    // Exact |d1| = 1 + 2.5u -> exact floored GCI = 1.25 + 3.125u (rounds up to 1.25 + 4u).
    let u = 2.0_f64.powi(-52);
    let (e, how) = super::grid_error_at(0.5 * u, 1.0 + 3.0 * u, Some(4.0), 2.0, Some(2.0), 0.0);
    assert_eq!(how, "three grids converging", "{e}");
    assert!(e >= 1.25 + 4.0 * u, "e={e} ({:?})", e.to_bits());
}

#[test]
fn claim_numbers_keep_four_significant_figures() {
    let said: Vec<String> = [1.0549064e-5, 1.7266e-4, 3.7413581, 4211.3, 123456.7, -0.25, 0.0, f64::INFINITY].map(sig).to_vec();
    assert_eq!(said, ["1.055e-5", "1.727e-4", "3.741", "4211", "123500", "-0.25", "0", "unbounded"]);
}

/// "At least" never says more than was found, nor "at most" less, and a number of four digits or fewer is itself.
#[test]
fn a_bound_is_rounded_away_from_what_it_bounds() {
    let said = |x: f64| [sig_down(x), sig(x), sig_up(x)];
    assert_eq!(said(0.125899998), ["0.1258", "0.1259", "0.1259"]);
    assert_eq!(said(0.99999999522), ["0.9999", "1", "1"]);
    assert_eq!(said(-0.12344), ["-0.1235", "-0.1234", "-0.1234"]);
    assert_eq!(said(123456.0), ["123400", "123500", "123500"]);
    assert_eq!(said(4.375f64.next_down()), ["4.375"; 3]);
    for x in [0.1, 0.3, 2.0, 0.0125, 1e-5, 4.35, 1234.0] {
        assert_eq!(said(x), [sig(x), sig(x), sig(x)]);
    }
    for k in 1..2000 {
        let x = (0.7310585786300049 * k as f64 % 20.0 - 10.0).exp2();
        let [low, _, high] = said(x).map(|s| s.parse::<f64>().unwrap());
        assert!(low <= x * (1.0 + 1e-12) && x <= high * (1.0 + 1e-12) && high - low <= 1.001e-3 * x, "{x}: {low} to {high}");
    }
}
