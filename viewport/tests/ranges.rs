//! Interval-arithmetic and GPU accuracy invariants for proving marches:
//! - `own_functions_keep_their_bounds_and_the_gpus_meet_wgsl`: composite bounds
//!   (`iv_sincos`, `iv_atan2`, `iv_powi`) enclose `ink-core` values across hard arguments,
//!   and GPU `exp`/`exp2`/`log`/`log2`/`sqrt`/division meet WGSL accuracy guarantees.
//! - `a_formulas_range_holds_every_value_in_its_box`: `part_range` encloses both double and
//!   GPU values across 8 box scales (10 mm down to 10 nm) and stays narrow (< 1 µm).
//! - `every_models_range_holds_every_value_in_its_box`: real `.ink` model formulas from
//!   `tests/ink/` hold every value in their boxes and stay narrow.
//! - `a_points_own_bound_holds_its_value`: `part_err` encloses double truth on synthetic and
//!   real `.ink` model formulas.
//! - `a_stretchs_slope_range_bounds_its_change`: `part_drange` + `dr_jump` bound finite
//!   changes along random ray stretches across synthetic and real `.ink` model formulas.
use super::{harness, kernel};

use harness::*;
use ink_viewport::compiled::{Changing, PRELUDE, Step};
use std::path::Path;

fn run(device: &wgpu::Device, queue: &wgpu::Queue, head: &str, body: &str, inp: &[[f32; 4]]) -> Vec<[f32; 4]> {
    run_with(device, queue, head, body, inp, &[0])
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
}

#[test]
fn own_functions_keep_their_bounds_and_the_gpus_meet_wgsl() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut r = Rng(7);
    let mut inp = Vec::new();
    for k in 0..(1 << 18) {
        let x = match k % 6 {
            0 => r.range(-3.2, 3.2),
            1 => r.range(-1e3, 1e3),
            2 => r.range(-1.2e5, 1.2e5),
            3 => (r.range(-6e4, 6e4).round() * std::f64::consts::FRAC_PI_2) as f32 as f64 * (1.0 + r.range(-4.0, 4.0) * 1.2e-7),
            4 => r.range(-1e-6, 1e-6),
            _ => (r.range(-40.0, 40.0).round() * std::f64::consts::FRAC_PI_2) as f32 as f64,
        };
        let (y, z) = match k % 5 {
            0 => (r.range(-10.0, 10.0), r.range(-10.0, 10.0)),
            1 => (r.range(-1e-20, 1e-20), r.range(-1.0, 1.0)),
            2 => {
                let a = r.range(0.0, 1.0);
                (a * (0.41421356 + r.range(-1e-6, 1e-6)), a)
            }
            3 => (r.range(-1.0, 1.0) * 1e-7, -r.range(0.5, 3.0)),
            _ => (r.range(-300.0, 300.0), r.range(-1e-3, 1e-3)),
        };
        inp.push([x as f32, y as f32, z as f32, r.range(0.0, 40.0) as f32]);
    }
    let head = PRELUDE;
    let sc = run(&device, &queue, head, "  iv_begin();\n  out[i] = iv_sincos(iv_exact(q.x));", &inp);
    let ae = run(
        &device,
        &queue,
        head,
        "  iv_begin();\n  let n = 1 + i32(u32(q.w) % 63u);\n  out[i] = vec4f(iv_atan2(iv_exact(q.y), iv_exact(q.z)), iv_powi(iv_exact(q.y), select(n, -n, u32(q.w) % 2u == 1u)));",
        &inp,
    );
    let (mut over, mut worst) = (Vec::new(), [0f64; 3]);
    let within = |lo: f32, hi: f32, v: f64| (lo as f64 <= -1e18 || lo as f64 <= v) && (hi as f64 >= 1e18 || v <= hi as f64);
    for (k, q) in inp.iter().enumerate() {
        let [x, y, z, w] = q.map(|v| v as f64);
        let (o, a) = (sc[k], ae[k]);
        for (lo, hi, want, what) in
            [(o[0], o[1], ink_core::graph::un_f64(ink_core::graph::UnOp::Sin, x), "sin"), (o[2], o[3], ink_core::graph::un_f64(ink_core::graph::UnOp::Cos, x), "cos")]
        {
            worst[0] = worst[0].max((hi - lo) as f64);
            if !within(lo, hi, want) {
                over.push(format!("{what}({x}): [{lo}, {hi}] leaves out {want}"));
            }
        }
        let want = ink_core::graph::atan2_f64(y, z);
        if !within(a[0], a[1], want) {
            over.push(format!("atan2({y}, {z}): [{}, {}] leaves out {want}", a[0], a[1]));
        }
        if (a[1] - a[0]) < 1.0 {
            worst[1] = worst[1].max((a[1] - a[0]) as f64);
        }
        let n0 = 1 + (w as u32 % 63) as i32;
        let n = if w as u32 % 2 == 1 { -n0 } else { n0 };
        let p = ink_core::graph::bin_f64(ink_core::graph::BinOp::Pow, y, n as f64);
        if !within(a[2], a[3], p) {
            over.push(format!("{y}^{n}: [{}, {}] leaves out {p}", a[2], a[3]));
        }
        if a[2] as f64 > -1e18 && (a[3] as f64) < 1e18 && p != 0.0 {
            worst[2] = worst[2].max(((a[3] - a[2]) as f64 / p.abs()).abs());
        }
    }
    eprintln!("{name}: widest sin or cos {:.2e}, atan2 {:.2e}; powers {:.2e} of their value", worst[0], worst[1], worst[2]);
    assert!(over.is_empty(), "{name}: {} values outside their intervals, e.g. {:?}", over.len(), &over[..over.len().min(5)]);

    let mut inp = Vec::new();
    for k in 0..(1 << 18) {
        let a = r.range(-80.0, 40.0) * if k % 3 == 0 { 0.01 } else { 1.0 };
        let b = 10f64.powf(r.range(-30.0, 30.0)) * if k % 7 == 0 { 1.0 + r.range(-0.5, 0.5) * 1e-3 } else { 1.0 };
        let c = 10f64.powf(r.range(-20.0, 20.0)) * if k % 2 == 0 { -1.0 } else { 1.0 };
        inp.push([a as f32, b as f32, c as f32, (b * c) as f32]);
    }
    let o1 = run(&device, &queue, "", "  out[i] = vec4f(exp(q.x), exp2(q.x), log(q.y), log2(q.y));", &inp);
    let o2 = run(&device, &queue, "", "  out[i] = vec4f(sqrt(q.y), q.w / q.z, q.z / q.y, 0.0);", &inp);
    let (mut over, mut worst) = (Vec::new(), [0f64; 7]);
    let unit = 1.1920929e-7f64;
    for (k, q) in inp.iter().enumerate() {
        let [a, b, c, w] = q.map(|v| v as f64);
        let rel = |got: f32, want: f64| (got as f64 - want).abs() / (want.abs() * unit);
        let cases = [
            (rel(o1[k][0], a.exp()), 3.0 + 2.0 * a.abs()),
            (rel(o1[k][1], a.exp2()), 3.0 + 2.0 * a.abs()),
            (if (0.5..=2.0).contains(&b) { (o1[k][2] as f64 - b.ln()).abs() / 2f64.powi(-21) } else { rel(o1[k][2], b.ln()) / 3.0 }, 1.0),
            (if (0.5..=2.0).contains(&b) { (o1[k][3] as f64 - b.log2()).abs() / 2f64.powi(-21) } else { rel(o1[k][3], b.log2()) / 3.0 }, 1.0),
            (rel(o2[k][0], b.sqrt()), 4.5),
            (if (2f64.powi(-126)..=2f64.powi(126)).contains(&c.abs()) && w.abs() >= 2f64.powi(-126) { rel(o2[k][1], w / c) } else { 0.0 }, 2.5),
            (if (2f64.powi(-126)..=2f64.powi(126)).contains(&b.abs()) && (c / b).abs() < 1e38 && (c / b).abs() > 1e-37 { rel(o2[k][2], c / b) } else { 0.0 }, 2.5),
        ];
        for (j, (e, allowed)) in cases.into_iter().enumerate() {
            let want = [a.exp(), a.exp2(), b.ln(), b.log2(), b.sqrt(), w / c, c / b][j];
            if !(want.abs() >= 1.2e-38 && want.abs() < 3e38) {
                continue;
            }
            worst[j] = worst[j].max(e / allowed);
            if e > allowed {
                over.push(format!("{}: {e:.2} units (allowed {allowed}) at {q:?}", ["exp", "exp2", "log", "log2", "sqrt", "division", "division"][j]));
            }
        }
    }
    eprintln!("{name}: exp, exp2, log, log2, sqrt, division at most {:?} of WGSL's accuracy", worst.map(|v| (v * 1000.0).round() / 1000.0));
    assert!(over.is_empty(), "{name}: {} values outside WGSL's accuracy, e.g. {:?}", over.len(), &over[..over.len().min(5)]);
}

fn belt_like() -> Changing {
    let mut c: Vec<Step> = Vec::new();
    let mut push = |op: u32, a: u32, b: u32, v: f64| {
        c.push(Step { op, a, b, c: 0, v });
        c.len() as u32 - 1
    };
    let (x, y, z, t) = (push(1, 0, 0, 0.0), push(2, 0, 0, 0.0), push(3, 0, 0, 0.0), push(4, 0, 0, 0.0));
    let cx = push(0, 0, 0, 301.25);
    let cy = push(0, 0, 0, -212.5);
    let dx = push(16, x, cx, 0.0);
    let dy = push(16, y, cy, 0.0);
    let th = push(21, dy, dx, 0.0);
    let r6 = push(0, 0, 0, 6.376);
    let st = push(17, th, r6, 0.0);
    let speed = push(0, 0, 0, 40.0);
    let shift = push(17, t, speed, 0.0);
    let st = push(15, st, shift, 0.0);
    let pi = push(0, 0, 0, std::f64::consts::PI);
    let u = push(17, st, pi, 0.0);
    let cu = push(12, u, 0, 0.0);
    let ncu = push(5, cu, 0, 0.0);
    let sq = push(8, ncu, 0, 0.0);
    let one = push(0, 0, 0, 1.0);
    let rest = push(16, one, sq, 0.0);
    let root = push(7, rest, 0, 0.0);
    let tri = push(21, ncu, root, 0.0);
    let h = push(0, 0, 0, 0.3);
    let tooth = push(17, tri, h, 0.0);
    let dx2 = push(8, dx, 0, 0.0);
    let dy2 = push(8, dy, 0, 0.0);
    let s2 = push(15, dx2, dy2, 0.0);
    let d = push(7, s2, 0, 0.0);
    let r = push(0, 0, 0, 6.9);
    let radial = push(16, d, r, 0.0);
    let radial = push(15, radial, tooth, 0.0);
    let band = push(6, z, 0, 0.0);
    let half = push(0, 0, 0, 3.0);
    let band = push(16, band, half, 0.0);
    push(20, radial, band, 0.0);
    Changing::new(c)
}

fn every_step() -> Changing {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    let mut code = vec![s(1, 0, 0, 0, 0.0), s(2, 0, 0, 0, 0.0), s(3, 0, 0, 0, 0.0), s(4, 0, 0, 0, 0.0), s(0, 0, 0, 0, 0.5)];
    let mut v = 0u32;
    for op in 5..=24u32 {
        let n = code.len() as u32;
        code.push(match op {
            5..=14 => s(op, 3, 0, 0, 0.0),
            15..=23 => s(op, 3, 4, 0, 0.0),
            _ => s(op, 3, 4, 3, 0.0),
        });
        let m = n;
        let n = code.len() as u32;
        code.push(match op {
            5..=14 => s(op, v, 0, 0, 0.0),
            15..=23 => s(op, v, m, 0, 0.0),
            _ => s(op, v, m, 1, 0.0),
        });
        v = n;
        let n = code.len() as u32;
        code.push(s(15, v, 2, 0, 0.0));
        v = n;
    }
    Changing::new(code)
}

#[test]
fn a_formulas_range_holds_every_value_in_its_box() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    for (what, f, centre, t) in [("belt-like", belt_like(), [301.25 + 6.9, -212.5, 0.0], 0.37), ("every step", every_step(), [0.3, -0.2, 0.4], 0.61)] {
        let (head, _) = compiled(&f, t);
        let mut r = Rng(11);
        let mut inp = Vec::new();
        let mut boxes = Vec::new();
        for k in 0..(1 << 16) {
            let size = 10f64.powi(1 - (k % 8));
            let spread = if k % 3 == 0 { 30.0 } else { 3.0 };
            let c: [f64; 3] = std::array::from_fn(|j| centre[j] + r.range(-spread, spread) * if j == 2 { 0.3 } else { 1.0 });
            let lo: [f64; 3] = std::array::from_fn(|j| c[j] - size * r.next());
            let hi: [f64; 3] = std::array::from_fn(|j| lo[j] + size * (0.2 + r.next()));
            let (lo, hi) = (lo.map(|v| v as f32), hi.map(|v| v as f32));
            for _ in 0..4 {
                let p: [f32; 3] = std::array::from_fn(|j| (lo[j] as f64 + (hi[j] - lo[j]) as f64 * r.next()) as f32);
                let p: [f32; 3] = std::array::from_fn(|j| p[j].clamp(lo[j], hi[j]));
                inp.push([lo[0], lo[1], lo[2], 0.0]);
                inp.push([hi[0], hi[1], hi[2], 0.0]);
                inp.push([p[0], p[1], p[2], 0.0]);
                boxes.push(p);
            }
        }
        let out = run(
            &device,
            &queue,
            &head,
            "  if i % 3u != 0u { return; }\n  let lo = q.xyz; let hi = inp[i + 1u].xyz; let p = inp[i + 2u].xyz;\n  let r = part_range(vec2f(lo.x, hi.x), vec2f(lo.y, hi.y), vec2f(lo.z, hi.z), 0xffffffffu);\n  out[i] = vec4f(r, part(p, 0xffffffffu), 0.0);",
            &inp,
        );
        let (mut bad, mut first, mut narrow) = (0, String::new(), 0usize);
        for (k, p) in boxes.iter().enumerate() {
            let o = out[3 * k];
            let (lo, hi, gpu) = (o[0] as f64, o[1] as f64, o[2] as f64);
            let exact = kernel::at(&f, t, p.map(|v| v as f64));
            let holds = |v: f64| lo.partial_cmp(&v) != Some(std::cmp::Ordering::Greater) && hi.partial_cmp(&v) != Some(std::cmp::Ordering::Less);
            narrow += (hi - lo < 1e-3) as usize;
            if !holds(exact) || !holds(gpu) {
                bad += 1;
                if first.is_empty() {
                    first = format!("at {p:?}: range {lo} .. {hi}, double {exact}, GPU {gpu}");
                }
            }
        }
        eprintln!("{name}, {what}: {} boxes, {bad} ranges missing a value, {narrow} narrower than 1 micrometre", boxes.len());
        assert_eq!(bad, 0, "{name}, {what}: {first}");
        assert!(narrow > boxes.len() / 8, "{what}: ranges too wide to prove anything ({narrow} of {} narrow)", boxes.len());
    }
}

/// Real `.ink` model formulas opened through `ink_open` (no external model folder needed).
fn model_formulas(most: usize) -> Vec<(String, Changing, f64, Vec<ink_viewport::shapes::WindowBox>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let opts = ink_viewport::ink_open::Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() };
    let mut out = Vec::new();
    for model in ["assembly.ink", "moving.ink", "grows.ink", "turning.ink", "twisted.ink"] {
        let o = ink_viewport::ink_open::open(&dir.join(model), &opts).unwrap_or_else(|e| panic!("{model}: {e}"));
        let s = &o.shapes;
        let mut all = Vec::new();
        for p in &s.parts {
            if p.windows.is_empty() {
                continue;
            }
            let w = p.windows.len() / 2;
            let t = s.t0 + (s.t1 - s.t0) * (w as f64 + 0.5) / p.windows.len() as f64;
            for (j, f) in std::iter::once(&p.formula).chain(&p.own).enumerate() {
                let boxes: Vec<_> = p.windows[w].iter().enumerate().filter(|(i, _)| p.named[w].get(*i).copied().unwrap_or(0) as usize == j).map(|(_, b)| *b).collect();
                if !boxes.is_empty() {
                    all.push((format!("{model} {} formula {j}", p.name), f.clone(), t, boxes));
                }
            }
        }
        let step = all.len().div_ceil(most).max(1);
        out.extend(all.into_iter().step_by(step));
    }
    out
}

fn holds(lo: f64, hi: f64, v: f64, slack: f64) -> bool {
    (lo <= -BIG || lo <= v + slack) && (hi >= BIG || hi >= v - slack)
}

#[test]
fn an_unknown_end_does_not_relax_the_opposite_bound() {
    assert!(!holds(-BIG, 5.0, f64::INFINITY, 0.0));
    assert!(!holds(5.0, BIG, f64::NEG_INFINITY, 0.0));
    assert!(holds(-BIG, 5.0, f64::NEG_INFINITY, 0.0));
    assert!(holds(5.0, BIG, f64::INFINITY, 0.0));
    assert!(!holds(-BIG, 5.0, f64::NAN, 0.0));
    assert!(!holds(5.0, BIG, f64::NAN, 0.0));
    assert!(holds(-BIG, BIG, f64::NAN, 0.0));
}

#[test]
fn every_models_range_holds_every_value_in_its_box() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let (mut judged, mut narrow) = (0, 0);
    for (what, f, t, boxes) in model_formulas(16) {
        let (head, prg) = compiled(&f, t);
        let mut r = Rng(17 + judged as u64);
        let (mut inp, mut pts) = (Vec::new(), Vec::new());
        for k in 0..(1 << 12) {
            let b = boxes[(r.next() * boxes.len() as f64) as usize % boxes.len()];
            let size = 10f64.powi(-(k % 4)) as f32;
            let c: [f32; 3] = std::array::from_fn(|a| b.0[a] + (b.1[a] - b.0[a]) * r.next() as f32);
            let lo: [f32; 3] = std::array::from_fn(|a| c[a] - size * r.next() as f32);
            let hi: [f32; 3] = std::array::from_fn(|a| lo[a] + size * (0.2 + r.next() as f32));
            let q: [f32; 3] = std::array::from_fn(|a| (lo[a] as f64 + (hi[a] - lo[a]) as f64 * r.next()).clamp(lo[a] as f64, hi[a] as f64) as f32);
            inp.extend([[lo[0], lo[1], lo[2], 0.0], [hi[0], hi[1], hi[2], 0.0], [q[0], q[1], q[2], 0.0]]);
            pts.push(q);
        }
        let out = run_with(
            &device,
            &queue,
            &head,
            "  if i % 3u != 0u { return; }\n  let h = inp[i + 1u].xyz;\n  let r = part_range(vec2f(q.x, h.x), vec2f(q.y, h.y), vec2f(q.z, h.z), 0xffffffffu);\n  out[i] = vec4f(r, part(inp[i + 2u].xyz, 0xffffffffu), 0.0);",
            &inp,
            &prg,
        );
        let mut bad = Vec::new();
        for (k, q) in pts.iter().enumerate() {
            let o = out[3 * k];
            let exact = kernel::at(&f, t, q.map(|v| v as f64));
            narrow += ((o[1] - o[0]) < 1e-3) as usize;
            if !holds(o[0] as f64, o[1] as f64, exact, 0.0) {
                bad.push(format!("box {:?}..{:?} at {q:?}: range {} .. {}, double {exact}, GPU {}", inp[3 * k], inp[3 * k + 1], o[0], o[1], o[2]));
            }
        }
        judged += pts.len();
        assert!(bad.is_empty(), "{name}, {what}: {} of {} ranges miss a value, e.g. {}", bad.len(), pts.len(), bad[0]);
    }
    eprintln!("{name}: {judged} ranges of the models' formulas hold every value ({narrow} narrower than a micrometre)");
    assert!(judged > 0 && narrow * 8 > judged, "ranges too wide to prove anything: {narrow} of {judged} narrow");
}

fn formulas_and_points() -> Vec<(String, Changing, f64, Vec<[f32; 3]>)> {
    let mut r = Rng(23);
    let mut cases = Vec::new();
    for (what, f, c) in [("belt-like", belt_like(), [301.25 + 6.9, -212.5, 0.0]), ("every step", every_step(), [0.3, -0.2, 0.4])] {
        let pts = (0..1 << 13).map(|_| std::array::from_fn(|j| (c[j] + r.range(-10.0, 10.0)) as f32)).collect();
        cases.push((what.to_string(), f, 0.43, pts));
    }
    for (what, f, t, boxes) in model_formulas(16) {
        let pts = (0..1 << 11)
            .map(|_| {
                let b = boxes[(r.next() * boxes.len() as f64) as usize % boxes.len()];
                std::array::from_fn(|a| b.0[a] + (b.1[a] - b.0[a]) * r.next() as f32)
            })
            .collect();
        cases.push((what, f, t, pts));
    }
    cases
}

fn bounded(v: f64, e: f64, exact: f64) -> bool {
    if e >= BIG {
        return true;
    }
    exact.is_finite() && (v - exact).abs() <= e
}

#[test]
fn a_points_own_bound_holds_its_value() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let (mut judged, mut known) = (0, 0);
    for (what, f, t, pts) in formulas_and_points() {
        let (head, prg) = compiled(&f, t);
        let inp: Vec<[f32; 4]> = pts.iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
        let out = run_with(&device, &queue, &head, "  let e = part_err(q.xyz, vec3f(0.0), 0xffffffffu);\n  out[i] = vec4f(e, part(q.xyz, 0xffffffffu), 0.0);", &inp, &prg);
        let (mut bad, mut es) = (Vec::new(), Vec::new());
        for (p, o) in pts.iter().zip(&out) {
            let exact = kernel::at(&f, t, p.map(|v| v as f64));
            let (v, e) = (o[0] as f64, o[1] as f64);
            if e < BIG {
                es.push(e);
            }
            if !bounded(v, e, exact) {
                bad.push(format!("at {p:?}: {v} (part: {}) against {exact}, bound {e:e}", o[2]));
            }
        }
        es.sort_by(|a, b| a.total_cmp(b));
        let median = es.get(es.len() / 2).copied().unwrap_or(f64::NAN);
        eprintln!("{name}, {what}: {} of {} points bounded (median {median:.2e}), {} off by more", es.len(), pts.len(), bad.len());
        assert!(bad.is_empty(), "{name}, {what}: {} points off by more than their bound, e.g. {}", bad.len(), bad[0]);
        judged += pts.len();
        known += es.len();
    }
    assert!(judged > 10000 && known * 10 > judged * 9, "{known} of {judged} points bounded");
}

#[test]
fn a_stretchs_slope_range_bounds_its_change() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut judged = 0;
    for (what, f, t, pts) in formulas_and_points() {
        let (head, prg) = compiled(&f, t);
        let mut r = Rng(29);
        let (mut inp, mut st) = (Vec::new(), Vec::new());
        for (k, a) in pts.iter().enumerate() {
            let len = 10f64.powi(1 - (k % 7) as i32);
            let d = loop {
                let d: [f64; 3] = std::array::from_fn(|_| r.range(-1.0, 1.0));
                let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                if n > 0.1 && n <= 1.0 {
                    break d.map(|v| (v / n) as f32);
                }
            };
            let b: [f32; 3] = std::array::from_fn(|j| (a[j] as f64 + d[j] as f64 * len) as f32);
            let grain: [f32; 3] = std::array::from_fn(|j| (a[j].abs() + d[j].abs() * len as f32) * 1.5e-7 + 1e-7);
            let lo: [f32; 3] = std::array::from_fn(|j| a[j].min(b[j]) - grain[j]);
            let hi: [f32; 3] = std::array::from_fn(|j| a[j].max(b[j]) + grain[j]);
            inp.extend([[lo[0], lo[1], lo[2], 0.0], [hi[0], hi[1], hi[2], 0.0], [d[0], d[1], d[2], 0.0]]);
            st.push((*a, d, len));
        }
        let out = run_with(
            &device,
            &queue,
            &head,
            "  if i % 3u != 0u { return; }\n  let h = inp[i + 1u].xyz;\n  let r = part_drange(vec2f(q.x, h.x), vec2f(q.y, h.y), vec2f(q.z, h.z), inp[i + 2u].xyz, 0xffffffffu);\n  out[i] = r;\n  out[i + 1u] = vec4f(dr_jump, 0.0, 0.0, 0.0);",
            &inp,
            &prg,
        );
        let (mut bad, mut finite) = (Vec::new(), 0);
        for (k, &(a, d, len)) in st.iter().enumerate() {
            let (o, jump) = (out[3 * k], out[3 * k + 1][0] as f64);
            let (rlo, rhi, dlo, dhi) = (o[0] as f64, o[1] as f64, o[2] as f64, o[3] as f64);
            let at = |s: f64| -> f64 { kernel::at(&f, t, std::array::from_fn(|j| a[j] as f64 + d[j] as f64 * s)) };
            let ss: Vec<f64> = (0..=8).map(|i| len * i as f64 / 8.0).collect();
            let vs: Vec<f64> = ss.iter().map(|&s| at(s)).collect();
            let slack = 1e-9 * (1.0 + vs.iter().filter(|v| v.is_finite()).fold(0f64, |m, v| m.max(v.abs())));
            for (&s, &v) in ss.iter().zip(&vs) {
                if !holds(rlo, rhi, v, slack) {
                    bad.push(format!("{what}: from {a:?} way {d:?} {len} long: value {v} at {s} outside its range {rlo} .. {rhi}"));
                }
            }
            if vs.iter().any(|v| !v.is_finite()) {
                if !(dlo <= -BIG || dhi >= BIG || jump >= BIG || rlo <= -BIG || rhi >= BIG) {
                    bad.push(format!("{what}: from {a:?} way {d:?} {len} long: values not finite, slope range {dlo} .. {dhi}, jump {jump}"));
                }
                continue;
            }
            if dlo <= -BIG || dhi >= BIG || jump >= BIG {
                continue;
            }
            finite += 1;
            for i in 0..ss.len() {
                for j in i + 1..ss.len() {
                    let (ds, dv) = (ss[j] - ss[i], vs[j] - vs[i]);
                    if dv < ds * dlo - jump - slack || dv > ds * dhi + jump + slack {
                        bad.push(format!("{what}: from {a:?} way {d:?} {len} long: change {dv} over {ds} outside {dlo} .. {dhi} times it, jump {jump}"));
                    }
                }
            }
        }
        eprintln!("{name}, {what}: {} stretches, {finite} with a finite slope range, {} faults", st.len(), bad.len());
        assert!(bad.is_empty(), "{name}: {} faults, e.g. {}", bad.len(), bad[0]);
        assert!(finite * 4 > st.len(), "{what}: slope ranges too seldom finite to prove anything ({finite} of {})", st.len());
        judged += st.len();
    }
    assert!(judged > 10000, "{judged} stretches judged");
}
