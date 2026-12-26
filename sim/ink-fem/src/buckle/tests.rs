use super::*;
use crate::eigen::uniform;

fn springs(n: usize, soft: usize, x: f64) -> impl Fn(&[f64]) -> Vec<f64> {
    let k = move |i: usize| 1.0 + 99.0 * (i as f64 / n as f64);
    let g = move |i: usize| if i == soft { -2.0 * k(i) } else { -1e-3 * k(i) };
    move |v: &[f64]| v.iter().enumerate().map(|(i, v)| (k(i) + x * g(i)) * v).collect()
}

fn cycle(n: usize) -> impl Fn(&[f64]) -> Vec<f64> {
    move |r: &[f64]| r.iter().enumerate().map(|(i, r)| r / ((1.0 + 99.0 * (i as f64 / n as f64)) * (1.0 + 0.3 * ((i % 7) as f64 - 3.0) / 3.0))).collect()
}

#[test]
fn a_single_buckling_direction_among_many_is_met() {
    let n = 40_000;
    let stable = |x: f64| stable_at(n, &springs(n, 31_337, x), &cycle(n), &|_| ());
    assert_eq!(stable(1.0), Some(Err(())), "the loads buckle one direction");
    assert_eq!(stable(0.6), Some(Err(())), "and at 0.6 of them: its factor is 0.5");
    assert_eq!(stable(0.45), Some(Ok(())), "and not at 0.45");
    assert_eq!(stable_at(16, &springs(16, 16, 0.0), &|r| r.iter().map(|v| -v).collect(), &|_| ()), None);
}

#[test]
fn a_lifted_check_takes_fewer_steps_to_the_same_answer() {
    let (n, soft) = (40_000, 31_337);
    let unit = |i: usize| {
        let mut v = vec![0.0; n];
        v[i] = 1.0 / (1.0 + 99.0 * (i as f64 / n as f64)).sqrt();
        v
    };
    let cycle = cycle(n);
    let t: &dyn Fn(&[f64]) -> Vec<f64> = &cycle;
    let run = |x: f64, pairs: Option<&[(f64, Vec<f64>)]>| {
        let (a, steps) = (springs(n, soft, x), std::cell::Cell::new(0));
        let counted = |v: &[f64]| {
            steps.set(steps.get() + 1);
            a(v)
        };
        let answer = match pairs.map(|p| lifted(&a, t, p, x)) {
            Some(Ok(lift)) => stable_at(n, &counted, &lift, &|_| ()),
            Some(Err(())) => Some(Err(())),
            None => stable_at(n, &counted, t, &|_| ()),
        };
        (answer, steps.get())
    };
    let exact = [(-2.0, unit(soft))];
    for x in [0.45, 0.499] {
        let ((plain, before), (lift, after)) = (run(x, None), run(x, Some(&exact)));
        assert!(plain == Some(Ok(())) && lift == plain && after < before, "{x}: {plain:?} in {before} steps, {lift:?} in {after}");
    }
    for wrong in [[(-1.0, unit(soft))], [(-2.0, unit(7))], [(-1.0, unit(7))]] {
        assert_eq!(run(0.6, Some(&wrong)).0, Some(Err(())), "{}", wrong[0].0);
        assert_eq!(run(0.45, Some(&wrong)).0, Some(Ok(())), "{}", wrong[0].0);
    }
    assert_eq!(run(0.6, Some(&exact)), (Some(Err(())), 0));
}

fn dense(n: usize, values: &[f64], seed: u64) -> (impl Fn(&[f64]) -> Vec<f64>, Vec<Vec<f64>>) {
    let mut q: Vec<Vec<f64>> = Vec::new();
    for i in 0..n {
        let mut v = uniform(seed.wrapping_add(i as u64), n);
        for u in &q {
            let c = dot(u, &v);
            v.iter_mut().zip(u).for_each(|(v, u)| *v -= c * u);
        }
        let l = dot(&v, &v).sqrt();
        v.iter_mut().for_each(|v| *v /= l);
        q.push(v);
    }
    let (values, directions) = (values.to_vec(), q.clone());
    let a = move |v: &[f64]| {
        let mut y = vec![0.0; v.len()];
        for (u, l) in directions.iter().zip(&values) {
            let c = l * dot(u, v);
            y.iter_mut().zip(u).for_each(|(y, u)| *y += c * u);
        }
        y
    };
    (a, q)
}

#[test]
fn a_check_lifted_by_any_modes_gives_the_plain_answer() {
    let mut cases = 0;
    for (trial, n) in (0..60).flat_map(|t| [4usize, 6, 12].map(move |n| (t, n))) {
        let seed = 0xD1B5_4A32_D192_ED03u64.wrapping_mul(trial as u64 + 1).wrapping_add(n as u64);
        let draw = uniform(seed ^ 0xFF, 2 * n + 2);
        let mut values: Vec<f64> = (0..n).map(|i| 0.01 * 1000f64.powf(draw[i] + 0.5)).collect();
        let t_diag: Vec<f64> = (0..n).map(|i| 0.3 * 10f64.powf(draw[n + i] + 0.5)).collect();
        let t = move |r: &[f64]| r.iter().zip(&t_diag).map(|(r, d)| r * d).collect::<Vec<f64>>();
        for buckles in [false, true] {
            if buckles {
                values[(trial * 7) % n] = -(1e-3 * 1000f64.powf(draw[2 * n] + 0.5));
            }
            let (a, q) = dense(n, &values, seed);
            let lowest = (0..n).min_by(|&i, &j| values[i].total_cmp(&values[j])).unwrap();
            let next = (0..n).filter(|&i| i != lowest).min_by(|&i, &j| values[i].total_cmp(&values[j])).unwrap();
            let mode = |i: usize| (values[i] - 1.0, q[i].clone());
            let across = {
                let v = uniform(seed ^ 0xA5, n);
                let l = dot(&v, &v).sqrt();
                v.iter().map(|v| v / l).collect::<Vec<f64>>()
            };
            let broken = |at: usize, value: f64| {
                let mut v = across.clone();
                v[at % n] = value;
                v
            };
            let lifts: Vec<Vec<(f64, Vec<f64>)>> = vec![
                vec![],
                vec![mode(lowest)],
                vec![mode(lowest), mode(next)],
                vec![(-0.9, across.clone())],
                vec![(-0.99, across.clone()), (-0.99, across.clone())],
                vec![(-1.0 + 1e-14, across.clone())],
                vec![(-1.0, across.clone())],
                vec![(-1.0 + 1e-14, q[lowest].clone())],
                vec![(f64::NAN, across.clone()), (f64::INFINITY, across.clone()), (f64::NEG_INFINITY, across.clone())],
                vec![(-0.9, broken(trial, f64::NAN)), (-0.9, broken(trial + 1, f64::INFINITY)), (-0.9, vec![0.0; n])],
            ];
            for pairs in &lifts {
                let answer = match lifted(&a, &t, pairs, 1.0) {
                    Ok(lift) => stable_at(n, &a, &lift, &|_| ()),
                    Err(()) => Some(Err(())),
                };
                let nus: Vec<f64> = pairs.iter().map(|p| p.0).collect();
                assert_eq!(answer, Some(if buckles { Err(()) } else { Ok(()) }), "n {n}, trial {trial}, values {values:?}, lifted at {nus:?}");
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 3600);
}

#[test]
fn a_mode_is_lifted_only_where_it_is_finite_and_softened() {
    let a = |v: &[f64]| vec![v[0], -v[1], 2.0 * v[2]];
    let t = |r: &[f64]| r.to_vec();
    let r = [0.3, -0.2, 0.7];
    let applied = |pairs: &[(f64, Vec<f64>)]| lifted(&a, &t, pairs, 1.0).map(|lift| lift(&r));
    assert_eq!(applied(&[(-0.5, vec![0.0, 1.0, 0.0])]), Err(()), "the operator buckles along it");
    for broken in [
        (f64::NAN, vec![1.0, 0.0, 0.0]),
        (f64::INFINITY, vec![1.0, 0.0, 0.0]),
        (-0.5, vec![f64::NAN, 0.0, 0.0]),
        (-0.5, vec![f64::INFINITY, 0.0, 0.0]),
        (-0.5, vec![0.0; 3]),
        (0.5, vec![1.0, 0.0, 0.0]),
    ] {
        assert_eq!(applied(std::slice::from_ref(&broken)), Ok(r.to_vec()), "{broken:?}");
    }
    assert_eq!(applied(&[(-0.5, vec![1.0, 0.0, 0.0])]), Ok(vec![0.6, -0.2, 0.7]));
    assert_eq!(applied(&[(-0.5, vec![1.0, 0.0, 0.0]), (-0.5, vec![1.0, 0.0, 0.0])]), Ok(vec![0.3 + 0.3 + 0.3, -0.2, 0.7]));
    for nu in [-1.0 + 1e-15, -1.0] {
        assert_eq!(applied(&[(nu, vec![0.0, 0.0, 1.0])]), Ok(vec![0.3, -0.2, 0.7 + LIFT_MOST * 0.7]), "{nu}");
    }
}

#[test]
fn an_operator_built_from_the_probe_passes_either_check() {
    let b = probe(4);
    let length = dot(&b, &b).sqrt();
    let e1: Vec<f64> = b.iter().map(|b| b / length).collect();
    let e2 = {
        let w = [1.0, -1.0, 1.0, -1.0];
        let c = dot(&w, &e1);
        let v: Vec<f64> = w.iter().zip(&e1).map(|(w, e)| w - c * e).collect();
        let l = dot(&v, &v).sqrt();
        v.iter().map(|v| v / l).collect::<Vec<f64>>()
    };
    let op = |m: [[f64; 2]; 2]| {
        let (e1, e2) = (e1.clone(), e2.clone());
        move |v: &[f64]| {
            let c = [dot(&e1, v), dot(&e2, v)];
            let d = [m[0][0] * c[0] + m[0][1] * c[1] - c[0], m[1][0] * c[0] + m[1][1] * c[1] - c[1]];
            v.iter().zip(&e1).zip(&e2).map(|((v, e1), e2)| v + d[0] * e1 + d[1] * e2).collect::<Vec<f64>>()
        }
    };
    let t = |r: &[f64]| r.to_vec();
    let v: Vec<f64> = e1.iter().zip(&e2).map(|(e1, e2)| 0.8 * e1 + 0.6 * e2).collect();
    let (y1, y2) = (1.0 + 127.0 * 0.64, 127.0 * 0.48);
    let m00 = -0.01;
    let m11 = (1.0 / 128.0 - 0.64 * m00) / (0.36 - 0.96 * y2 / y1);
    let m01 = -m11 * y2 / y1;
    let a = op([[m00, m01], [m01, m11]]);
    assert!(m00 * m11 < m01 * m01, "it buckles");
    assert!((dot(&v, &a(&v)) - 1.0 / 128.0).abs() < 1e-15, "the mode curves positively");
    let pairs = [(-127.0 / 128.0, v)];
    let lift = lifted(&a, &t, &pairs, 1.0).expect("not a buckle along the mode");
    assert_eq!(stable_at(4, &a, &lift, &|_| ()), Some(Ok(())), "built from b, it passes lifted");
    assert_eq!(stable_at(4, &a, &t, &|_| ()), Some(Err(())), "and not plain");
    assert_eq!(stable_at(4, &op([[1.0, 0.0], [0.0, -1.0]]), &t, &|_| ()), Some(Ok(())), "built from b, it passes plain");
}

#[test]
fn the_direction_the_right_hand_side_holds_least_of_is_met() {
    let n = 40_000;
    let b = probe(n);
    let least = (0..n).min_by(|&i, &j| b[i].abs().total_cmp(&b[j].abs())).unwrap();
    let (part, length) = (b[least].abs(), dot(&b, &b).sqrt());
    assert!(part < 1e-5 * length / 20.0 && part > 10.0 * STABLE_SHARE * PROBE_DEVIATION, "{part:e} of {length}");
    let stable = |x: f64| stable_at(n, &springs(n, least, x), &cycle(n), &|_| ());
    assert_eq!(stable(1.0), Some(Err(())), "the loads buckle it");
    assert_eq!(stable(0.6), Some(Err(())), "and at 0.6 of them: its factor is 0.5");
    assert_eq!(stable(0.51), Some(Err(())), "and at 0.51, where its part grows slowest");
    assert_eq!(stable(0.45), Some(Ok(())), "and not at 0.45");
    for n in [100usize, 10_000, 1_000_000] {
        let b = probe(n);
        let spread = b.iter().sum::<f64>() / (n as f64).sqrt();
        let each = (dot(&b, &b) / n as f64).sqrt();
        assert!((each / PROBE_DEVIATION - 1.0).abs() < 0.1 && spread.abs() < 4.0 * PROBE_DEVIATION, "{n}: {each} each, {spread} along all alike");
    }
}

#[test]
fn a_search_that_found_no_buckle_has_its_low_end_checked() {
    let n = 40_000;
    let stable = |x: f64| stable_at(n, &springs(n, 31_337, x), &cycle(n), &|_| ());
    assert_eq!(checked_low(f64::INFINITY, stable), (Some(0.390625), 0.78125, 9));
    let none = |x: f64| stable_at(n, &springs(n, n, x), &cycle(n), &|_| ());
    assert_eq!(checked_low(f64::INFINITY, none), (Some(100.0), f64::INFINITY, 1));
    assert_eq!(checked_low(0.45, stable), (Some(0.45), f64::INFINITY, 1));
    assert_eq!(checked_low(f64::INFINITY, |_| Some(Err(()))), (Some(0.0), 100.0 / 512.0, 10));
    assert_eq!(checked_low(f64::INFINITY, |_| None), (None, f64::INFINITY, 1));
    assert_eq!(finish_search(1.0, 0.0, None, None, stable), (0.390625, 0.78125, 9, None));
    assert_eq!(finish_search(1.0, 0.0, None, None, none), (100.0, f64::INFINITY, 1, None));
    // A search ended short of its tolerance: answered where the part is shown stable, and there alone.
    let short = || Some("short".to_string());
    assert_eq!(finish_search(-1e-3, 0.1, None, short(), none), (100.0, 1000.0, 1, None));
    assert_eq!(finish_search(-0.5, 0.1, None, short(), stable).3, short());
    assert_eq!(finish_search(-1e-3, 0.1, None, short(), |_| None).3, short());
    let (_, _, checks, fail) = finish_search(1.0, 0.0, Some("failed".into()), None, |_| panic!("must not run check after failure"));
    assert_eq!(checks, 0);
    assert!(fail.is_some());
}

#[test]
fn a_slow_search_still_halving_its_error_is_not_cut_short() {
    let m = 200;
    let stiff = move |i: usize| if i < m { 1.0 } else { 1.03 };
    let stiffness = move |v: &[f64]| -> Vec<f64> {
        (0..2 * m).map(|i| stiff(i) * (2.0 * v[i] - if !i.is_multiple_of(m) { v[i - 1] } else { 0.0 } - if i % m + 1 < m { v[i + 1] } else { 0.0 })).collect()
    };
    let kg = |v: &[f64]| -> Vec<f64> { v.iter().map(|v| -v).collect() };
    let cycle = move |rs: &[Vec<f64>]| -> Vec<Vec<f64>> { rs.iter().map(|r| r.iter().enumerate().map(|(i, r)| r / (2.0 * stiff(i))).collect()).collect() };
    let (nu, _, iterations, converged) = search(2 * m, &kg, &stiffness, &cycle, None);
    assert!(converged, "not resolved in {iterations} steps");
    // Softer strut: least stiffness eigenvalue 2 - 2 cos(pi / (m + 1)).
    let lowest = -1.0 / (2.0 - 2.0 * (std::f64::consts::PI / (m + 1) as f64).cos());
    assert!((nu[0] / lowest - 1.0).abs() <= BUCKLING_TOL, "{} against {lowest}", nu[0]);
}

#[test]
fn a_residual_not_a_number_is_no_distance() {
    assert_eq!(distance(&[2.0, 0.0], &[2.0, 5.0]), 2.0);
    assert_eq!(distance(&[1.0], &[-1.0]), 0.0);
    assert!(distance(&[1.0, 1.0], &[1.0, f64::NAN]).is_nan());
    assert!(distance(&[1.0], &[f64::NEG_INFINITY]).is_nan());
    assert!(distance(&[1.0], &[f64::INFINITY]).is_nan());

    let n = 6;
    let stiffness = |v: &[f64]| v.to_vec();
    let kg = |v: &[f64]| v.iter().map(|x| -x).collect();
    let calls = std::cell::Cell::new(0usize);
    let nan_on_residual = |rs: &[Vec<f64>]| {
        let c = calls.get();
        calls.set(c + 1);
        if c == 0 { rs.to_vec() } else { rs.iter().map(|r| vec![f64::NAN; r.len()]).collect() }
    };
    let (_, _, it, converged) = search(n, &kg, &stiffness, &nan_on_residual, None);
    assert!(!converged, "NaN residual converged in {it} steps");
    assert_eq!(it, 1);

    let all_nan = |rs: &[Vec<f64>]| rs.iter().map(|r| vec![f64::NAN; r.len()]).collect();
    let (_, _, it, converged) = search(n, &kg, &stiffness, &all_nan, None);
    assert!(!converged, "empty Ritz block converged in {it} steps");
    assert_eq!(it, 1);
}

#[test]
fn a_value_that_is_no_buckles_ends_no_search_early() {
    for steps in [1, BUCKLING_SEARCH - 1] {
        assert!(unresolved(-1.0, 1e-3, steps) <= 1.0, "a buckle's, resolved to a thousandth of itself, at step {steps}");
        assert!(unresolved(-1.0, 0.1, steps) > 1.0, "a buckle's, to a tenth, at step {steps}");
        for (nu, d) in [(1.0, 1e-3), (1.0, 0.0), (0.0, 0.0), (1e-4, 1e-4)] {
            assert!(unresolved(nu, d, steps) > 1.0, "{nu} to {d} at step {steps}");
        }
    }
    for (nu, d, stops) in [(1.0, 1e-3, true), (1e-4, 1e-3, true), (1e-4, 2e-3, false), (-1e-4, 5e-4, true), (-1e-3, 5e-4, false), (-1.0, 1e-3, true)] {
        assert_eq!(unresolved(nu, d, BUCKLING_SEARCH) <= 1.0, stops, "{nu} to {d}");
    }
}

#[test]
fn a_weighted_start_skips_nearly_empty_local_modes() {
    // 40 solid dofs with a true buckling mode at nu = -0.025 (factor 40), plus 40 nearly-empty
    // sliver dofs with tiny stiffness 1e-6 and a cluster of local modes near nu = -0.0033 (factor 300).
    let (solid, slivers) = (40usize, 40usize);
    let n = solid + slivers;
    let k_diag: Vec<f64> = (0..n).map(|i| if i < solid { 1.0 } else { 1e-6 }).collect();
    // Smooth lowest mode on solid block: tridiagonal Laplacian + 0.05 shift, minimum lambda_K ~= 0.056.
    let stiffness = |v: &[f64]| -> Vec<f64> {
        (0..n)
            .map(|i| if i < solid { (2.05 * v[i] - if i > 0 { v[i - 1] } else { 0.0 } - if i + 1 < solid { v[i + 1] } else { 0.0 }) * k_diag[i] } else { k_diag[i] * v[i] })
            .collect()
    };
    let lam_min = 0.05 + 2.0 - 2.0 * (std::f64::consts::PI / (solid + 1) as f64).cos();
    let nu_true = -0.025;
    let kg = |v: &[f64]| -> Vec<f64> {
        (0..n)
            .map(|i| {
                if i < solid {
                    nu_true * lam_min * v[i]
                } else {
                    let local_nu = -0.0033 - 1e-5 * ((i - solid) as f64 / slivers as f64);
                    local_nu * k_diag[i] * v[i]
                }
            })
            .collect()
    };
    let cycle = |rs: &[Vec<f64>]| -> Vec<Vec<f64>> { rs.iter().map(|r| r.iter().enumerate().map(|(i, &x)| x / if i < solid { 2.05 } else { k_diag[i] }).collect()).collect() };

    let (nu_plain, _, it_plain, conv_plain) = search(n, &kg, &stiffness, &cycle, None);
    let weights: Vec<f64> = (0..n).map(|i| if i < solid { 1.0 } else { k_diag[i] }).collect();
    let (nu_weighted, _, it_weighted, conv_weighted) = search(n, &kg, &stiffness, &cycle, Some(&weights));

    assert!(conv_weighted, "weighted search did not converge in {it_weighted} steps");
    assert!((nu_weighted[0] / nu_true - 1.0).abs() <= BUCKLING_TOL, "weighted got {}, want {nu_true}", nu_weighted[0]);
    // Unweighted search either locks onto the sliver local mode (|nu| << |nu_true|) or takes more steps.
    let plain_missed = !conv_plain || (nu_plain[0] / nu_true - 1.0).abs() > 0.1;
    assert!(plain_missed || it_weighted < it_plain, "plain: nu={} it={it_plain} conv={conv_plain}, weighted: nu={} it={it_weighted}", nu_plain[0], nu_weighted[0]);
}

#[test]
fn nodal_volume_weights_material_side_and_suppresses_air_side() {
    let full = nodal_volume(&full_moments(), 2.0);
    for v in full {
        assert!((v - 1.0).abs() < 1e-14, "{full:?}");
    }
    // Thin sliver in xi_0 in [1 - eps, 1], full in xi_1, xi_2 in [-1, 1].
    let eps = 1e-2;
    let mut m = [0.0; 27];
    let x0 = 4.0 * eps;
    let x1 = 4.0 * eps * (1.0 - 0.5 * eps);
    m[0] = x0;
    m[1] = x1;
    let nv = nodal_volume(&m, 2.0);
    // Material-side nodes (i & 1 == 1) carry ~eps; air-side nodes (i & 1 == 0) carry O(eps^2).
    for i in 0..8 {
        if i & 1 == 1 {
            assert!(nv[i] > 0.9 * eps && nv[i] < 1.1 * eps, "node {i}: {}", nv[i]);
        } else {
            assert!(nv[i] < 0.01 * eps, "air-side node {i}: {}", nv[i]);
        }
    }
    // Extreme or non-finite scales and moments never produce NaN, Inf, or out-of-range volumes.
    for bad_size in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e200] {
        assert_eq!(nodal_volume(&full_moments(), bad_size), [0.0; 8], "size={bad_size}");
    }
    let mut overflow = [0.0; 27];
    overflow[0] = f64::MAX;
    overflow[1] = f64::MAX;
    let nv_ov = nodal_volume(&overflow, 2.0);
    assert!(nv_ov.iter().all(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0), "{nv_ov:?}");
    let mut nan_m = full_moments();
    nan_m[0] = f64::NAN;
    assert_eq!(nodal_volume(&nan_m, 2.0), [0.0; 8]);
}

#[test]
fn start_weights_folds_hanging_nodes_floors_active_dofs_and_guards_extremes() {
    use crate::cells::{ALL, SimCell};

    let cell = |nodes: [u32; 8], level: u8, material: Option<[f64; 27]>| SimCell {
        idx: [0; 3],
        nodes,
        frac: 1.0,
        coef: 1.0,
        cut: u32::MAX,
        tape: None,
        mult: 1.0,
        nu: 0.3,
        mat: 0,
        material: material.map(Box::new),
        mask: ALL,
        level,
        sub: [0; 3],
        lam: None,
    };

    // 1. Conforming full-cell mesh (no cut cells, no hanging nodes) -> None.
    let conforming = System::new(3, vec![cell([0, 1, 2, 3, 4, 5, 6, 7], 0, None)], vec![], vec![], 8, &[], &[], 0, true);
    assert!(start_weights(&conforming, &[1.0], 1.0).is_none());

    // 2. Cut-cell mesh: compressed full cell + zero-moment empty cut cell + sliver cut cell.
    // Active nodes with zero material volume are floored at START_WEIGHT_FLOOR (never zeroed).
    let eps = 1e-2;
    let mut sliver = [0.0; 27];
    sliver[0] = 4.0 * eps;
    sliver[1] = 4.0 * eps * (1.0 - 0.5 * eps);
    let cut_sys = System::new(
        3,
        vec![cell([0, 1, 2, 3, 4, 5, 6, 7], 0, None), cell([8, 9, 10, 11, 12, 13, 14, 15], 0, Some([0.0; 27])), cell([16, 17, 18, 19, 20, 21, 22, 23], 0, Some(sliver))],
        vec![],
        vec![],
        24,
        &[],
        &[],
        0,
        true,
    );
    let w = start_weights(&cut_sys, &[2.0, 0.0, 0.0], 1.0).expect("cut-cell weights");
    assert_eq!(w.len(), 24 * 3);
    let solid_w = 1.0 + START_UNCOMPRESSED_FLOOR;
    assert!((w[0] - solid_w).abs() < 1e-14 && w[1] == w[0] && w[2] == w[0], "solid: {:?}", &w[0..3]);
    // Active node with zero material volume gets the positive floor, not 0.
    assert_eq!(w[8 * 3], START_WEIGHT_FLOOR);
    // Sliver material-side node (17, i=1) outweighs air-side node (16, i=0), which is floored/crushed.
    assert!(w[17 * 3] > 0.9 * eps * START_UNCOMPRESSED_FLOOR && w[17 * 3] < 1.1 * eps * START_UNCOMPRESSED_FLOOR);
    assert!(w[16 * 3] >= START_WEIGHT_FLOOR && w[16 * 3] < 1e-4 * solid_w, "air-side: {}", w[16 * 3]);

    // 3. Hanging-node / slave DOF folding across levels:
    // Coarse cell (level 0, nodes 0..8, uncompressed) + fine cell (level 1, nodes 8..16, compressed)
    // where slave node 8 is constrained to 0.5 * node 0 + 0.5 * node 1.
    let refined = System::new(
        3,
        vec![cell([0, 1, 2, 3, 4, 5, 6, 7], 0, None), cell([8, 9, 10, 11, 12, 13, 14, 15], 1, None)],
        vec![],
        vec![],
        16,
        &[(8, vec![(0, 0.5), (1, 0.5)])],
        &[],
        0,
        true,
    );
    let wr = start_weights(&refined, &[0.0, 1.0], 1.0).expect("refined weights");
    // Slave node 8 has all 3 DOFs zeroed after folding.
    assert_eq!(&wr[8 * 3..8 * 3 + 3], &[0.0, 0.0, 0.0]);
    // Master nodes 0 and 1 receive 0.5 * fine_vol (1/8 of coarse_vol) at weight (1 + floor):
    let want_master = (START_UNCOMPRESSED_FLOOR + 0.5 * 0.125 * (1.0 + START_UNCOMPRESSED_FLOOR)) / (1.0 + 0.5 * 0.125);
    for m in [0usize, 1] {
        for d in 0..3 {
            assert!((wr[m * 3 + d] - want_master).abs() < 1e-14, "master {m} dof {d}: {} vs {want_master}", wr[m * 3 + d]);
        }
    }
    // Uncoupled coarse node 2 keeps plain uncompressed weight; fine node 9 keeps compressed weight.
    assert!((wr[2 * 3] - START_UNCOMPRESSED_FLOOR).abs() < 1e-14);
    assert!((wr[9 * 3] - (1.0 + START_UNCOMPRESSED_FLOOR)).abs() < 1e-14);

    // 4. Extreme `h` is scale-invariant (no overflow/underflow); invalid `h` or lengths return None.
    for extreme_h in [1e200, 1e-200] {
        let we = start_weights(&refined, &[0.0, 1.0], extreme_h).expect("scale-invariant weights");
        assert_eq!(we, wr, "h={extreme_h}");
    }
    for bad_h in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(start_weights(&cut_sys, &[2.0, 0.0, 0.0], bad_h).is_none(), "h={bad_h}");
    }
    assert!(start_weights(&cut_sys, &[1.0], 1.0).is_none(), "length mismatch");

    // 5. Non-finite compressive strain falls back cleanly to bounded finite occupancy-only weights.
    for bad_cs in [[1.0, f64::NAN, 0.0], [1.0, f64::INFINITY, 0.0], [1.0, f64::NEG_INFINITY, 0.0]] {
        let wf = start_weights(&cut_sys, &bad_cs, 1.0).expect("occupancy-only fallback");
        assert!(wf.iter().all(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0 + START_UNCOMPRESSED_FLOOR), "{bad_cs:?}: {wf:?}");
        assert!((wf[0] - 1.0).abs() < 1e-14, "full cell gets occupancy 1.0: {}", wf[0]);
        assert_eq!(wf[8 * 3], START_WEIGHT_FLOOR);
    }

    // 6. Non-finite material moments or overflowing hang weights (including finite weights whose
    // folded accumulation overflows num and den to inf/inf) fall back cleanly to None.
    let mut inf_m = full_moments();
    inf_m[0] = f64::INFINITY;
    let bad_mat = System::new(3, vec![cell([0, 1, 2, 3, 4, 5, 6, 7], 0, Some(inf_m))], vec![], vec![], 8, &[], &[], 0, true);
    assert!(start_weights(&bad_mat, &[1.0], 1.0).is_none());

    for bad_terms in [vec![(0, f64::INFINITY)], vec![(0, f64::MAX); 16]] {
        let bad_hang =
            System::new(3, vec![cell([0, 1, 2, 3, 4, 5, 6, 7], 0, None), cell([8, 9, 10, 11, 12, 13, 14, 15], 0, None)], vec![], vec![], 16, &[(8, bad_terms)], &[], 0, true);
        assert!(start_weights(&bad_hang, &[0.0, 1.0], 1.0).is_none());
    }
}

#[test]
fn a_buckles_low_end_is_floored_at_the_stopping_tolerance() {
    let ok = |_: f64| Some(Ok(()));
    // Any residual below BUCKLING_TOL * (-nu0) produces the same tolerance-floored low end,
    // eliminating O(BUCKLING_TOL) iteration-stopping jitter while staying strictly sound.
    let (low_a, fac_a, _, fail_a) = finish_search(-0.5, 1e-4, None, None, ok);
    let (low_b, fac_b, _, fail_b) = finish_search(-0.5, 4e-3, None, None, ok);
    let want = 1.0 / ((1.0 + BUCKLING_TOL) * 0.5);
    assert!(fail_a.is_none() && fail_b.is_none());
    assert_eq!(fac_a, 2.0);
    assert_eq!(fac_b, 2.0);
    assert!((low_a - want).abs() < 1e-15 && (low_b - want).abs() < 1e-15, "{low_a} vs {low_b} vs {want}");
    // Larger residual (> BUCKLING_TOL * -nu0) is preserved as-is.
    let (low_wide, _, _, _) = finish_search(-0.5, 0.1, None, None, ok);
    assert!((low_wide - 1.0 / 0.6).abs() < 1e-15, "{low_wide}");
    // NaN residual is never replaced by the tolerance floor.
    let (low_nan, _, checks_nan, fail_nan) = finish_search(-0.5, f64::NAN, Some("nan".into()), None, |_| panic!("must not run check"));
    assert!(low_nan.is_infinite() && checks_nan == 0 && fail_nan.is_some());
}

#[test]
fn a_search_tells_when_its_quotient_puts_the_factor_under_the_checks_top() {
    let m = 200;
    let stiffness = move |v: &[f64]| -> Vec<f64> { (0..m).map(|i| 2.0 * v[i] - if i > 0 { v[i - 1] } else { 0.0 } - if i + 1 < m { v[i + 1] } else { 0.0 }).collect() };
    let mut cycle = |rs: &[Vec<f64>], _: &mut Vec<Vec<f64>>| -> Vec<Vec<f64>> { rs.iter().map(|r| r.iter().map(|r| r / 2.0).collect()).collect() };
    // The strut's least stiffness eigenvalue is 2 - 2 cos(pi / (m + 1)), 2.4e-4: under a geometric stiffness of -s its factor is 2.4e-4 / s.
    for (s, factor_under) in [(1.0, true), (1e-5, true), (1e-7, false)] {
        let under = AtomicBool::new(false);
        let mut products = |vs: &[Vec<f64>], _: &mut Vec<Vec<f64>>| (vs.iter().map(|v| v.iter().map(|v| -s * v).collect()).collect(), vs.iter().map(|v| stiffness(v)).collect());
        let (nu, _, _, _, _) = search_in(m, &mut products, &mut cycle, None, &[], &under);
        assert_eq!(under.load(Ordering::Relaxed), factor_under, "s {s}: quotient {}", nu[0]);
        assert_eq!(nu[0] < -1.0 / STABLE_TO, factor_under, "s {s}: what it tells is its last quotient's side too ({})", nu[0]);
    }
}

#[test]
fn a_check_given_up_ends_unanswered_and_one_left_to_run_answers_as_before() {
    let n = 40_000;
    let (a, t) = (springs(n, 31_337, 0.45), cycle(n));
    let steps = std::cell::Cell::new(0);
    let mut counted = |v: &[f64], out: &mut [f64]| {
        steps.set(steps.get() + 1);
        out.copy_from_slice(&a(v));
    };
    let mut precond = |r: &[f64], z: &mut [f64]| z.copy_from_slice(&t(r));
    assert_eq!(stable_at_in(n, &mut counted, &mut precond, &|_| (), &|| true), None);
    assert_eq!(steps.get(), 0, "given up before its first step, it takes none");
    let after_three = || steps.get() >= 3;
    assert_eq!(stable_at_in(n, &mut counted, &mut precond, &|_| (), &after_three), None);
    assert_eq!(steps.get(), 3, "given up after three steps, it takes no fourth");
    assert_eq!(stable_at_in(n, &mut counted, &mut precond, &|_| (), &|| false), stable_at(n, &a, &t, &|_| ()));
    assert_eq!(stable_at(n, &a, &t, &|_| ()), Some(Ok(())));
}

#[test]
fn sym3_eigenvalues_matches_dense_sym_eigen() {
    let cases = [
        [0.0; 6],
        [5.0, -3.0, 2.0, 0.0, 0.0, 0.0],
        [1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        [10.0, -4.0, 7.0, 3.5, -2.25, 1.75],
        [-1e6, 2e5, -3e4, 5e5, -1e5, 4e5],
        [1e-9, -2e-9, 3e-9, 4e-9, -5e-9, 6e-9],
    ];
    for s in cases {
        let a = [s[0], s[3], s[5], s[3], s[1], s[4], s[5], s[4], s[2]];
        let got = sym3_eigenvalues(&s);
        let want = crate::eigen::dense_sym_eigenvalues(&a, 3);
        let scale = want.iter().map(|v| v.abs()).fold(1.0_f64, f64::max);
        for (g, w) in got.iter().zip(&want) {
            assert!((g - w).abs() <= 1e-14 * scale, "{s:?}: got {got:?} vs want {want:?}");
        }
    }
}

#[test]
fn geometric_op_axis_csr_and_coarsest_kg_match_exact_reference() {
    use crate::cells::{ALL, SimCell};
    use crate::element::{combine, element_basis, full_moments};
    use crate::multigrid::Multigrid;
    use ink_core::hash::FxMap;

    let basis = element_basis(Physics::Elastic { nu: 0.3 });
    let k_ref = basis.matrix(Physics::Elastic { nu: 0.3 }, &full_moments(), 1.0);
    let mut node_map: FxMap<[i64; 3], u32> = FxMap::default();
    let mut node_idx = Vec::new();
    let mut get_node = |g: [i64; 3]| -> u32 {
        *node_map.entry(g).or_insert_with(|| {
            let id = node_idx.len() as u32;
            node_idx.push(g);
            id
        })
    };
    let mut cells = Vec::new();
    for ix in 0..4i64 {
        for iy in 0..2i64 {
            for iz in 0..2i64 {
                let nodes: [u32; 8] = std::array::from_fn(|k| get_node([ix + (k & 1) as i64, iy + ((k >> 1) & 1) as i64, iz + ((k >> 2) & 1) as i64]));
                cells.push(SimCell {
                    idx: [ix, iy, iz],
                    nodes,
                    frac: 1.0,
                    coef: 100.0,
                    cut: u32::MAX,
                    tape: None,
                    mult: 1.0,
                    nu: 0.3,
                    mat: 0,
                    material: None,
                    mask: ALL,
                    level: 0,
                    sub: [0; 3],
                    lam: None,
                });
            }
        }
    }
    let mut sys = System::new(3, cells, vec![k_ref], Vec::new(), node_idx.len(), &[], &[], 1, true);
    sys.shift = vec![0.0; sys.ndofs];
    for (ni, &g) in node_idx.iter().enumerate() {
        if g[0] == 0 {
            for d in 0..3 {
                sys.shift[ni * 3 + d] = 1e6;
            }
        }
    }

    let grads = gradient_basis();
    let full = combine(grads, &full_moments(), 1.0);
    let mut half_m = full_moments();
    half_m.iter_mut().for_each(|v| *v *= 0.5);
    let half = combine(grads, &half_m, 1.0);

    let matrices: Vec<[f64; 64]> = (0..sys.cells.len())
        .map(|ci| {
            if ci == 0 {
                [0.0; 64]
            } else {
                let sigma = [-0.2 - 0.03 * ci as f64, 0.05, -0.04, 0.01, -0.02, 0.03];
                geometric(&full, &sigma, 1.0)
            }
        })
        .collect();
    let free: Vec<Option<(Box<[[f64; 64]; 3]>, [bool; 3])>> = (0..sys.cells.len())
        .map(|ci| {
            if ci % 3 == 1 {
                let sigma = [-0.2 - 0.03 * ci as f64, 0.05, -0.04, 0.01, -0.02, 0.03];
                let g_half = geometric(&half, &sigma, 1.0);
                Some((Box::new([g_half, [0.0; 64], g_half]), [true, false, true]))
            } else {
                None
            }
        })
        .collect();

    // Compute exact EBE reference K_G * x on two test vectors.
    let n = sys.ndofs;
    let x0: Vec<f64> = (0..n).map(|i| (i as f64 * 0.29).sin()).collect();
    let x1: Vec<f64> = (0..n).map(|i| (i as f64 * 0.43).cos()).collect();
    let ebe_kg = |x: &[f64], scale: f64| -> Vec<f64> {
        let mut y = vec![0.0; n];
        for (ci, c) in sys.cells.iter().enumerate() {
            for d in 0..3 {
                let g = match free[ci].as_ref() {
                    Some((fg, axes)) if axes[d] => &fg[d],
                    _ => &matrices[ci],
                };
                for a in 0..8 {
                    let mut acc = 0.0;
                    for b in 0..8 {
                        acc += g[b * 8 + a] * x[c.nodes[b] as usize * 3 + d];
                    }
                    y[c.nodes[a] as usize * 3 + d] += scale * acc;
                }
            }
        }
        y
    };

    let g_op = GeometricOp::build(&sys, &matrices, free.clone());
    // Overwrite mode (`apply_scaled`) on dirty buffers must match EBE reference exactly.
    let mut y0 = vec![999.0; n];
    let mut y1 = vec![-777.0; n];
    g_op.apply_scaled(&sys, &[&x0, &x1], -2.5, &mut [&mut y0, &mut y1]);
    let ref0 = ebe_kg(&x0, -2.5);
    let ref1 = ebe_kg(&x1, -2.5);
    for (got, want) in [(&y0, &ref0), (&y1, &ref1)] {
        let scale = want.iter().map(|v| v.abs()).fold(1.0_f64, f64::max);
        let err = got.iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0_f64, f64::max);
        assert!(err <= 1e-13 * scale, "GeometricOp apply_scaled mismatch: {err:e}");
    }

    // CoarsestKg + shifted_coarsest must yield an SPD V-cycle preconditioner for `K + x K_G`.
    let mg = Multigrid::build(&sys, &node_idx).unwrap();
    let ckg = CoarsestKg::build(&mg, &g_op, &[]);
    let shifted = ckg.shifted_coarsest(&sys, &mg, 1.0, 0.5).expect("mildly shifted coarsest is SPD");
    let mut scratch = mg.scratch::<1>(&sys);
    let mut z = vec![0.0; n];
    mg.vcycle_into_with_coarsest(&sys, &x0, &mut z, &mut scratch, Some(&shifted));
    let rz = dot(&x0, &z);
    assert!(rz > 0.0 && rz.is_finite(), "shifted V-cycle must be SPD: x^T z = {rz:e}");
}
