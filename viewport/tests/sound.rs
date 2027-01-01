//! Adversarial raymarch tests on the GPU (sampling and proving, eye and lamp rays):
//! - `a_loose_slope_bound_does_not_hide_a_wall`: a flat wall with a servo case's
//!   slope bound, and a thin rib beside a nearly parallel ray.
//! - `a_formula_that_cancels_in_singles_is_never_sure_and_wrong`: catastrophic cancellation
//!   in f32 on the plane `z = 4`, plus completeness check on the plain plane `z - 4`.
//! - `an_atan2_of_tiny_operands_is_never_sure_and_wrong`: `z - atan2(x*s, s)` for scales
//!   `1e-44`..`1e-26`.
//! - `a_ray_point_far_from_the_origin_is_never_sure_and_wrong`: planes at `1e3`..`1e7`
//!   where single-precision coordinates carry rounding error.
use super::harness;

use harness::*;
use ink_viewport::compiled::{Changing, Step};
use ink_viewport::shapes::Cross;

fn march(device: &wgpu::Device, queue: &wgpu::Queue, code: &[Step], lip: f32, t: f64, march: Cross, rays: &[Ray]) -> Vec<Answer> {
    let f = Changing::new(code.to_vec());
    march_many(device, queue, &[f], &Default::default(), lip, t, march, rays)
}

#[test]
fn a_loose_slope_bound_does_not_hide_a_wall() {
    let _one = one_at_a_time();
    let Some((device, queue, _)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let step = |op, a, b, v| Step { op, a, b, c: 0, v };
    // A flat wall in a box whose other features give it a very loose bound
    // (a servo case on the robot arm). The eye and the lamp must both see it.
    let plane = [step(3, 0, 0, 0.)];
    let ray = Ray { p: [0., 0., 4.], md: [0., 0., -1.], span: 8., lamp: false, rec: 0, outside: true };
    let rays = [ray, Ray { lamp: true, ..ray }, Ray { span: 3., ..ray }, Ray { p: [0., 0., -4.], md: [0., 0., 1.], outside: false, ..ray }];
    for bound in [2400., 4.7e16] {
        let answers = march(&device, &queue, &plane, bound, 0., Cross::Sampling, &rays);
        let (right, _, _, bad) = judge(&rays, &answers, &|r| (r.span > 4.).then_some(4.), 0.01);
        assert_eq!(right, rays.len(), "{bound}: {bad:?} {answers:?}");
    }

    // A ray just above a face can need many small steps to see a thin rib.
    // Its field along the ray is min(gap, |x - center| - 0.025).
    let skim = Ray { p: [0.; 3], md: [1., 0., 0.], span: 100., ..ray };
    for (gap, center, bound) in [(0.001, 0.95, 1.), (0.0005, 0.15, 10.)] {
        let rib =
            [step(1, 0, 0, 0.), step(0, 0, 0, center), step(16, 0, 1, 0.), step(6, 2, 0, 0.), step(0, 0, 0, 0.025), step(16, 3, 4, 0.), step(0, 0, 0, gap), step(19, 5, 6, 0.)];
        let parallel = Ray { md: [0., 1., 0.], ..skim };
        let hits = march(&device, &queue, &rib, bound, 0., Cross::Sampling, &[skim, parallel]);
        let hit = hits[0];
        assert!(!hit.unsure && (hit.s * skim.span - (center as f32 - 0.025)).abs() < 0.01, "{gap}: {hit:?}");
        assert!(hits[1].unsure, "exhausting the search must not claim a clear path: {:?}", hits[1]);
    }
}

#[allow(clippy::approx_constant)]
fn cancelling() -> Vec<Step> {
    let mut c: Vec<Step> = Vec::new();
    let mut push = |op: u32, a: u32, b: u32, v: f64| {
        c.push(Step { op, a, b, c: 0, v });
        c.len() as u32 - 1
    };
    let (x, z) = (push(1, 0, 0, 0.0), push(3, 0, 0, 0.0));
    let k = push(0, 0, 0, 30000.0);
    let s = push(15, x, k, 0.0);
    let s = push(6, s, 0, 0.0);
    let s = push(16, s, k, 0.0);
    let g = push(16, s, x, 0.0);
    let mut p = push(0, 0, 0, 1.0);
    for a in [0.0, 1.0, 0.5, 0.318309886, 0.618033989, 0.141592654] {
        let a = push(0, 0, 0, a);
        let d = push(16, x, a, 0.0);
        p = push(17, p, d, 0.0);
    }
    let four = push(0, 0, 0, 4.0);
    let zz = push(16, z, four, 0.0);
    let gp = push(17, g, p, 0.0);
    let m = push(0, 0, 0, 1e6);
    let gp = push(17, gp, m, 0.0);
    push(15, zz, gp, 0.0);
    c
}

#[test]
fn a_formula_that_cancels_in_singles_is_never_sure_and_wrong() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let code = cancelling();
    let ray = |p, md, span, lamp| Ray { p, md, span, lamp, rec: 0, outside: true };
    let mut rays = vec![
        ray([0.27, 0.0, 8.0], [0.0, 0.0, -1.0], 8.0, false),
        ray([0.27, 0.0, 4.02], [0.0, 1.0, 0.0], 1.0, false),
        ray([0.27, 0.0, 4.02], [0.0, 1.0, 0.0], 1.0, true),
        ray([0.27, 0.0, 8.0], [0.0, 0.0, -1.0], 8.0, true),
    ];
    for k in 0..4000 {
        let x = 0.0005 + 0.999 * k as f32 / 4000.0;
        let lamp = k % 2 == 1;
        rays.push(ray([x, 0.3, 8.0], [0.0, 0.0, -1.0], 8.0, lamp));
        rays.push(ray([x, 0.0, 4.02], [0.0, 1.0, 0.0], 1.0, lamp));
        rays.push(ray([x, 0.0, 6.0], [0.0, 0.6, -0.8], 1.2, lamp));
    }
    let truth = |r: &Ray| -> Option<f64> {
        let (z0, dz) = (r.p[2] as f64, r.md[2] as f64);
        if dz >= 0.0 {
            return (z0 < 4.0).then_some(0.0);
        }
        let s = (4.0 - z0) / dz;
        (s <= r.span as f64).then_some(s)
    };
    for m in [Cross::Quick, Cross::Proof] {
        let answers = march(&device, &queue, &code, 1.0, 0.0, m, &rays);
        let (right, doubt, wrong, bad) = judge(&rays, &answers, &truth, 0.01);
        eprintln!("{name}, {m:?}: {} rays, {right} right and sure, {doubt} unsure or left, {wrong} sure and wrong", rays.len());
        assert_eq!(wrong, 0, "{name}, {m:?}: {wrong} sure and wrong, e.g. {}", bad.first().cloned().unwrap_or_default());
    }
    let plain = vec![Step { op: 3, a: 0, b: 0, c: 0, v: 0.0 }, Step { op: 0, a: 0, b: 0, c: 0, v: 4.0 }, Step { op: 16, a: 0, b: 1, c: 0, v: 0.0 }];
    for m in [Cross::Quick, Cross::Proof] {
        let answers = march(&device, &queue, &plain, 1.0, 0.0, m, &rays);
        let (right, doubt, wrong, bad) = judge(&rays, &answers, &truth, 0.01);
        eprintln!("{name}, {m:?}, plain plane: {right} right and sure, {doubt} unsure or left, {wrong} sure and wrong");
        assert_eq!(wrong, 0, "{}", bad.first().cloned().unwrap_or_default());
        assert!(right * 10 > rays.len() * 9, "{m:?}: only {right} of {} rays of a plain plane right and sure", rays.len());
    }
}

fn atan_plane(s: f64) -> Vec<Step> {
    let st = |op, a, b, v| Step { op, a, b, c: 0, v };
    vec![st(1, 0, 0, 0.0), st(0, 0, 0, s), st(17, 0, 1, 0.0), st(21, 2, 1, 0.0), st(3, 0, 0, 0.0), st(16, 4, 3, 0.0)]
}

#[test]
fn an_atan2_of_tiny_operands_is_never_sure_and_wrong() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let ray = |p, md, span, lamp| Ray { p, md, span, lamp, rec: 0, outside: true };
    let mut rays = vec![ray([1.0, 0.0, 2.0], [0.0, 0.0, -1.0], 2.0, false), ray([1.0, 0.0, 0.5], [0.0, 1.0, 0.0], 1.0, true)];
    for k in 0..2000 {
        let x = 8.0 * (k as f32 + 0.5) / 2000.0;
        let lamp = k % 2 == 1;
        rays.push(ray([x, 0.3, 8.0], [0.0, 0.0, -1.0], 8.0, lamp));
        rays.push(ray([x, 0.0, (x as f64).atan() as f32 + 0.02], [0.0, 1.0, 0.0], 1.0, lamp));
        rays.push(ray([x, 0.0, 0.5], [0.0, 1.0, 0.0], 1.0, lamp));
        rays.push(ray([x, 0.0, 3.0], [0.3, 0.0, -0.9539392], 3.0, lamp));
    }
    let truth = |r: &Ray| -> Option<f64> {
        let at = |s: f64| -> f64 {
            let q: [f64; 3] = std::array::from_fn(|k| r.p[k] as f64 + r.md[k] as f64 * s);
            q[2] - q[0].atan()
        };
        if at(0.0) < 0.0 {
            return Some(0.0);
        }
        let n = 4096;
        let mut prev = 0.0;
        for i in 1..=n {
            let s = r.span as f64 * i as f64 / n as f64;
            if at(s) < 0.0 {
                let (mut lo, mut hi) = (prev, s);
                for _ in 0..60 {
                    let m = 0.5 * (lo + hi);
                    if at(m) < 0.0 { hi = m } else { lo = m }
                }
                return Some(hi);
            }
            prev = s;
        }
        None
    };
    let mut faults = Vec::new();
    for s in [1e-32, 1e-44, 1e-38, 1e-35, 1e-30, 1e-26] {
        for m in [Cross::Quick, Cross::Proof] {
            let answers = march(&device, &queue, &atan_plane(s), 2.0, 0.0, m, &rays);
            let (right, doubt, wrong, bad) = judge(&rays, &answers, &truth, 0.01);
            eprintln!("{name}, s = {s:e}, {m:?}: {right} right and sure, {doubt} unsure or left, {wrong} sure and wrong");
            if wrong > 0 {
                faults.push(format!("s = {s:e}, {m:?}: {wrong} sure and wrong, e.g. {}", bad[0]));
            }
        }
    }
    assert!(faults.is_empty(), "{name}:\n{}", faults.join("\n"));
}

#[test]
fn a_ray_point_far_from_the_origin_is_never_sure_and_wrong() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let st = |op, a, b, v| Step { op, a, b, c: 0, v };
    let ray = |p, md, span, lamp| Ray { p, md, span, lamp, rec: 0, outside: true };
    let mut faults = Vec::new();
    for c in [999999.75f64, 1e3 + 0.3, 3e4 + 0.123, 4.5e5 + 0.07, 1e7 + 0.5, 2e5 - 0.01] {
        for axis in 1..=3u32 {
            let plane = vec![st(axis, 0, 0, 0.0), st(0, 0, 0, c), st(16, 0, 1, 0.0)];
            let a = axis as usize - 1;
            let mut rays = Vec::new();
            for k in 0..64 {
                let mut p = [0.37 * k as f32, -0.11 * k as f32, 0.05 * k as f32];
                p[a] = (c + 0.25 + 0.001 * k as f64) as f32;
                let mut md = [0.0f32; 3];
                md[a] = -1.0;
                rays.push(ray(p, md, 1.0, false));
                let mut md2 = [0.6f32, 0.6, 0.6];
                md2[a] = -0.5291503;
                rays.push(ray(p, md2, 2.0, k % 2 == 1));
            }
            let truth = |r: &Ray| -> Option<f64> {
                let (z0, dz) = (r.p[a] as f64 - c, r.md[a] as f64);
                if z0 < 0.0 {
                    return Some(0.0);
                }
                let s = -z0 / dz;
                (dz < 0.0 && s <= r.span as f64).then_some(s)
            };
            for lip in [0.0, 1.0] {
                for m in [Cross::Quick, Cross::Proof] {
                    let answers = march(&device, &queue, &plane, lip, 0.0, m, &rays);
                    let (right, doubt, wrong, bad) = judge(&rays, &answers, &truth, 0.01);
                    if wrong > 0 {
                        faults.push(format!("plane {c} on axis {axis}, slope bound {lip}, {m:?}: {right} right, {doubt} unsure, {wrong} sure and wrong, e.g. {}", bad[0]));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{name}:\n{}", faults.join("\n"));
}
