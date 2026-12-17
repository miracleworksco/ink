use super::{grid_count, same_slopes, volume_test, xorshift};
use crate::integral::bounds::{box_volume, branch_volume, every_value, has_sign_join, joins, over_slopes};
use crate::integral::clipping::{ROUNDING, bounded_slope_volume, cut, slope_volume, uniform_sum_below};
use crate::integral::sampling::{centroid, combined, fraction, shares_with};
use crate::integral::{ACCURACY, Until, integrate};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad, eval_interval_grad_every};
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, add_o, sub_o};
use ink_core::tape::BOTH;
use std::sync::Arc;

#[test]
fn a_sign_join_is_found_through_a_positive_scale() {
    let mut b = crate::test_fields::B::new();
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let join = b.bin(BinOp::Min, x, y);
    let neg = b.un(UnOp::Neg, join);
    for (k, found) in [(2.0, true), (0.5, true), (0.0, false), (-2.0, false)] {
        let k = b.c(k);
        for f in [b.bin(BinOp::Mul, k, join), b.bin(BinOp::Mul, join, k), b.bin(BinOp::Mul, k, neg)] {
            assert_eq!(has_sign_join(&b.tape(f)), found, "{:?}", b.tape(f).ssa);
        }
    }
    let by_x = b.bin(BinOp::Mul, x, join);
    assert!(!has_sign_join(&b.tape(by_x)));
    assert!(has_sign_join(&b.tape(join)));
}

#[test]
fn a_shared_edge_reads_its_gradients_in_one_pass() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let xy = b.bin(BinOp::Max, x, y);
    let xz = b.bin(BinOp::Max, x, z);
    let field = b.bin(BinOp::Min, xy, xz);
    let tape = b.tape(field);
    let pts: Vec<_> = (0..73).map(|i| [i as f64 / 32.0 - 1.0, 0.25, -0.25]).collect();
    let ctx = Ctx::new(0.0, vec![]);
    let sides = [1.0; 3];
    let got = shares_with(&tape, &pts, sides, 3, |roots| {
        assert_eq!(roots.len(), 5);
        let g = ink_core::eval::eval_grads_at(&tape, &ctx, &pts, roots);
        for (&i, row) in roots.iter().zip(&g) {
            assert_eq!(*row, ink_core::eval::eval_grads(&tape.cone(i), &ctx, &pts));
        }
        g
    });
    let gradients = |f| ink_core::eval::eval_grads(&b.tape(f), &ctx, &pts);
    let [x, y, z, xy, xz] = [x, y, z, xy, xz].map(gradients);
    let leaf = |g| {
        let f = fraction(g, sides);
        let (c, v) = centroid(g, sides, f);
        (f, c, v)
    };
    for (i, got) in got.iter().enumerate() {
        let a = combined(leaf(&x[i]), leaf(&y[i]), &x[i], &y[i], true);
        let b = combined(leaf(&x[i]), leaf(&z[i]), &x[i], &z[i], true);
        assert_eq!(*got, combined(a, b, &xy[i], &xz[i], false));
    }
}

#[test]
fn a_boxs_bounds_hold_its_material() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let sphere = b.ball(3.0);
    let (k, h) = (b.c(0.3), b.c(0.7));
    let (kx, hy) = (b.bin(BinOp::Mul, k, x), b.bin(BinOp::Mul, h, y));
    let plane = b.bin(BinOp::Add, kx, hy);
    let plane = b.bin(BinOp::Sub, plane, z);
    let f = b.c(5.0);
    let (fx, fy) = (b.bin(BinOp::Mul, f, x), b.bin(BinOp::Mul, f, y));
    let (sx, sy) = (b.un(UnOp::Sin, fx), b.un(UnOp::Sin, fy));
    let crate_ = b.bin(BinOp::Mul, sx, sy);
    let ctx = Ctx::new(0.0, vec![]);
    let mut rnd = xorshift(12345);
    for f in [sphere, plane, crate_] {
        let t = Arc::new(b.tape(f));
        for _ in 0..300 {
            let c: V3 = std::array::from_fn(|_| 6.0 * rnd() - 3.0);
            let w: V3 = std::array::from_fn(|_| 0.05 + 1.5 * rnd());
            let bx: [I; 3] = std::array::from_fn(|k| I::new(c[k] - w[k] / 2.0, c[k] + w[k] / 2.0));
            let Some(got) = volume_test(&t, &ctx, bx) else { continue };
            let (counted, slack) = grid_count(&t, &ctx, bx, w);
            let (est, lo, hi) = (got.share[0], got.share[1], got.share[2]);
            assert!(lo - slack <= counted && counted <= hi + slack, "{bx:?}: {lo} {hi}, counted {counted}");
            assert!(lo <= est && est <= hi && (est - counted).abs() <= (hi - lo).max(slack), "{bx:?}: {est} in {lo} {hi}, counted {counted}");
        }
    }
}

#[test]
fn a_boxs_bounds_from_its_terms_hold_its_material() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let mut rnd = xorshift(987654321);
    let ctx = Ctx::new(0.0, vec![]);
    fn leaf(b: &mut crate::test_fields::B, [x, y, z]: [ink_core::graph::NodeId; 3], kind: usize, r: &mut dyn FnMut() -> f64) -> ink_core::graph::NodeId {
        let mut c = |b: &mut crate::test_fields::B, lo: f64, hi: f64| b.c(lo + (hi - lo) * r());
        match kind {
            0 => {
                let (a, e, f, d) = (c(b, -1.0, 1.0), c(b, -1.0, 1.0), c(b, -1.0, 1.0), c(b, -1.0, 1.0));
                let (ax, ey, fz) = (b.bin(BinOp::Mul, a, x), b.bin(BinOp::Mul, e, y), b.bin(BinOp::Mul, f, z));
                let s = b.bin(BinOp::Add, ax, ey);
                let s = b.bin(BinOp::Add, s, fz);
                b.bin(BinOp::Sub, s, d)
            }
            1 | 2 => {
                let (cx, cy, cz, rad) = (c(b, -2.0, 2.0), c(b, -2.0, 2.0), c(b, -2.0, 2.0), c(b, 0.5, 2.5));
                let (dx, dy, dz) = (b.bin(BinOp::Sub, x, cx), b.bin(BinOp::Sub, y, cy), b.bin(BinOp::Sub, z, cz));
                let (dx, dy, dz) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, dy), b.un(UnOp::Square, dz));
                let s = b.bin(BinOp::Add, dx, dy);
                let s = if kind == 1 { b.bin(BinOp::Add, s, dz) } else { s };
                let s = b.un(UnOp::Sqrt, s);
                b.bin(BinOp::Sub, s, rad)
            }
            3 => {
                let (f, k) = (b.c(3.0), c(b, -0.5, 0.5));
                let (fx, fy) = (b.bin(BinOp::Mul, f, x), b.bin(BinOp::Mul, f, y));
                let (sx, sy) = (b.un(UnOp::Sin, fx), b.un(UnOp::Sin, fy));
                let s = b.bin(BinOp::Mul, sx, sy);
                b.bin(BinOp::Sub, s, k)
            }
            4 => b.thread_iso([x, y, z], 6.0, 1.0),
            _ => b.thread_iso([x, y, z], 4.0, 0.3),
        }
    }
    fn tree(b: &mut crate::test_fields::B, at: [ink_core::graph::NodeId; 3], depth: u32, r: &mut dyn FnMut() -> f64) -> ink_core::graph::NodeId {
        let pick = (r() * 12.0) as usize;
        if depth == 0 || pick >= 10 {
            let kind = (r() * 6.0) as usize;
            return leaf(b, at, kind, r);
        }
        let u = tree(b, at, depth - 1, r);
        match pick {
            0 | 1 => {
                let v = tree(b, at, depth - 1, r);
                b.bin(if pick == 0 { BinOp::Max } else { BinOp::Min }, u, v)
            }
            2 => {
                let v = tree(b, at, depth - 1, r);
                b.bin(BinOp::Emax, u, v)
            }
            3 => b.un(UnOp::Neg, u),
            8 => {
                let n = b.c(1.2 * r() - 0.6);
                match (r() * 3.0) as usize {
                    0 => b.bin(BinOp::Add, n, u),
                    1 => b.bin(BinOp::Sub, u, n),
                    _ => b.bin(BinOp::Sub, n, u),
                }
            }
            9 => {
                let n = b.c(if r() < 0.5 { -(0.3 + 2.0 * r()) } else { 0.3 + 2.0 * r() });
                match (r() * 3.0) as usize {
                    0 => b.bin(BinOp::Mul, n, u),
                    1 => b.bin(BinOp::Mul, u, n),
                    _ => b.bin(BinOp::Div, u, n),
                }
            }
            7 => {
                let (v, cond) = (tree(b, at, depth - 1, r), tree(b, at, depth - 1, r));
                b.0.select(cond, u, v)
            }
            _ => {
                let a = b.c(if pick == 6 { -(0.2 + r()) } else { 0.2 + r() });
                let m = b.un(UnOp::Abs, u);
                let m = b.bin(BinOp::Mul, a, m);
                let q = if pick == 5 { tree(b, at, depth - 1, r) } else { b.c(-0.3 * r()) };
                let q2 = b.c(0.5);
                let q = b.bin(BinOp::Mul, q2, q);
                if r() < 0.5 { b.bin(BinOp::Add, m, q) } else { b.bin(BinOp::Sub, q, m) }
            }
        }
    }
    let (mut tested, mut tighter) = (0, 0);
    for _ in 0..60 {
        let f = tree(&mut b, [x, y, z], 3, &mut rnd);
        let t = Arc::new(b.tape(f));
        for _ in 0..40 {
            let c: V3 = std::array::from_fn(|_| 5.0 * rnd() - 2.5);
            let w: V3 = std::array::from_fn(|_| 0.05 + 1.2 * rnd());
            let bx: [I; 3] = std::array::from_fn(|k| I::new(c[k] - w[k] / 2.0, c[k] + w[k] / 2.0));
            let Some(got) = volume_test(&t, &ctx, bx) else { continue };
            let (counted, slack) = grid_count(&t, &ctx, bx, w);
            let (lo, hi) = (got.share[1], got.share[2]);
            assert!(lo - slack <= counted && counted <= hi + slack, "{bx:?}: {lo} {hi}, counted {counted}");
            tested += 1;
            let whole = box_volume(bx);
            let mut ch = vec![BOTH; t.len()];
            eval_interval(&t, &ctx, bx, Some(&mut ch));
            let sub = t.narrowed_much(&ch);
            let (l, h) = slope_volume(eval_interval(&sub, &ctx, bx.map(|x| I::point(x.mid())), None), eval_interval_grad(&sub, &ctx, bx).d, bx);
            tighter += (hi - lo < 0.9 * (h.min(whole.hi) - l.max(0.0))) as usize;
        }
    }
    assert!(tested > 500 && tighter > tested / 20, "{tested} boxes, {tighter} tighter");
    let wall = b.slab(x, 0.31, 0.1);
    let got = volume_test(&Arc::new(b.tape(wall)), &ctx, [I::new(0.0, 1.0); 3]).unwrap();
    assert!((got.share[1] - 0.2).abs() < 1e-6 && (got.share[2] - 0.2).abs() < 1e-6, "{:?}", got.share);
    let (cond, ball) = (b.c(2.0), leaf(&mut b, [x, y, z], 1, &mut || 0.5));
    let cond = b.bin(BinOp::Sub, y, cond);
    let picked = b.0.select(cond, wall, ball);
    let got = volume_test(&Arc::new(b.tape(picked)), &ctx, [I::new(0.0, 1.0); 3]).unwrap();
    assert!((got.share[1] - 0.2).abs() < 1e-6 && (got.share[2] - 0.2).abs() < 1e-6, "{:?}", got.share);
    let (lo, hi) = (b.c(0.3), b.c(0.7));
    let (right, left) = (b.bin(BinOp::Sub, x, hi), b.bin(BinOp::Sub, lo, x));
    let faces = b.bin(BinOp::Max, right, left);
    let off = b.c(0.05);
    let moved = b.bin(BinOp::Add, off, faces);
    let two = b.c(2.0);
    let wall = b.bin(BinOp::Mul, two, moved);
    let minus = b.c(-0.25);
    let flipped = b.bin(BinOp::Mul, minus, wall);
    let outside = b.un(UnOp::Neg, flipped);
    let quarter = b.c(-4.0);
    let over = b.bin(BinOp::Div, flipped, quarter);
    let inner = b.c(0.1);
    let shell = b.bin(BinOp::Sub, faces, inner);
    let negated = b.un(UnOp::Neg, faces);
    let thin = b.bin(BinOp::Sub, inner, negated);
    let half = b.c(0.5);
    let halved = b.bin(BinOp::Div, faces, half);
    let halved = b.bin(BinOp::Add, halved, inner);
    // Each a wall between two faces a box holds: measured together, to its volume.
    for (f, (lo, hi)) in [(wall, (0.3, 0.3)), (outside, (0.3, 0.3)), (over, (0.3, 0.3)), (shell, (0.6, 0.6)), (thin, (0.2, 0.2)), (halved, (0.3, 0.3))] {
        let got = volume_test(&Arc::new(b.tape(f)), &ctx, [I::new(0.0, 1.0); 3]).unwrap();
        assert!((got.share[1] - lo).abs() < 1e-6 && (got.share[2] - hi).abs() < 1e-6, "{lo} {hi}: {:?}", got.share);
    }
    let half = b.c(0.5);
    let (u, v) = (b.bin(BinOp::Sub, x, half), b.bin(BinOp::Sub, y, half));
    let corner = b.bin(BinOp::Emax, u, v);
    let r = b.c(0.2);
    let round = b.bin(BinOp::Sub, corner, r);
    let got = volume_test(&Arc::new(b.tape(round)), &ctx, [I::new(0.5, 0.7), I::new(0.5, 0.7), I::new(0.0, 1.0)]).unwrap();
    let disc = std::f64::consts::PI * 0.04 / 4.0;
    assert!(got.share[1] <= disc && disc <= got.share[2], "{disc}: {:?}", got.share);
}

#[test]
fn a_tiny_field_is_bounded_as_any() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let sum = b.bin(BinOp::Add, x, y);
    let sum = b.bin(BinOp::Add, sum, z);
    let shift = b.c(4e-9);
    let plane = b.bin(BinOp::Sub, sum, shift);
    let scale = b.c(1e-100);
    let f = b.bin(BinOp::Mul, scale, plane);
    let shape = Arc::new(b.tape(f));
    let m = integrate(&shape, &[None], false, &Ctx::new(0.0, vec![]), [-2e-8; 3], [2e-8; 3], Until::Accuracy(ACCURACY));
    let (side, d) = (4e-8f64, 4e-9f64);
    let (u, c) = (d + 1.5 * side, side);
    let simplex = |t: f64| if t > 0.0 { t.powi(3) / 6.0 } else { 0.0 };
    let below = simplex(u) - 3.0 * simplex(u - c) + 3.0 * simplex(u - 2.0 * c) - simplex(u - 3.0 * c);
    assert!((below / 3.67786667e-23 - 1.0).abs() < 1e-6, "{below}");
    assert!(m.lo[0] <= below && below <= m.hi[0], "{m:?}");
}

#[test]
fn a_box_cut_by_a_plane_is_bounded_both_ways() {
    let h = [I::point(1.0), I::point(2.0), I::point(0.5)];
    for (r, a) in [(-0.3, [1.0, 0.5, -2.0]), (0.2, [-1.0, -0.25, 0.0]), (-1.0, [0.0, 0.0, 1.0]), (-0.7, [0.3, 0.2, 1e-6])] {
        let (up, down) = (cut(r, a, h, true), cut(r, a, h, false));
        let k = 200;
        let mut count = 0usize;
        for i in 0..k {
            for j in 0..k {
                for l in 0..k {
                    let u = [(i as f64 + 0.5) / k as f64, 2.0 * (j as f64 + 0.5) / k as f64, 0.5 * (l as f64 + 0.5) / k as f64];
                    count += (r + a[0] * u[0] + a[1] * u[1] + a[2] * u[2] < 0.0) as usize;
                }
            }
        }
        let grid = count as f64 / (k * k * k) as f64;
        assert!(down <= up && up - down <= 3e-3 && (down - 1e-2..=up + 1e-2).contains(&grid), "{r} {a:?}: {down} {up} counted {grid}");
    }
}

#[test]
fn slopes_read_from_every_value_are_the_fields_own() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z, t) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z), b.v(Var::T));
    let k = b.c(0.7);
    let kx = b.bin(BinOp::Mul, x, k);
    let fl = b.un(UnOp::Floor, kx);
    let teeth = b.bin(BinOp::Sub, kx, fl);
    let half = b.c(0.5);
    let teeth = b.bin(BinOp::Sub, teeth, half);
    let teeth = b.un(UnOp::Abs, teeth);
    let slab = b.slab(y, 0.25, 1.5);
    let body = b.bin(BinOp::Max, slab, teeth);
    let (xx, zz) = (b.bin(BinOp::Mul, x, x), b.bin(BinOp::Mul, z, z));
    let r2 = b.bin(BinOp::Add, xx, zz);
    let r = b.un(UnOp::Sqrt, r2);
    let r0 = b.c(2.0);
    let bore = b.bin(BinOp::Sub, r0, r);
    let angle = b.bin(BinOp::Atan2, y, x);
    let s = b.un(UnOp::Sin, angle);
    let tt = b.bin(BinOp::Sub, t, half);
    let picked = b.0.select(tt, s, bore);
    let joined = b.bin(BinOp::Max, body, picked);
    let block = b.cuboid([3.0, -1.0, 0.5], [1.0, 2.0, 0.75]);
    let shape = b.bin(BinOp::Min, joined, block);
    let p = b.c(3.0);
    let q = b.bin(BinOp::Div, x, p);
    let fq = b.un(UnOp::Floor, q);
    let m = b.bin(BinOp::Mul, p, fq);
    let rem = b.bin(BinOp::Sub, x, m);
    let one = b.c(1.0);
    let rem = b.bin(BinOp::Sub, rem, one);
    let notched = b.bin(BinOp::Max, shape, rem);
    let (plain, remainder) = (b.tape(shape), b.tape(notched));
    assert!(joins(&plain) && plain.remainders.is_empty() && !plain.jumps.is_empty());
    assert!(!remainder.remainders.is_empty());
    let mut forked = 0;
    for tape in [&plain, &remainder] {
        for at in [0.0, 1.0] {
            let ctx = Ctx::new(at, vec![]);
            for i in 0..400usize {
                let w = 0.001 * 1.7f64.powi((i % 17) as i32);
                let c: V3 = std::array::from_fn(|k| ((i * (7 + 3 * k)) % 23) as f64 * 0.37 - 4.0);
                let bx: [I; 3] = std::array::from_fn(|k| I::new(c[k] - w * (1.0 + k as f64 * 0.3), c[k] + w));
                let every = every_value(tape, &ctx, bx);
                let want = eval_interval_grad(tape, &ctx, bx).d;
                let got = over_slopes(tape, &ctx, bx, Some(&every));
                assert!(same_slopes(got, want), "box {bx:?} at t = {at}: {got:?}, not {want:?}");
                forked += ((bx[0].lo * 0.7).floor() != (bx[0].hi * 0.7).floor()) as usize;
            }
        }
    }
    assert!(forked > 50, "boxes straddling a floor: {forked}");
    let mut b = crate::test_fields::B::new();
    let x = b.v(Var::X);
    let fl = b.un(UnOp::Floor, x);
    let (y, z) = (b.v(Var::Y), b.v(Var::Z));
    let (yy, zz) = (b.bin(BinOp::Mul, y, y), b.bin(BinOp::Mul, z, z));
    let m = b.bin(BinOp::Add, yy, zz);
    let (a1, a2) = (b.bin(BinOp::Sub, x, fl), b.bin(BinOp::Sub, m, fl));
    let a = b.bin(BinOp::Sub, a1, a2);
    let r = b.un(UnOp::Sqrt, m);
    let half = b.c(0.5);
    let r = b.bin(BinOp::Sub, r, half);
    let a = b.bin(BinOp::Sub, a, r);
    let floor = b.c(-10.0);
    let f = b.bin(BinOp::Max, a, floor);
    let tape = b.tape(f);
    let j = tape.jumps[0] as usize;
    assert!(tape.remainders.is_empty() && tape.jumps.len() == 1 && tape.rejoin(j) > j + 1);
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [I::new(0.5, 1.5), I::new(-0.2, 0.2), I::new(-0.2, 0.2)];
    let want = eval_interval_grad(&tape, &ctx, bx).d;
    let got = over_slopes(&tape, &ctx, bx, Some(&every_value(&tape, &ctx, bx)));
    assert!(same_slopes(got, want) && want[1].hi.is_finite(), "{got:?}, not {want:?}");
}

#[test]
fn slopes_of_a_value_one_side_forks_too_deep_are_the_fields_own() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z, t) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z), b.v(Var::T));
    let k = b.un(UnOp::Floor, t);
    let half = b.c(0.5);
    let hk = b.bin(BinOp::Mul, half, k);
    let yk = b.bin(BinOp::Add, y, hk);
    let j = b.un(UnOp::Floor, yk);
    let fz = b.un(UnOp::Floor, z);
    let wz = b.bin(BinOp::Sub, z, fz);
    let q = b.bin(BinOp::Sub, wz, half);
    let q = b.un(UnOp::Abs, q);
    let tk = b.bin(BinOp::Sub, t, k);
    let tkj = b.bin(BinOp::Sub, tk, j);
    let five = b.c(5.0);
    let m = b.bin(BinOp::Max, q, five);
    let mj = b.bin(BinOp::Add, m, j);
    let mjk = b.bin(BinOp::Add, mj, k);
    let n = b.un(UnOp::Neg, mjk);
    let a = b.bin(BinOp::Sub, tkj, n);
    let nq = b.un(UnOp::Neg, q);
    let f = b.bin(BinOp::Sub, a, nq);
    let f = b.bin(BinOp::Sub, f, x);
    let c = b.c(5.5);
    let f = b.bin(BinOp::Sub, f, c);
    let tape = Arc::new(b.tape(f));
    assert!(joins(&tape) && tape.remainders.is_empty());
    let mut ctx = Ctx::new(1.0, vec![]);
    ctx.t_span = Some((0.5, 1.5));
    let (lo, hi) = ([0.5, -0.125, 0.875], [1.5, 0.125, 1.125]);
    let bx: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let want = eval_interval_grad(&tape, &ctx, bx).d;
    let every = every_value(&tape, &ctx, bx);
    assert!(!every.1 && !same_slopes(every.0[every.0.len() - 1].d, want) && want[2].hi.is_finite(), "{:?}, {want:?}", every.0[every.0.len() - 1].d);
    let got = over_slopes(&tape, &ctx, bx, Some(&every));
    assert!(same_slopes(got, want), "{got:?}, not {want:?}");
    let m = integrate(&tape, &[None], false, &ctx, lo, hi, Until::Res(0.125));
    assert!(m.boxes == 60 && m.lo[0] > 0.0029 && m.hi[0] > m.lo[0], "{m:?}");
}

#[test]
fn a_scaled_levels_outward_rounding_holds_a_face_within_an_ulp() {
    let mut b = crate::test_fields::B::new();
    let y = b.v(Var::Y);
    let c0 = b.c(-0.20884869992002497);
    let d = b.bin(BinOp::Sub, c0, y);
    let a = b.un(UnOp::Abs, d);
    let c1 = b.c(0.2);
    let a = b.bin(BinOp::Sub, a, c1);
    let c2 = b.c(-0.3);
    let u = b.bin(BinOp::Sub, c2, a);
    let one = b.c(1.0);
    let u = b.bin(BinOp::Mul, one, u);
    let s = b.c(-0.7);
    let u = b.bin(BinOp::Mul, u, s);
    let o = b.c(0.1);
    let f = b.bin(BinOp::Sub, u, o);
    let t = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [I::new(-0.60962223379161, 0.4113131371240162), I::new(-0.25170584277805796, -0.251705842777058), I::new(-0.5379447097820087, -0.196442600827631)];
    let vol = box_volume(bx);
    assert!(joins(&t));
    let got = branch_volume(&t, &ctx, bx, vol, eval_interval_grad_every(&t, &ctx, bx));
    let exact = 3.831035593e-14;
    assert!(got.lo <= exact && exact <= got.hi, "{got:?} misses {exact}");
}

#[test]
fn collapsed_slope_pass_and_uniform_sum_ulp_edge_stay_sound() {
    // Test uniform_sum_below when s exceeds total by a few ULPs (regression for u = total - s < 0 in m == 2).
    for &(c, s) in &[([1.0, 1.0, 0.0], 2.0 + 4.0 * f64::EPSILON), ([1.0, 0.5, 0.0], 1.5 + 2.0 * f64::EPSILON), ([1.0, 0.5, 0.25], 1.75 + 2.0 * f64::EPSILON)] {
        let lo = uniform_sum_below::<false>(c, s);
        let hi = uniform_sum_below::<true>(c, s);
        assert!(lo >= 1.0 - 2.0 * ROUNDING && hi == 1.0, "c={c:?} s={s}: lo={lo} hi={hi}");
    }
    // Test slope_volume with 0, 1, 2, and 3 constant-slope axes against exact plane cuts and dense sampling.
    let bx = [I::new(-0.3, 0.9), I::new(0.1, 1.4), I::new(-1.2, -0.2)];
    let vol = box_volume(bx);
    let cases: &[([I; 3], I)] = &[
        ([I::point(1.0), I::point(0.0), I::point(0.0)], I::point(0.15)),
        ([I::point(-0.7), I::point(0.4), I::point(0.0)], I::point(-0.2)),
        ([I::point(0.6), I::point(-0.8), I::point(0.3)], I::point(0.05)),
        ([I::point(0.5), I::new(-0.4, 0.2), I::point(-0.3)], I::new(-0.1, 0.05)),
        ([I::new(-0.5, 0.5), I::new(-0.2, 0.6), I::new(-0.3, 0.3)], I::point(0.0)),
        ([I::point(1.0), I::ENTIRE, I::point(0.0)], I::point(0.0)),
    ];
    for &(d, fc) in cases {
        let got = bounded_slope_volume(fc, d, bx, vol);
        assert!(got.lo >= 0.0 && got.lo <= got.hi && got.hi <= vol.hi, "d={d:?} fc={fc:?}: {got:?}");
        if d.iter().all(|x| x.is_finite()) {
            // Compare against direct 8-octant `cut` sum (the uncollapsed reference).
            let c = bx.map(|x| x.mid());
            let above: [I; 3] = std::array::from_fn(|k| sub_o(I::point(bx[k].hi), I::point(c[k])));
            let below: [I; 3] = std::array::from_fn(|k| sub_o(I::point(c[k]), I::point(bx[k].lo)));
            let ref_pass = |r: f64, upper: bool| -> f64 {
                let mut acc = I::point(0.0);
                for oct in 0..8usize {
                    let sign = |k: usize| (oct >> k) & 1 == 1;
                    let h: [I; 3] = std::array::from_fn(|k| if sign(k) { above[k] } else { below[k] });
                    let a: [f64; 3] = std::array::from_fn(|k| match (sign(k), upper) {
                        (true, true) => d[k].lo,
                        (true, false) => d[k].hi,
                        (false, true) => -d[k].hi,
                        (false, false) => -d[k].lo,
                    });
                    acc = add_o(acc, I::point(cut(r, a, h, upper)));
                }
                if upper { acc.hi } else { acc.lo }
            };
            let (ref_lo, ref_hi) = (ref_pass(fc.hi, false).max(0.0), ref_pass(fc.lo, true).min(vol.hi));
            // Collapsed constant axes are strictly tighter or equal within rounding (<= 1e-5 * vol).
            assert!(got.lo <= ref_hi + 1e-5 * vol.hi && got.hi + 1e-5 * vol.hi >= ref_lo, "d={d:?} got={got:?} ref=[{ref_lo}, {ref_hi}]");
            if d.iter().all(|x| x.lo == x.hi) && fc.lo == fc.hi {
                // Exact flat face: got.hi - got.lo must be tiny.
                assert!(got.hi - got.lo <= 1e-5 * vol.hi, "flat face too wide: {got:?}");
            }
        } else {
            assert_eq!(got.lo, 0.0);
            assert_eq!(got.hi, vol.hi);
        }
    }
    // Subnormal flat-axis cross section must still round outward (never understate volume).
    let sub_bx = [I::new(0.0, 2f64.powi(-537)), I::new(0.0, 9.0 * 2f64.powi(-539)), I::new(-2f64.powi(99), 2f64.powi(99))];
    let sub_vol = box_volume(sub_bx);
    let sub_got = bounded_slope_volume(I::point(-1.0), [I::point(0.0), I::point(0.0), I::new(-2f64.powi(100), 2f64.powi(100))], sub_bx, sub_vol);
    assert!(sub_got.hi >= 2.25 * 2f64.powi(-974), "subnormal flat cross-section understated: {sub_got:?}");
}
