//! Adversarial tests of the interval-bound mechanism on the GPU against `ink-core`:
//! - `formulas_at_random_keep_their_bounds`: random formulas over all ops (including grids)
//!   across f32's exponent range verified for `_err`, `_range`, and `_drange`.
//! - `marches_of_random_formulas_are_never_sure_and_wrong`: random surfaces marched with
//!   `Cross::Quick` and `Cross::Proof` on eye & lamp rays against double-precision truth.
//! - `a_grids_derivative_is_never_sure_and_wrong`: subnormal/flushing grid derivative adversaries.
//! - `a_far_eyes_depth_is_never_sure_and_wrong`: `depth_from` rounding up to 1e7 mm.
//! - `primitives_hold_every_value_on_this_gpu`: every `PRELUDE` primitive on hard singles,
//!   normal and with simulated subnormal flushing.
use super::{harness, kernel};

use harness::*;
use ink_viewport::compiled::{Changing, PRELUDE, Step, arity};
use ink_viewport::grids::Grid;
use ink_viewport::shapes::{Cross, cross_wgsl_for};

#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
    fn pick(&mut self, n: usize) -> usize {
        ((self.next() * n as f64) as usize).min(n - 1)
    }
    fn sign(&mut self) -> f64 {
        if self.next() < 0.5 { -1.0 } else { 1.0 }
    }
}

fn scale(r: &mut Rng) -> f64 {
    let e = match r.pick(7) {
        0 => r.range(-45.0, -37.5),
        1 => r.range(-37.5, -20.0),
        2 => r.range(-20.0, -3.0),
        3 => r.range(-3.0, 3.0),
        4 => r.range(3.0, 17.0),
        5 => r.range(17.0, 19.0),
        _ => 0.0,
    };
    let v = 10f64.powf(e);
    (v as f32) as f64
}

struct Gen {
    r: Rng,
    code: Vec<Step>,
    grids: Vec<Grid>,
    vars: Vec<u32>,
    scales: Vec<f64>,
}

const OPS: [u32; 21] = [5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25];

impl Gen {
    fn new(seed: u64, z: bool, t: bool) -> Gen {
        let mut g = Gen { r: Rng(seed), code: Vec::new(), grids: Vec::new(), vars: Vec::new(), scales: Vec::new() };
        for (op, on) in [(1, true), (2, true), (3, z), (4, t)] {
            if on {
                let i = g.push(op, 0, 0, 0, 0.0);
                g.vars.push(i);
            }
        }
        g
    }
    fn push(&mut self, op: u32, a: u32, b: u32, c: u32, v: f64) -> u32 {
        self.code.push(Step { op, a, b, c, v });
        self.code.len() as u32 - 1
    }
    fn konst(&mut self, v: f64) -> u32 {
        self.push(0, 0, 0, 0, v)
    }
    fn a_scale(&mut self) -> f64 {
        if !self.scales.is_empty() && self.r.next() < 0.4 {
            let k = self.r.pick(self.scales.len());
            return self.scales[k];
        }
        let s = scale(&mut self.r);
        self.scales.push(s);
        s
    }
    fn leaf(&mut self) -> u32 {
        let v = self.vars[self.r.pick(self.vars.len())];
        match self.r.pick(6) {
            0 | 1 => v,
            2 => {
                let s = self.a_scale() * self.r.sign();
                let k = self.konst(s);
                self.push(17, v, k, 0, 0.0)
            }
            3 => {
                let s = self.a_scale() * self.r.sign();
                let k = self.konst(s);
                let m = self.push(17, v, k, 0, 0.0);
                let w = self.r.range(-2.0, 2.0) * self.a_scale();
                let c = self.konst(w);
                self.push(15, m, c, 0, 0.0)
            }
            4 => {
                let s = self.a_scale() * self.r.sign();
                self.konst(s)
            }
            _ => {
                let w = self.r.range(-1.0, 1.0);
                let c = self.konst(w);
                self.push(16, v, c, 0, 0.0)
            }
        }
    }
    fn grid(&mut self) -> usize {
        let r = &mut self.r;
        let n = [2 + r.pick(3) as u32, 2 + r.pick(3) as u32, 2 + r.pick(2) as u32];
        let h = 10f64.powf(r.range(-6.0, 0.5));
        let origin = [r.range(-0.5, 0.5) * h, r.range(-0.5, 0.5) * h, r.range(-0.5, 0.5) * h];
        let count = (n[0] * n[1] * n[2]) as usize;
        let kind = r.pick(6);
        let base = (10f64.powf(r.range(-38.0, -28.0)) as f32).max(f32::MIN_POSITIVE);
        let values: Vec<f32> = (0..count)
            .map(|i| match kind {
                0 => {
                    if i & 1 == 0 {
                        base
                    } else {
                        base.next_up()
                    }
                }
                1 => f32::from_bits(1 + r.pick(1 << 22) as u32) * if i & 1 == 0 { 1.0 } else { -1.0 },
                2 => (r.range(-1.0, 1.0) * 1e17) as f32,
                3 => (r.range(-1.0, 1.0) * 10f64.powf(r.range(-40.0, 17.0))) as f32,
                4 => {
                    let a = (r.range(0.5, 2.0) * 10f64.powf(r.range(-30.0, 10.0))) as f32;
                    if r.next() < 0.5 { a } else { a.next_up() }
                }
                _ => r.range(-2.0, 2.0) as f32,
            })
            .collect();
        self.grids.push(Grid::new(origin, h, n, values));
        self.grids.len() - 1
    }
    fn expr(&mut self, depth: u32, op: Option<u32>) -> u32 {
        if op.is_none() && (depth == 0 || self.r.next() < 0.25) {
            return self.leaf();
        }
        let op = op.unwrap_or_else(|| OPS[self.r.pick(OPS.len())]);
        if op == 25 {
            let g = self.grid();
            let mask = self.r.pick(8) as u32;
            let h = self.grids[g].h();
            let mut q = [0u32; 3];
            for qk in &mut q {
                *qk = if self.r.next() < 0.7 {
                    let v = self.vars[self.r.pick(self.vars.len())];
                    if self.r.next() < 0.5 {
                        let w = h * self.r.range(0.5, 3.0);
                        let k = self.konst(w);
                        self.push(17, v, k, 0, 0.0)
                    } else {
                        v
                    }
                } else {
                    self.expr(depth.saturating_sub(1), None)
                };
            }
            return self.push(25, q[0], q[1], q[2], (8 * g + mask as usize) as f64);
        }
        let n = arity(op);
        let a = self.expr(depth.saturating_sub(1), None);
        let b = if n > 1 {
            if op == 22 && self.r.next() < 0.6 {
                let k = self.r.range(-8.0, 9.0).floor();
                self.konst(k)
            } else {
                self.expr(depth.saturating_sub(1), None)
            }
        } else {
            0
        };
        let c = if n > 2 { self.expr(depth.saturating_sub(1), None) } else { 0 };
        self.push(op, a, b, c, 0.0)
    }
}

fn random_formula(seed: u64, op: u32) -> Changing {
    let mut g = Gen::new(seed, true, seed.is_multiple_of(5));
    let depth = 2 + (seed % 3) as u32;
    g.expr(depth, Some(op));
    folded(g.code, std::sync::Arc::new(g.grids))
}

fn folded(mut code: Vec<Step>, grids: std::sync::Arc<Vec<Grid>>) -> Changing {
    let probe = Changing::with_grids(code.clone(), grids.clone());
    let v = kernel::steps(&code, &grids, 0.0, [0.0; 3]);
    for (i, s) in code.iter_mut().enumerate() {
        if probe.kinds[i] == 0 && s.op != 0 {
            *s = Step { op: 0, a: 0, b: 0, c: 0, v: v[i] };
        }
    }
    Changing::with_grids(code, grids)
}

fn at_err(f: &Changing, t: f64, p: [f64; 3]) -> (f64, f64) {
    let v = kernel::values(f, t, p);
    let u = f64::EPSILON;
    let mut e = vec![0f64; v.len()];
    for (i, s) in f.code.iter().enumerate() {
        let n = arity(s.op);
        let (a, b, c) = (if n > 0 { v[s.a as usize] } else { 0.0 }, if n > 1 { v[s.b as usize] } else { 0.0 }, if n > 2 { v[s.c as usize] } else { 0.0 });
        let (ea, eb, ec) = (if n > 0 { e[s.a as usize] } else { 0.0 }, if n > 1 { e[s.b as usize] } else { 0.0 }, if n > 2 { e[s.c as usize] } else { 0.0 });
        let w = v[i].abs();
        let lin = |d: f64| d.abs() * ea * 2.0 + 4.0 * u * w;
        e[i] = match s.op {
            0..=4 => 0.0,
            5 | 6 => ea,
            7 => {
                if a > 2.0 * ea {
                    lin(0.5 / a.sqrt())
                } else {
                    (a.max(0.0) + ea).sqrt() + 4.0 * u * w
                }
            }
            8 => 2.0 * a.abs() * ea + ea * ea + u * w,
            9 => lin(w),
            10 => {
                if a > 2.0 * ea {
                    lin(1.0 / a)
                } else if a + ea <= 0.0 {
                    0.0
                } else {
                    f64::INFINITY
                }
            }
            11 | 12 => ea + 4.0 * u,
            13 => lin(1.0 + w * w),
            14 => {
                if (a - a.floor()).min(a.floor() + 1.0 - a) > ea {
                    0.0
                } else {
                    ea.floor() + 1.0
                }
            }
            15 | 16 => ea + eb + u * w,
            17 => a.abs() * eb + b.abs() * ea + ea * eb + u * w,
            18 => {
                if b.abs() > 2.0 * eb {
                    (ea + w * eb) / (b.abs() - eb) + 2.0 * u * w
                } else if b == 0.0 && eb == 0.0 {
                    0.0
                } else {
                    f64::INFINITY
                }
            }
            19 | 20 => ea.max(eb),
            21 => {
                let r = (a * a + b * b).sqrt();
                if r > 2.0 * (ea + eb) && !(b < 0.0 && a.abs() <= ea) { 2.0 * (ea + eb) / r + 4.0 * u } else { f64::INFINITY }
            }
            22 => {
                if a > 2.0 * ea {
                    lin(b * w / a) + (w * a.ln()).abs() * eb * 2.0
                } else if ea == 0.0 && eb == 0.0 {
                    4.0 * u * w
                } else {
                    f64::INFINITY
                }
            }
            23 => ea + eb + 8.0 * u * w,
            24 => {
                if a < -ea {
                    eb
                } else if a >= ea {
                    ec
                } else {
                    eb.max(ec) + (b - c).abs()
                }
            }
            _ => {
                let (g, m) = ink_viewport::compiled::grid_of(s.v);
                let gr = &f.grids[g];
                let most = gr.values().iter().fold(0f64, |x, &y| x.max((y as f64).abs()));
                let k = m.count_ones() as i32;
                let lip = 2.0 * most / gr.h().powi(k + 1);
                let jump = if ea.max(eb).max(ec) > 0.0 && k > 0 { f64::INFINITY } else { 0.0 };
                lip * (ea + eb + ec) * 2.0 + 16.0 * u * most / gr.h().powi(k) + jump
            }
        };
        if !v[i].is_finite() || e[i].is_nan() {
            e[i] = f64::INFINITY;
        }
    }
    (*v.last().unwrap(), *e.last().unwrap())
}

fn holds(lo: f64, hi: f64, v: f64, slack: f64) -> bool {
    if v.is_nan() {
        return lo <= -BIG && hi >= BIG;
    }
    if v == f64::INFINITY {
        return hi >= BIG;
    }
    if v == f64::NEG_INFINITY {
        return lo <= -BIG;
    }
    if !slack.is_finite() {
        return true;
    }
    (lo <= -BIG || lo <= v + slack) && (hi >= BIG || hi >= v - slack)
}

#[test]
fn formulas_at_random_keep_their_bounds() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let formulas: usize = std::env::var("WFH_FUZZ_FORMULAS").ok().and_then(|v| v.parse().ok()).unwrap_or(420);
    let mut faults: Vec<String> = Vec::new();
    let (mut known, mut judged) = ([0usize; 3], [0usize; 3]);
    for fi in 0..formulas {
        let op = OPS[fi % OPS.len()];
        let f = random_formula(1000 + fi as u64, op);
        let t = 0.37;
        let (head, prg) = compiled(&f, t);
        let mut r = Rng(77 + fi as u64);
        let mut pts: Vec<([f32; 3], f32)> = Vec::new();
        for k in 0..256 {
            let s = match k % 4 {
                0 => 1.0,
                1 => 10f64.powf(r.range(-40.0, -5.0)),
                2 => 10f64.powf(r.range(-6.0, 0.0)),
                _ => 10f64.powf(r.range(0.0, 6.0)),
            };
            let p = [(r.range(-1.0, 1.0) * s) as f32, (r.range(-1.0, 1.0) * s) as f32, (r.range(-1.0, 1.0) * s) as f32];
            let pe = if k % 3 == 0 { 0.0 } else { (s * 10f64.powf(r.range(-9.0, -3.0))) as f32 };
            pts.push((p, pe));
        }
        let inp: Vec<[f32; 4]> = pts.iter().map(|(p, pe)| [p[0], p[1], p[2], *pe]).collect();
        let out = run_with(&device, &queue, &head, "out[i] = vec4f(part_err(q.xyz, vec3f(q.w), 0xffffffffu), 0.0, 0.0);", &inp, &prg);
        for ((p, pe), o) in pts.iter().zip(&out) {
            let (v, e) = (o[0] as f64, o[1] as f64);
            judged[0] += 1;
            if e.is_nan() || e >= BIG {
                continue;
            }
            known[0] += 1;
            let pe = *pe as f64;
            for c in 0..9 {
                let q: [f64; 3] = std::array::from_fn(|k| {
                    p[k] as f64
                        + if c == 8 {
                            0.0
                        } else if c >> k & 1 == 1 {
                            pe
                        } else {
                            -pe
                        }
                });
                let (d, slack) = at_err(&f, t, q);
                if d.is_nan() || d.is_finite() && !slack.is_finite() {
                    continue;
                }
                let ok = d.is_finite() && (v - d).abs() <= e * (1.0 + 1e-6) + slack + 1e-37;
                if !ok {
                    faults.push(format!("formula {fi} (last step {op}), point {p:?} +- {pe:e}, corner {c}: GPU {v:e} +- {e:e}, double {d:e} (slack {slack:e}): {:?}", f.code));
                    break;
                }
            }
        }
        let mut boxes = Vec::new();
        for (p, _) in &pts {
            let w = (10f64.powf(r.range(-7.0, 0.0)) * (p.iter().fold(1e-3f64, |a, &b| a.max((b as f64).abs())))) as f32;
            boxes.push(([p[0] - w, p[1] - w, p[2] - w], [p[0] + w, p[1] + w, p[2] + w]));
        }
        let inp: Vec<[f32; 4]> = boxes.iter().flat_map(|(lo, hi)| [[lo[0], lo[1], lo[2], 0.0], [hi[0], hi[1], hi[2], 0.0]]).collect();
        let out = run_with(
            &device,
            &queue,
            &head,
            "if i % 2u == 0u { let h = inp[i + 1u].xyz; out[i] = vec4f(part_range(vec2f(q.x, h.x), vec2f(q.y, h.y), vec2f(q.z, h.z), 0xffffffffu), 0.0, 0.0); }",
            &inp,
            &prg,
        );
        for (k, (lo, hi)) in boxes.iter().enumerate() {
            let o = out[2 * k];
            let (a, b) = (o[0] as f64, o[1] as f64);
            judged[1] += 1;
            if a <= -BIG && b >= BIG {
                continue;
            }
            known[1] += 1;
            for c in 0..12 {
                let q: [f64; 3] = std::array::from_fn(|j| if c < 8 { if c >> j & 1 == 1 { hi[j] as f64 } else { lo[j] as f64 } } else { r.range(lo[j] as f64, hi[j] as f64) });
                let (d, slack) = at_err(&f, t, q);
                if !holds(a, b, d, slack) {
                    faults.push(format!("formula {fi} (last step {op}), box {lo:?}..{hi:?}: range [{a:e}, {b:e}], double {d:e} at {q:?}: {:?}", f.code));
                    break;
                }
            }
        }
        let mut ways = Vec::new();
        for (lo, hi) in &boxes {
            let d = [r.range(-1.0, 1.0) as f32, r.range(-1.0, 1.0) as f32, r.range(-1.0, 1.0) as f32];
            ways.push((*lo, *hi, d));
        }
        let inp: Vec<[f32; 4]> = ways.iter().flat_map(|(lo, hi, d)| [[lo[0], lo[1], lo[2], 0.0], [hi[0], hi[1], hi[2], 0.0], [d[0], d[1], d[2], 0.0]]).collect();
        let out = run_with(
            &device,
            &queue,
            &head,
            "if i % 3u == 0u { let h = inp[i + 1u].xyz; let r = part_drange(vec2f(q.x, h.x), vec2f(q.y, h.y), vec2f(q.z, h.z), inp[i + 2u].xyz, 0xffffffffu); out[i] = r; out[i + 1u] = vec4f(dr_jump, 0.0, 0.0, 0.0); }",
            &inp,
            &prg,
        );
        for (k, (lo, hi, d)) in ways.iter().enumerate() {
            let o = out[3 * k];
            let jump = out[3 * k + 1][0] as f64;
            judged[2] += 1;
            let (ql, qh) = (o[2] as f64, o[3] as f64);
            if (ql <= -BIG && qh >= BIG) || jump >= BIG {
                continue;
            }
            known[2] += 1;
            let mid: [f64; 3] = std::array::from_fn(|j| 0.5 * (lo[j] as f64 + hi[j] as f64));
            let half = (0..3).map(|j| 0.5 * (hi[j] - lo[j]) as f64 / (d[j] as f64).abs().max(1e-30)).fold(f64::MAX, f64::min);
            for _ in 0..4 {
                let s0 = r.range(-half, half);
                let s1 = r.range(-half, half);
                let a: [f64; 3] = std::array::from_fn(|j| mid[j] + d[j] as f64 * s0);
                let b: [f64; 3] = std::array::from_fn(|j| mid[j] + d[j] as f64 * s1);
                let (fa, ea) = at_err(&f, t, a);
                let (fb, eb) = at_err(&f, t, b);
                if !(ea + eb).is_finite() || !fa.is_finite() || !fb.is_finite() {
                    continue;
                }
                let ds = s1 - s0;
                let ch = fb - fa;
                let (lo_c, hi_c) = if ds >= 0.0 { (ql * ds, qh * ds) } else { (qh * ds, ql * ds) };
                let slack = ea + eb + jump + 1e-9 * (fa.abs() + fb.abs() + (ql.abs() + qh.abs()) * ds.abs()) + 1e-37;
                let ok = (ql <= -BIG && ds > 0.0 || qh >= BIG && ds < 0.0 || ch >= lo_c - slack) && (qh >= BIG && ds > 0.0 || ql <= -BIG && ds < 0.0 || ch <= hi_c + slack);
                if !ok && ds != 0.0 {
                    faults.push(format!(
                        "formula {fi} (last step {op}), stretch in {lo:?}..{hi:?} along {d:?}: slope [{ql:e}, {qh:e}], jump {jump:e}, change {ch:e} over {ds:e}: {:?}",
                        f.code
                    ));
                    break;
                }
            }
        }
    }
    eprintln!(
        "{name}: {formulas} random formulas; points {} judged ({} known), boxes {} ({}), stretches {} ({}); {} faults",
        judged[0],
        known[0],
        judged[1],
        known[1],
        judged[2],
        known[2],
        faults.len()
    );
    for f in faults.iter().take(40) {
        eprintln!("FAULT {f}");
    }
    assert!(faults.is_empty(), "{name}: {} faults, first: {}", faults.len(), faults[0]);
}

struct Plane {
    f: Changing,
    g: Changing,
    c: f64,
    x0: f64,
    y0: f64,
    dx: f64,
}

fn random_surface(seed: u64, op: u32, pool: &mut Vec<Grid>) -> Option<Plane> {
    let mut g = Gen::new(seed, false, false);
    g.expr(2 + (seed % 3) as u32, Some(op));
    let mut r = Rng(seed * 31 + 5);
    let (x0, y0) = (r.range(-1.0, 1.0), r.range(-1.0, 1.0));
    let dx = 10f64.powf(r.range(-7.0, -1.0));
    let base = pool.len();
    pool.extend(g.grids.iter().cloned());
    let mut code = g.code.clone();
    for s in &mut code {
        if s.op == 25 {
            let (k, m) = ink_viewport::compiled::grid_of(s.v);
            s.v = (8 * (base + k) + m as usize) as f64;
        }
    }
    let pool_arc = std::sync::Arc::new(pool.clone());
    let mut code = folded(code, pool_arc.clone()).code;
    let gf = Changing::with_grids(code.clone(), pool_arc.clone());
    let v = kernel::at(&gf, 0.0, [x0 as f32 as f64, y0 as f32 as f64, 0.0]);
    if !v.is_finite() || v.abs() > 1e30 {
        return None;
    }
    let want = 10f64.powf(r.range(-1.5, 0.0));
    let k = if v == 0.0 { 1.0 } else { want / v.abs() };
    let (k1, k2) = if k.abs() > 1e17 { (1e17, (k / 1e17) as f32 as f64) } else { (k as f32 as f64, 1.0) };
    if k2.abs() > 1e17 || k1 == 0.0 || k2 == 0.0 {
        return None;
    }
    let root = code.len() as u32 - 1;
    let mut push = |op: u32, a: u32, b: u32, v: f64| {
        code.push(Step { op, a, b, c: 0, v });
        code.len() as u32 - 1
    };
    let ka = push(0, 0, 0, k1);
    let m1 = push(17, root, ka, 0.0);
    let kb = push(0, 0, 0, k2);
    let m2 = push(17, m1, kb, 0.0);
    let c = (r.range(1.0, 2.0) as f32) as f64;
    let cc = push(0, 0, 0, c);
    let surf = push(15, cc, m2, 0.0);
    let z = push(3, 0, 0, 0.0);
    push(16, z, surf, 0.0);
    let mut gcode = code.clone();
    gcode.truncate(surf as usize + 1);
    Some(Plane { f: folded(code, pool_arc.clone()), g: folded(gcode, pool_arc), c, x0, y0, dx })
}

#[test]
fn marches_of_random_formulas_are_never_sure_and_wrong() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let total: usize = std::env::var("WFH_FUZZ_SURFACES").ok().and_then(|v| v.parse().ok()).unwrap_or(336);
    let per_batch = 12usize;
    let mut faults = Vec::new();
    let (mut right, mut doubt, mut wrong, mut made) = (0, 0, 0, 0);
    let mut seed = 50_000u64;
    let mut done = 0usize;
    while done < total {
        let mut pool: Vec<Grid> = Vec::new();
        let mut planes = Vec::new();
        while planes.len() < per_batch && done < total {
            let op = OPS[done % OPS.len()];
            seed += 1;
            if let Some(p) = random_surface(seed, op, &mut pool) {
                planes.push((op, seed, p));
                done += 1;
            }
        }
        let pool = std::sync::Arc::new(pool);
        let formulas: Vec<Changing> = planes.iter().map(|(_, _, p)| Changing::with_grids(p.f.code.clone(), pool.clone())).collect();
        let heights: Vec<Changing> = planes.iter().map(|(_, _, p)| Changing::with_grids(p.g.code.clone(), pool.clone())).collect();
        let mut rays = Vec::new();
        let mut r = Rng(seed);
        for (k, (_, _, p)) in planes.iter().enumerate() {
            for j in 0..48 {
                let x = (p.x0 + p.dx * r.range(-1.0, 1.0)) as f32;
                let y = (p.y0 + p.dx * r.range(-1.0, 1.0)) as f32;
                let h = kernel::at(&heights[k], 0.0, [x as f64, y as f64, 0.0]);
                let base = if h.is_finite() && h.abs() < 100.0 { h } else { p.c };
                let z = (base + r.range(-0.2, 1.8)) as f32;
                let span = r.range(0.5, 3.0) as f32;
                rays.push(Ray { p: [x, y, z], md: [0.0, 0.0, -1.0], span, lamp: j % 2 == 1, rec: k as u32, outside: true });
            }
        }
        made += planes.len();
        let judgeable = |ray: &Ray| {
            let (h, e) = at_err(&heights[ray.rec as usize], 0.0, [ray.p[0] as f64, ray.p[1] as f64, 0.0]);
            h.is_finite() && e < 1e-3
        };
        let truth = |ray: &Ray| -> Option<f64> {
            let h = kernel::at(&heights[ray.rec as usize], 0.0, [ray.p[0] as f64, ray.p[1] as f64, 0.0]);
            let s = ray.p[2] as f64 - h;
            if s <= 0.0 {
                return Some(0.0);
            }
            (s <= ray.span as f64).then_some(s)
        };
        let rays: Vec<Ray> = rays.into_iter().filter(judgeable).collect();
        for m in [Cross::Quick, Cross::Proof] {
            let answers = march_many(&device, &queue, &formulas, &pool, 1.0, 0.0, m, &rays);
            let (a, b, c, bad) = judge(&rays, &answers, &truth, 0.01);
            right += a;
            doubt += b;
            wrong += c;
            for x in bad.into_iter().take(3) {
                let rec = x.split("rec: ").nth(1).and_then(|v| v.split('}').next()).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                let (op, sd, _) = &planes[rec];
                faults.push(format!("{m:?}, seed {sd} (g's last step {op}): {x}"));
            }
        }
    }
    eprintln!("{name}: {made} random surfaces, both marches: {right} right and sure, {doubt} unsure or left, {wrong} sure and wrong");
    for f in faults.iter().take(40) {
        eprintln!("FAULT {f}");
    }
    assert_eq!(wrong, 0, "{name}: {wrong} sure and wrong, first: {}", faults.first().cloned().unwrap_or_default());
}

#[test]
fn a_grids_derivative_is_never_sure_and_wrong() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut faults = Vec::new();
    let a = 1e-32f32;
    let s5 = 5e-39f32;
    for (what, values, mask, k2) in [
        ("1e-32 and the next single, x derivative", (0..8).map(|i| if i & 1 == 0 { a } else { a.next_up() }).collect::<Vec<f32>>(), 1u32, 1e15),
        ("subnormal 0 and 5e-39, x derivative", (0..8).map(|i| if i & 1 == 0 { 0.0 } else { s5 }).collect(), 1, 1e14),
        ("subnormal 5e-39 at one corner, xy derivative", (0..8).map(|i| if i == 7 { s5 } else { 0.0 }).collect(), 3, 1e8),
        ("subnormal 5e-39 at one corner, xyz derivative", (0..8).map(|i| if i == 7 { s5 } else { 0.0 }).collect(), 7, 1e2),
    ] {
        let g = Grid::new([0.0; 3], 1e-6, [2; 3], values);
        let st = |op, a, b, c, v| Step { op, a, b, c, v };
        let code = vec![
            st(1, 0, 0, 0, 0.0),
            st(2, 0, 0, 0, 0.0),
            st(3, 0, 0, 0, 0.0),
            st(25, 0, 1, 2, mask as f64),
            st(0, 0, 0, 0, 1e18),
            st(17, 3, 4, 0, 0.0),
            st(0, 0, 0, 0, k2),
            st(17, 5, 6, 0, 0.0),
            st(16, 2, 7, 0, 0.0),
            st(0, 0, 0, 0, 0.25),
            st(16, 8, 9, 0, 0.0),
        ];
        let pool = std::sync::Arc::new(vec![g]);
        let f = Changing::with_grids(code, pool.clone());
        let comp = Changing::with_grids(f.code[..4].to_vec(), pool.clone());
        let (chead, cprg) = compiled(&comp, 0.0);
        let out = run_with(
            &device,
            &queue,
            &chead,
            "out[i] = vec4f(part_err(q.xyz, vec3f(0.0), 0xffffffffu), part_range(vec2f(q.x - q.w, q.x + q.w), vec2f(q.y - q.w, q.y + q.w), vec2f(q.z - q.w, q.z + q.w), 0xffffffffu));",
            &[[5e-7, 5e-7, 5e-7, 0.0], [5e-7, 5e-7, 3.0, 0.0]],
            &cprg,
        );
        let want = kernel::at(&comp, 0.0, [5e-7f32 as f64, 5e-7f32 as f64, 5e-7f32 as f64]);
        let o = out[0];
        eprintln!("{name}, {what}: component GPU {} +- {}, range [{}, {}]; double {want:e}", o[0], o[1], o[2], o[3]);
        if o[1] < 1e18 && ((o[0] as f64 - want).abs() > o[1] as f64 * 1.000001) {
            faults.push(format!("{what}: point {} +- {} against {want:e}", o[0], o[1]));
        }
        if !((o[2] as f64) <= want && want <= o[3] as f64) {
            faults.push(format!("{what}: range [{}, {}] leaves out {want:e}", o[2], o[3]));
        }
        let zc_at = |x: f32, y: f32| 0.5 - kernel::at(&f, 0.0, [x as f64, y as f64, 0.5]);
        let zc = zc_at(5e-7, 5e-7);
        let mut rays = vec![
            Ray { p: [5e-7, 5e-7, 2.0], md: [0.0, 0.0, -1.0], span: 2.0, lamp: false, rec: 0, outside: true },
            Ray { p: [5e-7, 5e-7, 0.5], md: [0.0, 1.0, 0.0], span: 1.0, lamp: true, rec: 0, outside: true },
        ];
        let mut r = Rng(3);
        for k in 0..400 {
            let x = (r.range(0.0, 1e-6)) as f32;
            let y = (r.range(0.0, 1e-6)) as f32;
            rays.push(Ray { p: [x, y, (zc + r.range(-0.3, 2.0)) as f32], md: [0.0, 0.0, -1.0], span: 2.0, lamp: k % 2 == 1, rec: 0, outside: k % 4 != 2 });
        }
        let truth = |ray: &Ray| -> Option<f64> {
            let zc = zc_at(ray.p[0], ray.p[1]);
            if ray.md[2] == 0.0 {
                return (ray.p[2] as f64 <= zc).then_some(0.0);
            }
            let s = ray.p[2] as f64 - zc;
            if s <= 0.0 {
                return Some(0.0);
            }
            (s <= ray.span as f64).then_some(s)
        };
        for m in [Cross::Quick, Cross::Proof] {
            let answers = march_many(&device, &queue, std::slice::from_ref(&f), &pool, 1.0, 0.0, m, &rays);
            let (right, doubt, wrong, bad) = judge(&rays, &answers, &truth, 0.01);
            eprintln!("  {what}, {m:?}: {right} right and sure, {doubt} unsure or left, {wrong} sure and wrong");
            if wrong > 0 {
                faults.push(format!("{what}, {m:?}: {wrong} sure and wrong, e.g. {}", bad[0]));
            }
        }
    }
    assert!(faults.is_empty(), "{name}:\n{}", faults.join("\n"));
}

#[test]
fn a_far_eyes_depth_is_never_sure_and_wrong() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let st = |op, a, b, v| Step { op, a, b, c: 0, v };
    let plane = Changing::new(vec![st(3, 0, 0, 0.0), st(0, 0, 0, 0.03125), st(15, 0, 1, 0.0)]);
    let ray = Ray { p: [0.0, 0.0, 1.0], md: [0.0, 0.0, -1.0], span: 2.0, lamp: false, rec: 0, outside: true };
    for m in [Cross::Quick, Cross::Proof] {
        let a = march_many(&device, &queue, std::slice::from_ref(&plane), &std::sync::Arc::new(vec![]), 1.0, 0.0, m, &[ray])[0];
        eprintln!("{name}, {m:?}: local answer {a:?} (fraction 0.515625 is 1.03125)");
    }
    let mut r = Rng(11);
    let mut cases: Vec<[f32; 3]> = vec![[999999.0, 0.0, 1.03125]];
    for _ in 0..20000 {
        let tin = 10f64.powf(r.range(0.0, 7.0)) as f32;
        let a = (r.range(0.0, 1.0) * 10f64.powf(r.range(-3.0, 2.0))) as f32;
        let at = (r.range(0.0, 1.0) * 10f64.powf(r.range(-3.0, 2.0))) as f32;
        cases.push([tin, a, at]);
    }
    let inp: Vec<[f32; 4]> = cases.iter().map(|c| [c[0], c[1], c[2], 0.0]).collect();
    let head = format!("{}\n{}", ink_viewport::shapes::none().replace("fn fence_word() -> u32 { return 0u; }\n", ""), cross_wgsl_for(Cross::Proof));
    let head = format!("fn changing_pay(n: u32) -> bool {{ return true; }}\n{head}");
    let out = run_with(&device, &queue, &head, "out[i] = vec4f(depth_from(q.x, q.y, q.z), 0.0, 0.0);", &inp, &[0]);
    let (mut sure, mut unsure, mut wrong, mut first) = (0, 0, 0, String::new());
    for (c, o) in cases.iter().zip(&out) {
        let truth = c[0] as f64 + c[1] as f64 + c[2] as f64;
        if o[1].is_nan() || o[1] > 0.0015 {
            unsure += 1;
            continue;
        }
        sure += 1;
        if (o[0] as f64 - truth).abs() > 0.0015 {
            wrong += 1;
            if first.is_empty() {
                first = format!("tin {} + a {} + at {}: depth {} sure, truth {truth}", c[0], c[1], c[2], o[0]);
            }
        }
    }
    eprintln!("{name}: far-eye depth {:?} (truth 1000000.03125); {} depths: {sure} sure, {unsure} unsure, {wrong} sure and >0.0015 mm off", out[0], cases.len());
    assert_eq!(wrong, 0, "{name}: {first}");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Prim {
    Add,
    Sub,
    Mul,
    Div,
    Sq,
    Sqrt,
    Exp,
    Exp2,
    Log,
    Log2,
    Neg,
    Abs,
    Min,
    Max,
    Hull,
    Floor,
    Select,
    Single,
    Midrad,
    Box,
}

fn prim64(p: Prim, a: f64, b: f64, c: f64) -> f64 {
    use ink_core::graph::{BinOp as B, UnOp as U, bin_f64, un_f64};
    match p {
        Prim::Add => bin_f64(B::Add, a, b),
        Prim::Sub => bin_f64(B::Sub, a, b),
        Prim::Mul => bin_f64(B::Mul, a, b),
        Prim::Div => bin_f64(B::Div, a, b),
        Prim::Sq => un_f64(U::Square, a),
        Prim::Sqrt => un_f64(U::Sqrt, a),
        Prim::Exp => un_f64(U::Exp, a),
        Prim::Exp2 => a.exp2(),
        Prim::Log => un_f64(U::Ln, a),
        Prim::Log2 => a.log2(),
        Prim::Neg => un_f64(U::Neg, a),
        Prim::Abs => un_f64(U::Abs, a),
        Prim::Min => bin_f64(B::Min, a, b),
        Prim::Max => bin_f64(B::Max, a, b),
        Prim::Hull => a,
        Prim::Floor => un_f64(U::Floor, a),
        Prim::Select => kernel::steps(
            &[Step { op: 4, a: 0, b: 0, c: 0, v: 0.0 }, Step { op: 0, a: 0, b: 0, c: 0, v: b }, Step { op: 0, a: 0, b: 0, c: 0, v: c }, Step { op: 24, a: 0, b: 1, c: 2, v: 0.0 }],
            &[],
            a,
            [0.0; 3],
        )[3],
        Prim::Single | Prim::Midrad | Prim::Box => a,
    }
}

fn hard_singles(r: &mut Rng) -> Vec<f32> {
    let mut v: Vec<f32> = vec![
        0.0,
        f32::from_bits(1),
        f32::from_bits(0x007f_ffff),
        f32::MIN_POSITIVE,
        f32::MIN_POSITIVE.next_up(),
        2.0f32.powi(-125),
        1e-37,
        1e-36,
        1e-30,
        7.888609e-31,
        7.888609e-31f32.next_down(),
        1e-20,
        1.0000001e-20,
        1e-19,
        3e-19,
        1e-10,
        1e-5,
        0.41421356,
        0.5,
        1.0,
        1.0f32.next_up(),
        1.5,
        2.0,
        std::f32::consts::PI,
        41.0,
        59.0,
        87.0,
        125.0,
        1e5,
        1e10,
        1e17,
        1e18f32.next_down(),
        1e18,
        1e18f32.next_up(),
        1e19,
        3e38,
        f32::MAX,
    ];
    for k in 0..40 {
        let a = f32::from_bits(r.pick(0x7f80_0000) as u32);
        v.push(a);
        if k % 2 == 0 {
            v.push(a.next_up());
        }
    }
    let mut out = Vec::new();
    for x in v {
        out.push(x);
        out.push(-x);
    }
    out
}

fn run_prims(device: &wgpu::Device, queue: &wgpu::Queue, p: Prim, rows: &[([f32; 4], [f32; 2])], flush: bool) -> Vec<[f32; 4]> {
    let call = match p {
        Prim::Add => "iv_add(a, b)",
        Prim::Sub => "iv_sub(a, b)",
        Prim::Mul => "iv_mul(a, b)",
        Prim::Div => "iv_div(a, b)",
        Prim::Sq => "iv_sq(a)",
        Prim::Sqrt => "iv_sqrt(a)",
        Prim::Exp => "iv_exp(a)",
        Prim::Exp2 => "iv_exp2(a)",
        Prim::Log => "iv_log(a)",
        Prim::Log2 => "iv_log2(a)",
        Prim::Neg => "iv_neg(a)",
        Prim::Abs => "iv_abs(a)",
        Prim::Min => "iv_min(a, b)",
        Prim::Max => "iv_max(a, b)",
        Prim::Hull => "iv_hull(a, b)",
        Prim::Floor => "iv_floor(a)",
        Prim::Select => "iv_select(a, b, c)",
        Prim::Single => "iv_single(q.x, 0.5)",
        Prim::Midrad => "iv_midrad(a)",
        Prim::Box => "iv_box(vec3f(q.x), vec3f(abs(q.z)))[0]",
    };
    let mut head = PRELUDE.to_string();
    if flush {
        head = head.replace(
            "fn fz(x: f32) -> f32 {\n  return bitcast<f32>(bitcast<u32>(x) ^ fz0);\n}",
            "fn fz(x: f32) -> f32 {\n  let b = bitcast<u32>(x) ^ fz0;\n  return select(bitcast<f32>(b), 0.0, (b & 0x7f800000u) == 0u);\n}",
        );
        head = head.replace(
            "fn fz2(x: vec2f) -> vec2f {\n  return bitcast<vec2f>(bitcast<vec2u>(x) ^ vec2u(fz0));\n}",
            "fn fz2(x: vec2f) -> vec2f {\n  let b = bitcast<vec2u>(x) ^ vec2u(fz0);\n  return select(bitcast<vec2f>(b), vec2f(0.0), (b & vec2u(0x7f800000u)) == vec2u(0u));\n}",
        );
        head = head.replace(
            "fn fz3(x: vec3f) -> vec3f {\n  return bitcast<vec3f>(bitcast<vec3u>(x) ^ vec3u(fz0));\n}",
            "fn fz3(x: vec3f) -> vec3f {\n  let b = bitcast<vec3u>(x) ^ vec3u(fz0);\n  return select(bitcast<vec3f>(b), vec3f(0.0), (b & vec3u(0x7f800000u)) == vec3u(0u));\n}",
        );
        assert!(head.contains("0x7f800000u) == 0u);"), "the flushing fence was not put in");
    }
    let inp: Vec<[f32; 4]> = rows.iter().flat_map(|(ab, c)| [*ab, [c[0], c[1], 0.0, 0.0]]).collect();
    let body = format!(
        "iv_begin();\n  if i % 2u == 1u {{ return; }}\n  let a = iv_coord(q.x, q.y);\n  let b = iv_coord(q.z, q.w);\n  let c = iv_coord(inp[i + 1u].x, inp[i + 1u].y);\n  let r = {call};\n  out[i] = vec4f(r, 0.0, 0.0);"
    );
    let out = run_with(device, queue, &head, &body, &inp, &[0]);
    out.into_iter().step_by(2).collect()
}

#[test]
fn primitives_hold_every_value_on_this_gpu() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut r = Rng(2027);
    let singles = hard_singles(&mut r);
    let mut ivs: Vec<[f32; 2]> = singles.iter().map(|&x| [x, x]).collect();
    for _ in 0..400 {
        let a = singles[r.pick(singles.len())];
        let b = singles[r.pick(singles.len())];
        ivs.push([a.min(b), a.max(b)]);
    }
    for &x in singles.iter().filter(|x| x.abs() < 1e-30 && **x != 0.0).take(12) {
        ivs.push([x, x]);
        ivs.push([x.next_up(), x.next_up()]);
    }
    ivs.push([f32::MIN, f32::MAX]);
    ivs.push([-1.0, f32::MAX]);
    ivs.push([f32::MIN, 1.0]);
    let prims = [
        Prim::Add,
        Prim::Sub,
        Prim::Mul,
        Prim::Div,
        Prim::Sq,
        Prim::Sqrt,
        Prim::Exp,
        Prim::Exp2,
        Prim::Log,
        Prim::Log2,
        Prim::Neg,
        Prim::Abs,
        Prim::Min,
        Prim::Max,
        Prim::Hull,
        Prim::Floor,
        Prim::Select,
        Prim::Single,
        Prim::Midrad,
        Prim::Box,
    ];
    let unary = |p: Prim| matches!(p, Prim::Sq | Prim::Sqrt | Prim::Exp | Prim::Exp2 | Prim::Log | Prim::Log2 | Prim::Neg | Prim::Abs | Prim::Floor | Prim::Single | Prim::Midrad);
    let mut faults: Vec<String> = Vec::new();
    let mut judged = 0usize;
    for flush in [false, true] {
        for &p in &prims {
            let mut rows: Vec<([f32; 4], [f32; 2])> = Vec::new();
            if unary(p) || p == Prim::Box {
                for a in &ivs {
                    let pe = ivs[r.pick(ivs.len())][1];
                    rows.push(([a[0], a[1], pe, pe], [0.0, 0.0]));
                }
            } else {
                for a in &ivs {
                    for _ in 0..24 {
                        let b = ivs[r.pick(ivs.len())];
                        let c = ivs[r.pick(ivs.len())];
                        rows.push(([a[0], a[1], b[0], b[1]], c));
                    }
                }
                if matches!(p, Prim::Add | Prim::Sub | Prim::Mul | Prim::Div) {
                    for &a in &singles {
                        for &b in &singles {
                            rows.push(([a, a, b, b], [0.0, 0.0]));
                        }
                    }
                }
            }
            let out = run_prims(&device, &queue, p, &rows, flush);
            for ((ab, c), o) in rows.iter().zip(&out) {
                judged += 1;
                let (lo, hi) = (o[0] as f64, o[1] as f64);
                let bad_end = |x: f32| x.is_nan() || x.is_infinite() || (x != 0.0 && x.abs() < f32::MIN_POSITIVE) || (x.abs() > 1e18 && x.abs() != 1e19);
                if p == Prim::Midrad {
                    let (m, e) = (lo, hi);
                    let (a0, a1) = (ab[0] as f64, ab[1] as f64);
                    let known = a0 >= -1e18 && a1 <= 1e18;
                    if known && e < 1e18 && !(m - e <= a0 && a1 <= m + e) {
                        faults.push(format!("{p:?} flush={flush}: [{a0:e}, {a1:e}] gave {m:e} +- {e:e}"));
                    }
                    continue;
                }
                if bad_end(o[0]) || bad_end(o[1]) || o[0] > o[1] {
                    faults.push(format!("{p:?} flush={flush}: {ab:?} {c:?} gave a bad interval [{:e}, {:e}]", o[0], o[1]));
                    continue;
                }
                let pts = |l: f32, h: f32| -> Vec<f64> {
                    let (l, h) = (l as f64, h as f64);
                    let mut v = vec![l, h];
                    if l.is_finite() && h.is_finite() && h > l {
                        v.push(0.5 * (l + h));
                        v.push(l + 0.25 * (h - l));
                        if l < 0.0 && h > 0.0 {
                            v.push(0.0);
                        }
                    }
                    v
                };
                let (pa, pb, pc) = (pts(ab[0], ab[1]), pts(ab[2], ab[3]), pts(c[0], c[1]));
                let inside = |v: f64| v.abs() <= 1e18;
                let mut check = |a: f64, b: f64, cc: f64| {
                    let want = match p {
                        Prim::Single | Prim::Box => a,
                        _ => prim64(p, a, b, cc),
                    };
                    let ok = want.is_nan() || (lo <= -1e18 || lo <= want) && (hi >= 1e18 || want <= hi);
                    if !ok && faults.len() < 200 {
                        faults.push(format!(
                            "{p:?} flush={flush}: a {:?} b {:?} c {c:?}: at a={a:e} b={b:e} c={cc:e} the value {want:e} is outside [{lo:e}, {hi:e}]",
                            &ab[..2],
                            &ab[2..]
                        ));
                    }
                };
                if p == Prim::Single {
                    let x = ab[0];
                    if x.is_finite() && (x as f64).abs() <= 1e18 {
                        let (dn, up) = (x.next_down() as f64, x.next_up() as f64);
                        for v in [x as f64, 0.5 * (x as f64 + dn), 0.5 * (x as f64 + up)] {
                            check(v, 0.0, 0.0);
                        }
                    }
                    continue;
                }
                if p == Prim::Box {
                    let (x, pe) = (ab[0] as f64, (ab[2] as f64).abs());
                    if x.is_finite() && pe.is_finite() && (x.abs() + pe) <= 1e18 {
                        for s in [-1.0, 0.0, 1.0] {
                            check(x + s * pe, 0.0, 0.0);
                        }
                    }
                    continue;
                }
                for &a in pa.iter().filter(|v| inside(**v)) {
                    if unary(p) {
                        check(a, 0.0, 0.0);
                        continue;
                    }
                    for &b in pb.iter().filter(|v| inside(**v)) {
                        if p == Prim::Select {
                            for &cc in pc.iter().filter(|v| inside(**v)) {
                                check(a, b, cc);
                            }
                        } else {
                            check(a, b, 0.0);
                        }
                    }
                }
            }
        }
    }
    eprintln!("{name}: {judged} primitive results judged (as the GPU does it, and flushed), {} faults", faults.len());
    for f in faults.iter().take(30) {
        eprintln!("FAULT {f}");
    }
    assert!(faults.is_empty(), "{name}: {}", faults[0]);
}
