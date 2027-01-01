//! False claims a rewrite would call true: a frame, a fold, a union pruned near
//! a cutoff, a wheel unturned, each read where floats and reals part.

use super::*;

#[test]
fn a_frame_that_rides_one_cube_does_not_place_the_other_at_the_number_its_allowance_is_written() {
    // Two unit cubes, at t and at t + 1.25 + p along x, p = 0 within 0.5: a quarter
    // apart as written, and a quarter into each other where p is -0.5. In the frame
    // that rides the first the second is at 1.25 + p, not 1.25.
    let (mut v, p, k) = allowing("(import \"std\")\n(t-span 0 1s)\n(def cube (box 1 1 1))\n(def along (* 1mm/s t))", 0.5);
    let (cube, along) = (field(&v, "cube"), field(&v, "along"));
    let g = &mut v.doc.g;
    let (zero, apart) = (g.constant(0.0), g.constant(1.25));
    let far = g.add(along, apart);
    let far = g.add(far, p);
    let (a, b) = (placed(&mut v, cube, [along, zero, zero]), placed(&mut v, cube, [far, zero, zero]));
    let both = [0.5 + 0.4, 0.0, 0.0];
    assert!(at_param(&v, a, 0.5, both, &[(k, -0.5)]) < 0.0 && at_param(&v, b, 0.5, both, &[(k, -0.5)]) < 0.0);
    assert!(at(&v, b, 0.5, both) > 0.0);
    for claim in [Claim::Disjoint(a, b), Claim::Disjoint(b, a), Claim::Clearance(a, b, 0.125)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
}

#[test]
fn a_sum_in_a_moving_frame_does_not_lose_a_wave_its_allowance_scales() {
    // B + 1.25 + p wave beside a post that slides, p = 0 within 0.5: 0.25 clear as
    // written, where p wave is 0, and 0.25 inside the post at t = 1/64 where p is -0.5.
    let (mut v, p, k) = allowing(SLID, 0.5);
    let (b, wave, post) = (field(&v, "B"), field(&v, "wave"), field(&v, "sb"));
    let g = &mut v.doc.g;
    let lift = g.constant(1.25);
    let scaled = g.mul(p, wave);
    let more = g.add(lift, scaled);
    let f = g.add(b, more);
    assert!(at_param(&v, f, 1.0 / 64.0, [0.0; 3], &[(k, -0.5)]) < 0.0 && at(&v, post, 1.0 / 64.0, [0.0; 3]) < 0.0);
    assert!(at(&v, f, 1.0 / 64.0, [0.0; 3]) > 0.0);
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
}

#[test]
fn a_period_is_not_read_at_the_number_an_allowance_on_its_rate_is_written() {
    // B + 1.5 + cos(2 pi (1 + p) t) - cos(2 pi t) over 32 s, p = 0 within 1/64: as
    // written the cosines are one, the field repeats each second and is 0.5 clear. Where
    // p is 1/64 they are half a turn apart at t = 32 s: 1.5 inside the post.
    let span = (0.0, 32.0);
    let (mut v, p, k) = allowing(&SCENE.replace("(t-span 0 1s)", "(t-span 0 32s)\n(def turns (/ t 1s))"), 1.0 / 64.0);
    let (b, turns, post) = (field(&v, "B"), field(&v, "turns"), field(&v, "sb"));
    let g = &mut v.doc.g;
    let (one, lift, round) = (g.constant(1.0), g.constant(1.5), g.constant(std::f64::consts::TAU));
    let rate = g.add(one, p);
    let rate = g.mul(round, rate);
    let (fast, slow) = (g.mul(rate, turns), g.mul(round, turns));
    let (fast, slow) = (g.un(UnOp::Cos, fast), g.un(UnOp::Cos, slow));
    let beat = g.sub(fast, slow);
    let more = g.add(lift, beat);
    let f = g.add(b, more);
    let inside = at_param(&v, f, 32.0, [0.0; 3], &[(k, 1.0 / 64.0)]);
    assert!(inside < -1.4 && at(&v, post, 32.0, [0.0; 3]) < 0.0 && at(&v, f, 32.0, [0.0; 3]) > 0.4, "{inside}");
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held_over(&mut v, &claim, span, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
}

#[test]
fn a_sum_in_a_moving_frame_that_floats_cancel_is_not_read_as_reals_cancel_it() {
    // (A + 4) - A with A = 2^56 cos(t / 2^60 s), beside a post that slides: 4 in real
    // numbers, and 0 in the floats the evaluator computes (A + 4 rounds to A). The
    // frame that rides the post cancels sums; this one only to within its rounding.
    let mut v = view(&format!("{SLID}(def slow (/ (/ t 1s) 1152921504606846976))"), SPAN);
    let (slow, post) = (field(&v, "slow"), field(&v, "sb"));
    let g = &mut v.doc.g;
    let (big, four) = (g.constant(2f64.powi(56)), g.constant(4.0));
    let c = g.un(UnOp::Cos, slow);
    let a = g.mul(big, c);
    let a4 = g.add(a, four);
    let k = g.sub(a4, a);
    assert!(!g.fixed_scalar(k));
    assert_eq!(at(&v, k, 1.0 / 64.0, [0.0; 3]), 0.0);
    let f = dipping(&mut v, 1.25, k);
    assert!(at(&v, f, 1.0 / 64.0, [0.0; 3]) < 0.0 && at(&v, post, 1.0 / 64.0, [0.0; 3]) < 0.0);
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
    // What neither floats nor reals cancel is still read in the frame: 0.25 clear.
    let none = v.doc.g.constant(0.0);
    let clear = dipping(&mut v, 2.25, none);
    assert!(held(&mut v, &Claim::Disjoint(clear, post), ClaimOptions::default()).is_some());
}

#[test]
fn a_drive_substituted_sum_sizes_rounding_over_the_full_drive_range() {
    // Drive d = 2^56 t^2 over t in [0, 1] s: every time read routes through d, with
    // sin(d) giving a 2*pi period window while d's full range is [0, 2^56]. Over the
    // first period (d + 4) - d is 4 (clear of the post); at t = 1 (d = 2^56) floats
    // evaluate (d + 4) - d to 0, placing f inside the post at the origin.
    let src = "(import \"std\")\n(t-span 0 1s)\n\
               (def d (* 72057594037927936 (square (/ t 1s))))\n\
               (body post (shape (box 1 1 1)))\n\
               (assembly root (instance p post (at (move 0.25 (* 0.01 (sin d)) 0))))\n\
               (def B (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1)))\n\
               (def sb (shape-of root/p))\n";
    let mut v = view(src, SPAN);
    let (d, b, post) = (field(&v, "d"), field(&v, "B"), field(&v, "sb"));
    let g = &mut v.doc.g;
    let (four, half, quarter) = (g.constant(4.0), g.constant(0.5), g.constant(0.25));
    let d4 = g.add(d, four);
    let k = g.sub(d4, d);
    let sd = g.un(UnOp::Sin, d);
    let wobble = g.mul(quarter, sd);
    let f = g.add(b, half);
    let f = g.add(f, k);
    let f = g.add(f, wobble);
    assert_eq!(at(&v, k, 1.0, [0.0; 3]), 0.0);
    assert!(at(&v, f, 1.0, [0.0; 3]) < 0.0 && at(&v, post, 1.0, [0.0; 3]) < 0.0);
    assert!(at(&v, f, 0.0, [0.0; 3]) > 0.0);
    // Without the float-cancelling term k, every time read routes through d and drive
    // selection picks d with a 2*pi period window strictly shorter than its [0, 2^56] range.
    let clean = v.doc.g.add(b, half);
    let clean = v.doc.g.add(clean, wobble);
    let tk = v.t_param();
    let dr = drive(&mut v, &Claim::Disjoint(clean, post), &[clean, post], SPAN, tk, Some(d)).expect("d selected as periodic drive");
    assert_eq!(dr.node, d);
    assert!(dr.window.1 < dr.range.1, "window {:?} should be shorter than range {:?}", dr.window, dr.range);
    // Once the frame has substituted d, a cancelling sum over |d| still
    // needs to enclose the float at the far endpoint of this selected drive.
    let a = v.doc.g.un(UnOp::Abs, d);
    let shifted = v.doc.g.add(a, four);
    let original = v.doc.g.sub(shifted, a);
    let far = at(&v, original, SPAN.1, [0.0; 3]);
    assert_eq!(far, 0.0);
    let dk = v.doc.g.var(Var::Param(tk));
    let sum = v.doc.g.replace(original, &[(dr.node, dk)].into());
    let scope = v.ctx.with_band(tk, SPAN);
    let bound = v.at_point(scope, |v| cancel_in_frame(v, &[sum], &[], SPAN, tk, Some(&dr))[&sum]);
    let tape = Tape::new(&v.doc.g, bound);
    let first = v.ctx.with_band(tk, dr.window);
    let enclosure = ink_core::eval::eval_interval(&tape, &first, [interval::I::point(0.0); 3], None);
    assert!(enclosure.contains(far), "{enclosure:?} excludes {far}");
    // With k = (d + 4) - d present, the period reader must not treat k as periodic over d,
    // and the claim must not return a false yes.
    assert!(drive(&mut v, &Claim::Disjoint(f, post), &[f, post], SPAN, tk, Some(d)).is_none());
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions { through: Some(d), ..ClaimOptions::default() });
        assert!(c.is_none(), "{c:?}");
    }
}

#[test]
fn folding_a_scaled_drive_keeps_the_far_side_of_a_floor_boundary() {
    let span = (0.0, 100.0);
    let mut v = view("(import \"std\")\n(t-span 0 100s)\n(def d (/ t 1s))\n(def r (mod (* 0.29999999999999993 d) 3))", span);
    let r = field(&v, "r");
    let far = at(&v, r, span.1, [0.0; 3]);
    assert!(far > 2.99);
    let (Claim::Disjoint(folded, _), _) = folded_phase(&mut v, &Claim::Disjoint(r, r), span).expect("a scaled phase") else { unreachable!() };
    // At the reduced phase zero the nominal remainder is zero. The enclosure
    // must also cover the actual value just below three after ten periods.
    let ctx = Ctx { t_span: Some((0.0, 0.0)), ..v.ctx.clone() };
    let enclosure = ink_core::eval::eval_interval(&Tape::new(&v.doc.g, folded), &ctx, [interval::I::point(0.0); 3], None);
    assert!(enclosure.contains(far), "{enclosure:?} excludes {far}");
}

#[test]
fn folding_a_guarded_phase_keeps_the_fallback_at_the_endpoint() {
    let span = (0.0, 100.0);
    let mut v = view("(import \"std\") (t-span 0 100s) (def d (/ t 1s)) (def shift (* 0.25 d)) (def phase (select (- d 100) (mod shift 2) shift))", span);
    let phase = field(&v, "phase");
    let (Claim::Disjoint(folded, _), _) = folded_phase(&mut v, &Claim::Disjoint(phase, phase), span).unwrap() else { unreachable!() };
    let ctx = Ctx { t_span: Some((100.0, 100.0)), ..v.ctx.clone() };
    let end = ink_core::eval::eval_interval(&Tape::new(&v.doc.g, folded), &ctx, [interval::I::point(0.0); 3], None);
    assert!(end.contains(25.0), "{end:?}");
}

#[test]
fn a_far_union_member_must_clear_the_cutoff_even_at_a_corner_between_moments_with_the_allowance_spent() {
    use interval::I;
    // The second member grows into the top corner only near the wave's peak
    // and with its full negative allowance. At the centre of the box and at
    // every sampled moment its field is above the cutoff.
    let src = format!("{SCENE}(def corner (max (- 1 x) (- 1 y) (- 1 z)))\n(def arm (+ corner (- 1.375 wave)))");
    let (mut v, allowance, k) = allowing(&src, 0.5);
    let arm = field(&v, "arm");
    let arm = v.doc.g.add(arm, allowance);
    let out = v.doc.g.constant(4.0);
    let union = v.doc.g.min(arm, out);
    let region = [I::new(0.0, 1.0); 3];
    let cap = 0.25;
    let cut = over_bands(&mut v, &[union], |v, _| {
        let ctx = Ctx { t_span: Some(SPAN), ..v.ctx.clone() };
        combined::near_pieces(&mut v.doc.g, &ctx, region, union, cap)
    })
    .expect("the constant member drops");
    for t in (0..=16).map(|i| i as f64 / 16.0) {
        assert!(at_param(&v, union, t, [1.0; 3], &[(k, -0.5)]) > cap);
    }
    let at_peak = |f| at_param(&v, f, 1.0 / 64.0, [1.0; 3], &[(k, -0.5)]);
    assert_eq!(at_peak(union), -0.125);
    assert_eq!(at_peak(cut), at_peak(union));
}

#[test]
fn a_member_tied_at_the_cutoff_or_without_finite_bounds_is_kept() {
    use interval::I;
    let mut v = view(&format!("{SCENE}(def pole (ln (abs (- (/ t 1s) 0.015625))))"), SPAN);
    let pole = field(&v, "pole");
    let x = v.doc.g.var(Var::X);
    let cap = 0.25;
    let ctx = Ctx { t_span: Some(SPAN), ..v.ctx.clone() };
    // At x = cap the two sides can tie. One float further out is a strict win.
    let union = v.doc.g.min(pole, x);
    let prune = |v: &mut ModelView, edge| combined::near_pieces(&mut v.doc.g, &ctx, [I::new(edge, 1.0); 3], union, cap);
    assert!(prune(&mut v, cap).is_none());
    let cut = prune(&mut v, cap.next_up()).expect("the x member drops");
    assert_eq!(at(&v, cut, 1.0 / 64.0, [1.0; 3]), f64::NEG_INFINITY);
}

#[test]
fn different_faces_can_exclude_a_member_on_each_half_but_a_rounded_away_offset_cannot() {
    use interval::I;
    let mut v = view("(t-span 0 1s) (def u (/ t 1s)) (def away (max (- u 0.25) (- 0.75 u))) (param H 36028797018963968) (def lost (- (+ H x) H))", SPAN);
    let (away, lost) = (field(&v, "away"), field(&v, "lost"));
    let union = v.doc.g.min(away, lost);
    let ctx = Ctx { t_span: Some(SPAN), ..v.ctx.clone() };
    let region = [I::new(1.0, 2.0); 3];
    let cut = combined::near_pieces(&mut v.doc.g, &ctx, region, union, 0.125).expect("the two halves exclude the first member");
    assert!(!v.doc.g.depends_on(cut, |w| w == Var::T));
    // In reals the other member is x >= 1. The evaluated sum rounds back
    // to H, making the field zero throughout. Keep that value too.
    for root in [union, cut] {
        assert_eq!(at(&v, root, 0.5, [1.5; 3]), 0.0);
    }
}

#[test]
fn a_wheel_whose_turn_symmetry_fails_by_underflow_is_not_unturned() {
    // u = x * (2^-300)^4 * (2^300)^4, v = y * (2^-300 * 2^300)^4: real arithmetic
    // gives u^2 + v^2 = x^2 + y^2 (Order::Every), yet in binary64 u(2) underflows
    // to 0 while v(2) = 2. So max(u^2 + v^2 - 1, x^2 + y^2 - 16, |z| - 1) reads +3
    // at (0, 2, 0) unrotated and -1 after a 90 deg turn. Dropping the wheel's turn
    // shrinks the pruning box and drops a belt member at (0, 2, 0) that it strikes.
    let src = "(import \"std\")\n(t-span 0 1s)\n\
               (def wave (sin (* 5760deg (/ t 1s))))\n\
               (body dummy (shape (box 1 1 1)))\n\
               (assembly root (instance w dummy (at) (turn z (* 90deg wave))))\n\
               (def sw (shape-of root/w))\n\
               (def near (max (- (abs x) 0.25) (- (abs (- y 2)) 0.25) (- (abs z) 0.25)))\n\
               (def far (max (- (abs (- x (+ 10 (* 0.01 (sin (* 360deg (/ t 1s))))))) 0.25) (- (abs y) 0.25) (- (abs z) 0.25)))\n\
               (def belt (min near far))\n";
    let mut v = view(src, SPAN);
    let (_, placed_dummy) = v.doc.placements().into_iter().next().expect("a placed instance");
    let g = &mut v.doc.g;
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (down, up) = (g.constant(2f64.powi(-300)), g.constant(2f64.powi(300)));
    let mut u = x;
    for _ in 0..4 {
        u = g.mul(u, down);
    }
    for _ in 0..4 {
        u = g.mul(u, up);
    }
    let mut w = y;
    for _ in 0..4 {
        w = g.mul(w, down);
        w = g.mul(w, up);
    }
    let (u2, w2) = (g.un(UnOp::Square, u), g.un(UnOp::Square, w));
    let (x2, y2) = (g.un(UnOp::Square, x), g.un(UnOp::Square, y));
    let (one, sixteen) = (g.constant(1.0), g.constant(16.0));
    let uv = g.add(u2, w2);
    let uv1 = g.sub(uv, one);
    let xy = g.add(x2, y2);
    let xy16 = g.sub(xy, sixteen);
    let az = g.un(UnOp::Abs, z);
    let z1 = g.sub(az, one);
    let inner = g.max(uv1, xy16);
    let shape = g.max(inner, z1);
    let sym = ink_core::symmetry::turn_symmetry(&v.doc.g, shape);
    assert_eq!(sym, ink_core::symmetry::Symmetry { order: ink_core::symmetry::Order::Every, slack: 0.0 });
    let crate::Value::Field(wheel, _) = v.doc.to_world(&crate::Value::Field(shape, None), &placed_dummy.at) else { panic!("a field") };
    let belt = field(&v, "belt");
    // Unrotated (t = 0): +3 at (0, 2, 0). After 90 deg turn (t = 1/64): -1 at (0, 2, 0), inside both.
    assert_eq!(at(&v, wheel, 0.0, [0.0, 2.0, 0.0]), 3.0);
    assert_eq!(at(&v, wheel, 1.0 / 64.0, [0.0, 2.0, 0.0]), -1.0);
    assert!(at(&v, belt, 1.0 / 64.0, [0.0, 2.0, 0.0]) < 0.0);
    // `combined` must neither drop the wheel's rotation nor prune the belt member at (0, 2, 0).
    for claim in [Claim::Disjoint(belt, wheel), Claim::Disjoint(wheel, belt)] {
        if let Some((Claim::Disjoint(a, b), _)) = combined(&mut v, &claim, SPAN, 0.05) {
            let (b_side, w_side) = if matches!(claim, Claim::Disjoint(x, _) if x == belt) { (a, b) } else { (b, a) };
            assert!(v.doc.g.depends_on(w_side, |w| w == Var::T), "wheel rotation must not be dropped");
            assert!(at(&v, b_side, 1.0 / 64.0, [0.0, 2.0, 0.0]) < 0.0, "near belt member must not be pruned");
            assert!(at(&v, w_side, 1.0 / 64.0, [0.0, 2.0, 0.0]) < 0.0, "rotated wheel must still cover (0, 2, 0)");
        }
    }
}

#[test]
fn real_wrapped_scalar_cancellation_is_not_treated_as_zero_rounding_error() {
    // s = ((real 2^54) + 1) - (real 2^54): equals 1 in exact reals (so diag(1, 1, s) passes
    // Isometry::over and r[2][2] == 1), but evaluates to 0 in binary64. `z_turn_error` and
    // `shape_rounding` must not treat `Real(...)` as a fixed binary64 scalar with zero error.
    let src = "(import \"std\")\n(t-span 0 1s)\n\
               (param h 18014398509481984)\n\
               (def wave (sin (* 360deg (/ t 1s))))\n\
               (def belt (max (- (abs x) 0.5) (- (abs y) 0.5) (- (abs (- z (+ 10 (* 0.01 wave)))) 0.5)))\n";
    let mut v = view(src, SPAN);
    let g = &mut v.doc.g;
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let one = g.constant(1.0);
    let zero = g.constant(0.0);
    let p0 = g.var(Var::Param(0));
    let h = g.real(p0);
    let h_plus_1 = g.add(h, one);
    let s = g.sub(h_plus_1, h);
    let x2 = g.un(UnOp::Square, x);
    let y2 = g.un(UnOp::Square, y);
    let xy = g.add(x2, y2);
    let r = g.sub(xy, one);
    let az = g.un(UnOp::Abs, z);
    let z1 = g.sub(az, one);
    let shape = g.max(r, z1);
    let xf = Xf { r: [[one, zero, zero], [zero, one, zero], [zero, zero, s]], t: [zero; 3] };
    let crate::Value::Field(wheel, _) = v.doc.to_world(&crate::Value::Field(shape, None), &xf) else { panic!("a field") };
    let belt = field(&v, "belt");
    // In binary64 at (0, 0, 10), s == 0 so wheel maps z -> 0 and reads -1 (overlap with belt).
    assert_eq!(at(&v, wheel, 0.0, [0.0, 0.0, 10.0]), -1.0);
    assert!(at(&v, belt, 0.0, [0.0, 0.0, 10.0]) < 0.0);
    // `shape_rounding` must report nonzero error on `s` itself, and likewise when
    // wrapped in `Lipschitz` (which `Tape::fixed_of` treats as non-fixed).
    let s_err = combined::shape_rounding(&Tape::new(&v.doc.g, s), &v.ctx, [interval::I::point(0.0); 3], 0.0);
    assert!(s_err.is_none_or(|e| e >= 1.0), "shape_rounding must bound Real cancellation error: {s_err:?}");
    let lip_p0 = v.doc.g.lipschitz(p0, one);
    let lip_plus = v.doc.g.add(lip_p0, one);
    let lip_s = v.doc.g.sub(lip_plus, lip_p0);
    let lip_err = combined::shape_rounding(&Tape::new(&v.doc.g, lip_s), &v.ctx, [interval::I::point(0.0); 3], 0.0);
    assert!(lip_err.is_none_or(|e| e >= 1.0), "shape_rounding must bound Lipschitz cancellation error: {lip_err:?}");
    // `combined` must neither drop `xf` (unturning `wheel` would turn -1 into +9 at (0, 0, 10))
    // nor clip `belt` to a finite region via the fallback (which would cut away a box at (0, 0, 10)
    // when its small time term fits the rewrite error budget).
    if let Some((Claim::Disjoint(b_side, w_side), _)) = combined(&mut v, &Claim::Disjoint(belt, wheel), SPAN, 0.05) {
        assert!(at(&v, b_side, 0.0, [0.0, 0.0, 10.0]) < 0.0, "belt witness must not be clipped away");
        assert_eq!(at(&v, w_side, 0.0, [0.0, 0.0, 10.0]), -1.0, "wheel must not be unturned across Real cancellation");
    }
    let slow_box = {
        let g = &mut v.doc.g;
        let (x, y, z, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T));
        let half = g.constant(0.5);
        let ten = g.constant(10.0);
        let eps = g.constant(2.0f64.powi(-16));
        let ax = g.un(UnOp::Abs, x);
        let ay = g.un(UnOp::Abs, y);
        let dz = g.sub(z, ten);
        let az = g.un(UnOp::Abs, dz);
        let bx = g.sub(ax, half);
        let by = g.sub(ay, half);
        let bz = g.sub(az, half);
        let mxy = g.max(bx, by);
        let m = g.max(mxy, bz);
        let drift = g.mul(eps, t);
        g.add(m, drift)
    };
    assert!(at(&v, slow_box, 0.0, [0.0, 0.0, 10.0]) < 0.0);
    if let Some((Claim::Disjoint(b_side, w_side), _)) = combined(&mut v, &Claim::Disjoint(slow_box, wheel), SPAN, 0.05) {
        assert!(at(&v, b_side, 0.0, [0.0, 0.0, 10.0]) < 0.0, "fallback must not clip away witness on slow-drifting belt");
        assert_eq!(at(&v, w_side, 0.0, [0.0, 0.0, 10.0]), -1.0, "wheel witness must remain intact");
    }
}

#[test]
fn fallback_region_covers_both_real_and_rounded_rotation_angles() {
    // At h = 2^55 (ULP = 8), (h + pi) rounds to h in binary64, so
    // theta = ((real h) + pi) - (real h) equals pi in exact reals and 0 in binary64.
    // An off-center box at (+2, 0, 0) rotated by theta sits at (-2, 0, 0) in exact reals
    // and at (+2, 0, 0) in binary64. The fallback clipping region must be returned and
    // enclose BOTH centers so neither obstacle witness is clipped away.
    let src = "(import \"std\")\n(t-span 0 1s)\n(param h 36028797018963968)\n";
    let mut v = view(src, SPAN);
    let (wheel, obs_real, obs_f64) = {
        let g = &mut v.doc.g;
        let (x, y, z, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T));
        let zero = g.constant(0.0);
        let one = g.constant(1.0);
        let half = g.constant(0.5);
        let two = g.constant(2.0);
        let neg_two = g.constant(-2.0);
        let pi = g.constant(std::f64::consts::PI);
        let p0 = g.var(Var::Param(0));
        let h = g.real(p0);
        let h_plus_pi = g.add(h, pi);
        let theta = g.sub(h_plus_pi, h);
        let c = g.un(UnOp::Cos, theta);
        let s = g.un(UnOp::Sin, theta);
        let ns = g.un(UnOp::Neg, s);
        let dx = g.sub(x, two);
        let ax = g.un(UnOp::Abs, dx);
        let ay = g.un(UnOp::Abs, y);
        let az = g.un(UnOp::Abs, z);
        let bx = g.sub(ax, half);
        let by = g.sub(ay, half);
        let bz = g.sub(az, half);
        let bxy = g.max(bx, by);
        let shape = g.max(bxy, bz);
        let xf = Xf { r: [[c, ns, zero], [s, c, zero], [zero, zero, one]], t: [zero; 3] };
        let crate::Value::Field(wheel, _) = v.doc.to_world(&crate::Value::Field(shape, None), &xf) else { panic!("a field") };
        let g = &mut v.doc.g;
        let eps = g.constant(2.0f64.powi(-16));
        let drift = g.mul(eps, t);
        let make_obs = |g: &mut ink_core::graph::Graph, cx: u32| {
            let ox = g.sub(x, cx);
            let oax = g.un(UnOp::Abs, ox);
            let obx = g.sub(oax, half);
            let mxy = g.max(obx, by);
            let m = g.max(mxy, bz);
            g.add(m, drift)
        };
        let obs_real = make_obs(g, neg_two);
        let obs_f64 = make_obs(g, two);
        (wheel, obs_real, obs_f64)
    };
    // Verify binary64 evaluates theta = 0 so the wheel covers (+2, 0, 0).
    assert!(at(&v, wheel, 0.0, [2.0, 0.0, 0.0]) < 0.0, "binary64 wheel must sit at (+2, 0, 0)");
    for (obs, pt, label) in [(obs_real, [-2.0, 0.0, 0.0], "exact-real rotated box"), (obs_f64, [2.0, 0.0, 0.0], "binary64 rotated box")] {
        let Some((Claim::Disjoint(b_side, _), _)) = combined(&mut v, &Claim::Disjoint(obs, wheel), SPAN, 0.05) else {
            panic!("fallback should rewrite {label}");
        };
        assert!(at(&v, b_side, 0.0, pt) < 0.0, "fallback must not clip away {label}");
    }
}

#[test]
fn non_algebraic_orthogonality_from_real_angle_cancellation_is_rejected() {
    // At h = 2^54 (ULP = 4), theta = ((real h) + pi) - (real h) equals pi in exact reals
    // (cos(pi)^2 = 1) but 4.0 in binary64 (cos(4.0)^2 ~= 0.427), so diag(cos(theta)^2, 1, 1)
    // is orthogonal in exact reals yet stretches the x-preimage by ~2.34x in binary64.
    // Neither `unturned` nor `rotated_region` may certify it.
    let src = "(import \"std\")\n(t-span 0 1s)\n(param h 18014398509481984)\n";
    let mut v = view(src, SPAN);
    let (wheel, obs, r_mat) = {
        let g = &mut v.doc.g;
        let (x, y, z, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T));
        let zero = g.constant(0.0);
        let one = g.constant(1.0);
        let half = g.constant(0.5);
        let pi = g.constant(std::f64::consts::PI);
        let p0 = g.var(Var::Param(0));
        let h = g.real(p0);
        let h_plus_pi = g.add(h, pi);
        let theta = g.sub(h_plus_pi, h);
        let c = g.un(UnOp::Cos, theta);
        let c2 = g.un(UnOp::Square, c);
        let ax = g.un(UnOp::Abs, x);
        let ay = g.un(UnOp::Abs, y);
        let az = g.un(UnOp::Abs, z);
        let bx = g.sub(ax, one);
        let by = g.sub(ay, one);
        let bz = g.sub(az, one);
        let bxy = g.max(bx, by);
        let shape = g.max(bxy, bz);
        let r_mat = [[c2, zero, zero], [zero, one, zero], [zero, zero, one]];
        let xf = Xf { r: r_mat, t: [zero; 3] };
        let crate::Value::Field(wheel, _) = v.doc.to_world(&crate::Value::Field(shape, None), &xf) else { panic!("a field") };
        let g = &mut v.doc.g;
        let cx = g.constant(2.2);
        let ox = g.sub(x, cx);
        let oax = g.un(UnOp::Abs, ox);
        let obx = g.sub(oax, half);
        let oby = g.sub(ay, half);
        let obz = g.sub(az, half);
        let oxy = g.max(obx, oby);
        let obox = g.max(oxy, obz);
        let eps = g.constant(2.0f64.powi(-16));
        let drift = g.mul(eps, t);
        let obs = g.add(obox, drift);
        (wheel, obs, r_mat)
    };
    assert!(!ink_kernel::rigid::algebraic_orthogonal(&v.doc.g, &r_mat, &v.ctx, false));
    // In binary64, cos(4.0)^2 * 2.2 ~= 0.94 < 1, so wheel and obs overlap at (2.2, 0, 0).
    assert!(at(&v, wheel, 0.0, [2.2, 0.0, 0.0]) < 0.0);
    assert!(at(&v, obs, 0.0, [2.2, 0.0, 0.0]) < 0.0);
    assert!(combined(&mut v, &Claim::Disjoint(obs, wheel), SPAN, 0.05).is_none());
}

#[test]
fn time_dependent_solver_member_is_not_pruned_by_combined() {
    let build_scene = |with_solver: bool| {
        let src = "(param pos 20)\n(import \"std\")\n(t-span 0 1s)\n\
                   (def wheel (cylinder-z 1 2))\n\
                   (def belt (min (move (box 1 1 1) (* pos 1mm) 0 0)\n\
                                  (move (box 1 1 1) (+ 10 (* 2 (sin (* 360deg (/ t 1s))))) 0 0)))";
        let mut v = solved(src, "pos", with_solver.then_some(CROSSING));
        let wheel_shape = field(&v, "wheel");
        let belt = field(&v, "belt");
        let zero = v.doc.g.constant(0.0);
        let one = v.doc.g.constant(1.0);
        let shift = v.doc.g.constant(0.001);
        let xf = Xf { r: [[one, zero, zero], [zero, one, zero], [zero, zero, one]], t: [shift, zero, zero] };
        let crate::Value::Field(wheel, _) = v.doc.to_world(&crate::Value::Field(wheel_shape, None), &xf) else { panic!("a field") };
        (v, Claim::Disjoint(belt, wheel))
    };

    // Positive control: without the time-varying solver, `combined` rewrites and prunes the far box.
    let (mut v_ctrl, claim_ctrl) = build_scene(false);
    assert!(combined(&mut v_ctrl, &claim_ctrl, SPAN, 0.05).is_some(), "control scene must exercise combined rewrite");

    // With the time-varying solver, `combined` must refuse to rewrite or prune, and the claim must not prove Holds.
    let (mut v, claim) = build_scene(true);
    assert!(combined(&mut v, &claim, SPAN, 0.05).is_none());
    let out = crate::claims::check(&mut v, claim, None, crate::claims::ClaimOptions::default()).unwrap();
    assert_ne!(out.status, crate::claims::Status::Holds, "solver-driven crossing must never prove Holds: {out:?}");
}
