//! A number's grid part read from three cell sizes' means: the rule and its rates.

use super::*;

/// Three cell sizes converging past the lattice's second order take
/// `1.25 |x - x2|` (`PAST_ORDER`), covering mixed `h + s h^3` errors that
/// a `1/3` floor would undercut.
#[test]
fn three_grids_past_the_lattices_order_take_a_quarter_over_their_last_change() {
    let b = three(&[611.6, 611.8, 612.0, 611.8], 639.2, 752.8);
    let r = &b["rows"][0];
    assert_eq!(r["grid"]["half_width"], measured(1.25 * 27.4), "{b}");
    assert_eq!(r["grid"]["how"], PAST_ORDER, "{b}");
    let (lo, hi) = row(&b);
    let half = (hi - lo) / 2.0 / 611.8;
    assert!((0.056..0.061).contains(&half) && b.get("incomplete").is_none(), "+-{:.2}%: {b}", 100.0 * half);
    let b = three(&[1.896e-5, 1.896e-5], 3.226e-5, 1.760e-4);
    assert_eq!(b["rows"][0]["grid"]["half_width"], measured(1.25 * (3.226e-5 - 1.896e-5)), "{b}");
    assert_eq!(b["rows"][0]["grid"]["how"], PAST_ORDER, "{b}");
    assert!(b.get("incomplete").is_none(), "{b}");
    // Mixed h + s h^3 (observed order > 2, true error > 1.25 |d1| / 3): covered by 1.25 |d1|
    for (x, x2, x4, err) in [(101.08, 102.64, 109.12, 1.08), (101.10, 102.80, 110.40, 1.10), (101.15, 103.20, 113.60, 1.15)] {
        let (e, _) = lattice_error(x, x2, x4, [0.0; 3]);
        assert!(e >= err, "({x}, {x2}, {x4}): band {e} < true error {err}");
    }
}

/// What two means resolve where each size's placements' half-width is
/// `p` and `p2`, four placements each (`known_to`).
pub(super) fn resolve(p: f64, p2: f64) -> f64 {
    known_to(p, PLACEMENTS).hypot(known_to(p2, PLACEMENTS))
}

/// What each size's mean is known to, from placements' half-widths `p`.
fn known3(p: [f64; 3]) -> [f64; 3] {
    p.map(|v| known_to(v, PLACEMENTS))
}

/// Flat means no placements tell apart give a finite `ALIKE` band
/// whatever order noise puts them in (including the tee's fed inlet and
/// the pipe's largest speed); means with a resolved turning step (`100,
/// 101, 140`) are covered by the turning envelope rather than underestimated.
#[test]
fn two_finest_means_alike_within_what_they_resolve_read_no_trend() {
    let k = known3([5.0, 5.0, 5.0]);
    let f = resolve(5.0, 5.0);
    assert!((f - 10f64.sqrt()).abs() < 1e-12, "{f}");
    for x in [[100.02, 100.01, 100.005], [100.0, 100.0, 100.0], [101.0, 100.0, 100.0], [100.0, 103.0, 100.0], [100.0, 99.0, 103.0], [2000.000084, 2000.000136, 2000.000158]] {
        let (e, how) = lattice_error(x[0], x[1], x[2], k);
        assert!(how.contains("the two finest alike") && e.is_finite() && e >= 1.25 * f, "{x:?}: {e} {how}");
    }
    // two coarser alike (100, 100) while finest leaves them by > 1.3 k1: rejected
    assert_eq!(lattice_error(103.0, 100.0, 100.0, k), (f64::INFINITY, ALIKE_MAY_MOVE_APART));
    // turning/large coarsest step with unresolved first step: covered by capped turning envelope
    let (e_turn, _) = lattice_error(100.0, 101.0, 140.0, k);
    assert!(e_turn.is_finite() && e_turn > 15.0 && e_turn < 25.0, "turning must be covered without blowup: {e_turn}");
    // blown-up 4h with unresolved d1 stays bounded (not 0.58 * 1600 = 928)
    let (e_blow, _) = lattice_error(100.0, 100.5, 1700.0, [1.0, 1.0, 5.0]);
    assert!(e_blow.is_finite() && e_blow < 12.0, "blown-up 4h must not pollute unresolved d1: {e_blow}");
    // flat row with noisy k3 stays at 1.25 * f12 regardless of k3
    let f_flat = 0.01f64.hypot(0.01);
    for k3 in [0.01, 0.03, 0.1, 0.3, 10.0] {
        let (e_flat, how) = lattice_error(1.0, 1.0003, 1.0001, [0.01, 0.01, k3]);
        assert!(how == ALIKE && (e_flat - 1.25 * f_flat).abs() < 1e-12, "k3={k3}: {e_flat} {how}");
    }
    // non-finite uncertainty gives an infinite band, never exact
    assert!(lattice_error(1.0, 1.0, 1.0, [f64::INFINITY; 3]).0.is_infinite());
    assert!(lattice_error(1.0, 1.0, 1.0, [0.0, f64::NAN, 0.0]).0.is_infinite());
    // subnormal tolerance underflow with distinct x falls back to kernel, not 0
    assert!(lattice_error(0.0, 1e-317, 3e-317, [0.0; 3]).0 > 0.0);
    // the tee's inlet as measured: placements' half-widths 1.115e-4,
    // 3.497e-4 and 1.203e-4 on 0.25, 0.5 and 1 mm
    let kt = known3([1.115e-4, 3.497e-4, 1.203e-4]);
    let (e, how) = lattice_error(2000.000084, 2000.000136, 2000.000158, kt);
    assert!(how.contains("the two finest alike") && e.is_finite() && e < 1e-2, "{e} {how}");
    // (nothing known of the means but the solves' tolerance: alike to it,
    // the third far off: turning envelope covers it)
    let (e, _) = lattice_error(2000.0, 2000.00001, 2000.3, [0.0; 3]);
    assert!(e.is_finite() && e >= 1.25 * (1e-8 * 2000.3), "{e}");
    // the pipe's largest speed, 318.9, 323.8 and 333.9 mm/s, its
    // placements' half-widths 3.37, 13.6 and 75.2: finite and covers 318.3..325, < 400
    let kv = known3([3.374, 13.63, 75.19]);
    let (e, how) = lattice_error(318.92, 323.84, 333.88, kv);
    assert!(how == ALIKE && e.is_finite() && 318.92 + 3.374 + e > 325.0 && 318.92 + 3.374 + e < 400.0, "{e} {how}");
}

/// Diverging means (312, 304, 300) are rejected (or widened past 330)
/// even when 2h and 4h scatter widely; no poorly known coarse mean earns
/// a tight false-positive band.
#[test]
fn a_coarsest_mean_further_off_than_the_first_step_resolves_is_read() {
    let (x, x4) = (312.0, 300.0);
    for p in [[5.0, 20.0, 5.0], [5.0, 25.0, 5.0], [5.0, 20.0, 20.0], [5.0, 20.0, 30.0]] {
        let (e, how) = lattice_error(x, 304.0, x4, known3(p));
        assert!(e.is_infinite() || x + p[0] + e >= 330.0, "{p:?}: {e} ({how}) would falsely hold < 330");
    }
    // through a band: 2h's placements scattered four times as far -> rejected
    let at = |m: f64, s: f64| [m - 1.5 * s, m + 1.5 * s, m - 0.8 * s, m + 0.8 * s];
    let b = sizes(&at(312.0, 1.0), &at(304.0, 4.0), &at(300.0, 1.0));
    let r = &b["rows"][0];
    assert!(r["grid"]["how"] == ALIKE_MAY_MOVE_APART && r["low"].is_null() && r["high"].is_null(), "{b}");
}

/// `three` is continuous everywhere in `(x, x2, x3)`: no step
/// discontinuity across `|d1| = f12`, `d1 = 0`, `d2 = 0`, `|d2| = |d1|`,
/// or `|d1| = 3 |d2|`, on both `r = 2` and `r = sqrt(2)`.
#[test]
fn a_grid_part_does_not_step_as_the_first_difference_crosses_f_on_either_side() {
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut unit = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    for past in [true, false] {
        let mut max_j7 = 0.0f64;
        let mut max_j9 = 0.0f64;
        for _ in 0..2000 {
            let k1 = 10f64.powf(-1.0 + 2.0 * unit());
            let k2 = k1 * (0.5 + 7.5 * unit());
            let k3 = k2 * (0.5 + 7.5 * unit());
            let f12 = k1.hypot(k2);
            let d2 = (unit() - 0.5) * 20.0 * k3;
            for d1_base in [0.0, f12, -f12, d2, -3.0 * d2] {
                for (eps, max_j) in [(1e-7, &mut max_j7), (1e-9, &mut max_j9)] {
                    let lo = super::super::three(100.0, 100.0 + d1_base - eps * f12, 100.0 + d1_base - eps * f12 + d2, [k1, k2, k3], past).0;
                    let hi = super::super::three(100.0, 100.0 + d1_base + eps * f12, 100.0 + d1_base + eps * f12 + d2, [k1, k2, k3], past).0;
                    if lo.is_finite() && hi.is_finite() && lo < 1e4 * f12 && hi < 1e4 * f12 {
                        *max_j = (*max_j).max((hi - lo).abs() / lo.max(hi).max(1e-12));
                    } else if lo.is_finite() != hi.is_finite() {
                        let fin = if lo.is_finite() { lo } else { hi };
                        assert!(fin >= 1e4 * f12, "step to infinity at d1={d1_base}, d2={d2}: {lo} vs {hi}");
                    }
                }
            }
            let d1 = (unit() - 0.5) * 10.0 * f12;
            for (eps, max_j) in [(1e-7, &mut max_j7), (1e-9, &mut max_j9)] {
                let lo = super::super::three(100.0, 100.0 + d1, 100.0 + d1 - eps * f12, [k1, k2, k3], past).0;
                let hi = super::super::three(100.0, 100.0 + d1, 100.0 + d1 + eps * f12, [k1, k2, k3], past).0;
                if lo.is_finite() && hi.is_finite() && lo < 1e4 * f12 && hi < 1e4 * f12 {
                    *max_j = (*max_j).max((hi - lo).abs() / lo.max(hi).max(1e-12));
                } else if lo.is_finite() != hi.is_finite() {
                    let fin = if lo.is_finite() { lo } else { hi };
                    assert!(fin >= 1e4 * f12, "step to infinity at d2=0, d1={d1}: {lo} vs {hi}");
                }
            }
        }
        assert!(max_j9 < 1e-4 && max_j9 < 0.05 * max_j7 + 1e-10, "past={past}: j7={max_j7:e} j9={max_j9:e}");
    }
}

/// `lattice_error` scales linearly without under- or overflow from 1e-170
/// to 1e155.
#[test]
fn a_coarsest_off_index_holds_at_any_scale() {
    let (e_ref, how_ref) = lattice_error(0.0, -0.5, -2.5, [1.0, 1.0, 0.1]);
    assert!(e_ref.is_finite() && e_ref > 0.0, "{e_ref} {how_ref}");
    for f in [1e-170, 1.0, 1e155] {
        let (e, how) = lattice_error(0.0, -0.5 * f, -2.5 * f, [f, f, 0.1 * f]);
        assert!(how == how_ref && (e / (e_ref * f) - 1.0).abs() < 1e-12, "{f}: {e} {how}");
    }
    assert_eq!(lattice_error(0.0, 0.0, 0.0, [0.0; 3]), (0.0, ALIKE));
}

/// A band covers both a non-monotone turning
/// mean (`L + 3b h - b h^2`, true error 2b = 2p) and sub-first-order
/// convergence (`L + c h^0.3` with 4x/16x coarse scatter).
#[test]
fn a_band_covers_a_mean_that_turns_or_converges_under_first_order() {
    let at = |m: f64, s: f64| [m - s, m + s, m - 0.5 * s, m + 0.5 * s];
    let p = sizes(&at(0.0, 1.0), &at(0.0, 1.0), &at(0.0, 1.0))["rows"][0]["placement"]["half_width"].as_f64().unwrap();
    let (l, b) = (100.0, p);
    let turning = sizes(&at(l + 2.0 * b, 1.0), &at(l + 2.0 * b, 1.0), &at(l - 4.0 * b, 1.0));
    let f = resolve(p, 4.0 * p);
    let c = 0.9 * f / (2f64.powf(0.3) - 1.0);
    let slow = sizes(&at(l + c, 1.0), &at(l + c * 2f64.powf(0.3), 4.0), &at(l + c * 4f64.powf(0.3), 16.0));
    for b in [turning, slow] {
        let (lo, hi) = row(&b);
        assert!(lo <= l && l <= hi, "{lo} to {hi} for {l}: {b}");
    }
}

/// Monte Carlo verification of `flow-band-third-mean`: turning means,
/// sub-first-order convergence (`q = 0.3, 0.5, 0.75`), diverging means
/// (`312, 304, 300`, claim `< 330`), and converging flows (`p = 1..2`).
#[test]
fn a_band_controls_miss_and_divergence_rates_in_monte_carlo() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut unit = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut normal = || {
        let u1 = unit().max(1e-300);
        let u2 = unit();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    };
    let scale = T95[PLACEMENTS - 2] * (1.0 + 1.0 / PLACEMENTS as f64).sqrt();
    let trials = 4000usize;
    let mut eval = |mu: [f64; 3], ps_nom: [f64; 3], truth: f64, check_lt: Option<f64>| -> (f64, f64) {
        let (mut bad, mut refused) = (0usize, 0usize);
        for _ in 0..trials {
            let (mut m, mut p, mut k) = ([0.0; 3], [0.0; 3], [0.0; 3]);
            for l in 0..3 {
                let sd = ps_nom[l] / scale;
                let v: [f64; 4] = std::array::from_fn(|_| mu[l] + sd * normal());
                m[l] = v.iter().sum::<f64>() / 4.0;
                let sd_obs = (v.iter().map(|x| (x - m[l]).powi(2)).sum::<f64>() / 3.0).sqrt();
                p[l] = scale * sd_obs;
                k[l] = known_to(p[l], 4);
            }
            let (g, _) = lattice_error(m[0], m[1], m[2], k);
            if !g.is_finite() {
                refused += 1;
            } else if let Some(bound) = check_lt {
                if m[0] + p[0] + g < bound {
                    bad += 1;
                }
            } else if (m[0] - truth).abs() > p[0] + g {
                bad += 1;
            }
        }
        (bad as f64 / trials as f64, refused as f64 / trials as f64)
    };
    // 1. Turning mean L + 3b h - b h^2: was 38% / 24% / 9% (initially 72%) -> now <= 4%
    for grow in [1.0, 2.0, 4.0] {
        let (miss, _) = eval([102.0, 102.0, 96.0], [1.0, grow, grow * grow], 100.0, None);
        assert!(miss < 0.04, "turning grow={grow}: miss {:.1}%", 100.0 * miss);
    }
    // 2. Sub-first-order L + c h^q: was 28-85% at q=0.3 -> now <= 13% across all cases
    for q in [0.3, 0.5, 0.75] {
        for d1 in [0.6, 1.0, 1.5, 2.5] {
            let c = d1 / (2.0f64.powf(q) - 1.0);
            let (miss, _) = eval([100.0 + c, 100.0 + c * 2.0f64.powf(q), 100.0 + c * 4.0f64.powf(q)], [1.0, 4.0, 16.0], 100.0, None);
            assert!(miss < 0.13, "sub-1st q={q} d1={d1}: miss {:.1}%", 100.0 * miss);
        }
    }
    // 3. Diverging (312, 304, 300), claim < 330: was up to 19.6% -> now <= 3%
    for p2 in [15.0, 20.0, 30.0] {
        for p3 in [5.0, 20.0, 30.0] {
            let (hold, _) = eval([312.0, 304.0, 300.0], [5.0, p2, p3], 312.0, Some(330.0));
            assert!(hold < 0.03, "diverging p=[5,{p2},{p3}]: false hold {:.2}%", 100.0 * hold);
        }
    }
    // 4. Standard converging p in [1, 1.5, 2]: miss <= 4%
    for p_ord in [1.0, 1.5, 2.0] {
        for grow in [1.0, 2.0, 4.0] {
            for d1 in [0.0, 2.0, 5.0] {
                let c = d1 / (2.0f64.powf(p_ord) - 1.0);
                let (miss, _) = eval([300.0 + c, 300.0 + c * 2.0f64.powf(p_ord), 300.0 + c * 4.0f64.powf(p_ord)], [1.0, grow, grow * grow], 300.0, None);
                assert!(miss < 0.04, "converging p={p_ord} grow={grow} d1={d1}: miss {:.2}%", 100.0 * miss);
            }
        }
    }
}

/// Means moving apart or swinging wider give no grid part under any
/// spread; infinities follow the kernel's rule.
#[test]
fn means_moving_apart_or_swinging_wider_give_no_grid_part_under_any_spread() {
    let k = known3([5.0, 5.0, 5.0]);
    for (x, how) in
        [([312.0, 304.0, 300.0], "three grids moving apart"), ([103.0, 99.0, 100.0], "three grids swinging wider"), ([104.0, 100.0, 100.0001], "three grids swinging wider")]
    {
        assert_eq!(lattice_error(x[0], x[1], x[2], k), (f64::INFINITY, how), "{x:?}");
        assert!(ink_lang::claims::grid_error(x[0], x[1], Some(x[2]), 5.0).0.is_finite(), "{x:?}: finite against the half-width");
    }
    // through a band, each size's four placements 5 in half-width
    let at = |m: f64| [m - 1.5, m + 1.5, m - 0.8, m + 0.8];
    for x in [[312.0, 304.0, 300.0], [103.0, 99.0, 100.0]] {
        let b = sizes(&at(x[0]), &at(x[1]), &at(x[2]));
        let r = &b["rows"][0];
        let p = r["placement"]["half_width"].as_f64().unwrap();
        assert!((4.5..5.5).contains(&p) && r["grid"]["half_width"].is_null() && r["low"].is_null() && r["high"].is_null(), "{b}");
    }
    for x in [[f64::INFINITY, 1.05, 1.45], [1.0, f64::INFINITY, 1.45], [1.0, 1.05, f64::NEG_INFINITY]] {
        assert_eq!(lattice_error(x[0], x[1], x[2], k), (f64::INFINITY, "a grid's value infinite where another's is not"), "{x:?}");
    }
    assert_eq!(lattice_error(f64::INFINITY, f64::INFINITY, f64::INFINITY, k), (0.0, "three grids alike"));
}

/// The grid part does not step as the first difference crosses what the
/// two finest means resolve, where the three converge at first order or
/// faster (block over riding bar, pipe pressure drop).
#[test]
fn a_grid_part_does_not_step_where_the_first_difference_crosses_what_its_means_resolve() {
    for (x, k3) in [([2.2727f64, 2.3707, 2.6493], 0.2325), ([611.8, 639.2, 752.8], 81.8)] {
        let d1 = (x[0] - x[1]).abs();
        let ks = |f: f64| [f / 2f64.sqrt(), f / 2f64.sqrt(), k3];
        let (under, over) = (lattice_error(x[0], x[1], x[2], ks(0.999 * d1)), lattice_error(x[0], x[1], x[2], ks(1.001 * d1)));
        assert!(under.0.is_finite() && over.0.is_finite() && (over.0 / under.0 - 1.0).abs() < 5e-3, "{x:?}: {under:?} {over:?}");
    }
}

/// A claim's grids are read by the rule `ink flow`'s band takes
/// (`lattice_error`, through the package's `metric_grid_error`): what
/// each grid's mean is known to is its `resolves` (forms.rs, `Row::known`,
/// of the placements that gave it). A band of each size's placements and
/// a claim's three grids of the same placements read one grid error,
/// over means that converge at every order, oscillate, move apart and
/// swing wider, with placements that scatter by less and by more than
/// the means differ, and some that gave nothing; and every reading is
/// met.
#[test]
fn a_claims_grids_are_read_by_the_rule_ink_flows_band_takes() {
    use ink_lang::{Measured, Package};
    let grid = |x: f64, res: f64, known: f64| Measured { value: Ok(x), res: Some(res), resolves: known, ..Measured::none(String::new()) };
    let read = |x: [f64; 3], p: [f64; 3]| crate::Flow.metric_grid_error("drag", [0, 1, 2].map(|l| grid(x[l], [1.0, 2.0, 4.0][l], known_to(p[l], PLACEMENTS))).each_ref());
    assert!(read([1.0, 1.05, 1.45], [0.3, 0.3, 9.0]).is_some_and(|(e, how)| e.is_finite() && how == ALIKE));
    assert!(read([1.0, 1.05, 1.45], [0.01, 0.02, 0.05]).is_some_and(|(e, how)| (e - 1.25 * 0.05).abs() < 1e-12 && how == PAST_ORDER));
    assert_eq!(read([312.0, 304.0, 300.0], [5.0, 5.0, 5.0]), Some((f64::INFINITY, "three grids moving apart")));
    assert_eq!(read([312.0, 304.0, 300.0], [5.0, 20.0, 5.0]), Some((f64::INFINITY, ALIKE_MAY_MOVE_APART)));
    assert_eq!(read([103.0, 99.0, 100.0], [5.0, 5.0, 5.0]), Some((f64::INFINITY, "three grids swinging wider")));
    assert_eq!(read([f64::INFINITY, 1.05, 1.45], [0.3, 0.3, 0.3]), Some((f64::INFINITY, "a grid's value infinite where another's is not")));
    // (a grid with no value: none, and the kernel says why)
    let gone = Measured { value: Err("not steady".into()), ..grid(1.0, 1.0, 0.1) };
    assert_eq!(crate::Flow.metric_grid_error("drag", [&gone, &grid(1.05, 2.0, 0.1), &grid(1.45, 4.0, 0.1)]), None);

    // A band's row and a claim's grids, of the same placements.
    let paths = vec!["results.drag_n".to_string()];
    let members = |v: &[f64], gave: usize| -> Members {
        v.iter().enumerate().map(|(k, x)| if k < gave { Ok(Member { numbers: vec![(paths[0].clone(), *x)], metrics: Vec::new() }) } else { Err("not steady".into()) }).collect()
    };
    let none = [None, None, None, None];
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut unit = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut met = std::collections::BTreeMap::new();
    for k in 0..8000 {
        // means from a first difference of 0.001 to 30 of the finest's
        // scatter, a second from 3 times it the other way to 30 times
        // it, about any offset; each size's four placements scattered,
        // the coarser by up to 8 times the finest's, one of five sizes
        // with a placement that gave nothing
        let (scatter, offset) = (10f64.powf(-3.0 + 4.0 * unit()), [0.0, 1.0, -250.0, 1e4][k % 4]);
        let d1 = scatter * 10f64.powf(-3.0 + 4.5 * unit()) * if unit() < 0.5 { -1.0 } else { 1.0 };
        let ratio = [(-3.0, 0.0), (0.0, 1.0), (1.0, 4.0), (4.0, 30.0)][(k / 4) % 4];
        let d2 = d1 * (ratio.0 + (ratio.1 - ratio.0) * unit());
        let mu = [offset, offset - d1, offset - d1 - d2];
        let grow = 1.0 + 7.0 * unit();
        let placed: Vec<Vec<f64>> = (0..3).map(|l| (0..PLACEMENTS).map(|_| mu[l] + scatter * grow.powi(l as i32) * (unit() - 0.5)).collect()).collect();
        let gave: [usize; 3] = std::array::from_fn(|_| if unit() < 0.2 { PLACEMENTS - 1 } else { PLACEMENTS });
        let whole =
            super::super::band(&paths, &[], &[members(&placed[0], gave[0]), members(&placed[1], gave[1]), members(&placed[2], gave[2]), Vec::new()], 1.0, 1.0, true, &none, None);
        let stated = whole.rows[0].1.grid.map(|g| (g.0, g.1)).unwrap();
        // (each of a claim's grids: the flow run at its placements on that size alone)
        let grids: Vec<Measured> = (0..3)
            .map(|l| {
                let own = super::super::band(&paths, &[], &[members(&placed[l], gave[l]), Vec::new(), Vec::new(), Vec::new()], 1.0, 1.0, false, &none, None);
                let row = &own.rows[0].1;
                grid(row.mean.unwrap(), [1.0, 2.0, 4.0][l], row.known().unwrap())
            })
            .collect();
        let claimed = crate::Flow.metric_grid_error("drag", [&grids[0], &grids[1], &grids[2]]).unwrap();
        assert!(stated.1 == claimed.1 && (stated.0 == claimed.0 || stated.0.to_bits() == claimed.0.to_bits()), "{placed:?}: {stated:?} by `ink flow`, {claimed:?} by a claim");
        *met.entry(stated.1).or_insert(0) += 1;
    }
    eprintln!("{met:?}");
    for how in [
        ALIKE,
        ALIKE_COARSEST_OFF,
        ALIKE_MAY_MOVE_APART,
        ALIKE_OSCILLATING,
        PAST_ORDER,
        "three grids converging",
        "three grids oscillating",
        "three grids moving apart",
        "three grids swinging wider",
    ] {
        assert!(met.get(how).is_some_and(|n| *n >= 10), "{how}: {met:?}");
    }
}
