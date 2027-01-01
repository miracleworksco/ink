use super::cylinder;
use crate::integral::adaptive::{Kept, at_moment, integrate_within, keep, kept, out_of_reach};
use crate::integral::extrude::ExtrudePlan;
use crate::integral::{ACCURACY, BOXES, Until, about, integrate, measured, uniform};
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, mul_o};
use ink_core::tape::Tape;
use std::f64::consts::PI;
use std::sync::Arc;

#[test]
fn measurements_hold_known_volumes_and_moments() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let sq = [x, y, z].map(|a| b.un(UnOp::Square, a));
    let rr = b.bin(BinOp::Add, sq[0], sq[1]);
    let rho = b.un(UnOp::Sqrt, rr);
    let r3 = b.bin(BinOp::Add, rr, sq[2]);
    let len = b.un(UnOp::Sqrt, r3);
    let one = b.c(1.0);
    let ball = b.bin(BinOp::Sub, len, one);
    let (half, az) = (b.c(0.5), b.un(UnOp::Abs, z));
    let (side, ends) = (b.bin(BinOp::Sub, rho, half), b.bin(BinOp::Sub, az, one));
    let cyl = b.bin(BinOp::Max, side, ends);
    let below = b.0.select(z, ball, cyl);
    let nz = b.un(UnOp::Neg, z);
    let above = b.0.select(nz, cyl, ball);
    let (hb, hc) = (2.0 * PI / 15.0, PI / 64.0);
    let jump = [2.0 * PI / 3.0 + PI / 4.0, 0.0, 0.0, -PI / 4.0 + PI / 8.0, hb + hc, hb + hc, hb + PI / 12.0, 0.0, 0.0, 0.0];
    let (lo, hi) = (b.c(0.3), b.c(0.7));
    let (right, left) = (b.bin(BinOp::Sub, x, hi), b.bin(BinOp::Sub, lo, x));
    let faces = b.bin(BinOp::Max, right, left);
    let off = b.c(0.05);
    let moved = b.bin(BinOp::Add, off, faces);
    let k = b.c(-0.5);
    let scaled = b.bin(BinOp::Mul, moved, k);
    let wall = b.un(UnOp::Neg, scaled);
    let wall_want = [0.3, 0.0, 0.0, 0.0, 2.0 * 0.15f64.powi(3) / 3.0, 0.3 / 12.0, 0.3 / 12.0, 0.0, 0.0, 0.0];
    let fl = b.un(UnOp::Floor, x);
    let fr = b.bin(BinOp::Sub, x, fl);
    let u = b.bin(BinOp::Sub, fr, half);
    let au = b.un(UnOp::Abs, u);
    let inner = b.bin(BinOp::Sub, half, au);
    let outer = b.un(UnOp::Abs, inner);
    let fifth = b.c(0.2);
    let teeth = b.bin(BinOp::Sub, outer, fifth);
    let xx: f64 = [(0.0, 0.2), (0.8, 1.2), (1.8, 2.2), (2.8, 3.0)].iter().map(|&(a, c): &(f64, f64)| ((c - 1.5).powi(3) - (a - 1.5).powi(3)) / 3.0).sum();
    let teeth_want = [1.2, 0.0, 0.0, 0.0, xx, 0.1, 0.1, 0.0, 0.0, 0.0];
    let cases = [(below, [-1.1; 3], [1.1; 3], jump), (above, [-1.1; 3], [1.1; 3], jump), (wall, [0.0; 3], [1.0; 3], wall_want), (teeth, [0.0; 3], [3.0, 1.0, 1.0], teeth_want)];
    for (f, lo, hi, want) in cases {
        let t = Arc::new(b.tape(f));
        let m = integrate(&t, &[None], true, &ctx, lo, hi, Until::Moments(ACCURACY));
        for k in 0..10 {
            let slack = 1e-9 * want[0];
            assert!(m.lo[k] - slack <= want[k] && want[k] <= m.hi[k] + slack, "{k}: {} not in [{}, {}]", want[k], m.lo[k], m.hi[k]);
        }
        assert!(m.error(0) <= ACCURACY * want[0], "{m:?}");
    }
    let (d, p) = (4.0, 0.7);
    let thread = b.thread_iso([x, y, z], d, p);
    let t = Arc::new(b.tape(thread));
    let m = integrate(&t, &[None], false, &ctx, [-2.2, -2.2, -0.7], [2.2, 2.2, 0.7], Until::Accuracy(ACCURACY));
    let (major, minor) = (0.5 * d, 0.5 * d - 0.5412659 * p);
    let steps = 200_000;
    let dr = (major - minor) / steps as f64;
    let teeth: f64 = (0..steps)
        .map(|i| {
            let r = minor + (i as f64 + 0.5) * dr;
            let w = 0.375 * p - 0.5 * (r - minor) / 0.8660254;
            2.0 * PI * r * (2.0 * w / p).clamp(0.0, 1.0) * dr
        })
        .sum();
    let v = 1.4 * (PI * minor * minor + teeth);
    assert!(m.lo[0] - 1e-6 * v <= v && v <= m.hi[0] + 1e-6 * v, "{v} not in [{}, {}]", m.lo[0], m.hi[0]);
}

#[test]
fn a_proof_is_given_up_only_where_its_rates_stop_rising() {
    let rim = [(8221, 0.092156, 1.0), (16613, 0.071998, 1.0), (33235, 0.052626, 1.0), (67069, 0.03205, 1.0)];
    assert!(!out_of_reach(&rim[..3], ACCURACY) && !out_of_reach(&rim, ACCURACY));
    let at = |rates: &[f64]| {
        let mut m = vec![(1usize << 13, 0.2, 1.0)];
        for r in rates {
            let &(t, e, _) = m.last().unwrap();
            m.push((2 * t, e * 2f64.powf(-r), 1.0));
        }
        m
    };
    assert!(out_of_reach(&at(&[0.5, 0.48]), ACCURACY));
    assert!(!out_of_reach(&at(&[0.5, 0.55]), ACCURACY) && out_of_reach(&at(&[0.5, 0.48, 0.55]), ACCURACY));
    let past = [(8192, 0.2, 1.0), (16384, 0.2 * 2f64.powf(-0.5), 1.0), (65536, 0.2 * 2f64.powf(-1.45), 1.0)];
    assert!(out_of_reach(&past, ACCURACY));
}

#[test]
fn boxes_left_wider_than_the_res_are_estimated_at_it() {
    let mut b = crate::test_fields::B::new();
    let ball = b.ball(1.0);
    let t = Arc::new(b.tape(ball));
    let ctx = Ctx::new(0.0, vec![]);
    let exact = 4.0 / 3.0 * PI;
    let m = integrate_within(&t, &[None], false, &ctx, [-1.5; 3], [1.5; 3], Until::Res(0.01), 4096, None, false).0;
    assert!(!m.settled && m.lo[0] <= exact && exact <= m.hi[0], "{m:?}");
    let off = (m.sums[0] - exact) / exact;
    assert!(off.abs() < 3e-4, "{off}: {m:?}");
}

#[test]
fn a_tiny_res_on_a_capped_search_is_sampled_within_budget() {
    let mut b = crate::test_fields::B::new();
    let ball = b.ball(1000.0);
    let t = Arc::new(b.tape(ball));
    let m = integrate_within(&t, &[None], false, &Ctx::new(0.0, vec![]), [-1500.0; 3], [1500.0; 3], Until::Res(1e-5), 4096, None, false).0;
    let exact = 4.0 / 3.0 * PI * 1e9;
    assert!(!m.settled && m.lo[0] <= exact && exact <= m.hi[0], "{m:?}");
}

#[test]
fn walls_and_infill_are_proven() {
    let mut b = crate::test_fields::B::new();
    let ball = b.ball(20.0);
    let wall = b.c(1.6);
    let inner = b.bin(BinOp::Add, ball, wall);
    let (sparse, solid) = (b.c(0.2), b.c(1.0));
    let rho = b.0.select(inner, sparse, solid);
    let (shape, rho) = (Arc::new(b.tape(ball)), b.tape(rho));
    let ctx = Ctx::new(0.0, vec![]);
    let m = integrate(&shape, &[Some(&rho), None], false, &ctx, [-20.0; 3], [20.0; 3], Until::Accuracy(ACCURACY));
    let ball = |r: f64| 4.0 / 3.0 * PI * r.powi(3);
    let exact = ball(20.0) - 0.8 * ball(18.4);
    assert!(m.settled && m.sampled.is_none() && m.lo[0] <= exact && exact <= m.hi[0] && m.error(0) <= ACCURACY * m.sums[0], "{m:?}");
    assert!(m.boxes < 60_000, "{} boxes", m.boxes);
}

#[test]
fn moments_are_measured_about_the_body() {
    for c in [[10.0, 20.0, 30.0], [1e8; 3]] {
        let mut b = crate::test_fields::B::new();
        let cube = b.cuboid(c, [1.0; 3]);
        let shape = Arc::new(b.tape(cube));
        let (lo, hi) = (c.map(|v| v - 1.5), c.map(|v| v + 1.5));
        let m = integrate(&shape, &[None], true, &Ctx::new(0.0, vec![]), lo, hi, Until::Accuracy(ACCURACY));
        let want = [8.0, 0.0, 0.0, 0.0, 8.0 / 3.0, 8.0 / 3.0, 8.0 / 3.0, 0.0, 0.0, 0.0];
        assert_eq!(m.about, c);
        for k in 0..10 {
            assert!((m.sums[k] - want[k]).abs() <= 1e-7 && m.lo[k] <= want[k] + 1e-7 && want[k] - 1e-7 <= m.hi[k], "{k}: {m:?}");
        }
    }
}

#[test]
fn a_cylinders_and_a_balls_moments_are_proven_to_the_accuracy() {
    let (r, h) = (7.3, 41.9);
    let (cyl, clo, chi) = cylinder();
    let m = PI * r * r * h;
    let cylinder = (cyl, clo, chi, [m, 0.0, 0.0, 0.0, m * r * r / 4.0, m * r * r / 4.0, m * h * h / 12.0, 0.0, 0.0, 0.0]);
    let mut b = crate::test_fields::B::new();
    let ball = b.ball(10.0);
    let ball = Arc::new(b.tape(ball));
    let v = 4.0 / 3.0 * PI * 1000.0;
    let ball = (ball, [-11.0; 3], [11.0; 3], [v, 0.0, 0.0, 0.0, v * 20.0, v * 20.0, v * 20.0, 0.0, 0.0, 0.0]);
    for (shape, lo, hi, want) in [cylinder, ball] {
        let mass = integrate(&shape, &[None], true, &Ctx::new(0.0, vec![]), lo, hi, Until::Accuracy(ACCURACY));
        let m = integrate(&shape, &[None], true, &Ctx::new(0.0, vec![]), lo, hi, Until::Moments(ACCURACY));
        assert!(mass.error(0) <= ACCURACY * want[0] && mass.boxes < m.boxes, "{} boxes for the mass, {} for its moments", mass.boxes, m.boxes);
        let scale = |k: usize| match k {
            0 | 4..=6 => want[k],
            1..=3 => (want[0] * want[k + 3]).sqrt(),
            _ => [(4, 5), (5, 6), (6, 4)].map(|(i, j)| (want[i] * want[j]).sqrt())[k - 7],
        };
        assert!(m.settled, "{m:?}");
        for k in 0..10 {
            assert!(m.lo[k] <= want[k] && want[k] <= m.hi[k], "{k}: {} not in [{}, {}]", want[k], m.lo[k], m.hi[k]);
            assert!(m.error(k) <= 1.01 * ACCURACY * scale(k), "{k}: {} against {}", m.error(k), ACCURACY * scale(k));
        }
    }
}

#[test]
fn finer_sampling_keeps_the_accuracy_reached_for_a_threaded_blocks_moments() {
    let mut b = crate::test_fields::B::new();
    let xyz = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let thread = b.thread_iso(xyz, 4.0, 0.7);
    let bore = b.un(UnOp::Neg, thread);
    let block = b.cuboid([0.0; 3], [2.5; 3]);
    let part = b.bin(BinOp::Max, block, bore);
    let shape = Arc::new(b.tape(part));
    let m = integrate(&shape, &[None], true, &Ctx::new(0.0, vec![]), [-2.75; 3], [3.75, 2.75, 2.75], Until::Moments(ACCURACY));
    assert_moment_accuracy(&m);
}

fn assert_moment_accuracy(m: &crate::integral::Measured) {
    assert!(m.settled && m.sampled.is_none(), "{m:?}");
    for k in [0, 4, 5, 6] {
        assert!(m.error(k) <= ACCURACY * m.sums[k], "{k}: {m:?}");
    }
    for (k, i, j) in [(1, 0, 4), (2, 0, 5), (3, 0, 6), (7, 4, 5), (8, 5, 6), (9, 6, 4)] {
        assert!(m.error(k) <= ACCURACY * (m.sums[i] * m.sums[j]).sqrt(), "{k}: {m:?}");
    }
}

#[test]
fn a_finished_search_outlasts_paused_ones() {
    let (shape, lo, hi) = cylinder();
    let (ctx, gs) = (Ctx::new(0.0, vec![]), [None, None]);
    let paused = || match integrate_within(&shape, &gs, true, &ctx, lo, hi, Until::Accuracy(ACCURACY), BOXES, None, true).1 {
        Some(k @ Kept::Paused(_)) => k,
        _ => panic!("its search was not paused"),
    };
    let done = integrate(&shape, &gs, true, &ctx, lo, hi, Until::Moments(ACCURACY));
    let key = 0x6b65_7074_u128 << 96;
    keep(key, Kept::Done(done.clone()));
    keep(key + 1, paused());
    keep(key + 2, paused());
    let first = kept(key);
    let _ = (kept(key + 1), kept(key + 2));
    assert!(matches!(&first, Some(Kept::Done(m)) if format!("{m:?}") == format!("{done:?}")), "the first body's answer was not kept");
}

#[test]
fn moments_go_on_from_the_volumes_search() {
    let (shape, lo, hi) = cylinder();
    let (ctx, gs) = (Ctx::new(0.0, vec![]), [None, None]);
    for a in [ACCURACY, 2e-3, 5e-4, 1e-4] {
        let own = |until| integrate(&shape, &gs, true, &ctx, lo, hi, until);
        let (volume, kept) = integrate_within(&shape, &gs, true, &ctx, lo, hi, Until::Accuracy(a), BOXES, None, true);
        assert_eq!(format!("{volume:?}"), format!("{:?}", own(Until::Accuracy(a))));
        let resumed = match kept {
            Some(Kept::Paused(p)) => Some(p),
            Some(Kept::Done(m)) => {
                assert_eq!(format!("{m:?}"), format!("{:?}", own(Until::Moments(a))));
                continue;
            }
            None => panic!("its search was not kept"),
        };
        let (moments, again) = integrate_within(&shape, &gs, true, &ctx, lo, hi, Until::Moments(a), BOXES, resumed, true);
        assert!(again.is_none() && moments.boxes > volume.boxes, "{} boxes, then {}", volume.boxes, moments.boxes);
        assert_eq!(format!("{moments:?}"), format!("{:?}", own(Until::Moments(a))));
    }
}

#[test]
fn moments_first_preserves_the_mass_round_and_its_accuracy() {
    let (shape, lo, hi) = cylinder();
    let ctx = Ctx::new(0.0, vec![]);
    let ask = |until| measured(&shape, &[None, None], true, &ctx, lo, hi, until);
    let own = |until| integrate(&shape, &[None, None], true, &ctx, lo, hi, until);
    let moments = ask(Until::Moments(ACCURACY));
    let before = crate::cache::here().0;
    let mass = ask(Until::Accuracy(ACCURACY));
    if crate::cache::enabled() {
        assert_eq!(crate::cache::here(), (before, true), "the mass answer should already be on disk");
    }
    assert!(mass.boxes < moments.boxes);
    assert_eq!(format!("{moments:?}"), format!("{:?}", own(Until::Moments(ACCURACY))));
    assert_eq!(format!("{mass:?}"), format!("{:?}", own(Until::Accuracy(ACCURACY))));
    let tighter = Until::Accuracy(ACCURACY / 2.0);
    assert_eq!(format!("{:?}", ask(tighter)), format!("{:?}", own(tighter)));
}

#[test]
fn kept_search_does_not_collide_across_param_slots() {
    let cyl_param = |p_r: u32, p_h: Option<u32>| -> Arc<Tape> {
        let mut b = crate::test_fields::B::new();
        let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
        let (xx, yy) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y));
        let rr = b.bin(BinOp::Add, xx, yy);
        let r = b.un(UnOp::Sqrt, rr);
        let rp = b.v(Var::Param(p_r));
        let side = b.bin(BinOp::Sub, r, rp);
        let ends = match p_h {
            Some(k) => {
                let hp = b.v(Var::Param(k));
                let az = b.un(UnOp::Abs, z);
                b.bin(BinOp::Sub, az, hp)
            }
            None => b.slab(z, 5.1, 41.9 / 2.0),
        };
        let cyl = b.bin(BinOp::Max, side, ends);
        Arc::new(b.tape(cyl))
    };
    let (lo, hi) = ([-8.0, -8.0, 5.1 - 21.5], [8.0, 8.0, 5.1 + 21.5]);
    let gs = [None, None];
    let a = 2e-3;
    let (ta, tb) = (cyl_param(0, None), cyl_param(1, None));
    let (ctx_a, ctx_b) = (Ctx::new(0.0, vec![7.3]), Ctx::new(0.0, vec![0.0, 7.3]));
    let _ = measured(&ta, &gs, true, &ctx_a, lo, hi, Until::Accuracy(a));
    let _ = measured(&tb, &gs, true, &ctx_b, lo, hi, Until::Accuracy(a));
    let ma = measured(&ta, &gs, true, &ctx_a, lo, hi, Until::Moments(a));
    assert_eq!(format!("{ma:?}"), format!("{:?}", integrate(&ta, &gs, true, &ctx_a, lo, hi, Until::Moments(a))));
    let _ = measured(&tb, &gs, true, &ctx_b, lo, hi, Until::Accuracy(a));
    let _ = measured(&ta, &gs, true, &ctx_a, lo, hi, Until::Accuracy(a));
    let mb = measured(&tb, &gs, true, &ctx_b, lo, hi, Until::Moments(a));
    assert_eq!(format!("{mb:?}"), format!("{:?}", integrate(&tb, &gs, true, &ctx_b, lo, hi, Until::Moments(a))));
    let (lo2, hi2) = ([-8.0, -8.0, -21.5], [8.0, 8.0, 21.5]);
    let (tc, td) = (cyl_param(0, Some(1)), cyl_param(1, Some(0)));
    let (ctx_c, ctx_d) = (Ctx::new(0.0, vec![7.3, 20.95]), Ctx::new(0.0, vec![20.95, 7.3]));
    let _ = measured(&tc, &gs, true, &ctx_c, lo2, hi2, Until::Accuracy(a));
    let _ = measured(&td, &gs, true, &ctx_d, lo2, hi2, Until::Accuracy(a));
    let mc = measured(&tc, &gs, true, &ctx_c, lo2, hi2, Until::Moments(a));
    assert_eq!(format!("{mc:?}"), format!("{:?}", integrate(&tc, &gs, true, &ctx_c, lo2, hi2, Until::Moments(a))));
}

#[test]
fn a_moving_shape_is_worked_out_once_and_measured_where_it_is() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z, t) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z), b.v(Var::T));
    let mut off = t;
    for _ in 0..50 {
        let s = b.un(UnOp::Sin, off);
        off = b.bin(BinOp::Add, s, t);
    }
    let dx = b.bin(BinOp::Sub, x, off);
    let [xx, yy, zz] = [dx, y, z].map(|v| b.un(UnOp::Square, v));
    let rr = b.bin(BinOp::Add, xx, yy);
    let rr = b.bin(BinOp::Add, rr, zz);
    let (r, three) = (b.un(UnOp::Sqrt, rr), b.c(3.0));
    let ball = b.bin(BinOp::Sub, r, three);
    let moving = Arc::new(b.tape(ball));
    let over = Ctx { t_span: Some((0.2, 0.9)), ..Ctx::new(0.2, vec![]) };
    assert!(Arc::ptr_eq(&at_moment(&moving, &over), &moving), "over a span it still moves");
    for t in [0.2, 0.9] {
        let ctx = Ctx::new(t, vec![]);
        assert!(at_moment(&moving, &ctx).len() < 20, "its formulas of t are asked again in every box");
        let place = (0..50).fold(t, |x: f64, _| x.sin() + t);
        let m = measured(&moving, &[None, None], true, &ctx, [-9.0; 3], [9.0; 3], Until::Moments(ACCURACY));
        let v = 36.0 * PI;
        assert!(m.lo[0] <= v && v <= m.hi[0] && m.settled, "{m:?}");
        assert!(m.lo[1] <= v * place && v * place <= m.hi[1] && (m.sums[1] / m.sums[0] - place).abs() < 0.02, "{place}: {m:?}");
    }
}

#[test]
fn a_shape_at_its_jump_in_time_is_one_of_its_two_sides() {
    // A block that goes 30 mm in each beat of 0.1 s and starts again: at 0.5 s, 5 beats to their rounding, the block is at
    // one end or the other, never between.
    let mut b = crate::test_fields::B::new();
    let (x, y, z, t, beat, far) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z), b.v(Var::T), b.c(0.1), b.c(30.0));
    let n = b.bin(BinOp::Div, t, beat);
    let whole = b.un(UnOp::Floor, n);
    let part = b.bin(BinOp::Sub, n, whole);
    let off = b.bin(BinOp::Mul, part, far);
    let dx = b.bin(BinOp::Sub, x, off);
    let [sx, sy, sz] = [dx, y, z].map(|v| b.slab(v, 0.0, 5.0));
    let block = b.max3(sx, sy, sz);
    let block = Arc::new(b.tape(block));
    let ctx = Ctx::new(0.5, vec![]);
    assert!(Arc::ptr_eq(&at_moment(&block, &ctx), &block), "it is held between its sides");
    assert!(at_moment(&block, &Ctx::new(0.43, vec![])).len() < block.len(), "clear of its jump it is worked out once");
    let m = measured(&block, &[None], true, &ctx, [-6.0; 3], [36.0, 6.0, 6.0], Until::Accuracy(ACCURACY));
    let centre = m.about[0] + m.sums[1] / m.sums[0];
    assert!(centre.abs() < 0.1 || (centre - 30.0).abs() < 0.1, "{centre}: {m:?}");
}

#[test]
fn a_uniform_density_is_a_factor() {
    let (shape, lo, hi) = cylinder();
    let mut b = crate::test_fields::B::new();
    let p = b.v(Var::Param(0));
    let rho = b.tape(p);
    let x = b.v(Var::X);
    let graded = b.bin(BinOp::Add, p, x);
    let graded = b.tape(graded);
    let ctx = Ctx::new(0.0, vec![2.7]);
    let until = Until::Moments(ACCURACY);
    let m = uniform(&shape, &[Some(&rho), None], true, &ctx, lo, hi, until).expect("a param is the same everywhere");
    let own = measured(&shape, &[None, None], true, &ctx, lo, hi, until);
    let (r, h) = (7.3, 41.9);
    let v = PI * r * r * h;
    let mass = 2.7 * v;
    let want = [mass, 0.0, 0.0, 0.0, mass * r * r / 4.0, mass * r * r / 4.0, mass * h * h / 12.0, 0.0, 0.0, 0.0, v];
    for k in 0..11 {
        let w = if k < 10 { mul_o(I::point(2.7), I::new(own.lo[k], own.hi[k])) } else { I::new(own.lo[k], own.hi[k]) };
        assert!(m.lo[k] == w.lo && m.hi[k] == w.hi && m.lo[k] <= want[k] && want[k] <= m.hi[k], "{k}: {} not in [{}, {}]", want[k], m.lo[k], m.hi[k]);
        assert!(m.lo[k] <= m.sums[k] && m.sums[k] <= m.hi[k], "{k}: {m:?}");
    }
    assert!(m.error(0) <= ACCURACY * mass, "{m:?}");
    assert!(uniform(&shape, &[Some(&graded), None], true, &ctx, lo, hi, until).is_none());
}

#[test]
fn a_box_weighs_what_it_is() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (sx, sy, sz) = (b.slab(x, 0.3, 50.0), b.slab(y, 0.1, 50.0), b.slab(z, 0.7, 50.0));
    let xy = b.bin(BinOp::Emax, sx, sy);
    let cube = b.bin(BinOp::Emax, xy, sz);
    let shape = Arc::new(b.tape(cube));
    let m = integrate(&shape, &[None], false, &Ctx::new(0.0, vec![]), [-51.0; 3], [52.0; 3], Until::Accuracy(ACCURACY));
    assert!((m.sums[0] / 1e6 - 1.0).abs() < 1e-6, "{m:?}");
}

#[test]
fn lazy_surface_estimates_under_res_match_eager_estimates() {
    // Sphere with hole (exercises branches, moments, uniform & graded density, and finer pass).
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (xx, yy, zz) = (b.bin(BinOp::Mul, x, x), b.bin(BinOp::Mul, y, y), b.bin(BinOp::Mul, z, z));
    let xy = b.bin(BinOp::Add, xx, yy);
    let r2 = b.bin(BinOp::Add, xy, zz);
    let r = b.un(UnOp::Sqrt, r2);
    let rad = b.c(2.0);
    let sph = b.bin(BinOp::Sub, r, rad);
    let rc = b.un(UnOp::Sqrt, xy);
    let hr = b.c(0.7);
    let hole = b.bin(BinOp::Sub, hr, rc);
    let shape_root = b.bin(BinOp::Max, sph, hole);
    let shape = Arc::new(b.tape(shape_root));
    let mut bg = crate::test_fields::B::new();
    let gx = bg.v(Var::X);
    let three = bg.c(3.0);
    let dens_root = bg.bin(BinOp::Add, gx, three);
    let dens = bg.tape(dens_root);
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, hi) = ([-2.5; 3], [2.5; 3]);

    // Compare Until::Res output directly against surface_and_finer consistency.
    for &(moments, with_dens) in &[(false, false), (true, false), (true, true)] {
        let gs: Vec<Option<&Tape>> = if with_dens { vec![Some(&dens)] } else { vec![None] };
        let m = integrate(&shape, &gs, moments, &ctx, lo, hi, Until::Res(0.8));
        assert!(m.lo[0] <= m.sums[0] && m.sums[0] <= m.hi[0], "{m:?}");
        // Reference via tight accuracy must overlap certified bounds and sit close to estimate.
        let exact = integrate(&shape, &gs, moments, &ctx, lo, hi, Until::Accuracy(1e-3));
        for k in 0..m.sums.len() {
            assert!(m.lo[k] <= exact.hi[k] && exact.lo[k] <= m.hi[k], "component {k} disjoint: res={:?}..{:?} exact={:?}..{:?}", m.lo[k], m.hi[k], exact.lo[k], exact.hi[k]);
        }
    }
}

#[test]
fn piecewise_extrusion_bounds_hold_exact_volume_and_all_moments() {
    // Asymmetric stepped flange + shaft + off-center through-bore along Z:
    //   Layer 1: z in [1.0, 4.0], disk centered at (1.5, -0.5), R1 = 6.0, minus hole at (2.5, 0.5), Rh = 1.5
    //   Layer 2: z in [4.0, 11.0], disk centered at (1.5, -0.5), R2 = 3.5, minus same hole at (2.5, 0.5), Rh = 1.5
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (cx1, cy1) = (b.c(1.5), b.c(-0.5));
    let dx = b.bin(BinOp::Sub, x, cx1);
    let dy = b.bin(BinOp::Sub, y, cy1);
    let (dx2, dy2) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, dy));
    let r2_main = b.bin(BinOp::Add, dx2, dy2);
    let r_main = b.un(UnOp::Sqrt, r2_main);
    let (r1, r2) = (b.c(6.0), b.c(3.5));
    let (dr1, s1) = (b.bin(BinOp::Sub, r_main, r1), b.slab(z, 2.5, 1.5));
    let (dr2, s2) = (b.bin(BinOp::Sub, r_main, r2), b.slab(z, 7.5, 3.5));
    let d1 = b.bin(BinOp::Emax, dr1, s1);
    let d2 = b.bin(BinOp::Emax, dr2, s2);
    let body = b.bin(BinOp::Min, d1, d2);
    let (hcx, hcy) = (b.c(2.5), b.c(0.5));
    let hx = b.bin(BinOp::Sub, x, hcx);
    let hy = b.bin(BinOp::Sub, y, hcy);
    let (hx2, hy2) = (b.un(UnOp::Square, hx), b.un(UnOp::Square, hy));
    let r2_hole = b.bin(BinOp::Add, hx2, hy2);
    let r_hole = b.un(UnOp::Sqrt, r2_hole);
    let rh = b.c(1.5);
    let (drh, sh) = (b.bin(BinOp::Sub, r_hole, rh), b.slab(z, 6.0, 8.0));
    let hole = b.bin(BinOp::Emax, drh, sh);
    let neg_hole = b.un(UnOp::Neg, hole);
    let root = b.bin(BinOp::Max, body, neg_hole);
    let shape = Arc::new(b.tape(root));

    let (lo, hi) = ([-6.0, -8.0, 0.0], [9.0, 7.0, 12.0]);
    let ctx = Ctx::new(0.0, vec![]);
    let plan = ExtrudePlan::detect(&shape, &[None], &ctx, lo, hi, Until::Moments(ACCURACY)).expect("stepped part must factor along Z");
    assert_eq!(plan.axis, 2);
    assert!(plan.slabs.len() >= 2, "expected multiple slabs, got {}", plan.slabs.len());

    // Analytic moments of a disk (cx, cy, r) extruded over [z0, z1] about `o`.
    let o = about(lo, hi);
    let disk_moments = |cx: f64, cy: f64, r: f64, z0: f64, z1: f64| -> [f64; 10] {
        let a = PI * r * r;
        let (dx, dy) = (cx - o[0], cy - o[1]);
        let (u0, u1) = (z0 - o[2], z1 - o[2]);
        let i0 = z1 - z0;
        let i1 = 0.5 * i0 * (u0 + u1);
        let i2 = (u1.powi(3) - u0.powi(3)) / 3.0;
        let a_x = a * dx;
        let a_y = a * dy;
        let a_xx = a * (dx * dx + 0.25 * r * r);
        let a_yy = a * (dy * dy + 0.25 * r * r);
        let a_xy = a * dx * dy;
        [a * i0, a_x * i0, a_y * i0, a * i1, a_xx * i0, a_yy * i0, a * i2, a_xy * i0, a_y * i1, a_x * i1]
    };
    let m1 = disk_moments(1.5, -0.5, 6.0, 1.0, 4.0);
    let m2 = disk_moments(1.5, -0.5, 3.5, 4.0, 11.0);
    let mh = disk_moments(2.5, 0.5, 1.5, 1.0, 11.0);
    let want: [f64; 10] = std::array::from_fn(|k| m1[k] + m2[k] - mh[k]);

    let m = integrate(&shape, &[None], true, &ctx, lo, hi, Until::Moments(ACCURACY));
    assert!(m.settled, "{m:?}");
    for k in 0..10 {
        assert!(m.lo[k] <= want[k] && want[k] <= m.hi[k], "moment {k}: exact {} not in [{}, {}]", want[k], m.lo[k], m.hi[k]);
        assert!(m.lo[k] <= m.sums[k] && m.sums[k] <= m.hi[k], "moment {k}: est {} outside bounds [{}, {}]", m.sums[k], m.lo[k], m.hi[k]);
    }
    assert!(m.error(0) <= ACCURACY * want[0]);

    // Pause at Accuracy and resume at Moments must match direct Moments bit-for-bit.
    let (vol_m, kept) = integrate_within(&shape, &[None, None], true, &ctx, lo, hi, Until::Accuracy(2e-3), BOXES, None, true);
    let direct_vol = integrate(&shape, &[None, None], true, &ctx, lo, hi, Until::Accuracy(2e-3));
    assert_eq!(format!("{vol_m:?}"), format!("{direct_vol:?}"));
    let direct_mom = integrate(&shape, &[None, None], true, &ctx, lo, hi, Until::Moments(2e-3));
    match kept {
        Some(Kept::Paused(p)) => {
            let (resumed_m, _) = integrate_within(&shape, &[None, None], true, &ctx, lo, hi, Until::Moments(2e-3), BOXES, Some(p), true);
            assert_eq!(format!("{resumed_m:?}"), format!("{direct_mom:?}"));
        }
        Some(Kept::Done(dm)) => assert_eq!(format!("{dm:?}"), format!("{direct_mom:?}")),
        None => panic!("expected paused or done search"),
    }
}

#[test]
fn non_extruded_chamfered_shape_falls_back_to_3d_soundly() {
    // A cube with a 45-degree chamfer mixing x and z: extruded along Y only.
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (sx, sy, sz) = (b.slab(x, 0.0, 2.0), b.slab(y, 0.0, 2.0), b.slab(z, 0.0, 2.0));
    let xy = b.bin(BinOp::Max, sx, sy);
    let cube = b.bin(BinOp::Max, xy, sz);
    let xz = b.bin(BinOp::Add, x, z);
    let three = b.c(3.0);
    let chamfer = b.bin(BinOp::Sub, xz, three);
    let root = b.bin(BinOp::Max, cube, chamfer);
    let shape = Arc::new(b.tape(root));
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, hi) = ([-3.0; 3], [3.0; 3]);
    assert!(ExtrudePlan::detect(&shape, &[None], &ctx, lo, hi, Until::Accuracy(ACCURACY)).is_some_and(|p| p.axis == 1));
    // Now add a chamfer mixing y and z as well: none of X, Y, Z is piecewise extruded.
    let mut b2 = crate::test_fields::B::new();
    let (x, y, z) = (b2.v(Var::X), b2.v(Var::Y), b2.v(Var::Z));
    let (sx, sy, sz) = (b2.slab(x, 0.0, 2.0), b2.slab(y, 0.0, 2.0), b2.slab(z, 0.0, 2.0));
    let xy = b2.bin(BinOp::Max, sx, sy);
    let cube = b2.bin(BinOp::Max, xy, sz);
    let (xz, yz, three) = (b2.bin(BinOp::Add, x, z), b2.bin(BinOp::Add, y, z), b2.c(3.0));
    let c1 = b2.bin(BinOp::Sub, xz, three);
    let c2 = b2.bin(BinOp::Sub, yz, three);
    let m1 = b2.bin(BinOp::Max, cube, c1);
    let root2 = b2.bin(BinOp::Max, m1, c2);
    let shape2 = Arc::new(b2.tape(root2));
    assert!(ExtrudePlan::detect(&shape2, &[None], &ctx, lo, hi, Until::Accuracy(ACCURACY)).is_none());
    let m = integrate(&shape2, &[None], false, &ctx, lo, hi, Until::Accuracy(1e-3));
    assert!(m.settled && m.lo[0] <= m.sums[0] && m.sums[0] <= m.hi[0]);
}

#[test]
fn tagless_memo_and_dedup_none_match_direct_integrate() {
    let (shape, lo, hi) = cylinder();
    let mut b = crate::test_fields::B::new();
    let cyl = b.cylinder_z(7.3, 41.9, 5.1);
    let tagged_id = b.0.tag("body", cyl);
    let tagged = Arc::new(b.tape(tagged_id));
    let ctx = Ctx::new(0.0, vec![]);
    let m_plain = measured(&shape, &[None], true, &ctx, lo, hi, Until::Accuracy(ACCURACY));
    let m_tagged = measured(&tagged, &[None, None], true, &ctx, lo, hi, Until::Accuracy(ACCURACY));
    let direct = integrate(&shape, &[None, None], true, &ctx, lo, hi, Until::Accuracy(ACCURACY));
    assert_eq!(m_plain.sums[0], m_tagged.sums[0]);
    assert_eq!(m_tagged.sums[0], m_tagged.sums[10]);
    assert_eq!(format!("{m_tagged:?}"), format!("{direct:?}"));
}

#[test]
fn a_known_volume_does_not_settle_unresolved_moments() {
    let mut b = crate::test_fields::B::new();
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let sum = b.bin(BinOp::Add, x, y);
    let one = b.c(1.0);
    let face = b.bin(BinOp::Sub, sum, one);
    let shape = Arc::new(b.tape(face));
    let ask = |until| integrate_within(&shape, &[None], true, &Ctx::new(0.0, vec![]), [0.; 3], [1.; 3], until, 1, None, false).0;
    let mass = ask(Until::Accuracy(ACCURACY));
    assert!(mass.settled && mass.error(0) <= ACCURACY * mass.sums[0], "{mass:?}");
    let tensor = ask(Until::Moments(ACCURACY));
    assert!(!tensor.settled && tensor.unsettled().unwrap().contains("moments"), "{tensor:?}");
}

#[test]
fn a_density_gradient_needs_more_than_the_volume_of_a_full_box() {
    // Integrate 2 + x on the cube [-1,1]^3. Its mass is known immediately.
    // The box can split in x alone, leaving y and z straddling zero.
    let mut b = crate::test_fields::B::new();
    let full = b.c(-1.0);
    let (x, two) = (b.v(Var::X), b.c(2.0));
    let rho = b.bin(BinOp::Add, x, two);
    let (t, r) = (Arc::new(b.tape(full)), b.tape(rho));
    let m = integrate(&t, &[Some(&r)], true, &Ctx::new(0.0, vec![]), [-1.0; 3], [1.0; 3], Until::Moments(ACCURACY));
    assert_moment_accuracy(&m);
    let square = 16.0 / 3.0;
    for (i, value) in [16.0, 8.0 / 3.0, 0.0, 0.0, square, square, square, 0.0, 0.0, 0.0].into_iter().enumerate() {
        assert!(m.lo[i] <= value && value <= m.hi[i], "{i}: {m:?}");
    }
}

#[test]
fn a_density_gradient_on_part_of_a_box_keeps_the_clipped_moments() {
    // A slab on -1/4 <= x <= 3/4 in [-1,1]^3 with density 2 + z/100.
    // z and xz change sign but their density-weighted integrals are nonzero.
    let mut b = crate::test_fields::B::new();
    let (x, z, two, slope) = (b.v(Var::X), b.v(Var::Z), b.c(2.0), b.c(0.01));
    let slab = b.slab(x, 0.25, 0.5);
    let dz = b.bin(BinOp::Mul, z, slope);
    let rho = b.bin(BinOp::Add, two, dz);
    let (shape, density) = (Arc::new(b.tape(slab)), b.tape(rho));
    let ctx = Ctx::new(0.0, vec![]);
    let m = integrate_within(&shape, &[Some(&density)], true, &ctx, [-1.0; 3], [1.0; 3], Until::Moments(ACCURACY), crate::search::BATCH, None, false).0;
    assert_moment_accuracy(&m);
    for (i, value) in [8.0, 2.0, 0.0, 1.0 / 75.0, 7.0 / 6.0, 8.0 / 3.0, 8.0 / 3.0, 0.0, 0.0, 1.0 / 300.0].into_iter().enumerate() {
        assert!(m.lo[i] <= value && value <= m.hi[i], "{i}: {m:?}");
    }
}
