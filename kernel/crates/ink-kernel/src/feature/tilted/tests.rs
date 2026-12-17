mod caps;
mod symbolic;

use super::super::thickness::{extrusion_samples, ray_reach, thickness_samples, thinnest};
use super::super::{surface, thickness};
use crate::octree::Local;
use crate::test_fields::B;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, NodeId, UnOp, Var};
use ink_core::tape::Tape;
use ink_core::v3::sub;
use std::sync::Arc;

/// The coordinates a shape turned `ax` degrees about x, then `ay` about y, is read at, as
/// `(rotate-y (rotate-x f ax) ay)` warps them, each turn's sine and cosine a float.
fn turned(b: &mut B, ax: f64, ay: f64) -> [NodeId; 3] {
    turned_by(b, ax, ay, |b, deg| {
        let (s, c) = deg.to_radians().sin_cos();
        [b.c(s), b.c(c)]
    })
}

/// As std's `rotate-x` and `rotate-y` make them: each sine and cosine the real one, known
/// within bounds.
fn turned_as_std(b: &mut B, ax: f64, ay: f64) -> [NodeId; 3] {
    turned_by(b, ax, ay, |b, deg| {
        let deg = b.c(deg);
        b.0.turn_components(deg)
    })
}

fn turned_by(b: &mut B, ax: f64, ay: f64, sin_cos: impl Fn(&mut B, f64) -> [NodeId; 2]) -> [NodeId; 3] {
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let [s, c] = sin_cos(b, ay);
    let (cx, sz, sx, cz) = (b.bin(BinOp::Mul, c, x), b.bin(BinOp::Mul, s, z), b.bin(BinOp::Mul, s, x), b.bin(BinOp::Mul, c, z));
    let (x1, z1) = (b.bin(BinOp::Sub, cx, sz), b.bin(BinOp::Add, sx, cz));
    let [s, c] = sin_cos(b, ax);
    let (cy, sz, cz, sy) = (b.bin(BinOp::Mul, c, y), b.bin(BinOp::Mul, s, z1), b.bin(BinOp::Mul, c, z1), b.bin(BinOp::Mul, s, y));
    [x1, b.bin(BinOp::Add, cy, sz), b.bin(BinOp::Sub, cz, sy)]
}

/// The world box around a local box turned as `turned` turns it, padded by `m`.
fn turned_box(lo: V3, hi: V3, ax: f64, ay: f64, m: f64) -> (V3, V3) {
    let (sx, cx) = ax.to_radians().sin_cos();
    let (sy, cy) = ay.to_radians().sin_cos();
    let (mut a, mut b) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for k in 0..8 {
        let p: V3 = std::array::from_fn(|j| if (k >> j) & 1 == 1 { hi[j] } else { lo[j] });
        let (y1, z1) = (cx * p[1] - sx * p[2], sx * p[1] + cx * p[2]);
        let w = [cy * p[0] + sy * z1, y1, -sy * p[0] + cy * z1];
        for j in 0..3 {
            (a[j], b[j]) = (a[j].min(w[j] - m), b[j].max(w[j] + m));
        }
    }
    (a, b)
}

fn circle(b: &mut B, u: NodeId, v: NodeId, cu: f64, cv: f64, r: f64) -> NodeId {
    let (cu, cv, r) = (b.c(cu), b.c(cv), b.c(r));
    let (du, dv) = (b.bin(BinOp::Sub, u, cu), b.bin(BinOp::Sub, v, cv));
    let (uu, vv) = (b.un(UnOp::Square, du), b.un(UnOp::Square, dv));
    let s = b.bin(BinOp::Add, uu, vv);
    let d = b.un(UnOp::Sqrt, s);
    b.bin(BinOp::Sub, d, r)
}

/// A 0.8 x 10 stroke along the xy diagonal, extruded 0 to 2, and the box around it.
const STROKE: (V3, V3) = ([-HALF, -HALF, 0.0], [HALF, HALF, 2.0]);
const HALF: f64 = 5.4 * std::f64::consts::FRAC_1_SQRT_2;

fn stroke(b: &mut B, [x, y, z]: [NodeId; 3]) -> NodeId {
    let k = b.c(std::f64::consts::FRAC_1_SQRT_2);
    let (u, v) = (b.bin(BinOp::Add, x, y), b.bin(BinOp::Sub, x, y));
    let (u, v) = (b.bin(BinOp::Mul, u, k), b.bin(BinOp::Mul, v, k));
    let (across, along) = (b.slab(u, 0.0, 0.4), b.slab(v, 0.0, 5.0));
    let f = b.bin(BinOp::Max, across, along);
    let span = b.slab(z, 1.0, 1.0);
    b.bin(BinOp::Emax, f, span)
}

/// The thinnest wall the samples find, how many samples, and how many ray evaluations.
fn measured(t: &Arc<Tape>, lo: V3, hi: V3, cells: f64, spatial: bool) -> (Option<f64>, usize, usize) {
    let ctx = Ctx::new(0.0, vec![]);
    let (pts, h) = if spatial { surface(t, &ctx, lo, hi, cells) } else { thickness_samples(t, &ctx, lo, hi, cells) };
    let local = Local::new(t, &ctx, sub(lo, [h; 3]), 4.0 * h);
    let got = thinnest(&local, &pts, h, ray_reach(lo, hi, h)).unwrap().map(|w| w.1);
    (got, pts.len(), local.ray_evals())
}

fn takes_shortcut(t: &Arc<Tape>, lo: V3, hi: V3, cells: f64) -> bool {
    let ext = crate::query::max_extent(lo, hi);
    let h = ext / cells;
    extrusion_samples(t, &Ctx::new(0.0, vec![]), lo, hi, ext, h, ray_reach(lo, hi, h)).is_some()
}

#[test]
fn a_turned_extrusions_rays_cost_what_its_profiles_do() {
    let mut b = B::new();
    let at = turned(&mut b, 20.0, 30.0);
    let f = stroke(&mut b, at);
    let t = Arc::new(b.tape(f));
    let (lo, hi) = turned_box(STROKE.0, STROKE.1, 20.0, 30.0, 0.1);
    let cells = crate::query::max_extent(lo, hi) / 0.05;
    assert!(takes_shortcut(&t, lo, hi, cells));
    let (fast, fast_pts, fast_rays) = measured(&t, lo, hi, cells, false);
    let (full, full_pts, full_rays) = measured(&t, lo, hi, cells, true);
    let (fast, full) = (fast.unwrap(), full.unwrap());
    assert!((fast - 0.8).abs() < 1e-9 && (fast - full).abs() < 1e-12, "tilted {fast}, spatial {full}");
    assert!(fast_pts * 100 < full_pts, "tilted: {fast_pts} samples, spatial {full_pts}");
    assert!(fast_rays * 100 < full_rays, "tilted: {fast_rays} evaluations, spatial {full_rays}");
}

fn bracket_profile(b: &mut B, x: NodeId, y: NodeId) -> NodeId {
    let (sx1, sy1) = (b.slab(x, 0.0, 4.0), b.slab(y, -3.0, 1.0));
    let leg_a = b.bin(BinOp::Max, sx1, sy1);
    let (sx2, sy2) = (b.slab(x, -3.0, 1.0), b.slab(y, 0.0, 4.0));
    let leg_b = b.bin(BinOp::Max, sx2, sy2);
    b.bin(BinOp::Min, leg_a, leg_b)
}

fn cut_hole(b: &mut B, body: NodeId, hole: NodeId, span: NodeId) -> NodeId {
    let cutter = b.bin(BinOp::Emax, hole, span);
    let neg = b.un(UnOp::Neg, cutter);
    b.bin(BinOp::Max, body, neg)
}

#[test]
fn turned_extrusions_measure_what_sampling_in_space_does() {
    let ctx = Ctx::new(0.0, vec![]);
    // Between flat faces a turned extrusion measures what sampling it in space does. Where the
    // thinnest wall meets a round face of radius r, one slice meets that face once a grid step h,
    // as the kernel does for the part unturned, while sampling in space meets it at a new phase
    // each slice: both then lie within h^2 / 2r above the true wall.
    let check = |name: &str, t: Arc<Tape>, (lo, hi): (V3, V3), cells: f64, fast: bool, wall: f64, round: Option<f64>| {
        assert_eq!(takes_shortcut(&t, lo, hi, cells), fast, "{name}");
        let got = thickness(&t, &ctx, lo, hi, cells).unwrap().unwrap().1;
        let full = measured(&t, lo, hi, cells, true).0.unwrap();
        let h = crate::query::max_extent(lo, hi) / cells;
        match round {
            None => assert!((got - full).abs() < 1e-9 && (got - wall).abs() < 1e-9, "{name}: {got}, spatial {full}, wall {wall}"),
            Some(r) => assert!([got, full].iter().all(|&d| d > wall - 1e-9 && d < wall + h * h / (2.0 * r)), "{name}: {got}, spatial {full}, wall {wall}, h {h}"),
        }
    };

    for (ax, ay) in [(20.0, 30.0), (45.0, 0.0), (0.0, -60.0), (33.0, 71.0)] {
        let mut b = B::new();
        let at = turned(&mut b, ax, ay);
        let f = stroke(&mut b, at);
        check(&format!("stroke-{ax}-{ay}"), Arc::new(b.tape(f)), turned_box(STROKE.0, STROKE.1, ax, ay, 0.1), 64.0, true, 0.8, None);
    }

    {
        let mut b = B::new();
        let [x, y, z] = turned(&mut b, 35.0, -50.0);
        let (sx, sy, sz) = (b.slab(x, 0.0, 0.5), b.slab(y, 0.0, 0.75), b.slab(z, 0.0, 4.0));
        let f = b.max3(sx, sy, sz);
        check("beam", Arc::new(b.tape(f)), turned_box([-0.5, -0.75, -4.0], [0.5, 0.75, 4.0], 35.0, -50.0, 0.1), 48.0, true, 1.0, None);
    }

    {
        // A parallelogram sliding along x as z rises: no prism along z, but one along y.
        let mut b = B::new();
        let [x, y, z] = turned(&mut b, 30.0, 20.0);
        let k = b.c(0.5);
        let kz = b.bin(BinOp::Mul, k, z);
        let xs = b.bin(BinOp::Sub, x, kz);
        let (sx, sy, sz) = (b.slab(xs, 0.0, 1.0), b.slab(y, 0.0, 2.0), b.slab(z, 1.5, 1.5));
        let f = b.max3(sx, sy, sz);
        let wall = 2.0 / 1.25f64.sqrt();
        check("parallelepiped", Arc::new(b.tape(f)), turned_box([-1.0, -2.0, 0.0], [2.5, 2.0, 3.0], 30.0, 20.0, 0.1), 48.0, true, wall, None);
    }

    for (ax, ay) in [(25.0, 40.0), (60.0, 10.0)] {
        let mut b = B::new();
        let [x, y, z] = turned(&mut b, ax, ay);
        let outer = circle(&mut b, x, y, 0.0, 0.0, 2.5);
        let inner = circle(&mut b, x, y, 0.3, 0.0, 1.5);
        let hole = b.un(UnOp::Neg, inner);
        let ring = b.bin(BinOp::Max, outer, hole);
        let span = b.slab(z, 1.5, 1.5);
        let f = b.bin(BinOp::Emax, ring, span);
        check(&format!("eccentric-tube-{ax}-{ay}"), Arc::new(b.tape(f)), turned_box([-2.5, -2.5, 0.0], [2.5, 2.5, 3.0], ax, ay, 0.1), 48.0, true, 0.7, Some(1.5));
    }

    // An angled bracket: an L with a hole through its foot, 0.55 from either edge, extruded and turned.
    let bracket = |b: &mut B, [x, y, z]: [NodeId; 3], top: f64, cut: bool| {
        let l = bracket_profile(b, x, y);
        let hole = circle(b, x, y, 2.0, -3.0, 0.45);
        let sz = b.slab(z, 0.5 * top, 0.5 * top);
        if !cut {
            let hole = b.un(UnOp::Neg, hole);
            let prof = b.bin(BinOp::Max, l, hole);
            return b.bin(BinOp::Emax, prof, sz);
        }
        // The hole as its own cylinder, a little longer than the plate.
        let body = b.bin(BinOp::Emax, l, sz);
        let sz_cut = b.slab(z, 0.5 * top, 0.5 * top + 0.5);
        cut_hole(b, body, hole, sz_cut)
    };
    let shape = |top: f64, cut: bool| {
        let mut b = B::new();
        let at = turned(&mut b, 30.0, 20.0);
        let f = bracket(&mut b, at, top, cut);
        (Arc::new(b.tape(f)), turned_box([-4.0, -4.0, 0.0], [4.0, 4.0, top], 30.0, 20.0, 0.1))
    };
    let (t, bx) = shape(0.5, false);
    check("sheet-bracket-with-hole", t, bx, 48.0, true, 0.5, None);
    let (t, bx) = shape(2.0, false);
    check("bracket-with-hole", t, bx, 48.0, true, 0.55, Some(0.45));
    // A cap cut whose slab strictly covers the plate's drops as always-negative over the plate's
    // slab, so the cutter conjunct reads only the plane there and the extrusion stays a profile.
    let (t, bx) = shape(2.0, true);
    check("bracket-with-cut-hole", t, bx, 48.0, true, 0.55, Some(0.45));
}

fn coaxial_bracket(ax: f64, ay: f64, center: f64, half_length: f64) -> Arc<Tape> {
    let mut b = B::new();
    let [x, y, z] = turned(&mut b, ax, ay);
    let l = bracket_profile(&mut b, x, y);
    let hole = circle(&mut b, x, y, 2.0, -3.0, 0.45);
    let sz = b.slab(z, 1.0, 1.0);
    let body = b.bin(BinOp::Emax, l, sz);
    let sz_cut = b.slab(z, center, half_length);
    let f = cut_hole(&mut b, body, hole, sz_cut);
    Arc::new(b.tape(f))
}

// A blind or misaligned cutter still reads mixed axis-and-plane forms inside the plate's slab.
#[test]
fn a_blind_or_misaligned_cap_cut_falls_back() {
    let ctx = Ctx::new(0.0, vec![]);
    let (ax, ay) = (30.0_f64, 20.0_f64);
    let (lo, hi) = turned_box([-4.0, -4.0, 0.0], [4.0, 4.0, 2.0], ax, ay, 0.1);

    // A blind hole: its span ends 0.3 inside the plate's top, so a 0.3 floor is left under the hole.
    {
        let t = coaxial_bracket(ax, ay, 0.6, 1.1);
        assert!(!takes_shortcut(&t, lo, hi, 48.0), "blind cap must fall back");
        let got = thickness(&t, &ctx, lo, hi, 48.0).unwrap().unwrap().1;
        let full = measured(&t, lo, hi, 48.0, true).0.unwrap();
        assert!((got - full).abs() < 1e-9, "blind cap: fast {got}, spatial {full}");
        assert!(got < 0.4, "blind cap: wall {got} should be the 0.3 floor");
    }

    // A slightly misaligned hole axis (0.2 radians off the plate's z axis). Its span is wide along
    // its own axis but not along the plate's, so the cap conjunct cannot be certified away.
    {
        let mut b = B::new();
        let [x, y, z] = turned(&mut b, ax, ay);
        let l = bracket_profile(&mut b, x, y);
        let sz = b.slab(z, 1.0, 1.0);
        let body = b.bin(BinOp::Emax, l, sz);
        // The hole's own axis: a small tilt mixing z with a hair of x.
        let (s, c) = 0.2_f64.sin_cos();
        let (kc, ks) = (b.c(c), b.c(s));
        let (zc, xs) = (b.bin(BinOp::Mul, kc, z), b.bin(BinOp::Mul, ks, x));
        let z_hole = b.bin(BinOp::Add, zc, xs);
        let (cz, sz_c) = (b.bin(BinOp::Mul, kc, x), b.bin(BinOp::Mul, ks, z));
        let x_hole = b.bin(BinOp::Sub, cz, sz_c);
        let hole = circle(&mut b, x_hole, y, 2.0, -3.0, 0.45);
        // The cutter's slab is wide along z_hole, but z_hole differs from z at nonzero x.
        let sz_cut = b.slab(z_hole, 1.0, 1.5);
        let f = cut_hole(&mut b, body, hole, sz_cut);
        let t = Arc::new(b.tape(f));
        assert!(!takes_shortcut(&t, lo, hi, 48.0), "misaligned cap must fall back");
        let got = thickness(&t, &ctx, lo, hi, 48.0).unwrap().unwrap().1;
        let full = measured(&t, lo, hi, 48.0, true).0.unwrap();
        assert!((got - full).abs() < 1e-6, "misaligned cap: fast {got}, spatial {full}");
    }
}

#[test]
fn a_tilted_through_hole_takes_the_shortcut_and_matches_spatial_sampling() {
    let (ax, ay) = (30.0_f64, 20.0_f64);
    let (lo, hi) = turned_box([-4.0, -4.0, 0.0], [4.0, 4.0, 2.0], ax, ay, 0.1);
    let t = coaxial_bracket(ax, ay, 1.0, 1.5);
    assert!(takes_shortcut(&t, lo, hi, 48.0));
    let (fast, fast_pts, fast_rays) = measured(&t, lo, hi, 48.0, false);
    let (full, full_pts, full_rays) = measured(&t, lo, hi, 48.0, true);
    let (fast, full) = (fast.unwrap(), full.unwrap());
    // The same wall as the through-plate hole: the 0.55 thinnest wall, within h^2 / 2r of the
    // round face's true wall.
    let h = crate::query::max_extent(lo, hi) / 48.0;
    assert!(fast > 0.55 - 1e-9 && fast < 0.55 + h * h / (2.0 * 0.45), "fast {fast}");
    assert!((fast - full).abs() < h * h / (2.0 * 0.45) + 1e-9, "fast {fast}, spatial {full}");
    // Samples drop by ~25x and ray evaluations by ~12x: the profile is sampled just once on a
    // slice, and the caps need just one ray each; the spatial path meets every slice of the hole.
    assert!(fast_pts * 20 < full_pts, "tilted {fast_pts} vs spatial {full_pts} samples");
    assert!(fast_rays * 10 < full_rays, "tilted {fast_rays} vs spatial {full_rays} rays");
}

#[test]
fn turns_known_within_bounds_are_extrusions_too() {
    let mut b = B::new();
    let at = turned_as_std(&mut b, 20.0, 30.0);
    let f = stroke(&mut b, at);
    let t = Arc::new(b.tape(f));
    let (lo, hi) = turned_box(STROKE.0, STROKE.1, 20.0, 30.0, 0.1);
    assert!(takes_shortcut(&t, lo, hi, 64.0));
    let (fast, full) = (measured(&t, lo, hi, 64.0, false).0.unwrap(), measured(&t, lo, hi, 64.0, true).0.unwrap());
    assert!((fast - 0.8).abs() < 1e-9 && (fast - full).abs() < 1e-9, "tilted {fast}, spatial {full}");
}

/// A round bar along x + y, of radius 1 in x - y and z (so no extrusion along z), in a box that
/// holds it. `profile` adds a pair of walls on (x - y) + d x, and `span` a second pair of caps
/// on (x + y) + d x, each cutting one side.
fn bar_a_hair_off(d: f64, profile: bool, span: bool) -> (Arc<Tape>, V3, V3) {
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let (dx, u, s) = (b.c(d), b.bin(BinOp::Sub, x, y), b.bin(BinOp::Add, x, y));
    let dx = b.bin(BinOp::Mul, dx, x);
    let (mut prof, mut caps) = (circle(&mut b, u, z, 0.0, 0.0, 1.0), b.slab(s, 0.0, 2.0));
    if profile {
        let off = b.bin(BinOp::Add, u, dx);
        let wall = b.slab(off, 0.25, 0.75);
        prof = b.bin(BinOp::Max, prof, wall);
    }
    if span {
        let off = b.bin(BinOp::Add, s, dx);
        let cap = b.slab(off, 0.25, 2.0);
        caps = b.bin(BinOp::Max, caps, cap);
    }
    let f = b.bin(BinOp::Emax, prof, caps);
    (Arc::new(b.tape(f)), [-2.0; 3], [2.0; 3])
}

#[test]
/// S1a: read beside a form in the plane, one a hair off it can be divided back out into the
/// axis whole, so neither it nor a span a hair off the axis is an extrusion's.
fn a_shape_a_hair_off_is_no_extrusion() {
    let ctx = Ctx::new(0.0, vec![]);
    let (t, lo, hi) = bar_a_hair_off(0.0, false, false);
    assert!(takes_shortcut(&t, lo, hi, 32.0));
    for (profile, span) in [(true, false), (false, true)] {
        let (t, lo, hi) = bar_a_hair_off(2f64.powi(-54), profile, span);
        assert!(!takes_shortcut(&t, lo, hi, 32.0), "profile {profile}, span {span}");
        let got = thickness(&t, &ctx, lo, hi, 32.0).unwrap().map(|w| w.1);
        assert_eq!(got, measured(&t, lo, hi, 32.0, true).0);
    }
}

#[test]
/// S3: a box cuts each slice of a tilted extrusion differently, so a wall the middle slice
/// loses to the box another slice keeps.
fn a_box_that_cuts_a_tilted_extrusion_samples_it_in_space() {
    // Two bars along x + y from -2 to 2, k (x - y) and z across: a wide one, and beside it one
    // 0.5 thick.
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let k = b.c(std::f64::consts::FRAC_1_SQRT_2);
    let (s, u) = (b.bin(BinOp::Add, x, y), b.bin(BinOp::Sub, x, y));
    let (s, u) = (b.bin(BinOp::Mul, s, k), b.bin(BinOp::Mul, u, k));
    let (wide_u, wide_z, thin_u, thin_z) = (b.slab(u, 0.0, 1.0), b.slab(z, 0.0, 1.0), b.slab(u, 4.0, 0.25), b.slab(z, 0.0, 0.75));
    let (wide, thin) = (b.bin(BinOp::Max, wide_u, wide_z), b.bin(BinOp::Max, thin_u, thin_z));
    let (profile, span) = (b.bin(BinOp::Min, wide, thin), b.slab(s, 0.0, 2.0));
    let f = b.bin(BinOp::Emax, profile, span);
    let t = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]);
    // Bounding x to 2 leaves the thin bar out of the middle slice, where it starts at x = 2.65,
    // and in the box nearer the cap at -2. The wide bar alone would read 2.
    for (x, wall) in [(2.0, Some(0.5)), (1.25, None)] {
        let (lo, hi) = ([-x, -4.0, -2.0], [x, 4.0, 2.0]);
        assert!(!takes_shortcut(&t, lo, hi, 64.0), "x to {x}");
        let got = thickness(&t, &ctx, lo, hi, 64.0).unwrap().map(|w| w.1);
        assert_eq!(got, measured(&t, lo, hi, 64.0, true).0, "x to {x}");
        assert!(wall.is_none_or(|w| (got.unwrap() - w).abs() < 1e-9), "x to {x}: {got:?}");
    }
    // Whole in its box it is sampled by its profile, and reads the same wall.
    let (lo, hi) = ([-2.5, -4.75, -1.5], [4.75, 2.5, 1.5]);
    assert!(takes_shortcut(&t, lo, hi, 64.0));
    let (fast, full) = (measured(&t, lo, hi, 64.0, false).0.unwrap(), measured(&t, lo, hi, 64.0, true).0.unwrap());
    assert!((fast - 0.5).abs() < 1e-9 && (fast - full).abs() < 1e-9, "tilted {fast}, spatial {full}");
}

#[test]
fn a_twisted_or_tapered_turned_extrusion_falls_back() {
    let bx = turned_box([-2.0, -2.0, 0.0], [2.0, 2.0, 3.0], 30.0, 20.0, 0.1);
    let ctx = Ctx::new(0.0, vec![]);
    let check = |name: &str, f: &dyn Fn(&mut B, [NodeId; 3]) -> NodeId| {
        let mut b = B::new();
        let at = turned(&mut b, 30.0, 20.0);
        let profile = f(&mut b, at);
        let span = b.slab(at[2], 1.5, 1.5);
        let f = b.bin(BinOp::Emax, profile, span);
        let t = Arc::new(b.tape(f));
        assert!(!takes_shortcut(&t, bx.0, bx.1, 24.0), "{name} should fall back");
        let got = thickness(&t, &ctx, bx.0, bx.1, 24.0).unwrap().map(|w| w.1);
        assert_eq!(got, measured(&t, bx.0, bx.1, 24.0, true).0, "{name}");
    };
    let square = |b: &mut B, x: NodeId, y: NodeId| {
        let (sx, sy) = (b.slab(x, 0.0, 1.5), b.slab(y, 0.0, 0.8));
        b.bin(BinOp::Max, sx, sy)
    };
    check("tapered", &|b, [x, y, z]| {
        let k = b.c(0.1);
        let taper = b.bin(BinOp::Mul, k, z);
        let base = square(b, x, y);
        b.bin(BinOp::Add, base, taper)
    });
    check("twisted", &|b, [x, y, z]| {
        let rate = b.c(0.3);
        let a = b.bin(BinOp::Mul, rate, z);
        let (ca, sa) = (b.un(UnOp::Cos, a), b.un(UnOp::Sin, a));
        let (cx, sy) = (b.bin(BinOp::Mul, ca, x), b.bin(BinOp::Mul, sa, y));
        let xr = b.bin(BinOp::Add, cx, sy);
        let (cy, sx) = (b.bin(BinOp::Mul, ca, y), b.bin(BinOp::Mul, sa, x));
        let yr = b.bin(BinOp::Sub, cy, sx);
        square(b, xr, yr)
    });
}

#[test]
fn a_leaning_wall_can_enter_beyond_the_middle_slice() {
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let (s, u) = (b.bin(BinOp::Add, x, y), b.bin(BinOp::Sub, x, y));
    let lean = b.c(8e-7);
    let dz = b.bin(BinOp::Mul, lean, s);
    let v = b.bin(BinOp::Sub, z, dz);
    let (wu, wv, tu, tv) = (b.slab(u, 0.0, 2.0), b.slab(v, -2.0, 2.0), b.slab(u, 6.0, 1.5), b.slab(v, 2.2500015, 0.25));
    let (wide, thin) = (b.bin(BinOp::Max, wu, wv), b.bin(BinOp::Max, tu, tv));
    let (profile, caps) = (b.bin(BinOp::Min, wide, thin), b.slab(s, 0.0, 6.0));
    let f = b.bin(BinOp::Emax, profile, caps);
    let t = Arc::new(b.tape(f));
    let (lo, hi) = ([-10.0, -10.0, -6.0], [10.0, 10.0, 1.0]);
    let full = measured(&t, lo, hi, 20.0, true).0.unwrap();
    assert!((full - 0.5).abs() < 1e-9, "spatial wall {full}");
    let got = thickness(&t, &Ctx::new(0.0, vec![]), lo, hi, 20.0).unwrap().unwrap().1;
    assert!((got - full).abs() < 1e-9, "wall {got}, spatial {full}");
    assert!(!takes_shortcut(&t, lo, hi, 20.0));
}

#[test]
fn a_tiny_box_keeps_both_bars_in_the_tilted_profile() {
    let h = 2f64.powi(-600);
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let (u, s) = (b.bin(BinOp::Sub, x, y), b.bin(BinOp::Add, x, y));
    let (wu, wz) = (b.slab(u, 0., 6. * h), b.slab(z, 0., 5. * h));
    let (tu, tz) = (b.slab(u, 32. * h, 2. * h), b.slab(z, 0., 0.8 * h));
    let (wide, thin) = (b.bin(BinOp::Max, wu, wz), b.bin(BinOp::Max, tu, tz));
    let (profile, caps) = (b.bin(BinOp::Min, wide, thin), b.slab(s, 0., 2. * h));
    let f = b.bin(BinOp::Emax, profile, caps);
    let t = Arc::new(b.tape(f));
    let ctx = Ctx::new(0., vec![]);
    let (lo, hi) = ([-100. * h; 3], [100. * h; 3]);
    let (pts, step) = thickness_samples(&t, &ctx, lo, hi, 200.);
    assert_eq!(step, h);
    assert!(pts.iter().any(|(p, _, _)| p[0] - p[1] > 29. * h), "missing the bar at x-y = 32h");
    assert!(ray_reach(lo, hi, h) >= (200. * 3f64.sqrt() + 4.) * h);
    let wall = thickness(&t, &ctx, lo, hi, 200.).unwrap().unwrap().1 / h;
    assert!((wall - 1.6).abs() < 1e-9, "thin bar is 1.6h across, measured {wall}h");
}

fn pruning_bar(b: &mut B, x: NodeId, y: NodeId) -> NodeId {
    let (ax, ay) = (b.un(UnOp::Abs, x), b.un(UnOp::Abs, y));
    let mxy = b.bin(BinOp::Max, ax, ay);
    let k_b = b.c(4.25);
    b.bin(BinOp::Sub, mxy, k_b)
}

fn positive_axis_branch(b: &mut B, z: NodeId) -> NodeId {
    let zz = b.un(UnOp::Square, z);
    let inv1024 = b.c(1.0 / 1024.0);
    let c_lo = b.bin(BinOp::Add, inv1024, zz);
    let nine = b.c(9.0);
    let c_hi = b.bin(BinOp::Sub, nine, zz);
    b.bin(BinOp::Mul, c_lo, c_hi)
}

/// When a mixed-term `min(P, C)` certifies its axis branch `C` strictly positive across the
/// whole slab, the shortcut must drop `C` from the slice-sampling tape too, not only from its
/// mixed-term sign classification. Here `C = (1/1024 + z²)(9 - z²)` is positive on `z ∈ [-2, 2]`
/// but `C(0) = 9/1024 > 0` with `dC/dx = 0`, so on the mid-slice at grid centre `x = 0.5` the
/// retained `min(P, C) = C` stalls Newton with a zero x-gradient and the `x ∈ [3/32, 13/32]`
/// wall (thickness `5/16`) is missed. Dropping `C` from the slice tape leaves `P` whose
/// `|x - 0.25| - 0.15625` branch has `dP/dx = 1` at `x = 0.5`, so Newton steps to the wall.
#[test]
fn a_mixed_min_with_strictly_positive_axis_branch_prunes_the_slice_sampling_tape() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let s = b.slab(z, 0.0, 2.0);
    let bar = pruning_bar(&mut b, x, y);
    let one = b.c(1.0);
    let x1 = b.bin(BinOp::Add, x, one);
    let p_wall = b.slab(x, 0.25, 0.15625);
    let p = b.bin(BinOp::Min, x1, p_wall);
    let c = positive_axis_branch(&mut b, z);
    let pc = b.bin(BinOp::Min, p, c);
    let f = b.max3(s, bar, pc);
    let t = Arc::new(b.tape(f));
    let (lo, hi) = ([-5.0, -5.0, -5.0], [5.0, 5.0, 5.0]);
    let cells = 10.0;
    assert!(takes_shortcut(&t, lo, hi, cells), "mixed min(P, C) with C > 0 over the slab must still take the tilted shortcut");
    let got = thickness(&t, &ctx, lo, hi, cells).unwrap().unwrap().1;
    let full = measured(&t, lo, hi, cells, true).0.unwrap();
    let wall = 5.0 / 16.0;
    assert!((full - wall).abs() < 1e-9, "spatial sampling finds the {wall} wall, got {full}");
    assert!((got - wall).abs() < 1e-9, "shortcut must find the {wall} wall too, got {got} (spatial {full})");
}

/// Nested `Emax` surviving after pruning a strictly-positive axis sub-branch must stay an
/// `Emax` (preserving its smooth `hypot` gradient), not flatten into `Min` where the flat
/// branch `-L` stalls Newton at `(0.5, 0.5, 0.5)` and misses the `11/32` wall.
#[test]
fn a_mixed_nested_emax_preserves_its_surviving_emax_gradient() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let s = b.slab(z, 0.0, 2.0);
    let bar = pruning_bar(&mut b, x, y);
    let one = b.c(1.0);
    let x1 = b.bin(BinOp::Add, x, one);
    // L = min(1/8, 4 * (1/16 - |x - 1/2|))
    let half = b.c(0.5);
    let dx_l = b.bin(BinOp::Sub, x, half);
    let adx_l = b.un(UnOp::Abs, dx_l);
    let k16 = b.c(1.0 / 16.0);
    let diff_l = b.bin(BinOp::Sub, k16, adx_l);
    let four = b.c(4.0);
    let scaled_l = b.bin(BinOp::Mul, four, diff_l);
    let k8 = b.c(0.125);
    let l = b.bin(BinOp::Min, k8, scaled_l);
    // R = 11/64 - |x - 27/64|
    let k27 = b.c(27.0 / 64.0);
    let dx_r = b.bin(BinOp::Sub, x, k27);
    let adx_r = b.un(UnOp::Abs, dx_r);
    let k11 = b.c(11.0 / 64.0);
    let r = b.bin(BinOp::Sub, k11, adx_r);
    // C = (1/1024 + z^2) * (9 - z^2)
    let c = positive_axis_branch(&mut b, z);
    let nc = b.un(UnOp::Neg, c);
    let em_lr = b.bin(BinOp::Emax, l, r);
    let em_all = b.bin(BinOp::Emax, em_lr, nc);
    let neg_em = b.un(UnOp::Neg, em_all);
    let mixed = b.bin(BinOp::Min, x1, neg_em);
    let f = b.max3(s, bar, mixed);
    let t = Arc::new(b.tape(f));
    let (lo, hi) = ([-5.0, -5.0, -5.0], [5.0, 5.0, 5.0]);
    let cells = 10.0;
    assert!(takes_shortcut(&t, lo, hi, cells), "nested Emax with C > 0 must take the tilted shortcut");
    let got = thickness(&t, &ctx, lo, hi, cells).unwrap().unwrap().1;
    let full = measured(&t, lo, hi, cells, true).0.unwrap();
    let wall = 11.0 / 32.0;
    assert!((full - wall).abs() < 1e-9, "spatial sampling finds the {wall} wall, got {full}");
    assert!((got - wall).abs() < 1e-9, "shortcut must preserve surviving Emax gradient and find {wall}, got {got} (spatial {full})");
}
