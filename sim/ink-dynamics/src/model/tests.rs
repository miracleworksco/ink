use super::pinv;
use crate::answers::draws;

#[test]
fn a_stopped_measure_refuses_the_model_and_spinning_inertia() {
    // The kernel's deadline is process-wide, so only this test runs in the child.
    const CHILD: &str = "INK_TEST_STOPPED_DYNAMICS";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "model::tests::a_stopped_measure_refuses_the_model_and_spinning_inertia"])
            .env(CHILD, "1")
            .env("INK_NO_CACHE", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        return;
    }

    use crate::tests::REGISTRY;
    use ink_lang::{Doc, Open, view::ModelView};
    let load = || {
        Doc::load_str_in(
            &REGISTRY,
            r#"(import "std")
            (body disc (shape (subtract (cylinder-z 40 10) (move (cylinder-z 1 20) 20 0 0))) (attr density 7.8g/cm3))
            (assembly (wheel (angle 0)) (instance d disc (at) (turn z angle)))
            (assembly root (instance w (wheel (* 90deg/s t))))"#,
            "stopped.ink",
            std::path::Path::new("."),
            &[],
        )
        .unwrap()
        .with_coordinates("root")
        .unwrap()
    };
    let view = || {
        let doc = load();
        let ctx = doc.ctx(&[], 0.0).unwrap();
        ModelView::new(doc, ctx)
    };
    let mut build = view();
    let mut spin = view();
    let shape = spin.doc.body("disc").unwrap().shape;
    let m = spin.moments_checked(shape, None, None, true).unwrap().unwrap();
    let axis = ([0.0; 3], [0.0, 0.0, 1.0]);
    // The off-axis hole's inertia search has not run, though the whole body's has.
    let cut = ink_core::symmetry::nearly_about(&mut spin.doc.g, shape, 2, [0.0; 3]).unwrap().cut.unwrap();
    assert_ne!(cut, shape);

    ink_kernel::stop::at(1.0);
    assert!(matches!(super::spin::own_round(&mut spin, shape, None, &m, axis), Err(ink_kernel::stop::Stopped)));

    let e = super::Model::compile(&mut build, "root", [0.0, 0.0, -9.81], &[], false).err().expect("stopped inertia must refuse the model");
    assert_eq!(e.open, Some(Open::Stopped), "{}", e.message);
    assert!(e.message.contains("inertia") && !e.message.contains("not proven bounded"), "{}", e.message);
}

/// A groove turned round a wheel takes from the lug across it what it takes from the wheel. By hand: past the wheel's 20 mm
/// the lug's first moment is (729 x 6 - 400 x 6 + 18) / 2 = 996 mm^3 for each mm of its height, and the groove leaves 16 of 20.
#[test]
fn a_groove_takes_from_the_lug_it_crosses() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body wheel (attr density 7.8g/cm3)
          (shape (subtract (min (cylinder-z 20 20) (move (box 10 6 20) 22 0 0)) (subtract (cylinder-z 100 4) (cylinder-z 18 5)))))
        (assembly (spin (a 0)) (instance w wheel (at) (turn z a) (effort-limits -1N*m 1N*m)))
        (assembly root (instance s (spin (* 360deg (/ t 1s)))))"#;
    let doc = crate::tests::doc_in(src, "groove.ink");
    let m = crate::build(&doc.reloader().unwrap(), "root", [0.0; 3], 0.0, &[], true).unwrap();
    let b = &m.bodies[0];
    let (first, by_hand) = (b.mass * b.center[0], 996.0 * 16.0 * 7.8e-3);
    assert!((first - by_hand).abs() < 2e-3 * by_hand && b.unknown[0] < 2e-3 * by_hand, "{first} g mm, by hand {by_hand}, within {:?}", b.unknown);
}

/// A crank's bar and pin, weighed as a round core and the rest: a core beside the shaft moves the centre by what its mass is off
/// by, and a given mass moves it by how that is shared between them. By hand, 10 mm of a 2 mm pin at 22 mm, and the bar's own.
#[test]
fn a_cranks_imbalance_is_known_to_its_masses_errors() {
    let pin = std::f64::consts::PI * 4.0 * 10.0;
    for (bar, at) in [("(box 80 30 10)", 0.0), ("(move (box 80 30 10) 9 0 0)", 9.0), ("(move (cylinder-z 23 10) 9 0 0)", 9.0)] {
        let whole = if bar.contains("box") { 24000.0 } else { std::f64::consts::PI * 5290.0 };
        for mass in ["density 7.8g/cm3".to_string(), format!("mass {}g", 7.8e-3 * (whole + pin))] {
            let src = format!(
                r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
                (body crank (attr {mass}) (shape (min {bar} (move (cylinder-z 2 10) 22 0 10))))
                (assembly (spin (a 0)) (instance c crank (at) (turn z a) (effort-limits -1N*m 1N*m)))
                (assembly root (instance s (spin (* 360deg (/ t 1s)))))"#
            );
            let doc = crate::tests::doc_in(&src, "crank.ink");
            let m = crate::build(&doc.reloader().unwrap(), "root", [0.0; 3], 0.0, &[], true).unwrap();
            let (b, by_hand) = (&m.bodies[0], 7.8e-3 * (pin * 22.0 + whole * at));
            let off = (b.mass * b.center[0] - by_hand).abs();
            assert!(off <= b.unknown[0] + 1e-9 * by_hand && b.unknown[0] < 2e-2 * by_hand, "{bar}, {mass}: {off} g mm from {by_hand}, within {:?}", b.unknown);
        }
    }
}

#[test]
fn a_shared_direction_does_not_hide_a_unique_drive() {
    for unit in [1e-100, 1.0, 1e100] {
        let drive = [vec![unit, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]];
        // The shared drive alone carries the first load; the others split the remaining 5 1:4 by squared rating.
        for rating in [1e-100, 4e4, 1e100] {
            let pm = super::shares(&drive, &[rating, 1.0, 2.0], 2).unwrap();
            let f = [7.0 * unit, 12.0];
            for (row, expected) in pm.iter().zip([7.0, 1.0, 4.0]) {
                assert!((super::dot_n(row, &f) - expected).abs() < 1e-12, "{unit}, {rating}: {pm:?}");
            }
        }
    }
}

#[test]
fn a_fixed_drive_supplies_its_only_effort_when_the_other_can_balance_it() {
    let drives = [vec![1.0], vec![1.0]];
    for (spans, fixed, efforts) in [([0.0, 10.0], [3.0, 0.0], [3.0, 7.0]), ([0.0, 0.0], [3.0, 5.0], [4.0, 6.0])] {
        let (pm, offset) = super::drives::effort_split(&drives, &spans, &fixed, 1);
        for i in 0..2 {
            assert!((pm[i][0] * 10.0 + offset[i] - efforts[i]).abs() < 1e-12);
        }
    }
}

fn efforts(bm: &[Vec<f64>], span: &[f64], fixed: &[f64], f: &[f64]) -> Vec<f64> {
    let (pm, offset) = super::drives::effort_split(bm, span, fixed, f.len());
    pm.iter().zip(&offset).map(|(row, o)| super::dot_n(row, f) + o).collect()
}

fn assert_close(got: &[f64], want: &[f64], tol: f64, what: &str) {
    let size = want.iter().chain(got).map(|x| x.abs()).fold(0.0, f64::max);
    let worst = got.iter().zip(want).map(|(g, w)| (g - w).abs()).fold(0.0, f64::max);
    assert!(worst <= tol * size, "{what}: {got:?}, not {want:?} ({:e} of {size:e})", worst / size);
}

// Drives x and x + e y of span W, and y of span v: least (tau1² + tau2²)/W² + tau3²/v² in closed form
// (r = v²/W²).
fn nearly_parallel(e: f64, r: f64, f: [f64; 2]) -> Vec<f64> {
    let [x, y] = f;
    if e == 0.0 {
        return vec![x / 2.0, x / 2.0, y];
    }
    let n = 2.0 * r + e * e;
    vec![(r * x + e * e * x - e * y) / n, (r * x + e * y) / n, r * (2.0 * y - e * x) / n]
}

#[test]
fn nearly_parallel_strong_drives_beside_a_weak_one_split_to_rounding() {
    for e in [1e-3, 1e-6, 1e-9, 1e-12, 1e-15, 0.0] {
        let bm = [vec![1.0, 0.0], vec![1.0, e], vec![0.0, 1.0]];
        for (strong, weak) in [(100.0, 1.0), (1e30, 5.0), (5.0, 1e30), (1e-100, 1e100), (1e100, 1e-100), (1e200, 1e-200)] {
            let r = (weak / strong) * (weak / strong);
            for f in [[3.0, -2.0], [-7.0, 0.5], [1.0, 0.0], [0.0, 1.0]] {
                let want = nearly_parallel(e, r, f);
                if !want.iter().all(|x| x.is_finite()) {
                    continue;
                }
                for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
                    let bm: Vec<_> = order.iter().map(|&i| bm[i].clone()).collect();
                    let span: Vec<_> = order.iter().map(|&i| [strong, strong, weak][i]).collect();
                    let got = efforts(&bm, &span, &[0.0; 3], &f);
                    let got: Vec<_> = (0..3).map(|i| got[order.iter().position(|&j| j == i).unwrap()]).collect();
                    assert_close(&got, &want, 1e-13, &format!("e {e}, spans {strong} {weak}, f {f:?}, order {order:?}"));
                }
            }
        }
    }
}

#[test]
fn spans_far_apart_split_without_overflow() {
    for (a, b) in [(1e200, 1e-200), (1e-200, 1e200), (1e30, 5.0), (1e-100, 1e100)] {
        let r: f64 = (a / b) * (a / b);
        let share = if r.is_finite() { r / (1.0 + r) } else { 1.0 };
        let got = efforts(&[vec![1.0], vec![1.0]], &[a, b], &[0.0; 2], &[4.0]);
        assert_close(&got, &[4.0 * share, 4.0 * (1.0 - share)], 1e-15, &format!("{a} {b}"));
        let got = efforts(&[vec![1.0], vec![1.0], vec![1.0]], &[a, b, 0.0], &[0.0, 0.0, 3.0], &[4.0]);
        assert_close(&got, &[share, 1.0 - share, 3.0], 1e-15, &format!("{a} {b}, fixed"));
    }
}

#[test]
fn a_fixed_drive_beside_nearly_parallel_ones_keeps_its_effort() {
    let f = [3.0, -2.0];
    for e in [1e-3, 1e-6, 1e-9, 1e-12] {
        // Fixed on y: the strong pair alone moves x, so y's rest is theirs (as large as 1/e).
        let got = efforts(&[vec![1.0, 0.0], vec![1.0, e], vec![0.0, 1.0]], &[100.0, 100.0, 0.0], &[0.0, 0.0, 0.5], &f);
        let t2 = (f[1] - 0.5) / e;
        assert_close(&got, &[f[0] - t2, t2, 0.5], 1e-13, &format!("fixed y, e {e}"));
        let got = efforts(&[vec![1.0, 0.0], vec![1.0, e], vec![0.0, 1.0]], &[0.0, 100.0, 1.0], &[0.5, 0.0, 0.0], &f);
        assert_close(&got, &[0.5, f[0] - 0.5, f[1] - e * (f[0] - 0.5)], 1e-14, &format!("fixed x, e {e}"));
    }
}

// Reference: least |z| with (W B)ᵀ z = f, z = tau / span, by Householder QR of W B: z = Q R⁻ᵀ f.
fn householder(bm: &[Vec<f64>], span: &[f64], f: &[f64]) -> Vec<f64> {
    let (m, n) = (bm.len(), f.len());
    let mut a: Vec<Vec<f64>> = bm.iter().zip(span).map(|(b, s)| b.iter().map(|x| s * x).collect()).collect();
    let mut vs = Vec::new();
    for k in 0..n {
        let norm = (k..m).map(|i| a[i][k]).fold(0.0, f64::hypot);
        let alpha = -norm.copysign(a[k][k]);
        let mut v: Vec<f64> = (k..m).map(|i| a[i][k]).collect();
        v[0] -= alpha;
        let len = v.iter().copied().fold(0.0, f64::hypot);
        v.iter_mut().for_each(|x| *x /= len);
        for j in k..n {
            let d: f64 = (k..m).map(|i| v[i - k] * a[i][j]).sum();
            for i in k..m {
                a[i][j] -= 2.0 * d * v[i - k];
            }
        }
        vs.push(v);
    }
    let mut z = vec![0.0; m];
    for k in 0..n {
        z[k] = (f[k] - (0..k).map(|j| a[j][k] * z[j]).sum::<f64>()) / a[k][k];
    }
    for (k, v) in vs.iter().enumerate().rev() {
        let d: f64 = (k..m).map(|i| v[i - k] * z[i]).sum();
        for i in k..m {
            z[i] -= 2.0 * d * v[i - k];
        }
    }
    z.iter().zip(span).map(|(z, s)| z * s).collect()
}

#[test]
fn shared_drives_drawn_at_random_split_as_householder_does() {
    let mut draw = draws(0x9e37_79b9_7f4a_7c15);
    for case in 0..200 {
        let (nq, nd) = [(3, 5), (4, 6), (2, 4), (3, 4)][case % 4];
        let mut bm: Vec<Vec<f64>> = (0..nd).map(|_| (0..nq).map(|_| draw(-2.0, 2.0)).collect()).collect();
        for (k, row) in bm.iter_mut().enumerate().take(nq) {
            row[k] += 4.0 * if draw(0.0, 1.0) < 0.5 { -1.0 } else { 1.0 };
        }
        let e = [1e-3, 1e-9, 1e-12][case % 3];
        bm[nq] = bm[0].iter().enumerate().map(|(k, x)| x + if k == 1 { e } else { 0.0 }).collect();
        let span: Vec<f64> = (0..nd).map(|d| if d == 0 || d == nq { 0.5 * (draw(50.0, 200.0) - draw(-200.0, -50.0)) } else { 0.5 * (draw(0.5, 3.0) - draw(-3.0, -0.5)) }).collect();
        let f: Vec<f64> = (0..nq).map(|_| draw(-10.0, 10.0)).collect();
        let want = householder(&bm, &span, &f);
        let mut with_zero = bm.clone();
        with_zero.push(vec![0.0; nq]);
        let got = efforts(&with_zero, &[span.clone(), vec![1.0]].concat(), &vec![0.0; nd + 1], &f);
        assert_eq!(got[nd], 0.0);
        // Both within 1.2e-12 of the exact rational answer here; adding the strong pair first was 1.6e-2 off.
        assert_close(&got[..nd], &want, 1e-10, &format!("case {case}: {bm:?} {span:?}"));
    }
}

#[test]
fn drives_too_few_for_their_coordinates_take_the_least_squares_load() {
    // Fewer drives than coordinates: each takes its least-squares share, (B Bᵀ)⁻¹ B f.
    for e in [0.5, 1e-2, 1e-4] {
        let bm = [vec![1.0, 0.5, -0.25], vec![1.0, 0.5 + e, -0.25]];
        let f = [2.0, -1.0, 3.0];
        let g = |i: usize, j: usize| super::dot_n(&bm[i], &bm[j]);
        let b = [super::dot_n(&bm[0], &f), super::dot_n(&bm[1], &f)];
        let det = g(0, 0) * g(1, 1) - g(0, 1) * g(1, 0);
        let want = [(g(1, 1) * b[0] - g(0, 1) * b[1]) / det, (g(0, 0) * b[1] - g(1, 0) * b[0]) / det];
        // The answer is as sensitive as 1/e².
        let got = efforts(&bm, &[1.0, 3.0], &[0.0; 2], &f);
        assert_close(&got, &want, 1e-15 / (e * e), &format!("e {e}"));
    }
}

#[test]
fn rounded_proportional_drives_stay_undecided() {
    // Three times [1, 0.1] is not [3, 0.3] in floats: no proof they share a direction.
    assert!(super::shares(&[vec![1.0, 0.1], vec![3.0, 0.3]], &[10.0, 10.0], 2).is_err());
    assert!(super::shares(&[vec![3.0, 0.3], vec![1.0, 0.1]], &[10.0, 10.0], 2).is_err());
    assert!(super::shares(&[vec![1.0, 0.5], vec![2.0, 1.0], vec![0.0, 1.0]], &[10.0, 10.0, 1.0], 2).is_ok());
}

#[test]
fn strong_drives_enter_the_basis_before_distant_weak_ones() {
    // Unweighted distance puts the weak drives into the basis first and loses digits in proportion to
    // the weight ratio (1e-8 to 1.7e-2 off).
    for (g, e) in [(1e8, 1e-2), (1e14, 1e-2), (1e14, 1e-4)] {
        let bm = [vec![g, g * 0.5, g * -0.25], vec![g, g * (0.5 + e), g * -0.25], vec![g, g * 0.5, g * (-0.25 + e)], vec![0.3, 1.0, 0.2], vec![-0.2, 0.1, 1.0]];
        let span = [100.0, 100.0, 100.0, 1.0, 1.0];
        let f = [3.0 * g, -1.5 * g, 2.0 * g];
        let want = householder(&bm, &span, &f);
        let got = efforts(&bm, &span, &[0.0; 5], &f);
        assert_close(&got, &want, 1e-10, &format!("g {g}, e {e}"));
    }
}

#[test]
fn pinv_inverts_a_regular_matrix_and_drops_a_null_direction() {
    let a = vec![vec![4.0, 1.0], vec![1.0, 3.0]];
    let p = pinv(&a);
    for i in 0..2 {
        for j in 0..2 {
            let x: f64 = (0..2).map(|k| a[i][k] * p[k][j]).sum();
            assert!((x - if i == j { 1.0 } else { 0.0 }).abs() < 1e-14, "{x}");
        }
    }
    // [1 1; 1 1] = 2 u u^T, u = (1, 1)/sqrt 2: its pseudo-inverse is u u^T / 2.
    let p = pinv(&[vec![1.0, 1.0], vec![1.0, 1.0]]);
    assert!(p.iter().flatten().all(|x| (x - 0.25).abs() < 1e-15), "{p:?}");
}

// Held moments of 1e-30 make a site fed only by another, whose bound has no room of its own.
#[test]
fn frictions_feeding_round_are_bounded_above_every_pass() {
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    for case in 0..4000 {
        let n = 2 + case % 7;
        let slope: Vec<f64> = (0..n).map(|_| 0.5 * next()).collect();
        let gain: Vec<Vec<(usize, f64)>> = (0..n)
            .map(|j| {
                let mut g: Vec<(usize, f64)> = (0..n).map(|k| (k, next(), 2.0 * next() - 1.0)).filter(|x| x.1 < 0.6).map(|x| (x.0, x.2)).collect();
                let sum: f64 = g.iter().filter(|g| g.0 != j).map(|g| g.1.abs()).sum::<f64>() * slope[j];
                if sum > 0.9 {
                    g.iter_mut().for_each(|g| g.1 *= 0.9 / sum);
                }
                g
            })
            .collect();
        let held: Vec<f64> = (0..n)
            .map(|_| match next() {
                r if r < 0.25 => 0.0,
                r if r < 0.5 => 1e-30 * next(),
                _ => 10f64.powf(6.0 * next() - 3.0),
            })
            .collect();
        let bound = super::couplings::passes_bound(&slope, &held, &gain);
        let mut x = vec![0.0; n];
        for _ in 0..2000 {
            x = (0..n).map(|j| slope[j] * (held[j] + gain[j].iter().filter(|g| g.0 != j).map(|&(k, g)| g.abs() * x[k]).sum::<f64>())).collect();
            for j in 0..n {
                assert!(x[j] <= bound[j], "case {case}, site {j}: a pass {} above its bound {}", x[j], bound[j]);
            }
        }
        let big = x.iter().fold(0.0f64, |m, v| m.max(*v));
        for j in 0..n {
            assert!(bound[j] <= x[j] * (1.0 + 1e-6) + 1e-6 * big, "case {case}, site {j}: {} against where the passes settle, {}", bound[j], x[j]);
        }
    }
}

// The solve leaves the unfed site at -2.8e-14, which once made every site's bound infinite.
#[test]
fn a_solve_just_below_nothing_still_bounds_the_passes() {
    let slope = [0.2580250566487861, 0.4683836061657089, 0.4];
    let gain = vec![vec![], vec![(0, 0.1), (2, 0.25)], vec![(0, 3.0), (1, 0.75)]];
    let held = [0.0, 0.0, 750.0];
    let bound = super::couplings::passes_bound(&slope, &held, &gain);
    let mut x = vec![0.0; 3];
    for _ in 0..2000 {
        x = (0..3).map(|j| slope[j] * (held[j] + gain[j].iter().map(|&(k, g): &(usize, f64)| g.abs() * x[k]).sum::<f64>())).collect();
        assert!(x.iter().zip(&bound).all(|(x, b)| x <= b), "a pass {x:?} above its bound {bound:?}");
    }
    assert!(bound.iter().zip(&x).all(|(b, x)| b.is_finite() && *b <= x * (1.0 + 1e-6) + 1e-6 * 310.93), "{bound:?} against where the passes settle, {x:?}");
}

fn shares_of_pulls(p: &[f64]) -> Vec<f64> {
    let all: f64 = p.iter().map(|x| x.abs()).sum();
    p.iter().map(|x| if all > 0.0 { x.abs() / all } else { 1.0 / p.len() as f64 }).collect()
}

// Shares by pull size move by at most 2 d / P, and some draw moves past 1.5 d / P: the 2 is needed.
#[test]
fn a_routed_belts_shares_move_within_their_bound() {
    let mut draw = draws(0x2545_f491_4f6c_dd1du64);
    let mut past = false;
    for case in 0..20000 {
        let n = 2 + case % 4;
        let p: Vec<f64> = (0..n).map(|i| if i == 0 && case % 7 == 0 { 0.0 } else { draw(-50.0, 50.0) }).collect();
        let total: f64 = p.iter().map(|x| x.abs()).sum();
        let size = total * 10f64.powf(draw(-8.0, 1.0));
        let dp: Vec<f64> = (0..n).map(|_| size * draw(-1.0, 1.0)).collect();
        let d: f64 = dp.iter().map(|x| x.abs()).sum();
        let moved: Vec<f64> = p.iter().zip(&dp).map(|(a, b)| a + b).collect();
        let (s, t) = (shares_of_pulls(&p), shares_of_pulls(&moved));
        let shift: f64 = s.iter().zip(&t).map(|(a, b)| (a - b).abs()).sum();
        let bound = super::couplings::shares_move(d, total);
        assert!(shift <= bound * (1.0 + 1e-12) + 1e-15, "case {case}: pulls {p:?} moved by {dp:?}: shares moved {shift}, bound {bound}");
        past |= shift > 1.5 * d / total;
    }
    assert!(past, "a draw where 1.5 d / P is not enough");
    assert_eq!(super::couplings::shares_move(0.0, 0.0), 0.0);
    assert!(super::couplings::shares_move(1e-9, 0.0).is_infinite());
}

// The shared wrench x sum s_i w_i stays within `shared_move`, and some draw needs its shares' term.
#[test]
fn a_routed_belts_shared_friction_moves_within_its_bound() {
    use ink_core::v3::norm;
    let mut draw = draws(0x9e37_79b9_7f4a_7c15u64);
    let shared = |x: f64, s: &[f64], w: &[[f64; 3]]| -> [f64; 3] { std::array::from_fn(|k| x * s.iter().zip(w).map(|(s, w)| s * w[k]).sum::<f64>()) };
    let mut needed = false;
    for case in 0..20000 {
        let n = 2 + case % 4;
        let w: Vec<[f64; 3]> = (0..n).map(|_| [draw(-40.0, 40.0), draw(-40.0, 40.0), draw(-1.0, 1.0)]).collect();
        let p: Vec<f64> = (0..n).map(|i| if i == 0 && case % 7 == 0 { 0.0 } else { draw(-50.0, 50.0) }).collect();
        let total: f64 = p.iter().map(|x| x.abs()).sum();
        let size = total * 10f64.powf(draw(-8.0, 1.0));
        let dp: Vec<f64> = (0..n).map(|_| size * draw(-1.0, 1.0)).collect();
        let pull: f64 = dp.iter().map(|x| x.abs()).sum();
        let moved: Vec<f64> = p.iter().zip(&dp).map(|(a, b)| a + b).collect();
        let x = draw(-30.0, 30.0);
        let dx = if case % 3 == 0 { 0.0 } else { x.abs() * 10f64.powf(draw(-6.0, 0.5)) };
        let x2 = x + dx * draw(-1.0, 1.0);
        let (s, s2) = (shares_of_pulls(&p), shares_of_pulls(&moved));
        let (now, then) = (shared(x, &s, &w), shared(x2, &s2, &w));
        let real = norm(std::array::from_fn(|k| then[k] - now[k]));
        let unit = shared(1.0, &s, &w);
        let most = w.iter().map(|w| norm(*w)).fold(0.0, f64::max);
        let off = w.iter().map(|w| norm(std::array::from_fn(|k| w[k] - unit[k]))).fold(0.0, f64::max);
        let bound = super::couplings::shared_move(dx, most, x, pull, total, off);
        assert!(real <= bound * (1.0 + 1e-9) + 1e-12, "case {case}: friction {x} -> {x2}, pulls {p:?} moved by {dp:?}, wrenches {w:?}: moved {real}, bound {bound}");
        needed |= real > super::couplings::times(dx, most) * (1.0 + 1e-6) + 1e-9;
    }
    assert!(needed, "a draw its friction's own move does not cover");
}

#[test]
fn non_finite_measures_on_a_balanced_shaft_fail_closed_to_infinity_not_nan() {
    let dag = super::couplings::passes_bound(&[0.0, 0.5], &[f64::INFINITY, 2.0], &[vec![], vec![(0, 1.0)]]);
    assert_eq!(dag[0], 0.0);
    assert!(dag[1] >= 1.0 && dag[1].is_finite(), "dag: {dag:?}");
    let div = super::couplings::passes_bound(&[1.0, 1.0], &[1.0, 0.0], &[vec![(1, 1.5)], vec![(0, 1.5)]]);
    assert!(div.iter().all(|v| v.is_infinite()), "divergent loop: {div:?}");

    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body small (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body big (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body lump (shape (move (box 30 30 30) 60 0 0)) (attr density 20g/cm3))
(body arm (shape (move (box 40 10 10) 20 0 0)) (attr density 2.7g/cm3))
(assembly motor (instance rotor rotor) (instance pulley small (at (move 0 0 40))))
(assembly (spindle (a 0)) (instance pulley big (at (move 0 0 40))) (instance l lump (at (move 0 0 60)) (turn z (* -0.5 a))))
(assembly (drive (a 0))
  (instance m motor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance s (spindle a) (at (move 100 0 0)) (turn z (* 0.5 a)))
  (relate m/pulley s/pulley (belt-drive 10 20 50N 0.5 0.4)))
(assembly (side (b 0))
  (instance a arm (at (move 0 200 0)) (turn z b) (effort-limits -1e9N*mm 1e9N*mm)))
(assembly root (instance d (drive (* 360 (/ t 1s)))) (instance o (side (* 180 (/ t 1s)))))"#;
    use crate::tests::REGISTRY as REG;
    let d = ink_lang::Doc::load_str_in(&REG, src, "test.ink", std::path::Path::new("."), &[]).unwrap();
    let mut m = crate::build(&d.reloader().unwrap(), "root", [0.0, -9.81, 0.0], 0.0, &[], false).unwrap();
    let lump = m.bodies.iter_mut().find(|b| b.label == "root/d/s/l").expect("lump");
    lump.measure = vec![(f64::INFINITY, [0.0; 3], [[0.0; 3]; 3])];
    let at = m.at_once(0.0);
    assert!(at.mass[0].is_infinite() && !at.mass[0].is_nan(), "coupled actuator must be Inf: {:?}", at.mass);
    assert!(at.mass[1].is_finite() && at.mass[1] >= 0.0, "independent actuator must stay finite: {:?}", at.mass);
    assert!(at.mass_t.iter().all(|v| v.is_infinite()), "belt tensions must be Inf: {:?}", at.mass_t);
}

// At a 5e-324 rate, -0.49 * rate rounds to -0 but -0.51848037 * rate to -5e-324: a product's sign
// would turn friction off and on with no sign changed.
#[test]
fn power_enters_by_the_signs_not_their_product_at_a_subnormal_rate() {
    use super::couplings::{enters, leaves, losses};
    let rate = f64::from_bits(1);
    assert!(-0.49 * rate == 0.0 && -0.51848037 * rate < 0.0, "the product's underflow this guards");
    for held in [-0.49, -0.51848037] {
        assert!(enters(held, rate) && !leaves(held, rate), "{held}");
        assert!(leaves(-held, rate) && !enters(-held, rate), "{held}");
        let site = super::Site { held, held_roundoff: 0.0, rate, holding: false, eff: 0.5, worst: 1.0, weights: vec![1.0], gain: Vec::new(), total: held, stage: 0, lin: None };
        let (x, _) = losses(&[site], &[held]).unwrap();
        assert_eq!(x[0], held, "{held}: (1 - e) / e of what enters");
    }
    for (t, r) in [(0.0, 1.0), (-0.0, 1.0), (1.0, 0.0), (f64::NAN, 1.0), (1.0, f64::NAN)] {
        assert!(!enters(t, r) && !leaves(t, r), "{t} {r}");
    }
}

// 1 / (0.7 0.95) - 1 = 0.50375939849624060150...; to nearest 0.5037593984962405 (below), the least
// f64 at or above it 0.5037593984962409 (Python's fractions).
#[test]
fn stages_in_series_compound_their_worst_rounded_up() {
    use super::couplings::{compound, stage_worst};
    let (a, b) = (stage_worst(0.7, true), stage_worst(0.95, true));
    let nearest = (1.0 + (1.0 / 0.7 - 1.0)) * (1.0 + (1.0 / 0.95 - 1.0)) - 1.0;
    assert_eq!(nearest, 0.5037593984962405, "the rounding this guards");
    assert!(compound([a, b]) >= 1.503759398496241, "{}", compound([a, b]));
    let worst = ink_core::interval::sub_o(ink_core::interval::I::point(compound([a, b])), ink_core::interval::I::point(1.0)).hi;
    assert!(worst >= 0.5037593984962409, "{worst}");
    assert!(stage_worst(0.6, false) >= 0.4 && stage_worst(1.0, true) == 0.0 && stage_worst(1.0, false) == 0.0);
    assert_eq!(compound([0.0, stage_worst(1.0, true)]), 1.0);
}

fn still_model(motion: &str, cart: &str) -> super::Model {
    let src = format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body cart (shape (box 40 30 10)) {cart})
(body pul10 (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body pul20 (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body clamp (shape (box 10 10 6)) (attr density 2.7g/cm3))
(body lump (shape (move (box 30 30 30) 60 0 0)) (attr density 20g/cm3))
(assembly stepped (instance a pul10) (instance b pul20 (at (move 0 0 10))) (instance l lump (at (move 0 0 30))))
(assembly (sys (s 0))
  (instance clamp clamp (at (move -205 -10 0)))
  (instance p1 pul20 (at (move -200 0 10)) (turn z (rad->deg (/ (* -3 s) 20))) (effort-limits -10N*mm 10N*mm))
  (instance cart cart (at (move 0 0 -20)) (slide x s) (effort-limits -10N 10N))
  (instance idler stepped (at (move 0 0 20) (frame-of cart)) (turn z (rad->deg (/ (neg s) 10))))
  (relate clamp idler/a (belt-span (vec (vec -200 -10 0) (vec s -10 0)) (held 50N) 0.7))
  (relate idler/b p1 (belt-span (vec (vec s 20 10) (vec -200 20 10)) (held 50N) 0.7))
  (instance tag clamp (at (move (* 0.5 s) 40 0))))
(assembly root (instance sys (sys {motion})))
(load itq root/sys/idler (torque 0 0 -900N*mm))"#
    );
    use crate::tests::REGISTRY as REG;
    let d = ink_lang::Doc::load_str_in(&REG, &src, "still.ink", std::path::Path::new("."), &[]).unwrap();
    let paths: Vec<String> = ["root/sys/cart", "root/sys/idler", "root/sys/p1"].map(String::from).to_vec();
    crate::build(&d.reloader().unwrap(), "root", [0.0, -9.81, 0.0], 0.0, &paths, true).unwrap()
}

fn worked_out_in_full(m: &super::Model, t: f64, what: &str) -> (super::Moment, super::Moment) {
    let turned = [0.0, -1.0, 0.0, 0.6, 0.0, 0.8, -0.8, 0.0, 0.6, 5.0, -7.0, 11.0];
    let ident = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
    let rows = [[1.0, -2.0, 0.5, 0.0, 0.1, -0.3], [0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];
    let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<u64>>();
    let fast = m.at_once(t);
    crate::tests::FULL.set(true);
    let full = m.at_once(t);
    crate::tests::FULL.set(false);
    for (name, a, b) in [("mass", &fast.mass, &full.mass), ("mass_t", &fast.mass_t, &full.mass_t), ("effort", &fast.effort, &full.effort)] {
        assert_eq!(bits(a), bits(b), "{what} {t}: {name} {a:?} {b:?}");
    }
    for r in 0..m.reactions.len() {
        assert_eq!(fast.mass_w.is_empty(r), full.mass_w.is_empty(r), "{what} {t}: reaction {r}");
        for frame in [&ident, &turned] {
            assert_eq!(bits(&fast.mass_reach(r, frame)), bits(&full.mass_reach(r, frame)), "{what} {t}: reaction {r}");
        }
        assert_eq!(bits(&fast.mass_reach_mapped(r, &rows)), bits(&full.mass_reach_mapped(r, &rows)), "{what} {t}: reaction {r}");
    }
    (fast, full)
}

#[test]
fn a_still_bodys_measures_move_what_they_move_worked_out_in_full() {
    let mut apart = false;
    for motion in ["(* 100 (/ t 1s))", "(* 400 (/ t 1s) (/ t 1s))"] {
        let m = still_model(motion, "(attr density 2.7g/cm3)");
        apart |= m.bodies.iter().any(|b| b.apart) && m.bodies.iter().any(|b| !b.apart);
        for t in [0.0, 0.25] {
            let (fast, full) = worked_out_in_full(&m, t, motion);
            let count = |m: &super::Moment| m.mass_w.entries();
            assert!(count(&fast) < count(&full), "{motion} {t}: {} {}", count(&fast), count(&full));
            assert!(fast.unsolved.is_none(), "{motion} {t}: {:?}", fast.unsolved);
            assert!(fast.mass.iter().all(|x| *x > 0.0 && x.is_finite()), "{motion} {t}: {:?}", fast.mass);
        }
    }
    assert!(apart, "separated bodies and not");
}

#[test]
fn a_still_body_whose_inertia_overflows_is_not_known() {
    let motion = "(* 100 (/ t 1s))";
    let unbounded = |fast: &super::Moment, m: &super::Model, what: &str| {
        let cart = m.bodies.iter().position(|b| b.label.ends_with("/cart")).unwrap();
        let k = m.bodies[cart].of.clone();
        assert!(fast.mass.iter().all(|x| *x == f64::INFINITY), "{what}: {:?}", fast.mass);
        assert!(!k.is_empty(), "{what}");
        for r in k {
            assert_eq!(fast.mass_reach(r, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]), [f64::INFINITY; 6], "{what}: reaction {r}");
        }
    };
    let m = still_model(motion, "(attr density 2.7g/cm3) (attr spin-inertia (* 1g*mm2 (exp 1000)))");
    let cart = m.bodies.iter().position(|b| b.label.ends_with("/cart")).unwrap();
    assert_eq!(m.bodies[cart].inertia[2][2], f64::INFINITY);
    assert!(m.bodies[cart].measure.iter().all(|(dm, dc, di)| dm.is_finite() && dc.iter().chain(di.iter().flatten()).all(|x| x.is_finite())));
    let (fast, _) = worked_out_in_full(&m, 0.25, "spin-inertia");
    unbounded(&fast, &m, "spin-inertia");
    for base in [1e300, 1e305] {
        for first in [true, false] {
            let mut m = still_model(motion, "(attr density 2.7g/cm3)");
            let b = &mut m.bodies[cart];
            let alone: Vec<usize> = (0..b.measure.len()).filter(|&i| b.measure[i].0 == 0.0 && b.measure[i].1 == [0.0; 3]).collect();
            assert!(alone.len() > 1, "{alone:?}");
            b.inertia[0][0] = base;
            let i = if first { alone[0] } else { *alone.last().unwrap() };
            b.measure[i].2[0][0] = f64::MAX;
            let what = format!("{base} first {first}");
            let (fast, _) = worked_out_in_full(&m, 0.25, &what);
            unbounded(&fast, &m, &what);
        }
    }
}

// 1 within a band of 1 of a limit 2^-54 below it reads to nearest as a margin of exactly the band;
// f64::min takes the number over a NaN limit.
#[test]
fn an_effort_against_its_limits_is_rounded_outward() {
    use super::refusal::within;
    let tiny = 2f64.powi(-54);
    assert_eq!(within(1.0, 1.0, tiny, 10.0, 0.0), None);
    assert_eq!(within(1e-17, 1.0, -10.0, 1.0, 0.0), None);
    assert_eq!(within(5.0, 1.0, -10.0, 10.0, 0.0), Some(true));
    assert_eq!(within(0.0, 0.0, f64::NAN, 90.0, 0.0), None);
    assert_eq!(within(0.0, 0.0, -90.0, f64::NAN, 0.0), None);
    assert_eq!(within(f64::NAN, 0.0, -1.0, 1.0, 0.0), None);
    assert_eq!(within(f64::INFINITY, 0.0, -1.0, f64::INFINITY, 0.0), None);
    assert_eq!(within(0.0, f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, 0.0), None);
    assert_eq!(within(1e300, 1e300, f64::NEG_INFINITY, f64::INFINITY, 0.0), Some(true));
    assert_eq!(within(f64::MAX, f64::MAX, f64::NEG_INFINITY, f64::INFINITY, 0.0), Some(true));
    assert_eq!(within(0.0, 0.0, 0.0, 0.0, 0.0), Some(true));
    // Limits of 10 eased by 0.6: 10.5 within 0.2 reaches 10.7, past 10.6.
    assert_eq!(within(10.5, 0.2, -10.0, 10.0, 0.6), None);
    assert_eq!(within(-10.3, 0.2, -10.0, 10.0, 0.6), Some(true));
    assert_eq!(within(10.9, 0.2, -10.0, 10.0, 0.6), Some(false));
    assert_eq!(within(10.5, 0.0, -10.0, 10.0, 0.6), Some(true));
    assert_eq!(within(10.0, 0.2, -10.0, 10.0, f64::NAN), None);
}

// 28.95 N under -9_999_999_999_999_970 N eased by 1e16 N lies 1.05 N inside, but to nearest reads 2 N:
// past the 4% of its peak (1.158 N) a peak between moments may add.
#[test]
fn an_eased_margin_is_rounded_down() {
    use super::refusal::eased_margin;
    let (e, hi, tol) = (28.95, -9_999_999_999_999_970.0, 1e16);
    assert_eq!(hi - e + tol, 2.0, "to nearest");
    let m = eased_margin(e, f64::NEG_INFINITY, hi, tol);
    assert!((0.0..=1.05).contains(&m), "{m}");
    assert_eq!(eased_margin(5.0, -10.0, 10.0, 0.5), 5.5);
    assert_eq!(eased_margin(5.0, f64::NEG_INFINITY, f64::INFINITY, 0.5), f64::INFINITY);
    assert!(eased_margin(5.0, f64::NAN, 10.0, 0.5).is_nan() && eased_margin(f64::NAN, -10.0, 10.0, 0.5).is_nan());
    // Finite operands summed past f64's top round down to it, not up to +Inf.
    assert_eq!(eased_margin(-f64::MAX / 2.0, f64::NEG_INFINITY, f64::MAX, 0.0), f64::MAX);
    assert!([f64::NAN, f64::INFINITY, -1.0].iter().all(|&tol| eased_margin(5.0, -10.0, 10.0, tol).is_nan()));
}

// 1 + 2^-52 eased by 2^-53 is 1 + 2^-51 to nearest, which would meet an effort there.
#[test]
fn an_eased_limit_eases_it_no_more() {
    use super::refusal::eased;
    use ink_core::interval::I;
    let (hi, tol, e) = (1.0 + 2f64.powi(-52), 2f64.powi(-53), 1.0 + 2f64.powi(-51));
    assert_eq!(hi + tol, e, "to nearest");
    assert!(eased(I::point(hi), tol).1 < e);
    assert_eq!(-hi - tol, -e, "to nearest");
    assert!(eased(I::point(-hi), tol).0 > -e);
    assert_eq!(eased(I::new(-1.0, 2.0), 0.5), (1.5, -0.5));
    assert_eq!(eased(I::point(f64::NEG_INFINITY), 0.5).0, f64::NEG_INFINITY);
    assert_eq!(eased(I::point(f64::INFINITY), 0.5).1, f64::INFINITY);
    assert_eq!(eased(I::new(f64::INFINITY, f64::INFINITY), 0.5).0, f64::INFINITY);
    assert_eq!(eased(I::new(f64::NEG_INFINITY, f64::NEG_INFINITY), 0.5).1, f64::NEG_INFINITY);
}

// A benign model with no couplings must initialize `dead_point` to None and leave `coupling_refusals`
// empty: the new field plumbs cleanly through both the unsolved and the normal Moment paths.
#[test]
fn the_preserved_dead_point_defaults_to_none_in_a_healthy_or_unsolved_moment() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body a (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly root (instance a a (at) (slide x (* 10 (/ t 1s)))))"#;
    use crate::tests::REGISTRY as REG;
    let d = ink_lang::Doc::load_str_in(&REG, src, "dp_default.ink", std::path::Path::new("."), &[]).unwrap();
    let m = crate::build(&d.reloader().unwrap(), "root", [0.0, 0.0, -9.81], 0.0, &[], false).unwrap();
    let moment = m.at_once(0.0);
    assert!(moment.dead_point.is_none(), "healthy model must not report a dead point: {:?}", moment.dead_point);
    assert!(moment.coupling.is_none(), "healthy model must not report a coupling refusal: {:?}", moment.coupling);
    assert!(moment.coupling_refusals.is_empty() || moment.coupling_refusals.iter().all(Option::is_none));
}

const LINKS: &str = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn pin (f) (lambda (fa fb sa sb) (relation pin (couple (vec (vec "link" (get f "origin") (get f "x")) (vec "link" (get f "origin") (get f "y"))) 0))))
(fn pin-link (p q) (lambda (fa fb sa sb) (relation pin-link (couple (vec (vec "link" q (unit (- p q)))) 0))))
(body cart (shape (box 10 10 10)) (attr density 1g/cm3))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body small (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body big (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body tag (shape (box 1 1 1)))
(body spring (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly motor (instance rotor rotor) (instance pulley small (at (move 0 0 40))))
(assembly spindle (instance pulley big (at (move 0 0 40))))
(assembly (sled (x 0))
  (instance cart cart (at) (slide x x) (effort-limits -1e9N 1e9N))
  (instance block block (at (move 50 0 0) (frame-of cart)) (slide y 0))
  (relate cart block (pin-link (get (frame-of cart) "origin") (get (frame-of block) "origin"))))
(assembly (drive (a 0))
  (instance m motor (at (move 0 300 0)) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance s spindle (at (move 100 300 0)) (turn z (* 0.5 a)))
  (relate m/pulley s/pulley (belt-drive 10 20 50N 0.5 0.4)))
(assembly held (instance post block) (instance tag tag (at (move 0 0 20))))
(assembly hold
  (instance base block (at (move 0 600 0)))
  (instance h held (at (move 50 600 0)) (slide x 0))
  (relate base h/post (pin-link (get (frame-of base) "origin") (get (frame-of h/post) "origin"))))
(assembly (axis (c 0)) (instance b spring (at (move 0 -300 0)) (slide x c) (stiffness 100N/mm)))
(def r 50) (def l 150)
(body crank (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame pin (at (move 50 0 0))))
(fn phi (x) (acos (/ (- (+ (* x x) (* r r)) (* l l)) (* 2 x r))))
(assembly (ram (x 0))
  (instance piston block (at (move 0 -600 0)) (slide x x) (effort-limits -1e9N 1e9N))
  (instance crank crank (at (move 0 -600 0)) (turn z (rad->deg (phi x))))
  (relate crank piston (pin-link (get (frame-of crank pin) "origin") (get (frame-of piston) "origin"))))"#;

/// The models in `LINKS` under `root`, with a 900 N mm load on the belt's driven pulley.
fn links_model(parts: &str) -> (ink_lang::Doc, super::Model) {
    use crate::tests::REGISTRY as REG;
    let src = format!("{LINKS}\n(assembly root (instance d (drive (* 360 (/ t 1s)))) (instance k (axis 0)) {parts})\n(load spin root/d/s/pulley (torque 0 0 -900N*mm))");
    let d = ink_lang::Doc::load_str_in(&REG, &src, "links.ink", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{} at {}", e.message, e.line));
    let m = crate::build(&d.reloader().unwrap(), "root", [0.0, -9.81, 0.0], 0.0, &[], false).unwrap_or_else(|e| panic!("{}", e.message));
    (d, m)
}

fn coupling_named(m: &super::Model, part: &str) -> usize {
    m.couplings.iter().position(|c| c.name.contains(part)).unwrap_or_else(|| panic!("no coupling {part}"))
}

// A sled's link runs along x to a block on a passive slide along y: the block's balance reads the link through an all-zero
// row, so the link is at a dead point and its loaded joint's balance sits in a component of no lines. That unmet load is
// the link's to refuse: the belt train beside it, which shares nothing with it, keeps its tensions, its loss and its
// effort, and no refusal of the whole mechanism reaches it.
#[test]
fn a_loaded_passive_link_joint_at_a_dead_point_refuses_its_link_not_a_healthy_train() {
    let (_, m) = links_model("(instance s (sled (* 10 (/ t 1s))))");
    let now = m.at_once(0.0);
    let (link, belt) = (coupling_named(&m, "root/s/block"), coupling_named(&m, "belt-drive"));
    assert!(now.coupling.is_none(), "a dead point the link answers for refused the whole mechanism: {:?}", now.coupling);
    let refused = now.coupling_refusals[link].as_deref().unwrap_or("");
    assert!(refused.contains("dead point") && refused.contains("root/s/block"), "{:?}", now.coupling_refusals);
    assert!(now.coupling_refusals[belt].is_none(), "{:?}", now.coupling_refusals);
    let spans = &now.tensions[m.couplings[belt].line_range()];
    assert!(spans.iter().all(|t| t.is_finite() && *t > 0.0), "{spans:?}");
    let a = m.coords.iter().position(|c| c.name == "d.a").unwrap();
    // 900 N mm at the 2 : 1 pulley is 450 at the motor lossless, 900 through a drive of efficiency 0.5.
    assert!((now.effort[a] - 900.0).abs() < 1e-6 && m.refusal(a, &now).is_none(), "{} {:?}", now.effort[a], m.refusal(a, &now));
}

// A held post beside each linkage carries a massless tag, so its balance's reaction is not found and the whole mechanism is
// rolled back before the components are solved, `joint_errors` with it. The linkage's dead point (the sled's link across
// its block's slide, a slider-crank's rod along its crank) is kept through the rollback: `m.coupling` carries the
// sibling's reason, and `modes()` reads the dead point from what was kept.
#[test]
fn a_dead_point_survives_the_early_rollback_a_sibling_balance_forces() {
    for (parts, link) in [("(instance s (sled (* 10 (/ t 1s)))) (instance h hold)", "root/s/block"), ("(instance ram (ram 200)) (instance h hold)", "root/ram/crank")] {
        let (d, m) = links_model(parts);
        let now = m.at_once(0.0);
        let why = now.coupling.as_deref().unwrap_or_default();
        assert!(why.contains("root/h/h") && why.contains("no mass") && !why.contains("dead point"), "{parts}: {why:?}");
        assert!(now.joint_errors.is_empty() && now.tensions.is_empty(), "{parts}: {:?}", now.joint_errors);
        let dead = now.dead_point.as_deref().unwrap_or_else(|| panic!("{parts}: the dead point was lost in the rollback"));
        assert!(dead.contains("dead point") && dead.contains(link), "{parts}: {dead}");
        if link == "root/s/block" {
            let e = crate::model::modes::modes(&d.reloader().unwrap(), "root", 0.0).err().expect("no frequency at a dead point");
            assert!(e.message.contains("dead point") && e.message.contains(link), "{}", e.message);
        }
    }
}

// A refused block's unit move may be infinite: a balance reading its line through 1e-309 moves it past the largest float,
// and its free set's lift with it. A healthy site reads none of that block's lines; taken whole, the lift times the site's
// coefficient of 0 on them is NaN, and its friction's bound would be lost. With the block taken out, and each term the site
// does not read adding nothing, the healthy site's held moment moves by its own block's move alone.
#[test]
fn a_refused_blocks_infinite_lift_leaves_a_healthy_sites_friction_bound_finite() {
    use super::couplings::{along_move, passes_bound, without_refused};
    use crate::couple::Moved;
    let inf = f64::INFINITY;
    let whole = || Moved { dx: vec![1.0, -1.0, inf], off: vec![0.0, 0.0, inf], lifts: vec![(inf, vec![(2, 1.0)]), (3.0, vec![(0, 1.0)])] };
    let healthy = [(0usize, 10.0), (1, -10.0)];
    assert!((inf * 0.0).is_nan(), "the product this guards");
    // |10 x 1 - 10 x -1| = 20 from the least-norm move, 3 x |1 x 10| = 30 from the healthy block's own lift.
    assert_eq!(along_move(&healthy, &whole()), 50.0);
    let cleared = without_refused(whole(), |l| l == 2);
    assert_eq!((cleared.dx.as_slice(), cleared.off.as_slice()), (&[1.0, -1.0, 0.0][..], &[0.0, 0.0, 0.0][..]));
    assert_eq!(cleared.lifts, vec![(0.0, vec![]), (3.0, vec![(0, 1.0)])]);
    let held = along_move(&healthy, &cleared);
    assert_eq!(held, 50.0);
    let bound = passes_bound(&[0.5], &[held], &[vec![]]);
    assert!(bound.iter().all(|x| x.is_finite() && *x > 0.0), "{bound:?}");
}

#[test]
fn adding_or_removing_a_reverse_efficiency_changes_the_step_key() {
    use super::step_key::InputKey;
    let key = |reverse: &str| {
        let src = format!(
            r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 1s)
            (body block (shape (box 50 50 40)) (attr mass 1kg))
            (assembly (lift (a 0))
              (instance m block (at) (turn z a) (effort-limits -10N*mm 10N*mm))
              (instance n block (at (move 0 0 60)) (slide z (* 8 (/ a 360))))
              (relate m n (lead-screw 8 0.4 {reverse} (share 1))))
            (assembly root (instance l (lift 90)))"#
        );
        let doc = crate::tests::doc_in(&src, "lift.ink");
        let m = crate::build(&doc.reloader().unwrap(), "root", [0.0, 0.0, -10.0], 0.0, &[], false).unwrap();
        let key = if ink_kernel::cache::enabled() {
            m.step_key((0.0, 1.0)).expect("cacheable model")
        } else {
            // Check the same model inputs when the test runner disables the cache.
            let mut fp = ink_core::graph::Fingerprint::default();
            m.put(&mut fp);
            fp.value()
        };
        (key, m.at(0.0).effort[0])
    };
    let (estimated, torque) = key("");
    let (given, held) = key("-0.5");
    assert_ne!(estimated, given, "same EB, different holding balance");
    assert!(torque > 12.0 && held.abs() < 1e-9);
    assert_ne!(given, key("-0.4").0);
    assert_eq!(estimated, key("").0);
}
