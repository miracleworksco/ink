//! Each source against its textbook formula, the field's laws in free space, and the bounds against the truth.

use super::kernel::PER_AMP;
use super::*;
use ink_core::v3::norm;
use std::f64::consts::PI;

fn rig(sources: Vec<(Kind, Frame)>) -> Rig {
    Rig { sources: sources.into_iter().enumerate().map(|(i, (k, at))| Source::new(&format!("s{i}"), k, at).unwrap()).collect() }
}

fn one(kind: Kind) -> Rig {
    rig(vec![(kind, Frame::WORLD)])
}

/// The rotation by `deg` about `axis`, then a move to `origin`.
fn turned(axis: V3, deg: f64, origin: V3) -> Frame {
    let k = scale(axis, 1.0 / norm(axis));
    let (s, c) = deg.to_radians().sin_cos();
    let turn = |v: V3| -> V3 {
        let (kv, d) = (cross(k, v), ink_core::v3::dot(k, v));
        std::array::from_fn(|i| v[i] * c + kv[i] * s + k[i] * d * (1.0 - c))
    };
    Frame { origin, axes: Frame::WORLD.axes.map(turn) }
}

fn close(got: f64, want: f64, rel: f64, what: &str) {
    assert!((got - want).abs() <= rel * want.abs(), "{what}: {got:e}, not {want:e} (off by {:.2e})", (got / want - 1.0).abs());
}

fn apart(a: V3, b: V3) -> f64 {
    norm(sub(a, b))
}

const N52: f64 = 1.45;

/// mu0/4pi's worth of T for a current in A along mm.
fn mu0_mm() -> f64 {
    MU0 * 1e3
}

#[test]
fn a_loop_on_its_axis_is_the_textbook_formula() {
    let (r, amps) = (25.0, 2.0);
    let g = one(Kind::Loop { r, turns: 1.0, amps });
    for z in [0.0, 1e-3, 0.3, 10.0, -25.0, 80.0, 2500.0] {
        let (b, error) = g.b([0.0, 0.0, z]).unwrap();
        close(b[2], mu0_mm() * amps * r * r / (2.0 * (r * r + z * z).powf(1.5)), 1e-13, "loop on axis");
        assert!(b[0].hypot(b[1]) <= error && error < 1e-12 * b[2]);
    }
}

/// Bz and B_rho off the axis by the complete elliptic integrals K and E, by their arithmetic-geometric mean.
fn loop_by_elliptic(r: f64, amps: f64, rho: f64, z: f64) -> (f64, f64) {
    let (outer, inner) = ((r + rho) * (r + rho) + z * z, (r - rho) * (r - rho) + z * z);
    let k2 = 4.0 * r * rho / outer;
    let (mut a, mut b, mut sum, mut two) = (1.0, (1.0 - k2).sqrt(), 1.0 - 0.5 * k2, 0.5);
    // It doubles its digits each time.
    for _ in 0..8 {
        let c = 0.5 * (a - b);
        (a, b) = (0.5 * (a + b), (a * b).sqrt());
        two *= 2.0;
        sum -= two * c * c;
    }
    let k = PI / (2.0 * a);
    let e = k * sum;
    let c = 2.0 * PER_AMP * amps / outer.sqrt();
    (c * (k + (r * r - rho * rho - z * z) / inner * e), c * z / rho * (-k + (r * r + rho * rho + z * z) / inner * e))
}

#[test]
fn a_loop_off_its_axis_is_its_elliptic_integrals() {
    let (r, amps) = (25.0, 2.0);
    let g = one(Kind::Loop { r, turns: 1.0, amps });
    for (rho, z) in [(5.0, 3.0), (12.0, -7.0), (24.0, 0.0), (24.9, 0.05), (25.0, 0.2), (26.0, 1.0), (60.0, 40.0), (200.0, 10.0)] {
        let (bz, side) = loop_by_elliptic(r, amps, rho, z);
        let b = g.b([0.6 * rho, 0.8 * rho, z]).unwrap().0;
        assert!(apart(b, [0.6 * side, 0.8 * side, bz]) < 1e-11 * bz.hypot(side), "rho {rho}, z {z}: {b:?}, not {bz:e} along z and {side:e} out");
    }
}

#[test]
fn a_helmholtz_pair_is_even_to_the_fourth_order() {
    let (r, turns, amps) = (50.0, 100.0, 1.0);
    let g = one(Kind::Helmholtz { r, turns, amps });
    let b0 = 0.8f64.powf(1.5) * mu0_mm() * turns * amps / r;
    let centre = g.field([0.0; 3]).unwrap();
    close(centre.b[2], b0, 1e-14, "centre");
    assert!(centre.gradient[2][2].abs() < 1e-15 * b0 / r, "its first derivative is none: {:e}", centre.gradient[2][2]);
    // Bz(z) = b0 (1 - 144/125 (z/r)^4 + O(z^6)): no second or third derivative, and that fourth. The
    // sixth-order term's share at z is about (z/r)^2.
    let dz = |z: f64| g.field([0.0, 0.0, z]).unwrap().gradient[2][2] * r / b0;
    for z in [0.5, 1.0, 2.0] {
        let u: f64 = z / r;
        close(g.b([0.0, 0.0, z]).unwrap().0[2] / b0 - 1.0, -144.0 / 125.0 * u.powi(4), 2.0 * u * u + 1e-15 / u.powi(4), "fourth order");
        close(dz(z), -4.0 * 144.0 / 125.0 * u.powi(3), 3.0 * u * u, "its slope is a cube: no second or third derivative");
        close(dz(-z), -dz(z), 1e-9, "even in z");
    }
    let step = 0.05;
    let second = (dz(step) - dz(-step)) / (2.0 * step / r);
    let third = (dz(step) - 2.0 * dz(0.0) + dz(-step)) / (step / r).powi(2);
    assert!(second.abs() < 2.0 * 12.0 * 144.0 / 125.0 * (step / r).powi(2) && third.abs() < 1e-8, "second {second:e}, third {third:e}");
}

#[test]
fn a_helmholtz_pairs_spread_over_a_sphere_is_its_expansion_and_bounded() {
    let r = 50.0;
    let g = one(Kind::Helmholtz { r, turns: 100.0, amps: 1.0 });
    // The fourth-degree term over a ball of radius s: Bz = b0 (1 - 144/125 (s/r)^4 P4(cos)), P4 from -3/7 to 1,
    // and |B| is Bz to the eighth order.
    for s in [1.0, 2.0] {
        let u = g.over(&Region::Ball { r: s }, &Frame::WORLD).unwrap();
        let want = 144.0 / 125.0 * (s / r).powi(4) * (1.0 + 3.0 / 7.0);
        let (spread, tilt) = (u.spread.unwrap(), u.tilt.unwrap());
        close(spread.value, want, 0.01, "spread");
        let (lo, hi) = spread.bounds.expect("bounded");
        assert!(lo <= want * 1.001 && want <= hi && hi < 1.3 * want, "spread of {want:e} within {lo:e} to {hi:e}");
        // Across the axis that term is sin P4'(cos) / 5 of its size, at most 0.5275.
        let lean = (0.5275 * 144.0 / 125.0 * (s / r).powi(4)).to_degrees();
        close(tilt.value, lean, 0.01, "tilt");
        assert!(tilt.bounds.unwrap().1 >= lean && tilt.bounds.unwrap().1 < 1.4 * lean, "{tilt:?}");
    }
}

#[test]
fn a_maxwell_pairs_gradient_is_even_to_the_fifth_order() {
    let (r, turns, amps) = (50.0, 100.0, 1.0);
    let g = one(Kind::Maxwell { r, turns, amps });
    let dz = |z: f64| g.field([0.0, 0.0, z]).unwrap().gradient[2][2];
    // By the loop's formula, d = sqrt(3) r / 2: 3 mu0 N I r^2 d / (r^2 + d^2)^(5/2).
    let d = 0.5 * 3f64.sqrt() * r;
    close(dz(0.0), 3.0 * mu0_mm() * turns * amps * r * r * d / (r * r + d * d).powf(2.5), 1e-13, "gradient");
    assert!((dz(1.0) / dz(0.0) - 1.0).abs() < 5.0 * (1.0f64 / r).powi(4));
}

#[test]
fn a_solenoid_on_its_axis_is_the_textbook_formula_inside_and_out() {
    let (r, length, turns, amps) = (8.0, 40.0, 320.0, 0.7);
    let g = one(Kind::Solenoid { inner: r, outer: r, length, layers: 1, turns, amps });
    for z in [0.0, 5.0, 19.0, 25.0, 120.0] {
        let end = |s: f64| s / r.hypot(s);
        let want = 0.5 * mu0_mm() * turns * amps / length * (end(z + 0.5 * length) - end(z - 0.5 * length));
        close(g.b([0.0, 0.0, z]).unwrap().0[2], want, 1e-11, "solenoid");
    }
    // Layers are solenoids of their own, sharing the turns; and it is as many loops, close wound.
    let layered = one(Kind::Solenoid { inner: 8.0, outer: 10.0, length, layers: 2, turns, amps });
    let each = rig([8.0, 10.0].map(|r| (Kind::Solenoid { inner: r, outer: r, length, layers: 1, turns: turns / 2.0, amps }, Frame::WORLD)).into());
    let p = [3.0, 1.0, 24.0];
    assert!(apart(layered.b(p).unwrap().0, each.b(p).unwrap().0) < 1e-17);
    let n = 4000;
    let loops = rig((0..n).map(|i| (Kind::Loop { r, turns: turns / n as f64, amps }, Frame::at([0.0, 0.0, length * ((i as f64 + 0.5) / n as f64 - 0.5)]))).collect());
    for p in [[3.0, 1.0, 2.0], [12.0, 0.0, 15.0]] {
        let b = g.b(p).unwrap().0;
        assert!(apart(b, loops.b(p).unwrap().0) < 1e-6 * norm(b), "{p:?}: a sheet of current is its loops'");
    }
}

#[test]
fn a_disc_magnet_and_a_ring_on_their_axis_are_the_textbook_formula() {
    let on_axis = |r: f64, l: f64, z: f64| {
        let end = |s: f64| s / r.hypot(s);
        0.5 * N52 * (end(z + 0.5 * l) - end(z - 0.5 * l))
    };
    let (r, length) = (5.0, 3.0);
    let g = one(Kind::CylinderMagnet { r, length, bore: 0.0, br: N52 });
    for z in [0.0, 1.0, -1.4, 1.6, 2.5, 10.0, 30.0, 100.0] {
        close(g.b([0.0, 0.0, z]).unwrap().0[2], on_axis(r, length, z), 1e-11, "disc");
    }
    let ring = one(Kind::CylinderMagnet { r, length, bore: 2.0, br: N52 });
    for z in [0.0, 1.0, 2.5, 10.0] {
        close(ring.b([0.0, 0.0, z]).unwrap().0[2], on_axis(r, length, z) - on_axis(2.0, length, z), 1e-11, "ring");
    }
}

#[test]
fn a_bar_magnet_on_its_axis_is_the_arctangent_formula() {
    let (a, b, l) = (10.0, 6.0, 4.0);
    let g = one(Kind::BlockMagnet { size: [a, b, l], br: [0.0, 0.0, N52] });
    for gap in [0.1, 1.0, 3.0, 20.0, 60.0] {
        let end = |z: f64| (a * b / (2.0 * z * (4.0 * z * z + a * a + b * b).sqrt())).atan();
        close(g.b([0.0, 0.0, 0.5 * l + gap]).unwrap().0[2], N52 / PI * (end(gap) - end(gap + l)), 1e-11, "bar");
    }
    // A cube's middle is a third of its remanence short of it, whichever way it is magnetized.
    let br = [0.3, -0.8, 1.1];
    let cube = one(Kind::BlockMagnet { size: [7.0; 3], br });
    assert!(apart(cube.b([0.0; 3]).unwrap().0, scale(br, 2.0 / 3.0)) < 1e-15);
}

#[test]
fn a_straight_wire_and_a_square_of_wire_are_the_textbook_formulas() {
    let g = one(Kind::Path { points: vec![[0.0, 0.0, -30.0], [0.0, 0.0, 50.0]], turns: 1.0, amps: 4.0 });
    let (d, z) = (7.0f64, 10.0);
    let want = PER_AMP * 4.0 / d * ((z + 30.0) / d.hypot(z + 30.0) - (z - 50.0) / d.hypot(z - 50.0));
    let b = g.b([d, 0.0, z]).unwrap().0;
    close(b[1], want, 1e-14, "wire");
    assert_eq!(g.b([0.0, 0.0, 80.0]).unwrap().0, [0.0; 3], "past its end, on its line");
    let s = 20.0;
    let square = Kind::Path { points: vec![[s, s, 0.0], [-s, s, 0.0], [-s, -s, 0.0], [s, -s, 0.0], [s, s, 0.0]], turns: 3.0, amps: 2.0 };
    close(one(square).b([0.0; 3]).unwrap().0[2], 2.0 * 2f64.sqrt() * MU0 / PI * 6.0 / (2.0 * s * 1e-3), 1e-14, "square");
}

/// One of each source, turned and moved about.
fn mixed(at: &Frame) -> Rig {
    let kinds = [
        (Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 1.5, br: N52 }, turned([1.0, 2.0, 0.5], 40.0, [20.0, 0.0, 3.0])),
        (Kind::BlockMagnet { size: [10.0, 6.0, 4.0], br: [0.4, -0.9, 1.0] }, turned([0.2, -1.0, 0.7], 115.0, [-18.0, 5.0, 0.0])),
        (Kind::Helmholtz { r: 40.0, turns: 120.0, amps: 1.5 }, turned([1.0, 0.0, 0.3], 70.0, [0.0, 2.0, 1.0])),
        (Kind::Solenoid { inner: 6.0, outer: 8.0, length: 20.0, layers: 3, turns: 300.0, amps: -2.0 }, turned([0.0, 1.0, 0.1], 20.0, [0.0, -25.0, 6.0])),
        (
            Kind::Path { points: vec![[0.0, 0.0, 0.0], [9.0, 0.0, 0.0], [9.0, 5.0, 4.0], [0.0, 0.0, 0.0]], turns: 20.0, amps: 3.0 },
            turned([1.0, 1.0, 1.0], 200.0, [4.0, 22.0, -8.0]),
        ),
    ];
    rig(kinds.into_iter().map(|(k, f)| (k, at.compose(&f))).collect())
}

/// Points among, and far from, `mixed`'s sources, none in a magnet.
const ABOUT: [V3; 7] = [[0.0, 0.0, 0.0], [3.0, -4.0, 6.0], [13.0, 2.0, 0.5], [-10.0, 11.0, 3.0], [0.5, -25.0, 7.0], [60.0, -50.0, 30.0], [-9.0, 20.0, -14.0]];

#[test]
fn free_space_has_no_divergence_and_no_curl() {
    let g = mixed(&Frame::WORLD);
    for p in ABOUT {
        let f = g.field(p).unwrap();
        let d = f.gradient;
        let size = d.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
        let laws = [d[0][0] + d[1][1] + d[2][2], d[2][1] - d[1][2], d[0][2] - d[2][0], d[1][0] - d[0][1]];
        assert!(laws.iter().all(|l| l.abs() < 1e-12 * size), "at {p:?}: div and curl {laws:?} T/mm, of gradients of {size:e}");
        assert!(laws.iter().all(|l| l.abs() <= 6.0 * f.error[1]), "and within the error it states");
    }
}

#[test]
fn the_gradient_is_the_fields_slope() {
    let g = mixed(&Frame::WORLD);
    let h = 1e-3;
    for p in ABOUT {
        let f = g.field(p).unwrap();
        for j in 0..3 {
            let step = |k: f64| {
                let mut q = p;
                q[j] += k * h;
                g.b(q).unwrap().0
            };
            let (a, b, c, d) = (step(-2.0), step(-1.0), step(1.0), step(2.0));
            for i in 0..3 {
                let slope = (a[i] - 8.0 * b[i] + 8.0 * c[i] - d[i]) / (12.0 * h);
                assert!((slope - f.gradient[i][j]).abs() < 1e-10 * norm(f.b).max(1e-3), "at {p:?}, dB{i}/dx{j}: {} by steps {slope}", f.gradient[i][j]);
            }
        }
    }
}

#[test]
fn a_whole_rig_turned_turns_its_field() {
    let (still, at) = (mixed(&Frame::WORLD), turned([0.3, -0.8, 0.45], 137.0, [12.0, -7.0, 31.0]));
    let moved = mixed(&at);
    for p in ABOUT {
        let (a, b) = (still.field(p).unwrap(), moved.field(at.point(p)).unwrap());
        assert!(apart(at.direction(a.b), b.b) < 1e-13 * norm(b.b), "at {p:?}: {:?}, not {:?}", b.b, at.direction(a.b));
    }
    // And the forces with it.
    let (a, b) = (still.force(0).unwrap(), moved.force(0).unwrap());
    assert!(apart(at.direction(a.force), b.force) < 1e-9 * norm(b.force) && apart(at.direction(a.torque), b.torque) < 1e-9 * norm(b.torque));
}

/// The wanted values: the pole faces' charge summed over their area by mpmath, at 17 digits or more.
#[test]
fn off_axis_fields_are_a_high_precision_integrals_and_within_their_stated_error() {
    let disc = Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 0.0, br: 1.45 };
    let block = Kind::BlockMagnet { size: [10.0, 6.0, 4.0], br: [0.4, -0.9, 1.0] };
    let cases: &[(&Kind, V3, V3)] = &[
        (&disc, [3.0, 2.0, 4.0], [0.09142988009872319, 0.06095325339914879, 0.15503264442252816]),
        (&disc, [7.0, -1.0, 0.5], [0.0369543586891254, -0.005279194098446486, -0.12656363063357223]),
        (&disc, [30.0, 40.0, -20.0], [-0.00010910207747888114, -0.0001454694366385082, -0.00010181044746897338]),
        (&disc, [6.0, 0.0, 3.0], [0.1579890923530817, 0.0, 0.01961480755441078]),
        (&block, [8.0, 2.0, 1.0], [0.0261050687649107, 0.05619902758714385, -0.046849823683268865]),
        (&block, [1.0, 1.0, 6.0], [-0.005828308194739018, 0.06672851913689929, 0.07648023621599707]),
        (&block, [6.0, 4.0, 4.0], [0.012124820894886853, 0.06259127146608387, -0.014516646025141822]),
        (&block, [-60.0, 30.0, 45.0], [-8.638868178348711e-6, 2.9738979047417424e-5, -4.0743017686955923e-5]),
    ];
    for (kind, p, want) in cases {
        let (b, error) = one((*kind).clone()).b(*p).unwrap();
        assert!(apart(b, *want) <= error && error < 1e-9 * norm(*want), "{kind:?} at {p:?}: {b:?}, not {want:?}: off {:e}, states {error:e}", apart(b, *want));
    }
}

#[test]
fn a_point_on_a_surface_an_edge_or_a_wire_is_refused_not_infinite() {
    let disc = one(Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 0.0, br: N52 });
    let refused = |g: &Rig, p: V3, why: &str| {
        let r = g.field(p).unwrap_err();
        assert!(r.why.contains(why) && r.source == "s0" && !r.hint.is_empty(), "{p:?}: {r}");
        assert!(g.b(p).is_err());
    };
    refused(&disc, [1.0, 0.0, 1.5], "on its surface");
    refused(&disc, [3.0, 4.0, 0.0], "on its surface");
    refused(&disc, [5.000_001, 0.0, 1.500_001], "from a sharp edge");
    let block = one(Kind::BlockMagnet { size: [10.0, 6.0, 4.0], br: [0.0, 0.0, 1.0] });
    refused(&block, [5.0, 1.0, 0.0], "on its surface");
    refused(&block, [5.0, 3.0, 2.0], "from a sharp edge");
    refused(&one(Kind::Loop { r: 5.0, turns: 1.0, amps: 1.0 }), [0.0, 5.0, 0.0], "a wire of no thickness");
    refused(&one(Kind::Path { points: vec![[0.0; 3], [9.0, 0.0, 0.0]], turns: 1.0, amps: 1.0 }), [4.0, 0.0, 0.0], "a wire of no thickness");
    // Beside each, a number: along a face's plane past its edge, and over its corner.
    for p in [[5.0 + 1e-3, 1.0, 2.0], [5.0, 3.0, 2.001], [0.0, 0.0, 2.0 + 1e-6], [7.0, 3.0, 2.0], [5.0, 9.0, 2.0]] {
        let f = block.field(p).unwrap();
        assert!(f.b.iter().chain(f.gradient.iter().flatten()).all(|v| v.is_finite()), "{p:?}: {f:?}");
    }
    let region = Region::Ball { r: 1.0 };
    assert!(disc.over(&region, &Frame::at([0.0, 0.0, 1.5])).unwrap_err().why.contains("surface"));
}

#[test]
fn a_magnets_flux_is_whole_across_its_faces() {
    // The part of B through a pole face, and along a side, is the same just inside and just outside.
    let e = 1e-7;
    let disc = one(Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 2.0, br: N52 });
    let across = |g: &Rig, p: V3, n: V3| {
        let b = |s: f64| ink_core::v3::dot(g.b(ink_core::v3::add(p, scale(n, s * e))).unwrap().0, n);
        assert!((b(1.0) - b(-1.0)).abs() < 1e-5, "{p:?}: {} inside, {} outside", b(-1.0), b(1.0));
    };
    across(&disc, [3.0, 1.0, 1.5], [0.0, 0.0, 1.0]);
    across(&disc, [0.0, 5.0, 0.4], [0.0, 1.0, 0.0]);
    across(&disc, [2.0, 0.0, 0.4], [1.0, 0.0, 0.0]);
    let block = one(Kind::BlockMagnet { size: [10.0, 6.0, 4.0], br: [0.4, -0.9, 1.0] });
    across(&block, [5.0, 1.0, 0.5], [1.0, 0.0, 0.0]);
    across(&block, [1.0, -3.0, 0.5], [0.0, 1.0, 0.0]);
    across(&block, [0.0, 0.0, 2.0], [0.0, 0.0, 1.0]);
}

#[test]
fn a_regions_grid_integrates_polynomials() {
    let ball = Region::Ball { r: 2.0 };
    let can = Region::Cylinder { r: 2.0, length: 3.0 };
    let cube = Region::Box { size: [2.0, 3.0, 4.0] };
    // x^2 over a ball r^2/5, a disc r^2/4, a side a^2/12; x^2 z^2: r^4/35.
    for (region, powers, want) in [
        (&ball, [0, 0, 0], 1.0),
        (&ball, [2, 0, 0], 0.8),
        (&ball, [0, 0, 2], 0.8),
        (&ball, [2, 0, 2], 16.0 / 35.0),
        (&ball, [1, 2, 0], 0.0),
        (&can, [0, 0, 0], 1.0),
        (&can, [0, 2, 0], 1.0),
        (&can, [2, 0, 2], 0.75),
        (&can, [4, 0, 0], 2.0),
        (&cube, [2, 0, 0], 1.0 / 3.0),
        (&cube, [0, 4, 2], 81.0 / 16.0 / 5.0 * 4.0 / 3.0),
    ] {
        let got = region.moment(16, powers);
        assert!((got - want).abs() < 1e-13, "{region:?} {powers:?}: {got}, not {want}");
    }
}

#[test]
fn a_regions_bounds_hold_what_a_fine_search_finds() {
    let near = turned([1.0, 0.4, 0.0], 25.0, [3.0, 2.0, 9.0]);
    let g = rig(vec![
        (Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 0.0, br: N52 }, Frame::WORLD),
        (Kind::BlockMagnet { size: [4.0; 3], br: [1.2, 0.0, 0.3] }, Frame::at([14.0, 0.0, 8.0])),
    ]);
    for region in [Region::Ball { r: 2.0 }, Region::Box { size: [3.0, 2.0, 1.0] }, Region::Cylinder { r: 1.5, length: 3.0 }] {
        let u = g.over(&region, &near).unwrap();
        let (least, largest) = (u.least.bounds.unwrap(), u.largest.bounds.unwrap());
        let widest = u.tilt.unwrap();
        let tilt = widest.bounds.unwrap();
        let half = region.half();
        let (mut lo, mut hi, mut lean, mut sum, mut n) = (f64::INFINITY, 0.0f64, 0.0f64, 0.0, 0.0);
        let steps = 40;
        let at = |i: i32| f64::from(2 * i - steps) / f64::from(steps);
        for i in 0..=steps {
            for j in 0..=steps {
                for k in 0..=steps {
                    let q = [half[0] * at(i), half[1] * at(j), half[2] * at(k)];
                    if region.holds(q) {
                        let b = g.b(near.point(q)).unwrap().0;
                        let z = near.axes[2];
                        (lo, hi) = (lo.min(norm(b)), hi.max(norm(b)));
                        lean = lean.max(norm(cross(b, z)).atan2(ink_core::v3::dot(b, z)).to_degrees());
                        (sum, n) = (sum + norm(b), n + 1.0);
                    }
                }
            }
        }
        assert!(least.0 <= lo && u.least.value <= lo * (1.0 + 2e-3), "{region:?}: least {lo}, {least:?}");
        assert!(largest.1 >= hi && u.largest.value >= hi * (1.0 - 2e-3), "{region:?}: largest {hi}, {largest:?}");
        assert!(largest.1 - least.0 < 1.2 * (hi - lo), "{region:?}: bounds {} wide on a range of {}", largest.1 - least.0, hi - lo);
        assert!(tilt.1 >= lean && widest.value >= lean - 0.1 && tilt.0 <= widest.value, "{region:?}: tilt {lean}, {tilt:?}");
        let mean = u.mean.bounds.unwrap();
        assert!(mean.0 <= u.mean.value && u.mean.value <= mean.1 && (sum / n / u.mean.value - 1.0).abs() < 0.01, "{region:?}: mean {}, {mean:?}, found {}", u.mean.value, sum / n);
    }
    // A source within the ball about a region: values, and no bounds.
    let wide = g.over(&Region::Box { size: [12.0, 12.0, 0.5] }, &Frame::at([0.0, 0.0, 3.0])).unwrap();
    assert!(wide.largest.bounds.is_none() && wide.unbounded.unwrap().contains("s0"));
}

#[test]
fn a_coil_with_no_current_makes_no_field_and_no_nonsense() {
    let g = rig(vec![(Kind::Loop { r: 9.0, turns: 10.0, amps: 0.0 }, Frame::WORLD), (Kind::Loop { r: 9.0, turns: 10.0, amps: 0.0 }, Frame::at([0.0, 0.0, 5.0]))]);
    let u = g.over(&Region::Ball { r: 1.0 }, &Frame::WORLD).unwrap();
    for r in [u.least, u.largest, u.mean] {
        let (lo, hi) = r.bounds.unwrap();
        assert!(r.value == 0.0 && lo == 0.0 && hi < 1e-9, "{r:?}");
    }
    assert!(u.spread.is_none() && u.tilt.is_none(), "no field has no evenness and no direction");
    assert!(norm(g.force(0).unwrap().force) == 0.0);
}

/// Two loops on one axis: mutual inductance's slope, by its elliptic integrals.
fn loops_pull(a: f64, b: f64, d: f64, ia: f64, ib: f64) -> f64 {
    2.0 * PI * b * ib * loop_by_elliptic(a, ia, b, d).1 * 1e-3
}

#[test]
fn forces_are_the_textbooks_and_opposite() {
    // Two loops, currents alike: they attract.
    let (a, b, d) = (30.0, 20.0, 12.0);
    let g = rig(vec![(Kind::Loop { r: a, turns: 50.0, amps: 2.0 }, Frame::WORLD), (Kind::Loop { r: b, turns: 80.0, amps: 1.0 }, Frame::at([0.0, 0.0, d]))]);
    let f = g.force(1).unwrap();
    close(f.force[2], -loops_pull(a, b, d, 100.0, 80.0), 1e-11, "loops");
    let back = g.force(0).unwrap();
    assert!(apart(f.force, scale(back.force, -1.0)) < 1e-11 * norm(f.force));

    // A magnet and the sheet of current that has its field feel the same: charge against current.
    let (r, length) = (5.0, 4.0);
    let amps = N52 * length / mu0_mm();
    let place = turned([1.0, 0.0, 0.2], 30.0, [2.0, 1.0, 11.0]);
    let other = (Kind::BlockMagnet { size: [6.0, 8.0, 3.0], br: [0.2, 0.0, 1.3] }, place);
    let as_magnet = rig(vec![(Kind::CylinderMagnet { r, length, bore: 0.0, br: N52 }, Frame::WORLD), other.clone()]);
    let as_coil = rig(vec![(Kind::Solenoid { inner: r, outer: r, length, layers: 1, turns: 1.0, amps }, Frame::WORLD), other]);
    let (m, c) = (as_magnet.force(0).unwrap(), as_coil.force(0).unwrap());
    assert!(apart(m.force, c.force) < 1e-8 * norm(m.force) && apart(m.torque, c.torque) < 1e-8 * norm(m.torque), "{m:?}\n{c:?}");
    // Action and reaction, and their torques about one point.
    let o = as_magnet.force(1).unwrap();
    assert!(apart(m.force, scale(o.force, -1.0)) < 1e-8 * norm(m.force));
    let about = ink_core::v3::add(o.torque, cross(place.origin, o.force));
    assert!(apart(m.torque, scale(about, -1.0)) < 1e-8 * norm(m.torque), "{:?} and {about:?}", m.torque);

    // Far apart, two dipoles: 3 mu0 m1 m2 / (2 pi d^4), and the dipole estimate meets the integral.
    let far = |d: f64| {
        rig(vec![(Kind::CylinderMagnet { r, length, bore: 0.0, br: N52 }, Frame::WORLD), (Kind::CylinderMagnet { r, length, bore: 0.0, br: N52 }, Frame::at([0.0, 0.0, d]))])
    };
    let g = far(400.0);
    let f = g.force(1).unwrap();
    let m = g.sources[0].moment().unwrap()[2];
    close(m, N52 / MU0 * PI * r * r * length * 1e-9, 1e-14, "moment");
    close(f.force[2], -3.0 * MU0 * m * m / (2.0 * PI * 0.4f64.powi(4)), 1e-3, "dipoles");
    close(f.dipole.unwrap()[0][2], f.force[2], 1e-3, "dipole estimate");
    // Touching, long bars pull as Br^2 A / 2 mu0.
    let (r, length) = (5.0, 400.0);
    let bars = rig([0.0, length].map(|z| (Kind::CylinderMagnet { r, length, bore: 0.0, br: N52 }, Frame::at([0.0, 0.0, z]))).into());
    assert!(bars.overlaps().is_none(), "touching is not sharing space");
    let f = bars.force(1).unwrap();
    let want = -N52 * N52 * PI * r * r * 1e-6 / (2.0 * MU0);
    close(f.force[2], want, 2e-3, "touching");
    assert!(f.error.is_none(), "{f:?}");
}

#[test]
fn magnets_that_share_space_are_found() {
    let disc = Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 0.0, br: N52 };
    let g = rig(vec![(disc.clone(), Frame::WORLD), (disc.clone(), Frame::at([0.0, 0.0, 2.9]))]);
    let found = g.overlaps().unwrap();
    let deep = found.depth.unwrap();
    assert!(found.names == ["s0", "s1"] && deep > 0.0 && deep <= 0.05 + 1e-9, "{deep}");
    let nested = rig(vec![
        (Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 2.0, br: N52 }, Frame::WORLD),
        (Kind::CylinderMagnet { r: 1.9, length: 3.0, bore: 0.0, br: N52 }, Frame::WORLD),
    ]);
    assert!(nested.overlaps().is_none(), "one in the other's bore");
}

#[test]
fn a_source_that_cannot_be_is_refused() {
    for (kind, why) in [
        (Kind::Loop { r: 0.0, turns: 1.0, amps: 1.0 }, "above 0"),
        (Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 5.0, br: 1.0 }, "bore"),
        (Kind::Path { points: vec![[0.0; 3], [0.0; 3]], turns: 1.0, amps: 1.0 }, "are the same"),
        (Kind::Solenoid { inner: 5.0, outer: 4.0, length: 9.0, layers: 2, turns: 9.0, amps: 1.0 }, "outside its inner"),
        (Kind::BlockMagnet { size: [1.0; 3], br: [f64::NAN, 0.0, 0.0] }, "finite"),
    ] {
        assert!(Source::new("s", kind.clone(), Frame::WORLD).unwrap_err().contains(why), "{kind:?}");
    }
}

/// The force between long parallel wires: mu0 I1 I2 l / (2 pi d), which close loops come to.
#[test]
fn loops_far_closer_than_their_size_pull_as_parallel_wires() {
    let (r, d) = (1000.0, 0.1);
    let g = rig([0.0, d].map(|z| (Kind::Loop { r, turns: 1.0, amps: 10.0 }, Frame::at([0.0, 0.0, z]))).into());
    let f = g.force(1).unwrap().force;
    let want = -loops_pull(r, r, d, 10.0, 10.0);
    close(want, -MU0 * 100.0 * r / d, 1e-5, "parallel wires");
    close(f[2], want, 1e-8, "close loops");
}

#[test]
fn a_force_met_at_one_spot_of_a_long_wire_is_found() {
    let path = |x: f64, y0: f64, y1: f64| {
        let points = vec![[-x, y0, 0.0], [x, y0, 0.0], [x, y1, 0.0], [-x, y1, 0.0], [-x, y0, 0.0]];
        (Kind::Path { points, turns: 1.0, amps: 100.0 }, Frame::WORLD)
    };
    let g = rig(vec![path(50.0, -50.0, 0.0), path(0.5, 0.1, 1.1)]);
    let (large, small) = (g.force(0).unwrap().force, g.force(1).unwrap().force);
    assert!(apart(large, scale(small, -1.0)) < 1e-6 * norm(small), "{large:?} and {small:?}");
    close(norm(large), 0.018181, 1e-4, "the large path's force");
}

#[test]
fn a_region_whose_points_round_together_is_not_bounded_by_them() {
    let far = 1e16;
    let g = rig(vec![(Kind::Loop { r: 10.0, turns: 1.0, amps: 1.0 }, Frame::at([far; 3]))]);
    let u = g.over(&Region::Ball { r: 0.1 }, &Frame::at([far, far, far + 10.0])).unwrap();
    // At its near pole, 9.9 mm from the loop.
    let near = mu0_mm() * 100.0 / (2.0 * (100.0f64 + 9.9 * 9.9).powf(1.5));
    assert!(u.largest.bounds.is_none_or(|b| b.1 >= near), "{:?} leaves out {near:e}", u.largest);
}

#[test]
fn sizes_whose_cubes_overflow_give_the_field_or_none() {
    for size in [1e-110, 1e-60, 1e60, 1e110, 1e150] {
        let far = Frame::WORLD;
        let g = rig(vec![(Kind::Loop { r: size, turns: 1.0, amps: size }, far)]);
        close(g.b([0.0; 3]).unwrap().0[2], 0.5 * mu0_mm(), 1e-13, "a loop's centre");
        let s = size;
        let square = vec![[s, s, 0.0], [-s, s, 0.0], [-s, -s, 0.0], [s, -s, 0.0], [s, s, 0.0]];
        let g = rig(vec![(Kind::Path { points: square, turns: 1.0, amps: size }, far)]);
        close(g.b([0.0; 3]).unwrap().0[2], mu0_mm() * 2f64.sqrt() / PI, 1e-13, "a square's centre");
        for kind in [Kind::BlockMagnet { size: [size; 3], br: [0.0, 0.0, 1.2] }, Kind::CylinderMagnet { r: size, length: size, bore: 0.0, br: 1.2 }] {
            let unit = match kind {
                Kind::BlockMagnet { .. } => Kind::BlockMagnet { size: [1.0; 3], br: [0.0, 0.0, 1.2] },
                _ => Kind::CylinderMagnet { r: 1.0, length: 1.0, bore: 0.0, br: 1.2 },
            };
            let p = [0.3, 0.2, 1.1];
            let (b, want) = (one(kind).b(scale(p, size)).unwrap().0, one(unit).b(p).unwrap().0);
            assert!(apart(b, want) < 1e-12 * norm(want), "{size:e}: {b:?}, not {want:?}");
        }
    }
    // Past a double's range: no field, never none of it.
    let g = one(Kind::Loop { r: 1e-200, turns: 1.0, amps: 1e200 });
    assert!(g.b([0.0; 3]).is_err_and(|r| r.why.contains("range")) && g.field([0.0; 3]).is_err());
}

#[test]
fn thin_rings_that_share_space_are_found() {
    let ring = |r: f64| Kind::CylinderMagnet { r, length: 3.0, bore: r - 0.1, br: N52 };
    let at = |x: f64, z: f64| Frame::at([x, 0.0, z]);
    let shares = |a: Kind, b: Kind, f: Frame| rig(vec![(a, Frame::WORLD), (b, f)]).overlaps().is_some();
    assert!(shares(ring(10.0), ring(10.0), at(0.0, 0.0)), "the same place");
    assert!(shares(ring(10.0), ring(10.0), at(0.0, 2.0)), "part way up");
    assert!(shares(ring(10.0), ring(10.0), at(3.0, 0.0)), "crossing at two spots");
    assert!(shares(ring(10.0), ring(10.05), at(0.0, 0.0)), "half a wall");
    let through = turned([1.0, 0.0, 0.0], 90.0, [10.0, 0.0, 0.0]);
    assert!(shares(ring(10.0), Kind::CylinderMagnet { r: 0.02, length: 40.0, bore: 0.0, br: N52 }, through), "a wire of a rod through the wall");
    assert!(!shares(ring(10.0), ring(9.9), at(0.0, 0.0)), "one just inside the other touches it");
    assert!(!shares(ring(10.0), ring(10.0), at(0.0, 3.0)) && !shares(ring(10.0), ring(10.0), at(20.0, 0.0)), "end to end, side by side");
    let link = turned([1.0, 0.0, 0.0], 90.0, [10.0, 0.0, 0.0]);
    let chain = rig(vec![(ring(10.0), Frame::WORLD), (ring(9.0), link)]);
    assert_eq!(chain.overlaps(), None, "links of a chain");
}

#[test]
fn a_forces_bound_holds_the_truth_and_is_close() {
    // Loops, by their elliptic integrals: from far apart to a ten-thousandth of their size.
    for (a, b, d) in [(30.0, 20.0, 12.0), (30.0, 30.0, 1.0), (30.0, 29.0, 0.0), (1000.0, 1000.0, 0.1), (5.0, 80.0, 300.0)] {
        let g = rig(vec![(Kind::Loop { r: a, turns: 50.0, amps: 2.0 }, Frame::WORLD), (Kind::Loop { r: b, turns: 80.0, amps: 1.0 }, Frame::at([0.0, 0.0, d]))]);
        for (i, want) in [(1, -loops_pull(a, b, d, 100.0, 80.0)), (0, loops_pull(a, b, d, 100.0, 80.0))] {
            let f = g.force(i).unwrap();
            let error = f.error.unwrap();
            let whole = 2.0 * PI * b.min(a) * 80.0 * 1e-3 * norm(g.sources[1 - i].at.origin).max(1.0) * 1e-6;
            assert!((f.force[2] - want).abs() <= error[0] + 1e-9 * want.abs(), "{a} {b} {d}: {f:?}, not {want}");
            assert!(error[0] < 1e-5 * want.abs() + whole, "{a} {b} {d}: {f:?}");
        }
    }
    // A bound at a gap, and what each feels is what the other does.
    let disc = |z: f64| (Kind::CylinderMagnet { r: 5.0, length: 3.0, bore: 0.0, br: N52 }, Frame::at([0.0, 0.0, z]));
    let block = |at: V3| (Kind::BlockMagnet { size: [10.0, 10.0, 4.0], br: [0.3, 0.0, 1.2] }, Frame::at(at));
    let side = |x: f64, a: f64| (Kind::BlockMagnet { size: [10.0; 3], br: [1.3 * a.to_radians().sin(), 0.0, 1.3 * a.to_radians().cos()] }, Frame::at([x, 0.0, 0.0]));
    let ring = |z: f64| (Kind::CylinderMagnet { r: 9.0, length: 3.0, bore: 5.5, br: N52 }, Frame::at([0.0, 0.0, z]));
    let coil = |z: f64| (Kind::Solenoid { inner: 6.0, outer: 7.0, length: 12.0, layers: 2, turns: 200.0, amps: 2.0 }, Frame::at([0.0, 0.0, z]));
    for pair in [
        vec![disc(0.0), disc(3.05)],
        vec![block([0.0; 3]), block([0.5, 0.2, 4.1])],
        vec![disc(1.0), ring(0.0)],
        vec![disc(7.0), coil(0.0)],
        vec![block([0.0; 3]), disc(4.0)],
        vec![side(0.0, 0.0), side(10.05, 90.0)],
        vec![side(0.0, 30.0), side(10.05, 75.0)],
    ] {
        let g = rig(pair.clone());
        let [a, b] = [0, 1].map(|i| g.force(i).unwrap());
        let [ea, eb] = [&a, &b].map(|f| f.error.unwrap_or_else(|| panic!("{pair:?}: no bound")));
        let gross = norm(a.force);
        assert!(apart(a.force, scale(b.force, -1.0)) <= ea[0] + eb[0], "{pair:?}: {a:?}\n{b:?}");
        assert!(ea[0] < 1e-3 * gross && eb[0] < 1e-3 * gross, "{pair:?}: {a:?}\n{b:?}");
    }
}

#[test]
fn a_field_beside_a_rim_is_its_elliptic_integrals_however_near() {
    let (r, amps) = (1000.0, 10.0);
    let g = one(Kind::Loop { r, turns: 1.0, amps });
    for d in [30.0, 3.0, 0.3, 0.1, 0.01] {
        for (rho, z) in [(r + d, 0.0), (r - d, 0.3 * d), (r, d)] {
            let (bz, side) = loop_by_elliptic(r, amps, rho, z);
            let (b, error) = g.b([0.0, rho, z]).unwrap();
            assert!(apart(b, [0.0, side, bz]) < 1e-9 * bz.hypot(side) && error < 1e-8 * norm(b), "{d}: {b:?}, not {side:e}, {bz:e}; states {error:e}");
        }
    }
}

#[test]
fn a_tilt_is_at_least_what_its_error_leaves() {
    // Two loops all but cancel at the origin, leaving a field of their rounding's size and one across.
    let g = rig(vec![
        (Kind::Loop { r: 10.0, turns: 1.0, amps: 1e9 }, Frame::WORLD),
        (Kind::Loop { r: 10.0, turns: 1.0, amps: -1e9 }, Frame::WORLD),
        (Kind::Loop { r: 10.0, turns: 1.0, amps: 1e-5 }, turned([0.0, 1.0, 0.0], 90.0, [0.0; 3])),
    ]);
    let u = g.over(&Region::Ball { r: 0.01 }, &Frame::WORLD).unwrap();
    let (b, error) = g.b([0.0; 3]).unwrap();
    match u.tilt {
        None => assert!(u.least.bounds.unwrap().0 == 0.0, "{u:?}"),
        Some(t) => assert!(t.bounds.unwrap().0 <= 90.0 - (error / norm(b)).asin().to_degrees() + 1e-3, "{t:?}, off by {error:e} of {b:?}"),
    }
}

/// Whether `f` is given as within its bound of `want`, or as having no bound.
fn holds(f: V3, error: Option<f64>, want: V3) -> bool {
    error.is_none_or(|e| apart(f, want) <= e + 1e-6 * norm(want))
}

#[test]
fn a_force_far_from_the_origin_is_the_same_or_has_no_bound() {
    let s = 0.3;
    let square = Kind::Path { points: vec![[s, s, 0.0], [-s, s, 0.0], [-s, -s, 0.0], [s, -s, 0.0], [s, s, 0.0]], turns: 1.0, amps: 1000.0 };
    let pulled = |o: V3| {
        let up = add(o, [0.0, 0.0, 500.0]);
        rig(vec![(square.clone(), Frame::at(up)), (Kind::Loop { r: 1000.0, turns: 1.0, amps: 10_000.0 }, Frame::at(o))]).force(0).unwrap()
    };
    let near = pulled([0.0; 3]);
    close(near.force[2], -1.942221e-6, 1e-6, "at the origin");
    assert!(near.error.unwrap()[0] < 1e-3 * near.force[2].abs());
    // Crossed, one in the other: m x B.
    let turned_by = |o: V3| {
        let across = Frame { origin: o, ..turned([0.0, 1.0, 0.0], 90.0, o) };
        rig(vec![(Kind::Loop { r: 0.5, turns: 1.0, amps: 1000.0 }, across), (Kind::Loop { r: 1000.0, turns: 1.0, amps: 10_000.0 }, Frame::at(o))]).force(0).unwrap()
    };
    let crossed = turned_by([0.0; 3]);
    close(norm(crossed.torque), 0.0049348, 1e-5, "crossed");
    for far in [1e3, 1e9, 1e13, 1e16] {
        let f = pulled([far, far, 0.0]);
        assert!(holds(f.force, f.error.map(|e| e[0]), near.force) && apart(f.force, near.force) < 1e-6 * norm(near.force), "{far:e}: {f:?}");
        let t = turned_by([far; 3]);
        assert!(holds(t.torque, t.error.map(|e| e[1]), crossed.torque) && apart(t.torque, crossed.torque) < 1e-6 * norm(crossed.torque), "{far:e}: {t:?}");
    }
    // Where a place is no better than the parts are apart, nothing is sure.
    let far = pulled([1e16, 1e16, 0.0]);
    assert!(far.error.is_none_or(|e| e[0] > norm(far.force)), "{far:?}");
    // Nor is the field of a small path there, however far off it is asked.
    let g = rig(vec![(square, Frame::at([1e16, 1e16, 0.0]))]);
    let p = [1e16, 1e16, 1e6];
    let want = one(Kind::Loop { r: (4.0 * s * s / PI).sqrt(), turns: 1.0, amps: 1000.0 }).b([0.0, 0.0, 1e6]).unwrap().0;
    assert!(g.b(p).is_err() || apart(g.b(p).unwrap().0, want) <= g.b(p).unwrap().1 + 1e-6 * norm(want), "{:?}, not {want:?}", g.b(p));
}

#[test]
fn a_wire_in_a_magnets_metal_is_found_and_no_force_on_either_is_sure() {
    let magnet = |bore: f64| (Kind::CylinderMagnet { r: 10.0, length: 20.0, bore, br: 1.0 }, Frame::WORLD);
    let along_x = |o: V3| turned([0.0, 1.0, 0.0], 90.0, o);
    let coil = |r: f64, at: Frame| (Kind::Loop { r, turns: 1.0, amps: 100.0 }, at);
    let shares = |a: (Kind, Frame), b: (Kind, Frame)| {
        let g = rig(vec![a, b]);
        let found = g.overlaps().is_some_and(|o| o.depth.is_some());
        if found {
            assert!((0..2).all(|i| g.force(i).is_none_or(|f| f.error.is_none())), "{:?}", g.force(1));
        }
        found
    };
    assert!(shares(magnet(0.0), coil(1.0, along_x([0.0; 3]))), "inside it");
    assert!(shares(coil(30.0, along_x([0.0, 30.0, 0.0])), magnet(0.0)), "through it");
    assert!(shares(magnet(0.0), (Kind::Path { points: vec![[-50.0, 1.0, 2.0], [50.0, 3.0, -1.0]], turns: 1.0, amps: 1.0 }, Frame::WORLD)), "a straight wire through it");
    assert!(shares(magnet(0.0), (Kind::Solenoid { inner: 5.0, outer: 5.0, length: 60.0, layers: 1, turns: 9.0, amps: 1.0 }, Frame::WORLD)), "a winding in it");
    assert!(shares(magnet(0.0), (Kind::Helmholtz { r: 9.0, turns: 9.0, amps: 1.0 }, Frame::at([0.0, 0.0, 12.0]))), "one loop of a pair");
    // Round it, off it, and in its bore: apart, and sure.
    for at in [
        coil(12.0, Frame::WORLD),
        coil(5.0, Frame::at([0.0, 0.0, 14.0])),
        (Kind::Solenoid { inner: 10.5, outer: 12.0, length: 30.0, layers: 2, turns: 9.0, amps: 1.0 }, Frame::WORLD),
    ] {
        let g = rig(vec![magnet(0.0), at]);
        assert!(g.overlaps().is_none() && (0..2).all(|i| g.force(i).unwrap().error.is_some()), "{:?}", g.sources[1].kind);
    }
    let g = rig(vec![magnet(8.0), coil(3.0, along_x([0.0; 3]))]);
    assert!(g.overlaps().is_none());
    let [m, c] = [0, 1].map(|i| g.force(i).unwrap());
    assert!(apart(m.torque, scale(c.torque, -1.0)) <= m.error.unwrap()[1] + c.error.unwrap()[1] && norm(c.torque) > 0.0, "{m:?}\n{c:?}");
}

#[test]
fn a_field_whose_squares_underflow_has_its_own_tilt() {
    let ball = Region::Ball { r: 0.001 };
    let tilted = |amps: f64| rig(vec![(Kind::Loop { r: 10.0, turns: 1.0, amps }, turned([0.0, 1.0, 0.0], 30.0, [0.0; 3]))]).over(&ball, &Frame::WORLD).unwrap();
    for amps in [4e-158, 1e-200, 1e-250, 1.0, 1e160] {
        let u = tilted(amps);
        let t = u.tilt.unwrap();
        let (lo, hi) = t.bounds.unwrap();
        assert!((t.value - 30.0).abs() < 1e-3 && lo <= t.value && t.value <= hi && hi < 30.1, "{amps:e}: {t:?}");
        close(u.mean.value, tilted(1.0).mean.value * amps, 1e-9, "scales with its current");
    }
    // So small that rounding is all of it: no direction.
    assert!(tilted(1e-303).tilt.is_none());
}

#[test]
fn thin_rings_that_share_space_are_found_far_from_the_origin() {
    let ring = |r: f64| Kind::CylinderMagnet { r, length: 3.0, bore: r - 0.1, br: N52 };
    for far in [1e6, 1e12, 1e14, 1e16] {
        let g = rig(vec![(ring(10.0), Frame::at([far; 3])), (ring(10.0), Frame::at([far; 3]))]);
        assert!(g.overlaps().is_some_and(|o| o.depth.is_some()), "{far:e}");
        assert!(g.force(0).unwrap().error.is_none(), "{far:e}");
    }
    // Apart by less than a double can place them there: not called apart.
    let near = rig(vec![(ring(10.0), Frame::at([1e14; 3])), (ring(9.89), Frame::at([1e14; 3]))]);
    assert!(near.force(0).unwrap().error.is_none(), "{:?}", near.force(0));
    let clear = rig(vec![(ring(10.0), Frame::at([1e6; 3])), (ring(9.89), Frame::at([1e6; 3]))]);
    assert!(clear.overlaps().is_none());
}

#[test]
fn magnets_that_touch_have_no_bound_on_either() {
    let rod = |r: f64, length: f64, z: f64| (Kind::CylinderMagnet { r, length, bore: 0.0, br: 1.0 }, Frame::at([0.0, 0.0, z]));
    let bounds = |g: Rig| [0, 1].map(|i| g.force(i).unwrap().error.is_some());
    assert_eq!(bounds(rig(vec![rod(1.0, 2.0, 11.0), rod(10.0, 20.0, 0.0)])), [false; 2], "a small one on a large one's face");
    assert_eq!(bounds(rig(vec![rod(10.0, 20.0, 0.0), rod(1.0, 2.0, 11.01)])), [true; 2], "just off it");
    let block = |at: V3| (Kind::BlockMagnet { size: [4.0, 4.0, 2.0], br: [0.0, 0.0, 1.0] }, Frame::at(at));
    assert_eq!(bounds(rig(vec![block([0.0, 0.0, 11.0]), rod(10.0, 20.0, 0.0)])), [false; 2], "a block on it");
    assert_eq!(bounds(rig(vec![block([12.0, 0.0, 0.0]), rod(10.0, 20.0, 0.0)])), [false; 2], "a block against its side");
    let side = |x: f64| rig(vec![rod(1.0, 2.0, 0.0), (Kind::CylinderMagnet { r: 10.0, length: 20.0, bore: 0.0, br: 1.0 }, Frame::at([x, 0.0, 0.0]))]);
    assert_eq!((bounds(side(11.0)), bounds(side(11.01))), ([false; 2], [true; 2]), "side by side");
    let ringed = |r: f64| rig(vec![rod(r, 2.0, 0.0), (Kind::CylinderMagnet { r: 9.0, length: 8.0, bore: 5.0, br: 1.0 }, Frame::WORLD)]);
    assert_eq!((bounds(ringed(5.0)), bounds(ringed(4.99))), ([false; 2], [true; 2]), "in a bore");
}
