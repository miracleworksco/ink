//! How tight and how sound the gradient bounds are: periodic seams, helical
//! threads, atan2, remainders, opposite-sign min and max, and seams across params.

use crate::eval::Ctx;
use crate::graph::{Graph, Var};
use crate::tape::Tape;

#[test]
fn symbolic_n_floor_seam_proves_periodic_continuity_past_64_periods() {
    use crate::eval::{GradTimeCache, eval_interval_grad};
    use crate::graph::{BinOp, UnOp};
    use crate::interval::{self, I};

    // Periodic tooth wave `abs(u - 5*floor(u/5) - 2.5)` where `u = x + 100*t`, t in [0, 10] (200 periods > RUN=64).
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let t = g.var(Var::T);
    let speed = g.constant(100.0);
    let vt = g.mul(speed, t);
    let u = g.add(x, vt);
    let pitch = g.constant(5.0);
    let q = g.bin(BinOp::Div, u, pitch);
    let fl = g.un(UnOp::Floor, q);
    let mult = g.mul(pitch, fl);
    let rem = g.sub(u, mult);
    let half = g.constant(2.5);
    let centered = g.sub(rem, half);
    let wave = g.un(UnOp::Abs, centered);
    let tape = Tape::new(&g, wave);

    let ctx0 = Ctx::new(0.0, vec![]);
    let mut ctx_all = ctx0.clone();
    ctx_all.t = 5.0;
    ctx_all.t_span = Some((0.0, 10.0));
    let bx = [I::new(0.0, 3.0), I::point(0.0), I::point(0.0)];

    // Symbolic N proves continuity across all 200 integer seams in a single eval.
    let grad = eval_interval_grad(&tape, &ctx_all, bx);
    let lip = interval::lipschitz(&grad);
    assert!(lip.is_finite() && lip <= 1.01, "expected finite periodic Lipschitz <= 1, got {lip} ({grad:?})");

    // GradTimeCache matches eval_interval_grad across sub-slices too.
    let mut cache = GradTimeCache::new(&tape, &ctx0, bx);
    for (a, b) in [(0.0f64, 10.0f64), (0.0, 1.0), (3.5, 4.5)] {
        let mut c = ctx0.clone();
        c.t = a.midpoint(b);
        c.t_span = Some((a, b));
        let g_cached = cache.eval(&c);
        let g_direct = eval_interval_grad(&tape, &c, bx);
        assert!(g_cached.v.lo <= g_direct.v.lo && g_cached.v.hi >= g_direct.v.hi);
        let lc = interval::lipschitz(&g_cached);
        assert!(lc.is_finite() && lc <= 1.01, "cached slice [{a},{b}] got {lc}");
    }

    // Soundness check: discontinuous `floor(x)` is NOT continuous across seams and stays unbounded.
    let mut g_bad = Graph::new();
    let xb = g_bad.var(Var::X);
    let flb = g_bad.un(UnOp::Floor, xb);
    let tape_bad = Tape::new(&g_bad, flb);
    let grad_bad = eval_interval_grad(&tape_bad, &ctx0, [I::new(0.0, 200.0), I::point(0.0), I::point(0.0)]);
    assert!(!interval::lipschitz(&grad_bad).is_finite(), "raw floor must remain unbounded, got {grad_bad:?}");
}

#[test]
fn helical_thread_ray_bounds_stay_finite_and_sound_across_cuts_crests_and_axis() {
    use crate::eval::{eval_grad, eval_interval, eval_interval_grad, eval_point};
    use crate::graph::{BinOp, UnOp};
    use crate::interval::{self, I};

    // Exact `thread-iso` field graph for an M5 x 0.8 external helical thread:
    //   r = sqrt(x^2 + y^2), th = atan2(y, x),
    //   q = z / pitch - th / TAU, u = q - floor(q),
    //   wave = 1 - 2 * abs(u - 0.5),
    //   raw = max(r - r_major, r - (r_minor + depth * wave)),
    //   f = lipschitz(slope, raw, frame(x, y, z)).
    let pitch = 0.8f64;
    let r_major = 2.5f64;
    let r_minor = 2.066_987_298_107_781_f64;
    let depth = r_major - r_minor;
    // Exact analytical Lipschitz bound of this helical profile away from r=0 (and clamped on axis by outer max/r).
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (x2, y2) = (g.mul(x, x), g.mul(y, y));
    let r2 = g.add(x2, y2);
    let r = g.un(UnOp::Sqrt, r2);
    let th = g.bin(BinOp::Atan2, y, x);
    let p_c = g.constant(pitch);
    let deg = g.un(UnOp::Deg, th);
    let c360 = g.constant(360.0);
    let turns = g.bin(BinOp::Div, deg, c360);
    let zp = g.bin(BinOp::Div, z, p_c);
    let q = g.sub(turns, zp);
    let fl = g.un(UnOp::Floor, q);
    let u = g.sub(q, fl);
    let half = g.constant(0.5);
    let centered = g.sub(u, half);
    let tri = g.un(UnOp::Abs, centered);
    let two = g.constant(2.0);
    let one = g.constant(1.0);
    let two_tri = g.mul(two, tri);
    let wave = g.sub(one, two_tri);
    let d_c = g.constant(depth);
    let d_wave = g.mul(d_c, wave);
    let rmin_c = g.constant(r_minor);
    let r_prof = g.add(rmin_c, d_wave);
    let helical = g.sub(r, r_prof);
    let rmaj_c = g.constant(r_major);
    let cyl = g.sub(r, rmaj_c);
    let raw = g.bin(BinOp::Max, cyl, helical);
    let slope_c = g.constant(1.8);
    let bounded = g.lipschitz(raw, slope_c);

    let tape_raw = Tape::new(&g, raw);
    let tape = Tape::new(&g, bounded);
    let ctx = Ctx::new(0.0, vec![]);

    // 1. Ray crossing atan2 branch cut (x < 0, y straddling 0) on the raw unwrapped helix.
    let bx_cut = [I::new(-2.45, -2.15), I::new(-0.15, 0.15), I::new(0.1, 0.3)];
    let g_cut = eval_interval_grad(&tape_raw, &ctx, bx_cut);
    assert!(g_cut.d.iter().all(|d| d.is_finite()), "atan2 cut must stay finite: {g_cut:?}");
    assert!(interval::lipschitz(&g_cut).is_finite() && interval::lipschitz(&g_cut) < 3.0, "got {g_cut:?}");

    // 2. Axial ray piercing 100 thread crests & roots (floor seams > 64) on the raw unwrapped helix.
    let bx_axial = [I::point(2.3), I::point(0.0), I::new(0.0, 80.0)];
    let g_axial = eval_interval_grad(&tape_raw, &ctx, bx_axial);
    assert!(g_axial.d[2].is_finite() && g_axial.d[2].lo >= -1.2 && g_axial.d[2].hi <= 1.2, "axial slope blown up: {g_axial:?}");
    let v_axial = eval_interval(&tape_raw, &ctx, bx_axial, None);
    assert!(v_axial.lo >= -0.3 && v_axial.hi <= 0.3, "unit remainder should keep value tight: {v_axial:?}");

    // 3. Radial ray piercing the thread axis (r = 0) with the lipschitz wrapper: global Lipschitz
    //    bound stays finite (`<= slope`) so `rate_along` stays bounded without clobbering formula `d`.
    let bx_axis = [I::new(-3.0, 3.0), I::point(0.0), I::point(0.4)];
    let g_axis = eval_interval_grad(&tape, &ctx, bx_axis);
    let l_axis = interval::lipschitz(&g_axis);
    assert!(l_axis.is_finite() && l_axis <= 1.81, "axis Lipschitz must be bounded by promise: {g_axis:?}");

    // 4. Soundness check: verify directional derivative & value bounds enclose dense point gradients and secants.
    for &(bx, t) in &[(bx_cut, &tape_raw), (bx_axial, &tape_raw), (bx_axis, &tape)] {
        let gv = eval_interval_grad(t, &ctx, bx);
        let iv = eval_interval(t, &ctx, bx, None);
        let mut pts = Vec::new();
        for ix in 0..5 {
            for iy in 0..5 {
                for iz in 0..5 {
                    let at = |r: I, k: usize| r.lo + (r.hi - r.lo) * (k as f64 / 4.0);
                    pts.push([at(bx[0], ix), at(bx[1], iy), at(bx[2], iz)]);
                }
            }
        }
        for &p in &pts {
            let v = eval_point(t, &ctx, p);
            assert!(iv.contains(v), "iv {iv:?} missed {v} at {p:?}");
            assert!(gv.v.contains(v), "gv.v {:?} missed {v} at {p:?}", gv.v);
            // Away from the exact axis singularity, check analytical point gradient too.
            if p[0] * p[0] + p[1] * p[1] > 1e-6 {
                let d = eval_grad(t, &ctx, p);
                for k in 0..3 {
                    assert!(gv.d[k].contains(d[k + 1]), "gv.d[{k}] {:?} missed {} at {p:?}", gv.d[k], d[k + 1]);
                }
            }
        }
        // Secant check along each non-degenerate axis.
        let l_bound = interval::lipschitz(&gv);
        for axis in 0..3 {
            if bx[axis].lo == bx[axis].hi {
                continue;
            }
            for step in 0..8 {
                let mut p = [bx[0].lo.midpoint(bx[0].hi), bx[1].lo.midpoint(bx[1].hi), bx[2].lo.midpoint(bx[2].hi)];
                let a = bx[axis].lo + (bx[axis].hi - bx[axis].lo) * (step as f64 / 8.0);
                let b = bx[axis].lo + (bx[axis].hi - bx[axis].lo) * ((step + 1) as f64 / 8.0);
                p[axis] = a;
                let fa = eval_point(t, &ctx, p);
                p[axis] = b;
                let fb = eval_point(t, &ctx, p);
                let sec = (fb - fa) / (b - a);
                assert!(sec >= gv.d[axis].lo - 1e-12 && sec <= gv.d[axis].hi + 1e-12, "secant {sec} outside {:?} on axis {axis}", gv.d[axis]);
                assert!(sec.abs() <= l_bound + 1e-12, "|secant| {} > L {l_bound}", sec.abs());
            }
        }
    }
}

#[test]
fn d_atan2_bivariate_bounds_beat_naive_div_and_enclose_partials() {
    use crate::graph::UnOp;
    use crate::interval::{self, I};

    let cases = [(I::new(-2.0, 2.0), I::new(0.25, 2.0)), (I::new(0.2, 3.0), I::new(-3.0, 3.0)), (I::new(-1.5, 1.5), I::new(-2.5, -0.3))];
    for (y, x) in cases {
        let got = interval::d_atan2(y, x, [I::point(0.0), I::point(1.0), I::point(0.0)], [I::point(1.0), I::point(0.0), I::point(0.0)]).expect("away from origin");
        let r2 = interval::add_o(interval::un(UnOp::Square, y), interval::un(UnOp::Square, x));
        let naive_dx = -interval::div_o(y, r2);
        let naive_dy = interval::div_o(x, r2);
        // Strictly tighter than naive division by r^2 on at least one partial.
        let got_w = (got[0].hi - got[0].lo) + (got[1].hi - got[1].lo);
        let naive_w = (naive_dx.hi - naive_dx.lo) + (naive_dy.hi - naive_dy.lo);
        assert!(got_w < 0.5 * naive_w, "expected >2x tighter d_atan2: got {got:?} vs naive [{naive_dx:?}, {naive_dy:?}]");
        for iy in 0..=20 {
            let yv = if iy == 20 { y.hi } else { y.lo + (y.hi - y.lo) * (iy as f64 / 20.0) };
            for ix in 0..=20 {
                let xv = if ix == 20 { x.hi } else { x.lo + (x.hi - x.lo) * (ix as f64 / 20.0) };
                let d2 = xv * xv + yv * yv;
                assert!(got[0].contains(-yv / d2), "dx {:?} missed {} at ({xv},{yv})", got[0], -yv / d2);
                assert!(got[1].contains(xv / d2), "dy {:?} missed {} at ({xv},{yv})", got[1], xv / d2);
            }
        }
    }
}

#[test]
fn unit_and_shifted_remainders_tighten_and_enclose_floats_and_reals() {
    use crate::eval::{eval_interval, eval_interval_grad, eval_point};
    use crate::graph::UnOp;
    use crate::interval::I;

    // 1. Unit remainder `x - floor(x)` -> [0, 1]
    let mut g1 = Graph::new();
    let x1 = g1.var(Var::X);
    let fl1 = g1.un(UnOp::Floor, x1);
    let r1 = g1.sub(x1, fl1);
    let t1 = Tape::new(&g1, r1);
    assert!(!t1.unit_remainders.is_empty());

    // 2. Shifted polar fold `x - floor(x + 0.5)` -> [-0.5, 0.5] (+ float rounding)
    let mut g2 = Graph::new();
    let x2 = g2.var(Var::X);
    let half = g2.constant(0.5);
    let shifted = g2.add(x2, half);
    let fl2 = g2.un(UnOp::Floor, shifted);
    let r2 = g2.sub(x2, fl2);
    let t2 = Tape::new(&g2, r2);
    assert!(!t2.unit_remainders.is_empty());

    let ctx = Ctx::new(0.0, vec![]);
    let bx_multi = [I::new(-50.0, 50.0), I::point(0.0), I::point(0.0)];
    let v1 = eval_interval(&t1, &ctx, bx_multi, None);
    let vg1 = eval_interval_grad(&t1, &ctx, bx_multi).v;
    assert_eq!(v1, I::new(0.0, 1.0));
    assert_eq!(vg1, I::new(0.0, 1.0));

    let v2 = eval_interval(&t2, &ctx, bx_multi, None);
    let vg2 = eval_interval_grad(&t2, &ctx, bx_multi).v;
    assert!(v2.lo >= -0.5 - 1e-12 && v2.hi <= 0.5 + 1e-12, "shifted fold not tight: {v2:?}");
    assert!(vg2.lo >= -0.5 - 1e-12 && vg2.hi <= 0.5 + 1e-12, "shifted fold grad not tight: {vg2:?}");

    // Soundness across huge and extreme floats (including overflow of x + 0.5).
    for &(lo, hi) in &[(-1e15, 1e15), (1e15, 1e15 + 10.0), (1e307, f64::MAX), (-f64::MAX, -1e307)] {
        let bx = [I::new(lo, hi), I::point(0.0), I::point(0.0)];
        for t in [&t1, &t2] {
            let iv = eval_interval(t, &ctx, bx, None);
            let gv = eval_interval_grad(t, &ctx, bx).v;
            for &x in &[lo, hi, lo.midpoint(hi)] {
                let p = eval_point(t, &ctx, [x, 0.0, 0.0]);
                assert!(iv.contains(p), "iv {iv:?} missed {p} at {x:e}");
                assert!(gv.contains(p), "gv {gv:?} missed {p} at {x:e}");
            }
        }
    }
}

#[test]
fn opposite_sign_max_and_min_tighten_soundly_for_floats_and_reals() {
    use crate::eval::{eval_interval, eval_interval_grad, eval_point};
    use crate::graph::{BinOp, UnOp};
    use crate::interval::I;

    // 1. Zero-offset `max(x + p0, -(x + p1))` with p0 = p1 = 0 -> exact lo >= 0.0.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let p0 = g.var(Var::Param(0));
    let p1 = g.var(Var::Param(1));
    let a = g.add(x, p0);
    let b = g.add(x, p1);
    let nb = g.un(UnOp::Neg, b);
    let m = g.bin(BinOp::Max, a, nb);
    let tape = Tape::new(&g, m);
    let ctx_zero = Ctx::new(0.0, vec![0.0, 0.0]);
    let bx = [I::new(-1.0, 1.0), I::point(0.0), I::point(0.0)];
    let iv = eval_interval(&tape, &ctx_zero, bx, None);
    let gv = eval_interval_grad(&tape, &ctx_zero, bx).v;
    assert!(iv.lo >= 0.0, "zero-offset opposite max should prove non-negative: {iv:?}");
    assert!(gv.lo >= 0.0, "grad zero-offset opposite max should prove non-negative: {gv:?}");

    // 2. Dynamic Abs-peeled flush slabs with a positive gap:
    //    `max(-(abs(z - 10) - 2), abs(z - 15) - 2)` over `z in [0, 5]`:
    //    both `z - 10 < 0` and `z - 15 < 0`, so `-(10 - z - 2) = z - 8` and `15 - z - 2 = 13 - z`,
    //    sum = 5, so `max >= 2.5 > 0`.
    let mut ga = Graph::new();
    let z = ga.var(Var::Z);
    let c1 = ga.constant(10.0);
    let c2 = ga.constant(15.0);
    let d = ga.constant(2.0);
    let z1 = ga.sub(z, c1);
    let a1 = ga.un(UnOp::Abs, z1);
    let s1 = ga.sub(a1, d);
    let ns1 = ga.un(UnOp::Neg, s1);
    let z2 = ga.sub(z, c2);
    let a2 = ga.un(UnOp::Abs, z2);
    let s2 = ga.sub(a2, d);
    let ma = ga.bin(BinOp::Max, ns1, s2);
    let ta = Tape::new(&ga, ma);
    let iv_a = eval_interval(&ta, &Ctx::new(0.0, vec![]), [I::point(0.0), I::point(0.0), I::new(0.0, 5.0)], None);
    assert!(iv_a.lo > 2.4, "Abs-peeled opposite max should prove lo >= 2.5, got {iv_a:?}");

    // 3. IEEE 754 f64 rounding soundness regression:
    //    At u = -2^53 - 2, `a = (u + 0.75) + 2^53 = -2.0` (real -1.25) and
    //    `b = -((u + 1.25) + (2^53 + 2)) = -2.0` (real -0.75), so f64 `max(a, b) = -2.0`
    //    lies strictly below exact real `(a + b) / 2 = -1.0`. Both `eval_interval` and
    //    `eval_interval_grad` MUST enclose f64 `-2.0`.
    let mut gf = Graph::new();
    let xf = gf.var(Var::X);
    let p53 = (1u64 << 53) as f64;
    let k075 = gf.constant(0.75);
    let k125 = gf.constant(1.25);
    let kbig1 = gf.constant(p53);
    let kbig2 = gf.constant(p53 + 2.0);
    let f1 = gf.add(xf, k075);
    let fa = gf.add(f1, kbig1);
    let f2 = gf.add(xf, k125);
    let fb0 = gf.add(f2, kbig2);
    let fb = gf.un(UnOp::Neg, fb0);
    let mf = gf.bin(BinOp::Max, fa, fb);
    let tf = Tape::new(&gf, mf);
    let u = -p53 - 2.0;
    let p_val = eval_point(&tf, &Ctx::new(0.0, vec![]), [u, 0.0, 0.0]);
    assert_eq!(p_val, -2.0);
    let bxf = [I::new(u - 4.0, u + 4.0), I::point(0.0), I::point(0.0)];
    let iv_f = eval_interval(&tf, &Ctx::new(0.0, vec![]), bxf, None);
    let gv_f = eval_interval_grad(&tf, &Ctx::new(0.0, vec![]), bxf).v;
    assert!(iv_f.contains(p_val), "eval_interval {iv_f:?} failed to enclose f64 {p_val}");
    assert!(gv_f.contains(p_val), "eval_interval_grad {gv_f:?} failed to enclose f64 {p_val}");
}

#[test]
fn fast_seams_tracks_param_changes_and_matches_across_threads() {
    use crate::eval::{ParamSpans, eval_interval_grad};
    use crate::graph::{BinOp, UnOp};
    use crate::interval::{self, I};

    // Periodic tooth wave `abs(x - p0 * floor(x / p0) - 0.5 * p0)` reading param `p0`.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let p = g.var(Var::Param(0));
    let q = g.bin(BinOp::Div, x, p);
    let fl = g.un(UnOp::Floor, q);
    let pf = g.mul(p, fl);
    let rem = g.sub(x, pf);
    let half = g.constant(0.5);
    let hp = g.mul(half, p);
    let c = g.sub(rem, hp);
    let wave = g.un(UnOp::Abs, c);
    let tape = std::sync::Arc::new(Tape::new(&g, wave));
    let bx = [I::new(0.0, 10.0), I::point(0.0), I::point(0.0)];

    // Concrete params p0 = 2.0 and p0 = 3.0 both prove periodic continuity across seams.
    let g2 = eval_interval_grad(&tape, &Ctx::new(0.0, vec![2.0]), bx);
    let g3 = eval_interval_grad(&tape, &Ctx::new(0.0, vec![3.0]), bx);
    assert!(interval::lipschitz(&g2) <= 1.01, "p0=2: {g2:?}");
    assert!(interval::lipschitz(&g3) <= 1.01, "p0=3: {g3:?}");

    // Ranged param p0 in [1.5, 2.5]: floor is no longer fixed-period in Seam -> falls back safely.
    let mut ctx_ranged = Ctx::new(0.0, vec![2.0]);
    ctx_ranged.p_spans = ParamSpans::new([(0, (1.5, 2.5))]);
    let gr = eval_interval_grad(&tape, &ctx_ranged, bx);
    assert!(!interval::lipschitz(&gr).is_finite(), "ranged pitch must not falsely prove continuity: {gr:?}");

    // Concurrent calls on the same Arc<Tape> match bit-for-bit.
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let t = tape.clone();
            std::thread::spawn(move || {
                for _ in 0..64 {
                    let got = eval_interval_grad(&t, &Ctx::new(0.0, vec![2.0]), bx);
                    assert!(got.same_bits(&g2));
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn time_cache_follows_readers_beyond_a_fork() {
    use crate::eval::{GradTimeCache, eval_interval_grad};
    use crate::graph::UnOp;
    use crate::interval::{self, I};

    let mut g = Graph::new();
    let x = g.var(Var::X);
    let t = g.var(Var::T);
    let f = g.un(UnOp::Floor, t);
    let one = g.constant(1.0);
    let two = g.constant(2.0);
    let k = g.add(x, one);
    // k lies inside the floor's fork window, but its second reader lies outside.
    let d = g.sub(f, k);
    let m = g.mul(d, f);
    let m = g.sub(m, f);
    let u = g.mul(two, k);
    let root = g.sub(m, u);
    let tape = Tape::new(&g, root);
    let bx = [I::new(1.0, 2.0), I::point(0.0), I::point(0.0)];
    let mut ctx = Ctx::new(0.0, vec![]);
    let mut cache = GradTimeCache::new(&tape, &ctx, bx);
    for a in [0.0, 1.0, 0.0] {
        ctx.t = a + 0.25;
        ctx.t_span = Some((a, a + 0.5));
        let cached = cache.eval(&ctx);
        let direct = eval_interval_grad(&tape, &ctx, bx);
        assert_eq!(cached.v, direct.v);
        assert_eq!(interval::lipschitz(&cached), interval::lipschitz(&direct));
        assert!(interval::lipschitz(&cached) >= a + 2.0);
    }
}
