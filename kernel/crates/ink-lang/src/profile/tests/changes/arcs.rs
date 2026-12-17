use super::*;

#[test]
fn an_arc_drafted_away_between_two_samples_is_found() {
    // A radius-5 arc rounds the corner where the right wall x = X(z) and the top
    // y = Y(z) meet: that corner runs along the circle's tangent at (3, 4) d, inside
    // it only from z = 0.52125 to 0.54125, between the samples 0.5 and 0.5625. There
    // the arc vanishes and the corner is sharp; past it the arc comes back.
    let d = 0.999998;
    let corner = |z: f64| [3.0 * d + 0.8 * (z - 0.53125), 4.0 * d - 0.6 * (z - 0.53125)];
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let [x, y] = corner(z);
        let mut s = vec![[-6.0, -6.0, 0.0], [x, -6.0, 0.0]];
        if x * x + y * y > 25.0 {
            let (a, b) = ([x, (25.0 - x * x).sqrt()], [(25.0 - y * y).sqrt(), y]);
            let sweep = b[1].atan2(b[0]) - a[1].atan2(a[0]);
            s.extend([[a[0], a[1], (sweep / 4.0).tan()], [b[0], b[1], 0.0]]);
        } else {
            s.push([x, y, 0.0]);
        }
        s.push([-6.0, y, 0.0]);
        s
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    let drafts = [0.0, 0.8f64.atan().to_degrees(), 0.0, (-0.6f64).atan().to_degrees(), 0.0];
    // Over 0..1 the arc comes back, which a trim cannot carry: refused, saying where
    // (once its chord, growing as the root of its height past 0.54125, passes the
    // allowance).
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 1.0)).expect("refused");
    assert!((0.54125..0.5417).contains(&back_at(&e)), "{e}");
    // Ending in the gap, the arc is trimmed where it vanishes.
    let f = field(&drafted_src(&pts, &drafts, 0.0, 0.53));
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.0, &[0.52125, 0.53]) {
        holds(&f, Some(&sec(z.clamp(0.0, 0.53))), z, allow, ([-7.0, -7.0], [4.0, 5.0]), "arc");
    }
    lipschitz(&f, [-7.0, -7.0, -0.5], [4.0, 5.0, 1.0], 37, "arc");
}

#[test]
fn an_arc_moving_round_its_circle_as_it_vanishes_is_trimmed() {
    // A unit arc from 10 to 99 degrees, above y = -20, between a right wall x = X(z)
    // and a wall whose outward normal is at 179 degrees, n.p = K(z): over z = 0..1, X
    // runs from cos 10 to cos 170 and K from cos 80 to cos 9 degrees, so both ends of
    // the arc run round to 170 degrees, where it vanishes at z = 1 (its sweep falling
    // at 6.14 radians a unit of z, while its first chord's projection grows). Past
    // there it stays gone (its ends cross further): the walls meet at a sharp top.
    let deg = |a: f64| a.to_radians();
    let n = [deg(179.0).cos(), deg(179.0).sin()];
    let xr = |z: f64| deg(10.0).cos() + z * (deg(170.0).cos() - deg(10.0).cos());
    let kl = |z: f64| deg(80.0).cos() + z * (deg(9.0).cos() - deg(80.0).cos());
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let (x, k) = (xr(z), kl(z));
        let at_y = |y: f64| (k - n[1] * y) / n[0];
        let (tr, tl) = (x.acos(), deg(179.0) - k.acos());
        let mut s = vec![[at_y(-20.0), -20.0, 0.0], [x, -20.0, 0.0]];
        if tl > tr {
            s.extend([[tr.cos(), tr.sin(), ((tl - tr) / 4.0).tan()], [tl.cos(), tl.sin(), 0.0]]);
        } else {
            s.push([x, (k - n[0] * x) / n[1], 0.0]);
        }
        s
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    let drafts = [0.0, (deg(170.0).cos() - deg(10.0).cos()).atan().to_degrees(), 0.0, (deg(9.0).cos() - deg(80.0).cos()).atan().to_degrees()];
    let z1 = 1.005;
    let f = field(&drafted_src(&pts, &drafts, 0.0, z1));
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.5, &[1.0, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-2.0, -21.0], [2.0, 2.0]), "arc round its circle");
    }
    // Just under the sharp top at z = 1.004 (about (-0.9926, -0.0889)) is inside; just
    // over it, inside the unit circle the arc was on, is not.
    let top = sec(1.004)[2];
    assert!(f([top[0] - 1e-3, top[1] - 0.1, 1.004]) < 0.0, "under the top: {}", f([top[0] - 1e-3, top[1] - 0.1, 1.004]));
    assert!(f([top[0], top[1] + 0.05, 1.004]) > 0.0, "over the top: {}", f([top[0], top[1] + 0.05, 1.004]));
    lipschitz(&f, [-2.0, -21.0, -0.5], [2.0, 2.0, 1.5], 47, "arc round its circle");
}

#[test]
fn a_trimmed_arc_is_read_against_the_walls_left_after_a_later_trim() {
    // The arc of an_arc_drafted_away_between_two_samples_is_found, the square cut
    // below its right wall by x - y <= c(z), c falling 3 a unit of z, which reaches
    // the corner the arc left at z = 0.535: the bottom vanishes at z = 0.2034 (c = 0,
    // the cut reaching the left wall), the arc at 0.52125, the right wall at 0.535,
    // and the corner left (the cut meeting the top) stays inside the arc's circle
    // through z = 0.55. The arc, read against its old right wall, would come back
    // near 0.542; against the cut, it stays gone.
    let d = 0.999998;
    let corner = |z: f64| [3.0 * d + 0.8 * (z - 0.53125), 4.0 * d - 0.6 * (z - 0.53125)];
    let cut = |z: f64| {
        let c = corner(0.535);
        c[0] - c[1] - 3.0 * (z - 0.535)
    };
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let ([x, y], k) = (corner(z), cut(z));
        let mut s = if k > 0.0 { vec![[-6.0, -6.0, 0.0], [k - 6.0, -6.0, 0.0]] } else { vec![[-6.0, -6.0 - k, 0.0]] };
        if x - y < k {
            s.push([x, x - k, 0.0]);
            if x * x + y * y > 25.0 {
                let (a, b) = ([x, (25.0 - x * x).sqrt()], [(25.0 - y * y).sqrt(), y]);
                let sweep = b[1].atan2(b[0]) - a[1].atan2(a[0]);
                s.extend([[a[0], a[1], (sweep / 4.0).tan()], [b[0], b[1], 0.0]]);
            } else {
                s.push([x, y, 0.0]);
            }
        } else {
            s.push([y + k, y, 0.0]);
        }
        s.push([-6.0, y, 0.0]);
        s
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    assert_eq!(pts.len(), 6, "{pts:?}");
    let drafts = [0.0, (-3.0 / 2f64.sqrt()).atan().to_degrees(), 0.8f64.atan().to_degrees(), 0.0, (-0.6f64).atan().to_degrees(), 0.0];
    let z1 = 0.55;
    let f = field(&drafted_src(&pts, &drafts, 0.0, z1));
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.0, &[0.535 + cut(0.535) / 3.0, 0.52125, 0.535, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-7.0, -7.0], [4.0, 5.0]), "arc and cut");
    }
    // The corner at z = 0.55 (the cut meeting the top) is inside the circle: just
    // under the top, inside the cut is in the section and past it is not.
    let [x, y] = [cut(0.55) + corner(0.55)[1], corner(0.55)[1]];
    assert!(x * x + y * y < 25.0, "({x}, {y})");
    let (inside, past) = (f([x - 2e-3, y - 1e-3, z1]), f([x + 2e-3, y - 1e-3, z1]));
    assert!(inside < 0.0 && past > 0.0, "beside the corner: {inside} inside, {past} past");
    lipschitz(&f, [-7.0, -7.0, -0.5], [4.0, 5.0, 1.0], 53, "arc and cut");
}

#[test]
fn an_arc_trimmed_at_a_reflex_join_stays_gone() {
    // The rectangle x <= -3, 0 <= y <= 4.5 - z with a concave radius-5 arc about the
    // origin taking over its right wall above (-3, 4), clockwise to the top: it
    // vanishes at z = 0.5, where the top reaches (-3, 4), and the rectangle carries on.
    // Drawn back in, the arc meets the right wall at (-3, 4), on the branch the reflex
    // join takes, not at (-3, -4).
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let y = 4.5 - z;
        if y > 4.0 {
            let e = [-(25.0 - y * y).sqrt(), y];
            let sweep = e[1].atan2(e[0]) - 4f64.atan2(-3.0);
            vec![[-10.0, 0.0, 0.0], [-3.0, 0.0, 0.0], [-3.0, 4.0, (sweep / 4.0).tan()], [e[0], e[1], 0.0], [-10.0, y, 0.0]]
        } else {
            vec![[-10.0, 0.0, 0.0], [-3.0, 0.0, 0.0], [-3.0, y, 0.0], [-10.0, y, 0.0]]
        }
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    let z1 = 2.0;
    let src = drafted_src(&pts, &[0.0, 0.0, 0.0, -45.0, 0.0], 0.0, z1);
    let f = field(&src);
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 2.5, &[0.5, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-11.0, -1.0], [-1.0, 5.0]), "reflex arc");
    }
    lipschitz(&f, [-11.0, -1.0, -0.5], [-1.0, 5.0, 2.5], 59, "reflex arc");
}

#[test]
fn an_arc_trimmed_before_its_apex_stays_gone_past_it() {
    // The rectangle -10 <= x <= -3, 0 <= y <= 3 with a convex bump over its corner
    // (-3, 3): an arc of radius 5 - z about the origin. It vanishes at z = 5 - sqrt 18,
    // the circle through the corner, and its cone has its apex at z = 5: past there it
    // has no circle to come back on. The rectangle carries on to z = 6.
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let r = 5.0 - z;
        if r * r > 18.0 {
            let h = (r * r - 9.0).sqrt();
            let sweep = 3f64.atan2(-h) - h.atan2(-3.0);
            vec![[-10.0, 0.0, 0.0], [-3.0, 0.0, 0.0], [-3.0, h, (sweep / 4.0).tan()], [-h, 3.0, 0.0], [-10.0, 3.0, 0.0]]
        } else {
            vec![[-10.0, 0.0, 0.0], [-3.0, 0.0, 0.0], [-3.0, 3.0, 0.0], [-10.0, 3.0, 0.0]]
        }
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    let z1 = 6.0;
    let f = field(&drafted_src(&pts, &[0.0, 0.0, -45.0, 0.0, 0.0], 0.0, z1));
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 6.5, &[5.0 - 18f64.sqrt(), 5.0, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-11.0, -1.0], [-1.0, 5.0]), "bump");
    }
    lipschitz(&f, [-11.0, -1.0, -0.5], [-1.0, 5.0, 6.5], 61, "bump");
}

#[test]
fn a_major_arc_whose_ends_close_up_is_not_trimmed() {
    // A disc of radius 1 + z with a slot 1e-8 wide cut along +x down to a cap
    // x = 0.5 - z: its arc runs counter-clockwise from 5e-9 to 2 pi - 5e-9 radians.
    // The cap vanishes at z = 0.5, where the slot's sides meet at the origin; the
    // arc's chord there, 1.5e-8, is under the allowance, but the arc is a whole
    // circle long and growing: it stays.
    let d = 5e-9f64;
    let b = ((std::f64::consts::TAU - 2.0 * d) / 4.0).tan();
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let (r, c) = (1.0 + z, 0.5 - z);
        let mut s = vec![[r * d.cos(), r * d.sin(), b], [r * d.cos(), -r * d.sin(), 0.0]];
        if c > 0.0 {
            s.extend([[c, -c * d.tan(), 0.0], [c, c * d.tan(), 0.0]]);
        } else {
            s.push([0.0, 0.0, 0.0]);
        }
        s
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    let src = drafted_src(&pts, &[45.0, 0.0, -45.0, 0.0], 0.0, 1.0);
    let f = field(&src);
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.5, &[0.5, 1.0]) {
        holds(&f, Some(&sec(z.clamp(0.0, 1.0))), z, allow, ([-2.5, -2.5], [2.5, 2.5]), "slotted disc");
    }
    lipschitz(&f, [-2.5, -2.5, -0.5], [2.5, 2.5, 1.5], 67, "slotted disc");
}

#[test]
fn a_straight_wall_trimmed_before_its_neighbour_is_watched_past_it() {
    // Above y = 0 and right of x = -10, left of the concave arc x = -sqrt(25 - y^2),
    // under three walls: B, x <= -4.95 + z / 2; C, y <= 1 + z; and D, y <= 1 + z +
    // (x + sqrt 21 - 2 (z - 1)) / 10. B vanishes between the arc and C at z = 0.1848,
    // and C at z = 1, where D reaches the arc at (-sqrt 21, 2), inside B. The corner
    // the arc and D meet at then runs out past B at z = 2.7348: there B cuts it
    // again, which a trim cannot carry. Refused, saying where; built short of it.
    let s21 = 21f64.sqrt();
    let (zb, zc) = (0.18481157563002257, 2.7347856517481546);
    let xb = |z: f64| -4.95 + 0.5 * z;
    let dk = |z: f64| 1.0 + z + (s21 - 2.0 * (z - 1.0)) / 10.0;
    let on_d = |z: f64| {
        let a = dk(z);
        let x = (-a / 5.0 - ((a / 5.0).powi(2) - 4.04 * (a * a - 25.0)).sqrt()) / 2.02;
        [x, a + x / 10.0]
    };
    let arc_to = |e: P| [-5.0, 0.0, ((e[1].atan2(e[0]) - std::f64::consts::PI) / 4.0).tan()];
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let (y, a) = (1.0 + z, dk(z));
        let mut s = vec![[-10.0, 0.0, 0.0]];
        if z < zb {
            let e = [xb(z), (25.0 - xb(z).powi(2)).sqrt()];
            s.extend([arc_to(e), [e[0], e[1], 0.0], [xb(z), y, 0.0], [2.0 * (z - 1.0) - s21, y, 0.0]]);
        } else if z < 1.0 {
            let e = [-(25.0 - y * y).sqrt(), y];
            s.extend([arc_to(e), [e[0], e[1], 0.0], [2.0 * (z - 1.0) - s21, y, 0.0]]);
        } else {
            let e = on_d(z);
            s.extend([arc_to(e), [e[0], e[1], 0.0]]);
        }
        s.push([-10.0, a - 1.0, 0.0]);
        s
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    let d = (0.8 / 1.01f64.sqrt()).atan().to_degrees();
    let drafts = [0.0, 0.0, 0.5f64.atan().to_degrees(), 45.0, d, 0.0];
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 3.0)).expect("refused");
    assert!((back_at(&e) - zc).abs() < 1e-3 && e.contains("(-4.95, "), "{e}");
    let z1 = 2.5;
    let f = field(&drafted_src(&pts, &drafts, 0.0, z1));
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 3.0, &[zb, 1.0, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-11.0, -1.0], [-2.0, 5.0]), "B, C and D");
    }
    lipschitz(&f, [-11.0, -1.0, -0.5], [-2.0, 5.0, 3.0], 71, "B, C and D");
}

#[test]
fn an_arc_whose_wall_beside_it_has_missed_its_circle_stays_gone_past_a_later_trim() {
    // The rectangle -10 <= x <= -3, -5 <= y <= 1 with a convex bump over its corner
    // (-3, 1), an arc of radius 5 - z about the origin, and its bottom right cut by
    // x + y <= -7 + 2 z. The arc vanishes at z = 5 - sqrt 10, its circle through the
    // corner; past z = 2 the wall x = -3 beside it misses its circle (r < 3): it is
    // gone for good. The cut takes x = -3 at z = 2.5, its corner with the top then
    // running from (-3, 1) to (-1, 1) at z = 3.5, into the circle (at z = 10 / 3):
    // the arc, already gone for good, does not come back there.
    let gone = 5.0 - 10f64.sqrt();
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let r = 5.0 - z;
        let mut s = vec![[-10.0, -5.0, 0.0], [-2.0 + 2.0 * z, -5.0, 0.0]];
        if z < 2.5 {
            s.push([-3.0, -4.0 + 2.0 * z, 0.0]);
            if r * r > 10.0 {
                let (h, g) = ((r * r - 9.0).sqrt(), (r * r - 1.0).sqrt());
                let sweep = 1f64.atan2(-g) - h.atan2(-3.0);
                s.extend([[-3.0, h, (sweep / 4.0).tan()], [-g, 1.0, 0.0]]);
            } else {
                s.push([-3.0, 1.0, 0.0]);
            }
        } else {
            s.push([-8.0 + 2.0 * z, 1.0, 0.0]);
        }
        s.push([-10.0, 1.0, 0.0]);
        s
    };
    let pts: Vec<[f64; 4]> = sec(0.0).iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    assert_eq!(pts.len(), 6, "{pts:?}");
    let drafts = [0.0, 2f64.sqrt().atan().to_degrees(), 0.0, -45.0, 0.0, 0.0];
    let z1 = 3.5;
    let src = drafted_src(&pts, &drafts, 0.0, z1);
    let f = try_field(&src).unwrap_or_else(|e| panic!("{}", e.message));
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 4.0, &[gone, 2.0, 2.5, 10.0 / 3.0, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-11.0, -6.0], [6.0, 6.0]), "dead arc");
    }
    lipschitz(&f, [-11.0, -6.0, -0.5], [6.0, 6.0, 4.0], 73, "dead arc");
}

#[test]
fn a_straight_wall_trimmed_beside_an_arc_is_watched_as_the_arc_turns() {
    // Above y = -2 and right of x = -60, left of the concave arc x = -sqrt(25 - y^2),
    // under three walls: B, x <= -4; C, y <= 4 - 5 z; and D, y <= -1 - sqrt(24) / 5 +
    // 3 (z - 1) - x / 5. B vanishes between the arc and C at z = 0.2, and C at z = 1,
    // where D reaches the arc at (-sqrt 24, -1): there the arc's outward normal,
    // (sqrt 24, 1) / 5, puts B's outside the arc's and D's. But as the corner the arc
    // and D meet rises round the circle, the arc turns: D reaches (-4, 3) at z = 1 +
    // (3.2 + sqrt(24) / 5) / 3, where B cuts the corner again (at z = 2.5 it runs from
    // (-4, 3) to (-4, 3.5 + (4 - sqrt 24) / 5)). Refused, saying where; built short of
    // it. The same chain closed on its other side (the arc convex, the corner reflex,
    // each draft reversed) has the same edge come back there: refused alike.
    let s24 = 24f64.sqrt();
    let back = 1.0 + (3.2 + s24 / 5.0) / 3.0;
    let yd = |z: f64, x: f64| -1.0 - s24 / 5.0 + 3.0 * (z - 1.0) - x / 5.0;
    let sweep = -(0.75f64.atan() + (2.0 / 21f64.sqrt()).atan());
    let arc = [-(21f64.sqrt()), -2.0, (sweep / 4.0).tan(), 0.0];
    let chain = [arc, [-4.0, 3.0, 0.0, 0.0], [-4.0, 4.0, 0.0, 0.0], [-40.0 - s24, 4.0, 0.0, 0.0], [-60.0, yd(0.0, -60.0), 0.0, 0.0]];
    let (c, d) = ((-5f64).atan().to_degrees(), (15.0 / 26f64.sqrt()).atan().to_degrees());
    let mut pts = vec![[-60.0, -2.0, 0.0, 0.0]];
    pts.extend(chain);
    let drafts = [0.0, 0.0, 0.0, c, d, 0.0];
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 3.0)).expect("refused");
    assert!((back_at(&e) - back).abs() < 1e-3 && e.contains("(-4, 3)"), "{e}");
    let src = drafted_src(&pts, &drafts, 0.0, 2.3);
    assert!(refused(&src).is_none(), "{:?}", refused(&src));
    let f = field(&src);
    for z in [0.5, 1.5, 2.3] {
        let v = f([-30.0, 0.0, z]);
        assert!(v < 0.0, "inside at (-30, 0, {z}): {v}");
    }
    let mut other = chain.to_vec();
    other.extend([[-60.0, 20.0, 0.0, 0.0], [10.0, 20.0, 0.0, 0.0], [10.0, -2.0, 0.0, 0.0]]);
    let reversed = [0.0, 0.0, -c, -d, 0.0, 0.0, 0.0, 0.0];
    let e = refused(&drafted_src(&other, &reversed, 0.0, 3.0)).expect("refused");
    assert!((back_at(&e) - back).abs() < 1e-3 && e.contains("(-4, 3)"), "{e}");
    assert!(refused(&drafted_src(&other, &reversed, 0.0, 2.3)).is_none());
}

/// A staircase: the plateau y <= 0 left of x = 0, the step x <= 0 down to a slope
/// x + y <= 2u - 1 (u = z - 0.01), over x >= -5, y >= -5. Its corner (0, 0) is
/// capped by a run of walls drafted in, y <= x - 2u, a convex arc about (3, -1) of
/// radius sqrt 10 - u, and y <= 4x - 4u (then, with `cap`, y + x / 2 <= 3u / 4), all
/// of which shrink to the corner at u = 0. Past u = 0.312 the line after the arc
/// misses its circle: the arc, in the middle of the run, has ended for good. The
/// slope takes the step at u = 0.5, its corner with the plateau then running right
/// along y = 0, into the arc's circle at u = 1.096 (and out past y <= 4x - 4u at u =
/// 1, which cuts no edge there). Its points and drafts, and its section past u = 0.
fn staircase(cap: bool) -> (Vec<[f64; 4]>, Vec<f64>, impl Fn(f64) -> Vec<[f64; 3]>) {
    let u = |z: f64| z - 0.01;
    let r0 = 10f64.sqrt() + 0.01;
    let root = |a: f64, b: f64, c: f64, s: f64| (-b + s * (b * b - 4.0 * a * c).sqrt()) / (2.0 * a);
    // The arc's ends at u = -0.01, where y = x + 0.02 and y = 4x + 0.04 meet the circle.
    let a1 = root(2.0, -3.96, 10.0404 - r0 * r0, -1.0);
    let a2 = root(17.0, 2.32, 10.0816 - r0 * r0, 1.0);
    let (p1, p2) = ([a1, a1 + 0.02], [a2, 4.0 * a2 + 0.04]);
    let ang = |p: P| (p[1] + 1.0).atan2(p[0] - 3.0);
    let bulge = ((ang(p2) - ang(p1)) / 4.0).tan();
    assert!(bulge > 0.0, "{bulge}");
    let mut pts = vec![
        [-5.0, 0.0, 0.0, 0.0],
        [-5.0, -5.0, 0.0, 0.0],
        [3.98, -5.0, 0.0, 0.0],
        [0.0, -1.02, 0.0, 0.0],
        [0.0, 0.02, 0.0, 0.0],
        [p1[0], p1[1], bulge, 0.0],
        [p2[0], p2[1], 0.0, 0.0],
    ];
    let deg = |s: f64| s.atan().to_degrees();
    let mut drafts = vec![0.0, 0.0, deg(2f64.sqrt()), 0.0, deg(-(2f64.sqrt())), -45.0, deg(-4.0 / 17f64.sqrt())];
    if cap {
        // y + x / 2 <= -0.0075 at u = -0.01 meets y = 4x + 0.04, then y = 0 at x = -0.015.
        let a = -0.0475 / 4.5;
        pts.extend([[a, 4.0 * a + 0.04, 0.0, 0.0], [-0.015, 0.0, 0.0, 0.0]]);
        drafts.extend([deg(0.75 / 1.25f64.sqrt()), 0.0]);
    } else {
        pts.push([-0.01, 0.0, 0.0, 0.0]);
        drafts.push(0.0);
    }
    let sec = move |z: f64| -> Vec<[f64; 3]> {
        let u = u(z);
        let mut s = vec![[-5.0, 0.0, 0.0], [-5.0, -5.0, 0.0], [2.0 * u + 4.0, -5.0, 0.0]];
        if u < 0.5 {
            s.extend([[0.0, 2.0 * u - 1.0, 0.0], [0.0, 0.0, 0.0]]);
        } else {
            s.push([2.0 * u - 1.0, 0.0, 0.0]);
        }
        s
    };
    (pts, drafts, sec)
}

#[test]
fn an_arc_dead_in_the_middle_of_a_trimmed_run_stays_gone_past_a_later_trim() {
    // The staircase's dead arc does not come back where the corner runs into its circle.
    let (pts, drafts, sec) = staircase(false);
    let z1 = 1.5;
    let src = drafted_src(&pts, &drafts, 0.0, z1);
    let f = try_field(&src).unwrap_or_else(|e| panic!("{}", e.message));
    let allow = 100.0 * allowance(&pts);
    for z in heights(0.02, 2.0, &[0.322, 0.51, 1.106, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-6.0, -6.0], [7.0, 1.0]), "staircase");
    }
    lipschitz(&f, [-6.0, -6.0, 0.02], [7.0, 1.0, 2.0], 79, "staircase");
}

#[test]
fn a_straight_wall_trimmed_with_a_dead_arc_is_still_watched() {
    // The staircase capped by y + x / 2 <= 3u / 4 too: retiring the dead arc leaves
    // the run's straight walls watched. The corner the slope and the plateau meet at,
    // (2u - 1, 0), runs out past the cap at u = 2, where it cuts the plateau back
    // (to x = 3.75 at u = 2.5): refused there, saying where. Built short of it, the
    // section is the staircase's.
    let (pts, drafts, sec) = staircase(true);
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 2.6)).expect("refused");
    assert!((back_at(&e) - 2.01).abs() < 1e-3 && e.contains("to (-0.015, 0)"), "{e}");
    let z1 = 1.5;
    let src = drafted_src(&pts, &drafts, 0.0, z1);
    let f = try_field(&src).unwrap_or_else(|e| panic!("{}", e.message));
    let allow = 100.0 * allowance(&pts);
    for z in heights(0.02, 2.0, &[0.51, 1.01, z1]) {
        holds(&f, Some(&sec(z.clamp(0.0, z1))), z, allow, ([-6.0, -6.0], [7.0, 1.0]), "capped staircase");
    }
}

#[test]
fn a_straight_wall_crossed_harmlessly_is_still_watched_for_a_return() {
    // Above y = -4.5 and right of x = -60, left of the concave arc x = -sqrt(25 - y^2),
    // under B, x <= -4; C, y <= -2 - 1.5 z; and D, y <= -3.5 + 3 (z - 1) - (x - x0) / 5,
    // x0 = -sqrt(51) / 2. B vanishes at z = 2/3, and C at z = 1, where D reaches the arc
    // at (x0, -3.5), outside B. The corner the arc and D meet at then rises round the
    // circle, crossing B at (-4, -3), cutting no edge there (inside B, the corner
    // convex), and back at (-4, 3), where B cuts it again: refused there, saying where.
    let x0 = -(51f64.sqrt()) / 2.0;
    let back = 1.0 + (6.5 + (-4.0 - x0) / 5.0) / 3.0;
    let yd = |z: f64, x: f64| -3.5 + 3.0 * (z - 1.0) - (x - x0) / 5.0;
    let s = 4.75f64.sqrt();
    let sweep = (-3f64).atan2(-4.0) - (-4.5f64).atan2(-s);
    let pts = [
        [-60.0, -4.5, 0.0, 0.0],
        [-s, -4.5, (sweep / 4.0).tan(), 0.0],
        [-4.0, -3.0, 0.0, 0.0],
        [-4.0, -2.0, 0.0, 0.0],
        [x0 - 22.5, -2.0, 0.0, 0.0],
        [-60.0, yd(0.0, -60.0), 0.0, 0.0],
    ];
    let drafts = [0.0, 0.0, 0.0, (-1.5f64).atan().to_degrees(), (15.0 / 26f64.sqrt()).atan().to_degrees(), 0.0];
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 4.0)).expect("refused");
    assert!((back_at(&e) - back).abs() < 1e-3 && e.contains("(-4, -3)"), "{e}");
    let src = drafted_src(&pts, &drafts, 0.0, 3.0);
    assert!(refused(&src).is_none(), "{:?}", refused(&src));
    let f = field(&src);
    for z in [0.5, 1.5, 2.5, 3.0] {
        let v = f([-30.0, -4.0, z]);
        assert!(v < 0.0, "inside at (-30, -4, {z}): {v}");
    }
}

#[test]
fn a_straight_wall_crossed_within_its_allowance_is_still_watched_for_a_return() {
    // The chain of a_straight_wall_trimmed_beside_an_arc_is_watched_as_the_arc_turns,
    // B moved to x <= -4.999999, just inside the arc's leftmost point (-5, 0), and C
    // to y <= 1 - 2z. B vanishes at z = 0.4984 and C at z = 1, where D reaches the arc
    // at (-sqrt 24, -1), outside B. The corner the arc and D meet at then rises round
    // the circle, crossing into B at z = 1.32554 (cutting no edge there) and out again
    // at z = 1.32765, only 1e-6 inside it between (under the allowance): there B
    // cuts the corner again (0.817 long at z = 1.6). Refused there, saying where.
    let s24 = 24f64.sqrt();
    let xb = -4.999999f64;
    let yd = |z: f64, x: f64| -1.0 - s24 / 5.0 + 3.0 * (z - 1.0) - x / 5.0;
    let top = (25.0 - xb * xb).sqrt();
    let sweep = -((2.0 / 21f64.sqrt()).atan() + (top / -xb).atan());
    let pts = [
        [-60.0, -2.0, 0.0, 0.0],
        [-(21f64.sqrt()), -2.0, (sweep / 4.0).tan(), 0.0],
        [xb, top, 0.0, 0.0],
        [xb, 1.0, 0.0, 0.0],
        [-25.0 - s24, 1.0, 0.0, 0.0],
        [-60.0, yd(0.0, -60.0), 0.0, 0.0],
    ];
    let drafts = [0.0, 0.0, 0.0, (-2f64).atan().to_degrees(), (15.0 / 26f64.sqrt()).atan().to_degrees(), 0.0];
    let e = refused(&drafted_src(&pts, &drafts, 0.0, 1.6)).expect("refused");
    assert!((back_at(&e) - 1.32765).abs() < 2e-3 && e.contains("(-4.999999, "), "{e}");
    // Must build cleanly past the harmless first crossing at z = 1.32554 up to z = 1.3266 (before the return at 1.32765).
    for end in [1.3, 1.3266] {
        let src = drafted_src(&pts, &drafts, 0.0, end);
        assert!(refused(&src).is_none(), "z = 0..{end}: {:?}", refused(&src));
    }
    let f = field(&drafted_src(&pts, &drafts, 0.0, 1.3266));
    for z in [0.5, 1.0, 1.3, 1.3266] {
        let v = f([-30.0, -1.0, z]);
        assert!(v < 0.0, "inside at (-30, -1, {z}): {v}");
    }
}
