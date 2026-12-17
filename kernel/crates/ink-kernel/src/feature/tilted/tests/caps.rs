use super::circle;
use crate::feature::thickness::{CertifiedSpan, certify_span, extrusion_samples, ray_reach, thinnest};
use crate::octree::Local;
use crate::query::{Side, crossing_bracket};
use crate::test_fields::B;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, Var};
use ink_core::interval::I;
use ink_core::v3::{scale, sub};
use std::sync::Arc;

#[test]
/// S2: each cap has one ray, placed in world coordinates: where those are too coarse to put it
/// within a ray's entry reach of the cap, there is no shortcut.
fn a_caps_ray_brackets_its_entry_or_there_is_no_shortcut() {
    // A bar along x + y from 2^-9 to 2^20, `out` from the origin along x - y, on a
    // grid step of 1. At out = 2^45 a float's x + y there is a multiple of 2^-7, so no point
    // is within the entry reach of 0.001 of the cap at 2^-9. Round in x - y and z, so it is no
    // extrusion along z. The box is the bar's own, or `wide`: as far out the other way too, so
    // the line its caps are found on runs through the origin, where floats are fine; asked to
    // the tolerance of a part 64 across, the caps were found there and their rays put where
    // they bracket nothing.
    let (from, to) = (2f64.powi(-9), 2f64.powi(20));
    let ctx = Ctx::new(0.0, vec![]);
    let near = [(0, Some(true)), (20, Some(true)), (30, Some(true)), (33, None), (36, None), (40, Some(false)), (45, Some(false))].map(|(e, fast)| (e, false, fast));
    let wide = [(20, None), (30, None), (36, None), (40, Some(false)), (44, Some(false)), (45, Some(false))].map(|(e, fast)| (e, true, fast));
    for (e, wide, fast) in near.into_iter().chain(wide) {
        let out = if e == 0 { 0.0 } else { 2f64.powi(e) };
        let mut b = B::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (s, u) = (b.bin(BinOp::Add, x, y), b.bin(BinOp::Sub, x, y));
        let (profile, span) = (circle(&mut b, u, z, 2.0 * out, 0.0, 4.0), b.slab(s, 0.5 * (from + to), 0.5 * (to - from)));
        let f = b.bin(BinOp::Emax, profile, span);
        let t = Arc::new(b.tape(f));
        let (lo, hi) = ([out - 8.0, -out - 8.0, -8.0], [out + 0.5 * to + 8.0, -out + 0.5 * to + 8.0, 8.0]);
        let (lo, hi) = if wide { ([-out - 8.0, lo[1], lo[2]], [hi[0], out + 0.5 * to + 8.0, hi[2]]) } else { (lo, hi) };
        let (ext, h) = (if wide { 64.0 } else { crate::query::max_extent(lo, hi) }, 1.0);
        let pts = extrusion_samples(&t, &ctx, lo, hi, ext, h, ray_reach(lo, hi, h));
        assert!(fast.is_none_or(|f| f == pts.is_some()), "out 2^{e}, wide {wide}: shortcut {}", pts.is_some());
        let Some(pts) = pts else { continue };
        let local = Local::new(&t, &ctx, sub(lo, [h; 3]), 4.0 * h);
        let caps: Vec<_> = pts.iter().filter(|s| s.1[2] == 0.0 && (s.1[0] - s.1[1]).abs() < 1e-9).collect();
        assert_eq!(caps.len(), 2, "out 2^{e}, wide {wide}");
        for &&(p, n, _) in &caps {
            let entry = crossing_bracket(&local, p, scale(n, -1.0), 0.0, I::new(-1e-3 * h, 1e-3 * h), Side::Inside);
            assert!(entry.is_some(), "out 2^{e}, wide {wide}: the cap's ray from {p:?} brackets no entry");
        }
        // And the rays measure the bar: 8 / sqrt 2 across where it is thinnest, which a grid
        // step of 1 meets within half a step.
        let wall = thinnest(&local, &pts, h, ray_reach(lo, hi, h)).unwrap().unwrap().1 - 32f64.sqrt();
        assert!(wall > -1e-6 - 1e3 * f64::EPSILON * out && wall < 0.5, "out 2^{e}, wide {wide}: {wall} over");
    }
}

#[test]
fn a_tiny_direction_keeps_its_transverse_displacement() {
    let frame = super::super::Frame { e: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], axis: Some(2) };
    let reach = 2f64.powi(-500);
    for t in [2f64.powi(-600), f64::from_bits(1)] {
        let drift = super::super::off(&[t, 0.0, t].map(I::point), &frame, reach).unwrap();
        assert!(drift >= reach && drift <= reach * (1.0 + 1e-12), "drift {drift:e}, reach {reach:e}");
    }
}

#[test]
fn the_cap_transfer_includes_the_rounded_frame_projection() {
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let (s, u) = (b.bin(BinOp::Add, x, y), b.bin(BinOp::Sub, x, y));
    let span_coordinate = b.tape(s);
    let (profile, caps) = (circle(&mut b, u, z, 0.0, 0.0, 1.0), b.slab(s, 0.0, 2.0));
    let f = b.bin(BinOp::Emax, profile, caps);
    let ctx = Ctx::new(0.0, vec![]);
    let found = super::super::extrusions(&Arc::new(b.tape(f)), &ctx, ([-3.; 3], [3.; 3]), 1., 12., 0.00025, |_, frame, line, _, lean| {
        let s = frame.coords([1., 0., 0.])[2];
        assert_eq!(s.abs(), 1.0 / 2f64.sqrt());
        let interval = ink_core::interval::add_o(I::point(s), I::new(-lean, lean));
        let r = frame.range(&span_coordinate, &ctx, line, interval);
        assert!(r.contains(1.), "world x+y = 1, reference range {r:?}, transfer {lean}");
        Some(CertifiedSpan { z0: -1., z1: 1., outer_lo: -1., outer_hi: 1. })
    });
    assert_eq!(found.len(), 1);
}

#[test]
fn a_slanted_cap_needs_more_room_than_its_reference_line() {
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let k = b.0.within(-6e-5, 6e-5, 5e-5, 1);
    let dx = b.bin(BinOp::Mul, k, x);
    let s = b.bin(BinOp::Add, z, dx);
    let (cap, profile) = (b.slab(s, 0., 1.999), circle(&mut b, x, y, 0., 0., 0.9));
    let f = b.bin(BinOp::Emax, profile, cap);
    let t = Arc::new(b.tape(f));
    let ctx = Ctx::new(0., vec![]);
    let padded = ([-1., -1., -2.00003], [1., 1., 3.]);
    let found = super::super::extrusions(&t, &ctx, padded, 1., 10., 0.00025, |span, frame, line, s, lean| {
        let certify = |lean| certify_span(span, &ctx, frame, line, s, 1., 1e-8, 0.001, 0.05, lean);
        // At x=0 the lower cap has room for the 0.001 entry bracket. At x=0.8 the
        // admitted slope 5e-5 moves the cap down 0.00004, leaving only 0.00099.
        assert!(certify(0.).is_some());
        assert!(certify(lean).is_none());
        Some(CertifiedSpan { z0: -1.999, z1: 1.999, outer_lo: -1.999, outer_hi: 1.999 })
    });
    assert_eq!(found.len(), 1);
}
