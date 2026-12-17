//! The bounds of a box's material where faces meet and where they curve (faces.rs): they hold the exact volume and
//! moments of shapes known in closed form, and stay as tight as they were made.

use super::adaptive::Integrals;
use super::bounds::box_volume;
use super::faces::{ALWAYS, MAYBE, NEVER, Region, Round};
use super::{ACCURACY, Until, integrate};
use crate::test_fields::B;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_points};
use ink_core::graph::{BinOp, NodeId, UnOp, Var};
use ink_core::interval::I;
use ink_core::tape::{OWN_TAPE_AT_MOST, Tape};
use std::f64::consts::PI;
use std::sync::Arc;

fn xorshift(mut seed: u64) -> impl FnMut() -> f64 {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn unit() -> [I; 3] {
    [I::new(0.0, 1.0); 3]
}

/// The bounds of one box's material: its low and high ends.
fn box_bounds(t: &Arc<Tape>, bx: [I; 3]) -> Option<(f64, f64)> {
    let ctx = Ctx::new(0.0, vec![]);
    let q = Integrals { shape: t, gs: &[None], moments: false, tight_moments: false, skip_est: false, about: [0.0; 3], ctx: &ctx, n: 1 };
    q.test(t, bx, OWN_TAPE_AT_MOST).map(|got| (got.share[1], got.share[2]))
}

/// The bounds of the ten moments about `about` of one box's material: each one's low and high end.
fn box_moments(t: &Arc<Tape>, bx: [I; 3], about: V3) -> Option<[(f64, f64); 10]> {
    let ctx = Ctx::new(0.0, vec![]);
    let q = Integrals { shape: t, gs: &[None], moments: true, tight_moments: false, skip_est: false, about, ctx: &ctx, n: 10 };
    q.test(t, bx, OWN_TAPE_AT_MOST).map(|got| std::array::from_fn(|k| (got.share[10 + k], got.share[20 + k])))
}

const POWERS: [[i32; 3]; 10] = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [2, 0, 0], [0, 2, 0], [0, 0, 2], [1, 1, 0], [0, 1, 1], [1, 0, 1]];

/// The ten moments about `about` summed over an n^3 grid of the box's points, and the most each product is in the box.
fn counted_moments(t: &Tape, bx: [I; 3], about: V3, n: usize) -> ([f64; 10], [f64; 10]) {
    let w: V3 = bx.map(|x| x.hi - x.lo);
    let pts: Vec<V3> = (0..n * n * n).map(|i| std::array::from_fn(|k| bx[k].lo + w[k] * (((i / n.pow(k as u32)) % n) as f64 + 0.5) / n as f64)).collect();
    let mut v = Vec::new();
    eval_points(t, &Ctx::new(0.0, vec![]), &pts, &mut v);
    let cell = w[0] * w[1] * w[2] / pts.len() as f64;
    let (mut sums, mut most) = ([0.0; 10], [0.0f64; 10]);
    for (p, &f) in pts.iter().zip(&v) {
        for (j, pw) in POWERS.iter().enumerate() {
            let m = (0..3).map(|k| (p[k] - about[k]).powi(pw[k])).product::<f64>();
            most[j] = most[j].max(m.abs());
            if f < 0.0 {
                sums[j] += m * cell;
            }
        }
    }
    (sums, most)
}

/// The share of an n^3 grid of the box's points the shape holds, as a volume, and what a grid that fine can miss.
fn counted(t: &Tape, bx: [I; 3], n: usize) -> (f64, f64) {
    let w: V3 = bx.map(|x| x.hi - x.lo);
    let pts: Vec<V3> = (0..n * n * n).map(|i| std::array::from_fn(|k| bx[k].lo + w[k] * (((i / n.pow(k as u32)) % n) as f64 + 0.5) / n as f64)).collect();
    let mut v = Vec::new();
    eval_points(t, &Ctx::new(0.0, vec![]), &pts, &mut v);
    let vol = w[0] * w[1] * w[2];
    (v.iter().filter(|&&x| x < 0.0).count() as f64 / pts.len() as f64 * vol, 3.0 / n as f64 * vol)
}

fn volume(r: &mut Region, part: u32, b: [I; 3]) -> I {
    r.volume(part, b, b.map(|x| x.mid()), box_volume(b))
}

#[test]
fn a_region_of_flat_faces_is_measured_where_they_meet() {
    let b = unit();
    let (zero, one, minus) = (I::point(0.0), I::point(1.0), I::point(-1.0));
    let mut r = Region::default();
    // A wall between two faces of one axis: cut at each, exact.
    let (right, left) = (r.face(I::point(-0.2), [one, zero, zero]), r.face(I::point(-0.2), [minus, zero, zero]));
    let wall = r.and(right, left);
    let got = volume(&mut r, wall, b);
    assert!(got.lo <= 0.4 && 0.4 <= got.hi && got.hi - got.lo < 1e-6, "{got:?}");
    // Its sum and difference alone leave it anywhere from 0.4 to 0.7: the faces are measured together.
    let either = r.or(right, left);
    let all = volume(&mut r, either, b);
    assert!((all.lo - 1.0).abs() < 1e-6 && all.hi == 1.0, "{all:?}");
    // Two slanted faces: x + y < 1 and x < y is a quarter of the box, either is three quarters.
    r.clear();
    let (p, q) = (r.face(zero, [one, one, zero]), r.face(zero, [one, minus, zero]));
    let (both, either) = (r.and(p, q), r.or(p, q));
    for (part, want) in [(both, 0.25), (either, 0.75)] {
        let got = volume(&mut r, part, b);
        assert!(got.lo <= want && want <= got.hi && got.hi - got.lo < 0.01, "{want}: {got:?}");
    }
    // Three faces at a corner, none along an axis: x + y + z < 1.2, x - y < 0.1, y - z < 0.2, against a count.
    r.clear();
    let faces = [(0.3, [one, one, one]), (-0.1, [one, minus, zero]), (-0.2, [zero, one, minus])].map(|(c, d): (f64, _)| r.face(I::point(c), d));
    let pair = r.and(faces[0], faces[1]);
    let corner = r.and(pair, faces[2]);
    let got = volume(&mut r, corner, b);
    let n: usize = 200;
    let inside = (0..n * n * n)
        .filter(|i| {
            let [x, y, z]: V3 = std::array::from_fn(|k| (((i / n.pow(k as u32)) % n) as f64 + 0.5) / n as f64);
            x + y + z < 1.2 && x - y < 0.1 && y - z < 0.2
        })
        .count() as f64
        / (n * n * n) as f64;
    assert!(got.lo - 0.01 <= inside && inside <= got.hi + 0.01 && got.hi - got.lo < 0.03, "{inside}: {got:?}");
    // A part not known counts for nothing from below and for all of it from above.
    r.clear();
    let half = r.face(I::point(0.0), [one, zero, zero]);
    assert_eq!(r.face(I::point(0.0), [I::ENTIRE, zero, zero]), MAYBE);
    let (with, or) = (r.and(half, MAYBE), r.or(half, MAYBE));
    let (got, any) = (volume(&mut r, with, b), volume(&mut r, or, b));
    assert!(got.lo == 0.0 && (got.hi - 0.5).abs() < 1e-6 && (any.lo - 0.5).abs() < 1e-6 && any.hi == 1.0, "{got:?} {any:?}");
    assert_eq!((r.and(half, NEVER), r.or(half, ALWAYS), r.and(half, ALWAYS), r.or(half, NEVER)), (NEVER, ALWAYS, half, half));
    // A term's own face with its region: either holds material, both hold all of it.
    r.clear();
    let (inner, own) = (r.face(I::new(-0.1, 0.1), [one, zero, zero]), r.face(I::new(-0.05, 0.05), [one, zero, zero]));
    let known = r.known(inner, own);
    let got = volume(&mut r, known, b);
    assert!((got.lo - 0.45).abs() < 1e-6 && (got.hi - 0.55).abs() < 1e-6, "{got:?}");
    // A term at most 0 that is flat at 0 below the centre: all of that half may be at most 0, none of it is below.
    for (closed, most) in [(false, 0.5), (true, 1.0)] {
        r.clear();
        let flat = r.round(zero, [I::new(-1.0, 0.0), zero, zero], None, closed);
        let got = volume(&mut r, flat, b);
        assert!(got.lo == 0.0 && (got.hi - most).abs() < 1e-6, "{closed}: {got:?}");
    }
    // A round term whose slopes have no bound is bounded by its own.
    r.clear();
    let disc = Round { s: 1.0, rows: [[0.5, 1.0, 0.0, 0.0], [0.5, 0.0, 1.0, 0.0], [0.0; 4]], n: 2, q: [0.0; 3], k: I::point(-0.8), nonneg_u: [false; 3] };
    let unbounded = r.round(I::point(0.5f64.sqrt() - 0.8), [I::ENTIRE, I::ENTIRE, zero], Some(disc), false);
    let (got, want) = (volume(&mut r, unbounded, b), PI * 0.16);
    assert!(unbounded != MAYBE && got.lo <= want && want <= got.hi && got.hi - got.lo < 0.02, "{want}: {got:?}");
    // Slopes known only to a range: the volume under every plane within them is held.
    r.clear();
    let loose = r.face(I::new(-0.02, 0.01), [I::new(0.8, 1.2), I::new(-0.3, 0.1), zero]);
    let got = volume(&mut r, loose, b);
    let mut rnd = xorshift(77);
    for _ in 0..200 {
        let (c, a, e) = (-0.02 + 0.03 * rnd(), 0.8 + 0.4 * rnd(), -0.3 + 0.4 * rnd());
        // c + a (x - 1/2) + e (y - 1/2) < 0 over the unit square, by the strip of x each y leaves.
        let steps = 2000;
        let exact = (0..steps).map(|i| ((0.5 - (c + e * ((i as f64 + 0.5) / steps as f64 - 0.5)) / a).clamp(0.0, 1.0)) / steps as f64).sum::<f64>();
        assert!(got.lo <= exact + 1e-9 && exact <= got.hi + 1e-9, "{c} {a} {e}: {exact} not in {got:?}");
    }
}

#[test]
fn a_round_face_is_measured_from_its_own_form() {
    let b = unit();
    let (zero, one) = (I::point(0.0), I::new(0.0, 1.0));
    let row = |c: f64, d: [f64; 3]| [c, d[0], d[1], d[2]];
    // The centre of the unit box is (1/2, 1/2, 1/2): each row is its value there and its slopes.
    let cyl = |s: f64, level: f64| Round { s, rows: [row(0.5, [1.0, 0.0, 0.0]), row(0.5, [0.0, 1.0, 0.0]), [0.0; 4]], n: 2, q: [0.0; 3], k: I::point(level), nonneg_u: [false; 3] };
    let mut r = Region::default();
    let at_centre = 0.5f64.sqrt();
    // A quarter of a cylinder of radius 0.8 about the z axis, and what it leaves of the box.
    let quarter = PI * 0.64 / 4.0;
    for (s, want) in [(1.0, quarter), (-1.0, 1.0 - quarter)] {
        r.clear();
        let level = -0.8 * s;
        let fc = I::point(s * at_centre + level);
        let d = if s > 0.0 { [one, one, zero] } else { [I::new(-1.0, 0.0), I::new(-1.0, 0.0), zero] };
        let face = r.round(fc, d, Some(cyl(s, level)), false);
        let got = volume(&mut r, face, b);
        assert!(got.lo <= want && want <= got.hi && got.hi - got.lo < 0.02, "{want}: {got:?}");
        // By its slopes alone the same face is bounded an order looser.
        r.clear();
        let flat = r.face(fc, d);
        let loose = volume(&mut r, flat, b);
        assert!(loose.lo <= want && want <= loose.hi && loose.hi - loose.lo > 10.0 * (got.hi - got.lo), "{loose:?} against {got:?}");
    }
    // An eighth of a ball of radius 0.9.
    r.clear();
    let ball =
        Round { s: 1.0, rows: [row(0.5, [1.0, 0.0, 0.0]), row(0.5, [0.0, 1.0, 0.0]), row(0.5, [0.0, 0.0, 1.0])], n: 3, q: [0.0; 3], k: I::point(-0.9), nonneg_u: [false; 3] };
    let face = r.round(I::point(0.75f64.sqrt() - 0.9), [one; 3], Some(ball), false);
    let (got, want) = (volume(&mut r, face, b), 4.0 / 3.0 * PI * 0.729 / 8.0);
    assert!(got.lo <= want && want <= got.hi && got.hi - got.lo < 0.035, "{want}: {got:?}");
    // A cone, its length less z below 0: a quarter of a cone of height 1 and radius 1.
    r.clear();
    let cone = Round { q: [0.0, 0.0, -1.0], k: I::point(-0.5), ..cyl(1.0, 0.0) };
    let face = r.round(I::point(at_centre - 0.5), [one, one, I::point(-1.0)], Some(cone), false);
    let (got, want) = (volume(&mut r, face, b), PI / 12.0);
    assert!(got.lo <= want && want <= got.hi && got.hi - got.lo < 0.025, "{want}: {got:?}");
    // The cylinder's wall with a slanted face across it: x^2 + y^2 < 0.64 and x < y, an eighth of its disc.
    r.clear();
    let side = r.round(I::point(at_centre - 0.8), [one, one, zero], Some(cyl(1.0, -0.8)), false);
    let slant = r.face(I::point(0.0), [I::point(1.0), I::point(-1.0), zero]);
    let wedge = r.and(side, slant);
    let (got, want) = (volume(&mut r, wedge, b), PI * 0.64 / 8.0);
    assert!(got.lo <= want && want <= got.hi && got.hi - got.lo < 0.025, "{want}: {got:?}");
    // Boxes of every size and place about a cone off its axis, against a count: none misses.
    let mut rnd = xorshift(4242);
    for _ in 0..300 {
        let c: V3 = std::array::from_fn(|_| 4.0 * rnd() - 2.0);
        let w: V3 = std::array::from_fn(|_| 0.02 + 2.0 * rnd() * rnd());
        let bx: [I; 3] = std::array::from_fn(|k| I::new(c[k] - 0.5 * w[k], c[k] + 0.5 * w[k]));
        let (s, tilt, level) = (if rnd() < 0.5 { 1.0 } else { -1.0 }, rnd() - 0.5, 1.5 * rnd() - 0.2);
        // s |(x + 0.3 z, y - 0.2 z)| + tilt (z - c_z) - s level.
        let rows = [row(c[0] + 0.3 * c[2], [1.0, 0.0, 0.3]), row(c[1] - 0.2 * c[2], [0.0, 1.0, -0.2]), [0.0; 4]];
        let round = Round { s, rows, n: 2, q: [0.0, 0.0, tilt], k: I::point(-s * level), nonneg_u: [false; 3] };
        let value = |p: V3| s * ((p[0] + 0.3 * p[2]).hypot(p[1] - 0.2 * p[2]) - level) + tilt * (p[2] - c[2]);
        r.clear();
        // Its slopes are within 1.1 along x and y, 0.4 + |tilt| along z.
        let face = r.round(I::point(value(c)), [I::new(-1.1, 1.1), I::new(-1.1, 1.1), I::new(-0.9, 0.9)], Some(round), false);
        let got = volume(&mut r, face, bx);
        let n: usize = 30;
        let inside = (0..n * n * n).filter(|i| value(std::array::from_fn(|k| bx[k].lo + w[k] * (((i / n.pow(k as u32)) % n) as f64 + 0.5) / n as f64)) < 0.0).count();
        let (count, slack) = (inside as f64 / (n * n * n) as f64 * w[0] * w[1] * w[2], 3.0 / n as f64 * w[0] * w[1] * w[2]);
        assert!(got.lo - slack <= count && count <= got.hi + slack, "{bx:?} {s} {tilt} {level}: {count} not in {got:?}");
    }
}

/// x, y, z turned so the third axis lies along (1, 2, 2) / 3.
fn turned(b: &mut B) -> ([NodeId; 3], [V3; 3]) {
    let axes = [[2.0 / 3.0, 1.0 / 3.0, -2.0 / 3.0], [2.0 / 3.0, -2.0 / 3.0, 1.0 / 3.0], [1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0]];
    let at = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let coords = axes.map(|e| {
        let terms = [0, 1, 2].map(|k| {
            let c = b.c(e[k]);
            b.bin(BinOp::Mul, c, at[k])
        });
        let s = b.bin(BinOp::Add, terms[0], terms[1]);
        b.bin(BinOp::Add, s, terms[2])
    });
    (coords, axes)
}

fn len2(b: &mut B, u: NodeId, v: NodeId) -> NodeId {
    let (uu, vv) = (b.un(UnOp::Square, u), b.un(UnOp::Square, v));
    let s = b.bin(BinOp::Add, uu, vv);
    b.un(UnOp::Sqrt, s)
}

fn less(b: &mut B, a: NodeId, c: f64) -> NodeId {
    let c = b.c(c);
    b.bin(BinOp::Sub, a, c)
}

struct Known {
    name: &'static str,
    shape: Arc<Tape>,
    lo: V3,
    hi: V3,
    /// The moments about the region's centre that are known, by index.
    want: Vec<(usize, f64)>,
    /// The most boxes its volume may take to the accuracy.
    boxes: usize,
}

fn known_shapes() -> Vec<Known> {
    let mut out = Vec::new();
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    // A tube: a cylinder of radius 3 and height 4 with a bore of radius 1.25, countersunk by a cone to radius 2 at the top.
    let rho = len2(&mut b, x, y);
    let (outer, ends) = (less(&mut b, rho, 3.0), b.slab(z, 0.0, 2.0));
    let (bore, sink) = (less(&mut b, rho, 1.25), b.bin(BinOp::Sub, rho, z));
    let hole = b.bin(BinOp::Min, bore, sink);
    let (solid, open) = (b.bin(BinOp::Max, outer, ends), b.un(UnOp::Neg, hole));
    let tube = b.bin(BinOp::Max, solid, open);
    // The countersink is a frustum from radius 2 at z = 2 down to the bore's 1.25 at z = 1.25.
    let frustum = PI * 0.75 / 3.0 * (4.0 + 2.0 * 1.25 + 1.5625);
    let v = PI * 9.0 * 4.0 - PI * 1.5625 * 3.25 - frustum;
    out.push(Known { name: "tube", shape: Arc::new(b.tape(tube)), lo: [-3.5, -3.5, -2.5], hi: [3.5, 3.5, 2.5], want: vec![(0, v), (1, 0.0), (2, 0.0), (7, 0.0)], boxes: 150 });
    // A cylinder of radius 1.5 and height 5 along (1, 2, 2) / 3: its second moments are V (R^2 / 4 (1 - n n) + H^2 / 12 n n).
    let ([u, w, t], axes) = turned(&mut b);
    let (side, caps) = (len2(&mut b, u, w), b.un(UnOp::Abs, t));
    let (side, caps) = (less(&mut b, side, 1.5), less(&mut b, caps, 2.5));
    let slanted = b.bin(BinOp::Max, side, caps);
    let (v, n) = (PI * 2.25 * 5.0, axes[2]);
    let second = |i: usize, j: usize| v * (0.5625 * ((i == j) as u8 as f64 - n[i] * n[j]) + 25.0 / 12.0 * n[i] * n[j]);
    let want = vec![(0, v), (1, 0.0), (2, 0.0), (3, 0.0), (4, second(0, 0)), (5, second(1, 1)), (6, second(2, 2)), (7, second(0, 1)), (8, second(1, 2)), (9, second(2, 0))];
    out.push(Known { name: "slanted cylinder", shape: Arc::new(b.tape(slanted)), lo: [-3.5; 3], hi: [3.5; 3], want, boxes: 700 });
    // A ball of radius 1 where x < 0.2, a cube of side 1 beyond: a select's two branches.
    let (ball, cube) = (b.ball(1.0), b.cuboid([0.0; 3], [0.5; 3]));
    let cond = less(&mut b, x, 0.2);
    let picked = b.0.select(cond, ball, cube);
    let v = PI * (0.2 - 0.008 / 3.0 + 2.0 / 3.0) + 0.3;
    out.push(Known { name: "select", shape: Arc::new(b.tape(picked)), lo: [-1.25; 3], hi: [1.25; 3], want: vec![(0, v), (2, 0.0), (3, 0.0)], boxes: 800 });
    // A shell: a box of side 4 less one of side 3.9, its wall thinner than any box that settles it.
    let (outer, inner) = (b.cuboid([0.0; 3], [2.0; 3]), b.cuboid([0.0; 3], [1.95; 3]));
    let inner = b.un(UnOp::Neg, inner);
    let shell = b.bin(BinOp::Max, outer, inner);
    let v = 64.0 - 3.9f64.powi(3);
    let xx = (2.0f64.powi(5) - 1.95f64.powi(5)) * 8.0 / 3.0;
    out.push(Known { name: "shell", shape: Arc::new(b.tape(shell)), lo: [-2.5; 3], hi: [2.5; 3], want: vec![(0, v), (1, 0.0), (4, xx), (5, xx), (6, xx), (7, 0.0)], boxes: 8 });
    // A filleted bar: emax(|x| - 1, |y| - 0.5) < 0.25 is a 2.5 by 1.5 rectangle with corners of radius 0.25, 3 long.
    let (ax, ay) = (b.un(UnOp::Abs, x), b.un(UnOp::Abs, y));
    let (ax, ay) = (less(&mut b, ax, 1.0), less(&mut b, ay, 0.5));
    let corner = b.bin(BinOp::Emax, ax, ay);
    let (profile, length) = (less(&mut b, corner, 0.25), b.slab(z, 0.0, 1.5));
    let bar = b.bin(BinOp::Max, profile, length);
    let v = (2.5 * 1.5 - (4.0 - PI) * 0.0625) * 3.0;
    out.push(Known {
        name: "filleted bar",
        shape: Arc::new(b.tape(bar)),
        lo: [-1.5, -1.0, -2.0],
        hi: [1.5, 1.0, 2.0],
        want: vec![(0, v), (1, 0.0), (2, 0.0), (3, 0.0)],
        boxes: 800,
    });
    // An M4 x 0.7 rod 1.4 long, its thread's volume by rings.
    let (d, p) = (4.0, 0.7);
    let thread = b.thread_iso([x, y, z], d, p);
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
    out.push(Known { name: "threaded rod", shape: Arc::new(b.tape(thread)), lo: [-2.2, -2.2, -0.7], hi: [2.2, 2.2, 0.7], want: vec![(0, v)], boxes: 6_000 });
    out
}

#[test]
fn bounds_hold_known_volumes_and_moments_within_their_boxes() {
    let ctx = Ctx::new(0.0, vec![]);
    for k in known_shapes() {
        let m = integrate(&k.shape, &[None], true, &ctx, k.lo, k.hi, Until::Accuracy(ACCURACY));
        let v = k.want[0].1;
        let scale = v * (0..3).map(|a| (k.hi[a] - k.lo[a]).powi(2)).sum::<f64>();
        for &(i, want) in &k.want {
            let slack = 1e-9 * if i == 0 { v } else { scale };
            assert!(m.lo[i] - slack <= want && want <= m.hi[i] + slack, "{}, moment {i}: {want} not in [{}, {}]", k.name, m.lo[i], m.hi[i]);
        }
        assert!(m.settled && m.sampled.is_none() && m.error(0) <= ACCURACY * v, "{}: {m:?}", k.name);
        assert!(m.boxes <= k.boxes, "{}: {} boxes, over {}", k.name, m.boxes, k.boxes);
    }
}

#[test]
fn a_boxs_bounds_stay_tight_where_faces_meet_and_curve() {
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let tight = |name: &str, t: Tape, bx: [I; 3], exact: f64, within: f64| {
        let (lo, hi) = box_bounds(&Arc::new(t), bx).unwrap_or_else(|| panic!("{name}: no material"));
        let whole = box_volume(bx).hi;
        assert!(lo - 1e-12 * whole <= exact && exact <= hi + 1e-12 * whole, "{name}: {exact} not in [{lo}, {hi}]");
        assert!(hi - lo <= within * whole, "{name}: [{lo}, {hi}] is {} of its box, over {within}", (hi - lo) / whole);
    };
    // A sheet 0.02 thick across a box 50 times its thickness.
    let sheet = b.slab(x, 0.513, 0.01);
    tight("sheet", b.tape(sheet), unit(), 0.02, 1e-6);
    // The same sheet slanted: |x + y - 1| / sqrt 2 < 0.01.
    let s = b.bin(BinOp::Add, x, y);
    let c = b.c(std::f64::consts::FRAC_1_SQRT_2);
    let s = b.bin(BinOp::Mul, s, c);
    let slant = b.slab(s, std::f64::consts::FRAC_1_SQRT_2, 0.01);
    tight("slanted sheet", b.tape(slant), unit(), 0.02 * std::f64::consts::SQRT_2 - 0.0002, 0.01);
    // A plate's edge where two slanted faces meet: x + 2 y < 1.3 and 2 x - y < 0.4.
    let two = b.c(2.0);
    let (y2, x2) = (b.bin(BinOp::Mul, two, y), b.bin(BinOp::Mul, two, x));
    let (p, q) = (b.bin(BinOp::Add, x, y2), b.bin(BinOp::Sub, x2, y));
    let (p, q) = (less(&mut b, p, 1.3), less(&mut b, q, 0.4));
    let edge = b.bin(BinOp::Max, p, q);
    // Its corners are (0, 0), (0.2, 0), (0.42, 0.44) and (0, 0.65).
    tight("edge", b.tape(edge), unit(), 0.1805, 0.02);
    // A hole through a plate, in a box as wide as the hole: z in 0.25 .. 0.75 less x^2 + y^2 < 0.36.
    let rho = len2(&mut b, x, y);
    let (hole, plate) = (less(&mut b, rho, 0.6), b.slab(z, 0.5, 0.25));
    let hole = b.un(UnOp::Neg, hole);
    let holed = b.bin(BinOp::Max, plate, hole);
    tight("holed plate", b.tape(holed), unit(), 0.5 * (1.0 - PI * 0.09), 0.01);
    // A chamfered rim: under the cone |(x, y)| + z < 1.2 and inside the cylinder of radius 0.9.
    let cone = b.bin(BinOp::Add, rho, z);
    let (cone, wall) = (less(&mut b, cone, 1.2), less(&mut b, rho, 0.9));
    let rim = b.bin(BinOp::Max, cone, wall);
    let (rim, bx) = (b.tape(rim), unit());
    let (count, slack) = counted(&rim, bx, 160);
    let (lo, hi) = box_bounds(&Arc::new(rim), bx).unwrap();
    assert!(lo - slack <= count && count <= hi + slack && hi - lo <= 0.035, "rim: {count} against [{lo}, {hi}]");
    // A fillet between two faces, in a box as wide as its radius: emax(x - 0.4, y - 0.4) < 0.5.
    let (u, v) = (less(&mut b, x, 0.4), less(&mut b, y, 0.4));
    let fillet = b.bin(BinOp::Emax, u, v);
    let fillet = less(&mut b, fillet, 0.5);
    tight("fillet", b.tape(fillet), unit(), 0.81 - (1.0 - PI / 4.0) * 0.25, 0.12);
    // A box wholly within one branch of a select reads that branch alone.
    let cond = less(&mut b, x, 2.0);
    let picked = b.0.select(cond, sheet, holed);
    tight("select", b.tape(picked), unit(), 0.02, 1e-6);
}

/// One of the first `kinds` of a plane, a cylinder or a hole off the origin (twice), a cone, a ball and a thread,
/// along the axes or turned.
fn term(b: &mut B, at: [NodeId; 3], turned: [NodeId; 3], kinds: f64, r: &mut dyn FnMut() -> f64) -> NodeId {
    let c = |b: &mut B, lo: f64, hi: f64, r: &mut dyn FnMut() -> f64| b.c(lo + (hi - lo) * r());
    let [x, y, z] = if r() < 0.5 { at } else { turned };
    match (r() * kinds) as usize {
        0 => {
            let (a, e, f) = (c(b, -1.0, 1.0, r), c(b, -1.0, 1.0, r), c(b, -1.0, 1.0, r));
            let (ax, ey, fz) = (b.bin(BinOp::Mul, a, x), b.bin(BinOp::Mul, e, y), b.bin(BinOp::Mul, f, z));
            let s = b.bin(BinOp::Add, ax, ey);
            let s = b.bin(BinOp::Add, s, fz);
            less(b, s, 0.8 * r() - 0.4)
        }
        1 | 2 => {
            let (cx, cy) = (c(b, -1.5, 1.5, r), c(b, -1.5, 1.5, r));
            let (dx, dy) = (b.bin(BinOp::Sub, x, cx), b.bin(BinOp::Sub, y, cy));
            let rho = len2(b, dx, dy);
            let side = less(b, rho, 0.3 + 1.5 * r());
            if r() < 0.5 { side } else { b.un(UnOp::Neg, side) }
        }
        // k |(x, y)| + m z less a level.
        3 => {
            let rho = len2(b, x, y);
            let (k, m) = (c(b, 0.3, 1.2, r), c(b, -1.0, 1.0, r));
            let (kr, mz) = (b.bin(BinOp::Mul, k, rho), b.bin(BinOp::Mul, z, m));
            let s = b.bin(BinOp::Add, kr, mz);
            less(b, s, 1.2 * r())
        }
        4 => {
            let (cx, cy, cz) = (c(b, -1.0, 1.0, r), c(b, -1.0, 1.0, r), c(b, -1.0, 1.0, r));
            let d = [b.bin(BinOp::Sub, x, cx), b.bin(BinOp::Sub, y, cy), b.bin(BinOp::Sub, z, cz)].map(|d| b.un(UnOp::Square, d));
            let s = b.bin(BinOp::Add, d[0], d[1]);
            let s = b.bin(BinOp::Add, s, d[2]);
            let len = b.un(UnOp::Sqrt, s);
            less(b, len, 0.4 + 1.2 * r())
        }
        _ => b.thread_iso([x, y, z], 3.0, 0.5),
    }
}

/// Terms joined by one of the first `ops` of a max and a min (twice each), a select, an abs moved by a number, an emax
/// at a level, an abs by a number less another term, and a scale by a number.
fn joined(b: &mut B, at: [NodeId; 3], turned: [NodeId; 3], (kinds, ops): (f64, f64), depth: u32, r: &mut dyn FnMut() -> f64) -> NodeId {
    if depth == 0 || r() < 0.15 {
        return term(b, at, turned, kinds, r);
    }
    let (u, v) = (joined(b, at, turned, (kinds, ops), depth - 1, r), joined(b, at, turned, (kinds, ops), depth - 1, r));
    match (r() * ops) as usize {
        0 | 1 => b.bin(BinOp::Max, u, v),
        2 | 3 => b.bin(BinOp::Min, u, v),
        4 => {
            let cond = term(b, at, turned, kinds, r);
            b.0.select(cond, u, v)
        }
        // A shell of one, with the other.
        5 => {
            let off = b.c(0.3 * r() - 0.15);
            let m = b.un(UnOp::Abs, u);
            let m = b.bin(BinOp::Sub, m, off);
            b.bin(BinOp::Max, m, v)
        }
        // A fillet between two, at a level over 0 or under it.
        6 => {
            let corner = b.bin(BinOp::Emax, u, v);
            less(b, corner, 0.6 * r() - 0.2)
        }
        // a |u| + q, q no number.
        7 => {
            let a = b.c(if r() < 0.5 { -(0.3 + r()) } else { 0.3 + r() });
            let m = b.un(UnOp::Abs, u);
            let m = b.bin(BinOp::Mul, a, m);
            let half = b.c(0.5);
            let q = b.bin(BinOp::Mul, half, v);
            if r() < 0.5 { b.bin(BinOp::Add, m, q) } else { b.bin(BinOp::Sub, q, m) }
        }
        _ => {
            let n = b.c(if r() < 0.5 { -(0.4 + 2.0 * r()) } else { 0.4 + 2.0 * r() });
            let off = b.c(0.3 * r() - 0.15);
            let s = if r() < 0.5 { b.bin(BinOp::Mul, n, u) } else { b.bin(BinOp::Div, u, n) };
            let s = b.bin(BinOp::Add, off, s);
            b.bin(BinOp::Max, s, v)
        }
    }
}

#[test]
fn bounds_of_joined_round_and_flat_terms_hold_a_count() {
    let mut b = B::new();
    let at = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let ([u, w, t], _) = turned(&mut b);
    let mut rnd = xorshift(20261205);
    // Planes and round terms under max, min, select and shells; then with fillets, sums with a fold and scales, whose
    // sides are one face each; then with threads, whose seams leave a box open whatever its other faces.
    for (kinds, most_open) in [((5.0, 6.0), 0.02), ((5.0, 9.0), 0.08), ((6.0, 9.0), 0.25)] {
        let (mut tested, mut width, mut whole) = (0, 0.0, 0.0);
        for _ in 0..40 {
            let f = joined(&mut b, at, [u, w, t], kinds, 3, &mut rnd);
            let tape = Arc::new(b.tape(f));
            for _ in 0..40 {
                let c: V3 = std::array::from_fn(|_| 4.0 * rnd() - 2.0);
                let side: V3 = std::array::from_fn(|_| 0.03 + 1.5 * rnd() * rnd());
                let bx: [I; 3] = std::array::from_fn(|k| I::new(c[k] - side[k] / 2.0, c[k] + side[k] / 2.0));
                let Some((lo, hi)) = box_bounds(&tape, bx) else { continue };
                // A count is off by what its cells hide: of the order of 1 / n^2 of the box, and up to half a layer of
                // cells for a face along them. One outside the bounds is counted again finer, and held to under a
                // layer of those.
                let (mut count, mut slack) = counted(&tape, bx, 40);
                if count < lo || hi < count {
                    (count, slack) = counted(&tape, bx, 100);
                    slack *= 0.3;
                }
                assert!(lo - slack <= count && count <= hi + slack, "{bx:?}: {count} not in [{lo}, {hi}]");
                tested += 1;
                width += hi - lo;
                whole += box_volume(bx).hi;
            }
        }
        assert!(tested > 400 && width < most_open * whole, "{tested} boxes, {} of their volume open", width / whole);
    }
}

#[test]
fn a_boxs_moments_are_bounded_from_its_pieces() {
    let mut b = B::new();
    let at = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let [x, y, z] = at;
    // A wall across the box is cut at its faces: its moments are its slab's own, about any point.
    let wall = b.slab(x, 0.513, 0.01);
    let about = [0.2, -0.3, 1.5];
    let got = box_moments(&Arc::new(b.tape(wall)), unit(), about).unwrap();
    let (cx, cy, cz) = (0.513 - about[0], 0.5 - about[1], 0.5 - about[2]);
    let want = [1.0, cx, cy, cz, cx * cx + 0.01f64.powi(2) / 3.0, cy * cy + 1.0 / 12.0, cz * cz + 1.0 / 12.0, cx * cy, cy * cz, cz * cx].map(|m| 0.02 * m);
    for k in 0..10 {
        assert!(got[k].0 <= want[k] + 1e-12 && want[k] <= got[k].1 + 1e-12 && got[k].1 - got[k].0 < 1e-6, "{k}: {} not within {:?}", want[k], got[k]);
    }
    // A plate with a hole as wide as the box: by the box's reach alone its first moment along x is known to the
    // material's volume times the box's side, 0.36; from its pieces, to under a tenth of that.
    let rho = len2(&mut b, x, y);
    let (hole, plate) = (less(&mut b, rho, 0.6), b.slab(z, 0.5, 0.25));
    let hole = b.un(UnOp::Neg, hole);
    let holed = b.bin(BinOp::Max, plate, hole);
    let got = box_moments(&Arc::new(b.tape(holed)), unit(), [0.0; 3]).unwrap();
    // Over the quarter disc x^2 + y^2 < 0.36 the integral of x is 0.6^3 / 3: the plate's is the square's less it, by its 0.5.
    let first = 0.5 * (0.5 - 0.216 / 3.0);
    assert!(got[1].0 <= first && first <= got[1].1 && got[1].1 - got[1].0 < 0.03, "{first}: {:?}", got[1]);
    assert!(got[2].0 <= first && first <= got[2].1 && got[2].1 - got[2].0 < 0.03, "{first}: {:?}", got[2]);
    // Joined terms in boxes of every size and place, about a point outside them: each moment holds a count's.
    let ([u, w, t], _) = turned(&mut b);
    let mut rnd = xorshift(31_415_926);
    let (mut tested, mut tighter) = (0, 0);
    for _ in 0..40 {
        let f = joined(&mut b, at, [u, w, t], (6.0, 9.0), 3, &mut rnd);
        let tape = Arc::new(b.tape(f));
        for _ in 0..20 {
            let c: V3 = std::array::from_fn(|_| 4.0 * rnd() - 2.0);
            let side: V3 = std::array::from_fn(|_| 0.03 + 1.5 * rnd() * rnd());
            let bx: [I; 3] = std::array::from_fn(|k| I::new(c[k] - side[k] / 2.0, c[k] + side[k] / 2.0));
            let about = [0.3, -0.2, 0.1];
            let Some(got) = box_moments(&tape, bx, about) else { continue };
            let (sums, most) = counted_moments(&tape, bx, about, 32);
            let hidden = 3.0 / 32.0 * side[0] * side[1] * side[2];
            for k in 0..10 {
                // What the grid's cells can hide of the material, at the most the product is in the box.
                let slack = hidden * most[k] + 1e-12;
                assert!(got[k].0 - slack <= sums[k] && sums[k] <= got[k].1 + slack, "{bx:?}, moment {k}: {} not in {:?}", sums[k], got[k]);
            }
            tested += 1;
            // Against the box's reach times the volume's bounds, along x.
            let reach = (bx[0].lo - about[0], bx[0].hi - about[0]);
            let by_reach = [reach.0 * got[0].0, reach.0 * got[0].1, reach.1 * got[0].0, reach.1 * got[0].1];
            let plain = by_reach.iter().fold(f64::NEG_INFINITY, |m, &v| m.max(v)) - by_reach.iter().fold(f64::INFINITY, |m, &v| m.min(v));
            tighter += (got[1].1 - got[1].0 < 0.5 * plain) as usize;
        }
    }
    assert!(tested > 250 && 2 * tighter > tested, "{tested} boxes, {tighter} with a first moment under half its reach's");
}

#[test]
fn extreme_dyadic_slab_second_moment_and_infinite_extent_are_sound() {
    let mut b = B::new();
    let x = b.v(Var::X);
    // Extreme dyadic aspect ratio: [0, A] x [0, 1/A] x [0, 1] with A = 2^-400 and abs(x) - A/8.
    // Material is 0 <= x < A/8; centred about (A/2, 1/(2A), 1/2), true second x-moment is 37*A^2 / 1536.
    let a = 2.0f64.powi(-400);
    let ax = b.un(UnOp::Abs, x);
    let c = b.c(a / 8.0);
    let slab = b.bin(BinOp::Sub, ax, c);
    let tape = Arc::new(b.tape(slab));
    let bx = [I::new(0.0, a), I::new(0.0, 1.0 / a), I::new(0.0, 1.0)];
    let about = [0.5 * a, 0.5 / a, 0.5];
    let got = box_moments(&tape, bx, about).unwrap();
    let true_mxx = 37.0 * a * a / 1536.0;
    assert!(got[4].0 <= true_mxx && true_mxx <= got[4].1, "centred second x-moment {true_mxx:e} must lie in {:?}", got[4]);

    // Infinite extent with moments enabled must not panic in slab subdivision.
    let mut b2 = B::new();
    let [y2, z2] = [Var::Y, Var::Z].map(|v| b2.v(v));
    let yz = b2.bin(BinOp::Add, y2, z2);
    let ayz = b2.un(UnOp::Abs, yz);
    let one = b2.c(1.0);
    let f2 = b2.bin(BinOp::Sub, ayz, one);
    let tape2 = Arc::new(b2.tape(f2));
    let inf_bx = [I::new(f64::NEG_INFINITY, 1.0), I::new(0.0, 1.0), I::new(0.0, 1.0)];
    let _ = box_moments(&tape2, inf_bx, [0.0; 3]);
}
