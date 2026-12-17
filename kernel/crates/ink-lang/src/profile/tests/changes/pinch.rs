use super::*;

#[test]
fn a_short_edge_growing_where_another_vanishes_stays() {
    // A 10 by 10 square, its corners (10, 10) and (0, 0) chamfered 2e-7 along each
    // leg, both under the allowance: the first leans out at 45 degrees and vanishes
    // at z = 2e-7 / sqrt 2, while the second leans in and grows, cutting the corner
    // off to x + y = sqrt 2 by z = 1.
    let c = 2e-7;
    let pts = [[c, 0.0], [10.0, 0.0], [10.0, 10.0 - c], [10.0 - c, 10.0], [0.0, 10.0], [0.0, c]];
    let drafts = [0.0, 0.0, 45.0, 0.0, 0.0, -45.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, 0.0, 1.0));
    let walls: Vec<_> = (0..6).map(|i| wall(pts[i], pts[(i + 1) % 6], drafts[i])).collect();
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.5, &[c / 2f64.sqrt()]) {
        holds(&f, clipped(&walls, z.clamp(0.0, 1.0)).as_deref(), z, allow, ([-1.0, -1.0], [11.0, 11.0]), "chamfers");
    }
    for z in [0.5, 1.0, 2.0] {
        let v = f([0.25, 0.25, z]);
        assert!(v > 0.0, "the corner the growing chamfer cut off, at z = {z}: {v}");
    }
    lipschitz(&f, [-1.0, -1.0, -0.5], [11.0, 11.0, 1.5], 41, "chamfers");
}

#[test]
fn a_square_with_a_long_thin_tail_carries_on_where_a_chamfer_vanishes() {
    // A unit square with a tail 0.0005 wide out to x = 10000: its allowance is 1e-3,
    // and twice its area is under the allowance times its perimeter, yet the square
    // is far wider than the allowance. Its corner (0, 1), chamfered 0.1, leans out
    // at 45 degrees: the chamfer vanishes at z = 0.1 / sqrt 2, and the square
    // carries on, its corner sharp.
    let (lo, hi) = (0.49975, 0.50025);
    let pts = [[0.0, 0.0], [1.0, 0.0], [1.0, lo], [10000.0, lo], [10000.0, hi], [1.0, hi], [1.0, 1.0], [0.1, 1.0], [0.0, 0.9]];
    let mut drafts = [0.0; 9];
    drafts[7] = 45.0;
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, 0.0, 1.0));
    let gone = 0.1 / 2f64.sqrt();
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let z = z.clamp(0.0, 1.0);
        let mut s: Vec<P> = pts.to_vec();
        if z < gone {
            let c = 0.1 - z * 2f64.sqrt();
            (s[7], s[8]) = ([c, 1.0], [0.0, 1.0 - c]);
        } else {
            s.splice(7..9, [[0.0, 1.0]]);
        }
        s.into_iter().map(|p| [p[0], p[1], 0.0]).collect()
    };
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.5, &[gone]) {
        holds(&f, Some(&sec(z)), z, allow, ([-0.5, -0.5], [1.5, 1.5]), "square and tail");
    }
    for z in [0.5, 1.0, 3.0] {
        let v = f([0.5, 0.25, z]);
        assert!(v < -0.2, "the square, at z = {z}: {v}");
    }
}

#[test]
fn a_section_closing_on_its_span_end_is_empty_past_it() {
    // A bar of half-width tan 45 degrees, its long walls leaning in at 45 degrees:
    // they meet on the span's very end, z = 1 (or, leaning out over -1..0, at its
    // start, z = -1), and nothing is beyond it.
    let w = 45f64.to_radians().tan();
    let pts = [[-w, -5.0], [w, -5.0], [w, 5.0], [-w, 5.0]];
    for (drafts, z0, z1, ridge) in [([0.0, -45.0, 0.0, -45.0], 0.0, 1.0, 1.0), ([0.0, 45.0, 0.0, 45.0], -1.0, 0.0, -1.0)] {
        let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, z0, z1));
        let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], drafts[i])).collect();
        let allow = 100.0 * allowance(&pts);
        for z in heights(z0 - 1.0, z1 + 1.0, &[ridge]) {
            holds(&f, clipped(&walls, z.clamp(z0, z1)).as_deref(), z, allow, ([-2.0, -6.0], [2.0, 6.0]), "bar");
        }
        for past in [0.001, 1.0, 99.0] {
            let z = ridge + past * ridge.signum();
            for p in [[0.0, 0.0], [0.0, 4.0], [0.5, -4.0]] {
                let v = f([p[0], p[1], z]);
                assert!(v >= past, "past the ridge at z = {ridge}, at ({}, {}, {z}): {v}", p[0], p[1]);
            }
        }
    }
}

#[test]
fn a_thin_bar_an_edge_vanishes_from_carries_on() {
    // A bar 2e-7 wide (under 100 times its allowance) whose right wall x = 2e-7 + z
    // leans out at 45 degrees, its top-right chamfer x + y = 10 + 1e-7 + 3 z faster: the
    // chamfer vanishes at z = 5e-8, the bar then 2.5e-7 wide, and the bar carries on
    // past it, 1 wide at z = 1. Thin where the chamfer vanishes, it has not closed.
    let pts = [[0.0, 0.0], [2e-7, 0.0], [2e-7, 10.0 - 1e-7], [1e-7, 10.0], [0.0, 10.0]];
    let drafts = [0.0, 45.0, (3.0 / 2f64.sqrt()).atan().to_degrees(), 0.0, 0.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, 0.0, 1.0));
    let walls: Vec<_> = (0..5).map(|i| wall(pts[i], pts[(i + 1) % 5], drafts[i])).collect();
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.5, &[5e-8]) {
        holds(&f, clipped(&walls, z.clamp(0.0, 1.0)).as_deref(), z, allow, ([-1.0, -1.0], [2.0, 11.0]), "thin bar");
    }
    for z in [0.5, 1.0, 3.0] {
        let v = f([0.5, 5.0, z]);
        assert!(v < 0.0 && v >= -0.5 - allow, "the bar at (0.5, 5, {z}): {v}");
    }
    // At z = 1, nearest the right wall leaning out at 45 degrees: 0.5000002 / sqrt 2 deep.
    let v = f([0.5, 5.0, 1.0]);
    assert!((v + 0.5000002 / 2f64.sqrt()).abs() <= allow, "the bar at (0.5, 5, 1): {v}");
    lipschitz(&f, [-1.0, -1.0, -0.5], [2.0, 11.0, 1.5], 43, "thin bar");
}

#[test]
fn a_section_narrow_on_its_span_end_is_read_on_straight_beyond() {
    // The bar that closes on its span's end, 2.5e-7 wider each side: at the span's
    // end it is 5e-7 wide (over its allowance, under 100 times it), built there,
    // and read on straight beyond it, not closed.
    let w = 45f64.to_radians().tan() + 2.5e-7;
    let pts = [[-w, -5.0], [w, -5.0], [w, 5.0], [-w, 5.0]];
    for (drafts, z0, z1, end) in [([0.0, -45.0, 0.0, -45.0], 0.0, 1.0, 1.0), ([0.0, 45.0, 0.0, 45.0], -1.0, 0.0, -1.0)] {
        let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, z0, z1));
        let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], drafts[i])).collect();
        let allow = 100.0 * allowance(&pts);
        for z in heights(z0 - 1.0, z1 + 1.0, &[end]) {
            holds(&f, clipped(&walls, z.clamp(z0, z1)).as_deref(), z, allow, ([-2.0, -6.0], [2.0, 6.0]), "narrow bar");
        }
        for past in [0.001, 1.0, 99.0] {
            let z = end + past * end.signum();
            let v = f([0.0, 0.0, z]);
            assert!((v + 2.5e-7).abs() <= allow, "past the span's end at z = {end}, at (0, 0, {z}): {v}");
        }
    }
}

#[test]
fn a_growing_section_whose_trim_is_refused_is_not_closed() {
    // A bar 10 long and 5e-7 wide (under 100 times its allowance), its corner (10, 0)
    // rounded 1e-7, its right wall x = 10 + z leaning out at 45 degrees under a
    // top-right chamfer x + y = 10 + 2.5e-7 held upright: the right wall's edge
    // reaches the round at z = 1.5e-7, where the bar is thin and its area grows at
    // 1e-7 a unit of z. The trim beside the round is refused, not read as the bar
    // closing: its inside is still there.
    let w = 5e-7;
    let pts = [[0.0, 0.0, 0.0, 0.0], [10.0, 0.0, 0.0, 1e-7], [10.0, w / 2.0, 0.0, 0.0], [10.0 - w / 2.0, w, 0.0, 0.0], [0.0, w, 0.0, 0.0]];
    let src = drafted_src(&pts, &[0.0, 45.0, 0.0, 0.0, 0.0], 0.0, 1.0);
    let e = refused(&src).expect("refused");
    let at: f64 = e.split("vanishes at z = ").nth(1).and_then(|s| s.split(':').next()).and_then(|s| s.parse().ok()).expect(&e);
    assert!((at - 1.5e-7).abs() < 1e-9 && !e.contains("closes"), "{e}");
}

#[test]
fn a_bar_under_its_allowance_closing_on_its_span_end_is_empty_past_it() {
    // A bar 10 long and 5e-7 wide (over its allowance, under 100 times it) whose top
    // wall leans in 5e-7 a unit of z: it closes on the ridge y = 0 at the span's end,
    // z = 1, its corners moving under the allowance over the whole span. Narrow from
    // the start, it still closes there: nothing is read on beyond it.
    let w = 5e-7f64;
    let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, w], [0.0, w]];
    let drafts = [0.0, 0.0, (-w).atan().to_degrees(), 0.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, 0.0, 1.0));
    let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], drafts[i])).collect();
    let allow = 100.0 * allowance(&pts);
    for z in heights(-1.0, 1.0, &[1.0]) {
        holds(&f, clipped(&walls, z.clamp(0.0, 1.0)).as_deref(), z, allow, ([-1.0, -1.0], [11.0, 1.0]), "closing bar");
    }
    for past in [0.001, 1.0, 99.0] {
        for p in [[5.0, w / 2.0], [1.0, 0.0], [9.0, w]] {
            let v = f([p[0], p[1], 1.0 + past]);
            assert!(v >= past - allow, "past the ridge at z = 1, at ({}, {}, {}): {v}", p[0], p[1], 1.0 + past);
        }
    }
}

#[test]
fn a_spur_drafted_shut_off_a_thin_bar_is_refused_not_closed() {
    // A bar 10 by 5e-7 (under 100 times its allowance) with a spur 4 long and 2e-7
    // tall off its bottom right, the spur's top y = 2e-7 (1 - z) leaning in: at z = 1
    // the spur's top meets its bottom and its end vanishes, while the bar is still
    // 5e-7 tall. The whole outline is then within 100 times its allowance of one
    // segment, and shrinking, yet only the spur has collapsed, the bar's walls still
    // bounding it: the section pinches there, and has not closed. Refused at the
    // pinch, saying where, whether the bar's left wall stands (everything then moving
    // under the allowance over the span, which is not read on through the pinch: that
    // would leave the spur a sheet past it, the field nought on its floor half a unit
    // above where it shut) or leans in, x = z. Built short of it, the bar is there.
    let (h, top) = (2e-7f64, 5e-7);
    let pts = [[0.0, 0.0, 0.0, 0.0], [14.0, 0.0, 0.0, 0.0], [14.0, h, 0.0, 0.0], [10.0, h, 0.0, 0.0], [10.0, top, 0.0, 0.0], [0.0, top, 0.0, 0.0]];
    for left in [0.0, -45.0] {
        let drafts = [0.0, 0.0, (-h).atan().to_degrees(), 0.0, 0.0, left];
        let e = refused(&drafted_src(&pts, &drafts, 0.0, 2.0)).expect("refused");
        assert!((vanish_at(&e) - 1.0).abs() < 1e-6 && e.contains("pinches") && !e.contains("closes"), "{e}");
        let f = field(&drafted_src(&pts, &drafts, 0.0, 0.9));
        for z in [0.5, 0.9, 1.5] {
            let v = f([5.0, top / 2.0, z]);
            assert!(v < 0.0, "the bar at (5, {}, {z}): {v}", top / 2.0);
        }
    }
}

#[test]
fn a_bar_still_shrinking_where_its_spur_pinches_is_refused_not_closed() {
    // The spur off the thin bar, the bar's left wall x = z leaning in and its top y =
    // 9e-7 - 4e-7 z: at z = 1 the spur closes, and the bar's step and left wall are each
    // 5e-7 long (under 100 times the allowance) and shrinking, yet the bar is still
    // 5e-7 tall and closes only at z = 2.25 (at z = 2 it runs from x = 2 to 10, 1e-7
    // tall). Its short walls do not vanish with the spur, and the walls left facing
    // each other 5e-7 apart are no ridge: the spur pinches there, refused, the bar not
    // capped at z = 1.
    let (h, top) = (2e-7f64, 9e-7);
    let pts = [[0.0, 0.0, 0.0, 0.0], [14.0, 0.0, 0.0, 0.0], [14.0, h, 0.0, 0.0], [10.0, h, 0.0, 0.0], [10.0, top, 0.0, 0.0], [0.0, top, 0.0, 0.0]];
    let drafts = [0.0, 0.0, (-h).atan().to_degrees(), 0.0, (-4e-7f64).atan().to_degrees(), -45.0];
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 2.0)).expect("refused");
    assert!((vanish_at(&e) - 1.0).abs() < 1e-6 && e.contains("pinches") && !e.contains("closes"), "{e}");
    let f = field(&drafted_src(&pts, &drafts, 0.0, 0.9));
    for z in [0.5, 0.9] {
        let v = f([5.0, 2e-7, z]);
        assert!(v < 0.0, "the bar at (5, 2e-7, {z}): {v}");
    }
}

#[test]
fn a_spur_pinching_too_slowly_to_read_as_vanishing_is_refused_not_closed() {
    // The spur off the stationary thin bar, its top y = 2e-7 (1 - z / 1e12) leaning in
    // so slowly that near the pinch, z = 1e12, the narrowest spur a float holds there
    // (about 2.65e-23) is far wider than the allowance's height lets an edge vanishing
    // be: no edge reads as drafted to nothing, yet the section is thin and shrinking.
    // The bar is still 5e-7 tall: the section has not closed (its area is not gone
    // within the allowance's height), and is refused, not capped.
    let (h, top) = (2e-7f64, 5e-7);
    let pts = [[0.0, 0.0, 0.0, 0.0], [14.0, 0.0, 0.0, 0.0], [14.0, h, 0.0, 0.0], [10.0, h, 0.0, 0.0], [10.0, top, 0.0, 0.0], [0.0, top, 0.0, 0.0]];
    let drafts = [0.0, 0.0, (-h / 1e12).atan().to_degrees(), 0.0, 0.0, 0.0];
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 2e12)).expect("refused");
    assert!(e.contains("pinches") && !e.contains("closes"), "{e}");

    // The same slow top wall on a plain rectangle (x = 0..10, y = 0..h) genuinely closes on a ridge
    // near z = 1e12: the whole section collapses within the resolved height bracket and builds cleanly.
    let rect_pts = [[0.0, 0.0, 0.0, 0.0], [10.0, 0.0, 0.0, 0.0], [10.0, h, 0.0, 0.0], [0.0, h, 0.0, 0.0]];
    let rect_drafts = [0.0, 0.0, (-h / 1e12).atan().to_degrees(), 0.0];
    let rect_src = drafted_src(&rect_pts, &rect_drafts, 0.0, 2e12);
    assert!(refused(&rect_src).is_none(), "slow rectangle closure should build: {:?}", refused(&rect_src));
    let rf = field(&rect_src);
    assert!(rf([5.0, 0.5 * h, 0.0]) < 0.0 && rf([5.0, 0.5 * h, 1.5e12]) > 0.0);

    // A bar that stays strictly open at the first failing height H (positive height 2*s*d
    // at H even though it would close within 2*d past H - d) must still be refused as a pinch
    // rather than capped as a ridge closure, both upward and downward.
    let big_h = 5.0 * 2f64.powi(38);
    let d = 2f64.powi(-12);
    let s = 2f64.powi(-62);
    let spur_h = s * big_h;
    let bar_h = 2.5 * s * big_h + 2.0 * s * d;
    let bar_pts = [[0.0, 0.0, 0.0, 0.0], [14.0, 0.0, 0.0, 0.0], [14.0, spur_h, 0.0, 0.0], [10.0, spur_h, 0.0, 0.0], [10.0, bar_h, 0.0, 0.0], [0.0, bar_h, 0.0, 0.0]];
    let up_drafts = [0.0, 0.0, (-s).atan().to_degrees(), 0.0, (-2.5 * s).atan().to_degrees(), 0.0];
    let e_up = refused(&drafted_src(&bar_pts, &up_drafts, 0.0, 2f64.powi(41))).expect("upward pinch refused");
    assert!(e_up.contains("pinches") && !e_up.contains("closes"), "{e_up}");
    let dn_drafts = [0.0, 0.0, s.atan().to_degrees(), 0.0, (2.5 * s).atan().to_degrees(), 0.0];
    let e_dn = refused(&drafted_src(&bar_pts, &dn_drafts, -2f64.powi(41), 0.0)).expect("downward pinch refused");
    assert!(e_dn.contains("pinches") && !e_dn.contains("closes"), "{e_dn}");

    // A rectangle whose interval trace stops 2 ulps before its actual ridge closure H
    // (width 8, height 1.5, top slope -2^-41 over [0, (2^53 - 1) * 2^41]) must still find
    // the failing height H and close cleanly rather than being refused as a pinch.
    let wide_rect = [[0.0, 0.0, 0.0, 0.0], [8.0, 0.0, 0.0, 0.0], [8.0, 1.5, 0.0, 0.0], [0.0, 1.5, 0.0, 0.0]];
    let wide_drafts = [0.0, 0.0, (-2f64.powi(-41)).atan().to_degrees(), 0.0];
    let wide_end = ((1u64 << 53) - 1) as f64 * 2f64.powi(41);
    let wide_src = drafted_src(&wide_rect, &wide_drafts, 0.0, wide_end);
    assert!(refused(&wide_src).is_none(), "wide-span rectangle closure should build: {:?}", refused(&wide_src));
    let wf = field(&wide_src);
    assert!(wf([4.0, 0.5, 0.0]) < 0.0 && wf([4.0, 0.5, 4.0 * 2f64.powi(40)]) > 0.0);

    // Translating rectangle y in [1 + z, 2 + z] over [0, 2*B - 10] with B = 2^53 and
    // exact slopes [-1, 0, +1, 0]: at z = B - 1 both walls round to B so solve fails.
    // Single-ulp lookahead must stop at B - 1 (9007199254740991) and refuse rather than
    // jumping over it to B where solve succeeds again.
    let big_b = 2f64.powi(53);
    let shift_pts = [[0.0, 1.0, 0.0, 0.0], [10.0, 1.0, 0.0, 0.0], [10.0, 2.0, 0.0, 0.0], [0.0, 2.0, 0.0, 0.0]];
    let w = walls::Walls::new(&shift_pts, &[-1.0, 0.0, 1.0, 0.0]).unwrap();
    let e_shift = w.drafted(0.0, 2.0 * big_b - 10.0).err().expect("rounding-collapsed translating rectangle refused");
    assert!(e_shift.contains("9007199254740991") && !e_shift.contains("closes"), "{e_shift}");

    // Subnormal t retreat: square of side 2^-51 with top wall slope -0.75 over [0, 2^1023]
    // has certified t = 2^-1074 and height(t) = 2^-51, with 2^52 floats down to 2^-52;
    // bounded bit-index bisection must terminate immediately (<= 64 steps).
    let tiny = 2f64.powi(-51);
    let tiny_pts = [[0.0, 0.0, 0.0, 0.0], [tiny, 0.0, 0.0, 0.0], [tiny, tiny, 0.0, 0.0], [0.0, tiny, 0.0, 0.0]];
    let tw = walls::Walls::new(&tiny_pts, &[0.0, 0.0, -0.75, 0.0]).unwrap();
    let _ = tw.drafted(0.0, 2f64.powi(1023));

    // Lower-bound retreat in `attempt`: square of side 2^-53 with exact slopes [0, 1, 1, 0]
    // over [-1, 10] has back = 1/11 and lo = 0.0 with 2^52 floats up to 2^-52; bounded
    // bit-index bisection must terminate immediately.
    let s53 = 2f64.powi(-53);
    let sq53 = [[0.0, 0.0, 0.0, 0.0], [s53, 0.0, 0.0, 0.0], [s53, s53, 0.0, 0.0], [0.0, s53, 0.0, 0.0]];
    let w53 = walls::Walls::new(&sq53, &[0.0, 1.0, 1.0, 0.0]).unwrap();
    let _ = w53.drafted(-1.0, 10.0);
}
