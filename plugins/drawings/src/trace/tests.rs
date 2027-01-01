use super::*;
use ink_core::v3::{cross, dot};

/// A ray's crossings, bit for bit.
fn bits(h: &Hits) -> Vec<(u64, [u32; 3], u16, bool, bool)> {
    h.c.iter().map(|c| (c.t.to_bits(), c.n.map(f32::to_bits), c.part, c.enter, c.cut)).collect()
}

#[test]
fn cameras_are_right_handed_and_third_angle() {
    for cam in [Camera::FRONT, Camera::TOP, Camera::RIGHT, Camera::iso()] {
        let n = cross(cam.u, cam.v);
        for k in 0..3 {
            assert!((n[k] + cam.d[k]).abs() < 1e-12, "{cam:?}");
        }
        assert!((dot(cam.u, cam.u) - 1.0).abs() < 1e-12 && (dot(cam.v, cam.v) - 1.0).abs() < 1e-12);
    }
    // The isometric view looks down on the top, from the front and the right.
    let iso = Camera::iso();
    assert!(iso.d[2] < 0.0 && iso.d[1] > 0.0 && iso.d[0] < 0.0);
    let (p, t) = Camera::FRONT.project([3.0, 4.0, 5.0]);
    assert_eq!((p, t), ([3.0, 5.0], 4.0));
    assert_eq!(Camera::FRONT.point(p, t), [3.0, 4.0, 5.0]);
}

#[test]
fn rays_exactly_on_a_face_or_tangent_to_a_wall_end_at_once() {
    // A 20 mm cube and a 5 mm radius post beside it; rays run along the cube's faces, down its
    // edges and tangent to the post: where the field is zero along the whole ray.
    let src = "(import \"std\") (body block (shape (min (box 20 20 20) (move (extrude-z (circle-2d 5) -10 10) 30 0 0))))";
    let model = Model::of(src);
    let clock = std::time::Instant::now();
    let mut rays = 0;
    for first_only in [false, true] {
        let (lo, hi, _) = Camera::FRONT.window(model.lo, model.hi);
        let tracer = Tracer::of(&model, Camera::FRONT, (lo, hi), 2.0, None, first_only, None);
        for p in [[10.0, 0.0], [-10.0, 3.0], [0.0, 10.0], [4.0, -10.0], [10.0, 10.0], [-10.0, -10.0], [35.0, 0.0], [25.0, 7.0], [30.0, 10.0]] {
            let hits = tracer.cast(p);
            rays += 1;
            // Through material or past it, never stuck on it: in and out, or nothing at all.
            let c = &hits.c;
            assert!(c.len() <= 2, "{p:?}: {c:?}");
            if let [a, b] = c.as_slice() {
                assert!(a.enter && !b.enter && a.t < b.t, "{p:?}: {c:?}");
            }
            if first_only {
                assert!(c.len() <= 1 && c.iter().all(|c| c.enter), "{p:?}: {c:?}");
            }
        }
        // Just inside a face, the ray is in the cube from its front face to its back.
        let inside = tracer.cast([10.0 - 1e-6, 0.0]);
        assert!((inside.c[0].t + 10.0).abs() < 1e-6, "{:?}", inside.c);
        if !first_only {
            assert!((inside.c[1].t - 10.0).abs() < 1e-6, "{:?}", inside.c);
        }
    }
    // Each ray decided in microseconds; a ray that halved its way along a face took minutes.
    assert!(clock.elapsed() < std::time::Duration::from_secs(5), "{rays} rays in {:?}", clock.elapsed());
}

#[test]
fn rays_beside_a_tilted_bore_are_proven_clear_along_them_and_find_the_same_crossings() {
    // A plate with a bore tilted 30 degrees, seen down the bore: rays a hair from its wall run
    // beside it the plate's whole thickness. Proven clear along the ray, each is decided in a
    // few steps, where halving its box took thousands; and every crossing is the same, bit for bit.
    let src = "(import \"std\") (body plate (shape (subtract (extrude-z (rounded-rect-2d 40 30 2) 0 10) \
               (place (extrude-z (circle-2d 2) -10 22) (at (rot-y 30) (move 0 0 5))))))";
    let model = Model::of(src);
    let axis = [-(30f64.to_radians().sin()), 0.0, -(30f64.to_radians().cos())];
    let cam = Camera::looking(axis);
    assert!(cam.d.iter().filter(|x| **x != 0.0).count() > 1);
    let (lo, hi, _) = cam.window(model.lo, model.hi);
    let (c, _) = cam.project([0.0, 0.0, 5.0]);
    let mut steps = [0usize; 2];
    let mut casts: [Vec<Hits>; 2] = Default::default();
    for (k, along) in [false, true].into_iter().enumerate() {
        for first_only in [false, true] {
            let mut tracer = Tracer::of(&model, cam, (lo, hi), 2.0, None, first_only, None);
            tracer.slanted = along;
            for by in [1e-2, 1e-4, 1e-6, 1e-7, -1e-7, -1e-6, -1e-4, -1e-2] {
                for a in [0.3f64, 1.9, 4.0] {
                    let r = 2.0 + by;
                    casts[k].push(tracer.cast([c[0] + r * a.cos(), c[1] + r * a.sin()]));
                }
            }
            steps[k] += tracer.steps.load(std::sync::atomic::Ordering::Relaxed);
        }
    }
    for (a, b) in casts[0].iter().zip(&casts[1]) {
        assert_eq!(bits(a), bits(b));
    }
    // Inside the bore a ray meets nothing; just outside, the plate from face to face.
    assert!(casts[1][..12].iter().all(|h| h.c.len() == 2) && casts[1][12..24].iter().all(|h| h.c.is_empty()), "{:?}", &casts[1][..24]);
    assert!(10 * steps[1] < steps[0], "{steps:?} steps");
}

#[test]
fn rays_through_a_slab_that_reads_only_its_depth_find_what_each_would_alone() {
    // A plate drilled and pocketed, its faces at round depths (every root lands on a zero),
    // seen square-on and edge-on, all crossings and the first: the rays of a tile that take a
    // slab's crossings from the first through it find, bit for bit, what each finds tracing
    // it alone; and most of a face seen square-on is taken so.
    let src = "(import \"std\") (body plate (shape (subtract (extrude-z (rounded-rect-2d 60 40 3) -1.55 0) \
               (move (extrude-z (circle-2d 2.1) -3 1) 12 7 0) (move (extrude-z (rounded-rect-2d 20 9 2) -0.8 1) -14 -6 0))))";
    let model = Model::of(src);
    for cam in [Camera::TOP, Camera::FRONT] {
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        for first_only in [false, true] {
            let traced = |reuse: bool| {
                let mut tracer = Tracer::of(&model, cam, (lo, hi), 2.0, None, first_only, None);
                tracer.reuse = reuse;
                // Off round numbers, as a view's rays are, and some through the faces' rounding.
                let rays: Vec<Hits> =
                    (0..97 * 61).map(|k| tracer.cast([lo[0] - 0.71 + (k % 97) as f64 * 0.6457, lo[1] - 0.33 + (k / 97) as f64 * (hi[1] - lo[1] + 0.7) / 60.0])).collect();
                (rays, tracer.reused.load(std::sync::atomic::Ordering::Relaxed))
            };
            let ((alone, none), (alike, reused)) = (traced(false), traced(true));
            assert_eq!(none, 0);
            for (a, b) in alone.iter().zip(&alike) {
                assert_eq!(bits(a), bits(b), "{cam:?} first_only {first_only}");
            }
            if cam == Camera::TOP {
                assert!(reused > 97 * 61 / 2, "{reused} slabs taken alike of {} rays", 97 * 61);
            }
        }
    }
}

#[test]
fn rays_beside_flush_filleted_edges_keep_the_same_crossings() {
    // Two nearly flush faces. Just outside, the ball fits past both edges
    // and the ray sees the separate bar behind them. Just inside it sees both.
    let src = r#"(import "std")
        (body block (shape (min (fillet-union (box 10 10 10) (box 10 10.002 14) 2 90)
                                (move (box 2 14 8) -9 0 0))))"#;
    let model = Model::of(src);
    let cam = Camera::RIGHT;
    let (lo, hi, _) = cam.window(model.lo, model.hi);
    let mut steps = [0; 2];
    let mut casts: [Vec<Hits>; 2] = Default::default();
    for (k, tighten) in [false, true].into_iter().enumerate() {
        let mut tracer = Tracer::new(&model, cam, (lo, hi), 2.0, None);
        tracer.tighten = tighten;
        for y in [5.15, 5.45, 4.9] {
            casts[k].push(tracer.cast([y, 0.0]));
        }
        steps[k] = tracer.steps.load(std::sync::atomic::Ordering::Relaxed);
    }
    for (a, b) in casts[0].iter().zip(&casts[1]) {
        assert_eq!(bits(a), bits(b));
    }
    assert_eq!(casts[1].iter().map(|h| h.c.len()).collect::<Vec<_>>(), [2, 2, 4]);
    assert!(steps[0] > 10 * steps[1], "{steps:?}");
}

#[test]
fn midpoint_precheck_cuts_interval_gradients_on_threaded_rays_bit_identically() {
    // Grazing rays along and across a modelled helical thread: pre-checking a same-sign stretch
    // at its midpoint before `eval_interval_grad` produces bit-for-bit identical crossings while
    // cutting interval-gradient passes.
    let src = "(import \"std\") (body nut (shape (subtract (box 14 14 10) (thread-iso 6 1))))";
    let model = Model::of(src);
    for cam in [Camera::TOP, Camera::FRONT] {
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let mut grads = [0usize; 2];
        let mut casts: [Vec<Hits>; 2] = Default::default();
        for (k, precheck) in [false, true].into_iter().enumerate() {
            let mut tracer = Tracer::new(&model, cam, (lo, hi), 2.0, None);
            tracer.mid_precheck = precheck;
            for i in 0..25 {
                for j in 0..25 {
                    let p = [lo[0] + (i as f64 + 0.37) * (hi[0] - lo[0]) / 25.0, lo[1] + (j as f64 + 0.61) * (hi[1] - lo[1]) / 25.0];
                    casts[k].push(tracer.cast(p));
                }
            }
            // Grazing rays right beside the thread's major/minor diameter.
            for m in 0..40 {
                let r = 2.4 + m as f64 * 0.02;
                casts[k].push(tracer.cast([r, 0.13]));
            }
            grads[k] = tracer.grad_evals.load(std::sync::atomic::Ordering::Relaxed);
        }
        for (a, b) in casts[0].iter().zip(&casts[1]) {
            assert_eq!(bits(a), bits(b), "{cam:?}");
        }
        assert!(grads[1] < grads[0], "{cam:?}: expected fewer interval-gradient evals, got {grads:?}");
    }
}

#[test]
fn midpoint_keeps_both_crossings_of_a_steep_off_center_fin() {
    let src = r#"(import "std")
        (body fin (shape (max (box 10 20 10) (* 10000 (- (abs (- y 1.2345)) 0.0001)))))"#;
    let model = Model::of(src);
    let (lo, hi, _) = Camera::FRONT.window(model.lo, model.hi);
    for precheck in [false, true] {
        let mut tracer = Tracer::new(&model, Camera::FRONT, (lo, hi), 2.0, None);
        tracer.mid_precheck = precheck;
        let hits = tracer.cast([0.0, 0.0]);
        assert_eq!(hits.c.len(), 2, "{:?}", hits.c);
        assert!(hits.c[0].enter && !hits.c[1].enter);
        assert!((hits.c[0].t - 1.2344).abs() < tracer.eps);
        assert!((hits.c[1].t - 1.2346).abs() < tracer.eps);
    }
}

#[test]
fn lazy_first_only_and_spatial_grid_match_eager_bit_identically() {
    // Multi-part assembly with overlapping foreground, occluded interior, and flush faces:
    // lazy tiles + spatial part grid + `seen_preferring` must match eager full-cast `Hits::first()`
    // bit-for-bit on every camera.
    let src = r#"(import "std")
        (body shell (shape (subtract (box 40 30 20) (extrude-z (circle-2d 6) -12 12))))
        (body core (shape (extrude-z (circle-2d 4) -8 8)))
        (body cap (shape (box 14 14 4)))
        (assembly root
            (instance a shell)
            (instance b core)
            (instance c cap (at (move 0 0 12)))
            (instance d cap (at (move 15 8 10))))"#;
    let model = Model::of(src);
    let bits = |c: Option<Crossing>| c.map(|c| (c.t.to_bits(), c.n.map(f32::to_bits), c.part, c.enter, c.cut));
    // And from a cutting plane through every part: the faces it makes start the rays in material.
    for (cam, cut) in [Camera::FRONT, Camera::TOP, Camera::RIGHT, Camera::iso()].into_iter().flat_map(|c| [(c, None), (c, Some(0.5))]) {
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let eager = Tracer::of(&model, cam, (lo, hi), 4.0, cut, false, None);
        let lazy = Tracer::of(&model, cam, (lo, hi), 4.0, cut, true, None);
        let (mut prev, mut cuts) = (u16::MAX, 0);
        for j in 0..23 {
            for i in 0..29 {
                let p = [lo[0] - 0.5 + (i as f64 + 0.37) * (hi[0] - lo[0] + 1.0) / 29.0, lo[1] - 0.5 + (j as f64 + 0.61) * (hi[1] - lo[1] + 1.0) / 23.0];
                let want = eager.cast(p).first().copied();
                let prefer = if prev != u16::MAX { std::slice::from_ref(&prev) } else { &[] };
                let got = lazy.seen_preferring(p, prefer, f64::INFINITY);
                assert_eq!(bits(got), bits(want), "{cam:?} cut {cut:?} at {p:?}");
                prev = got.map_or(u16::MAX, |c| c.part);
                cuts += usize::from(got.is_some_and(|c| c.cut));
            }
        }
        assert_eq!(cuts > 0, cut.is_some(), "{cam:?} cut {cut:?}");
    }
}

#[test]
fn thickness_keeps_ties_and_disconnected_spans() {
    let src = r#"(import "std")
        (body fork (shape (min (move (box 8 2 8) 0 -5 0) (move (box 4 6 8) 0 4 0))))"#;
    let model = Model::of(src);
    for cam in [Camera::FRONT, Camera::iso()] {
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let tracer = Tracer::new(&model, cam, (lo, hi), 1.0, None);
        for i in -12..=12 {
            let p = [i as f64 * 0.5, 0.0];
            let exact = tracer.cast(p).material(0).into_iter().map(|(a, b)| b - a).reduce(f64::max);
            assert_eq!(tracer.thickness(0, p, 0.0), exact);
            if let Some(best) = exact {
                assert_eq!(tracer.thickness(0, p, best), exact);
            }
        }
        assert_eq!(tracer.thickness(0, [0.0, 0.0], 100.0), None);
    }
}

#[test]
fn seen_hinted_and_clear_foreground_match_eager_even_with_adversarial_hints() {
    // Thin hollow shell in front of a curved wire torus and back plate: verify that tangent-plane
    // bracket hints (including intentionally wrong/deep/shallow hints) and foreground-air pruning
    // never miss an earlier lip, overhang, or wire and stay within rounding of an eager full cast.
    let src = r#"(import "std")
        (body shell (shape (subtract (box 40 30 16) (move (box 36 26 20) 0 0 -1.6))))
        (body wire (shape (move (torus-z 8 1.1) 0 0 2)))
        (body plate (shape (move (box 28 20 2) 0 0 -6)))
        (assembly root
            (instance a shell)
            (instance b wire)
            (instance c plate))"#;
    let model = Model::of(src);
    for cam in [Camera::FRONT, Camera::TOP, Camera::iso()] {
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let eager = Tracer::of(&model, cam, (lo, hi), 3.0, None, false, None);
        let lazy = Tracer::of(&model, cam, (lo, hi), 3.0, None, true, None);
        let tol = 1e-11 * model.extent();
        for j in 0..19 {
            for i in 0..23 {
                let pa = [lo[0] + (i as f64 + 0.31) * (hi[0] - lo[0]) / 23.0, lo[1] + (j as f64 + 0.47) * (hi[1] - lo[1]) / 19.0];
                let pb = [pa[0] + 0.25, pa[1] + 0.15];
                let pm = [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])];
                let want = eager.cast(pm).first().copied();
                let fa = lazy.seen(pa, f64::INFINITY);
                let fb = lazy.seen(pb, f64::INFINITY);
                let clear = match (fa, fb) {
                    (Some(a), Some(b)) => lazy.clear_foreground(pa, pb, [a.part, b.part], a.t.max(b.t) + 0.3),
                    (Some(a), None) | (None, Some(a)) => lazy.clear_foreground(pa, pb, [a.part, u16::MAX], a.t + 0.3),
                    (None, None) => None,
                };
                // Try both a plausible hint from `fa` and an intentionally wrong deeper hint.
                for bias in [0.0, 2.5, -3.0] {
                    let hints: Vec<(u16, f64, f64)> = fa.map(|a| (a.part, a.t + bias, 0.08)).into_iter().collect();
                    let prefer: Vec<u16> = fa.into_iter().chain(fb).map(|c| c.part).collect();
                    let got = lazy.seen_hinted(pm, &prefer, &hints, clear.as_ref(), f64::INFINITY);
                    match (got, want) {
                        (None, None) => {}
                        (Some(g), Some(w)) => {
                            assert_eq!((g.part, g.enter, g.cut), (w.part, w.enter, w.cut), "{cam:?} bias {bias} at {pm:?}");
                            assert!((g.t - w.t).abs() <= tol, "{cam:?} bias {bias} at {pm:?}: {} vs {}", g.t, w.t);
                        }
                        _ => panic!("{cam:?} bias {bias} at {pm:?}: got {got:?}, want {want:?}"),
                    }
                }
            }
        }
    }
}
