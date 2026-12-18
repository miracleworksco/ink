//! Kernel-semantics, wide-grid, large-constant, and independent literal-constant fuzz regressions:
//! - `kernel_moment_atan`: `z - atan2(-t, -1)` at `t = 0` (`+pi`, not `-pi`).
//! - `kernel_log_zero`: `select(ln(x), z - 1, z - 2)` at `x = 0` and `t = 0` (`ln(0) = -inf`).
//! - `constant_pow`, `kernel_moment_pow`: `select(-pow(2, 1024), ...)` overflow to `-inf`.
//! - `wide_grid`: 16,777,218-point grid past exact f32 indexing is marked unprovable and never sure-and-wrong.
//! - `large_constant_shader`: `z - atan2(y, -1.8258329e26)` compiles and encloses truth.
//! - `independent_fuzz_with_literal_constants`: 112 independent tapes with literal constants across
//!   point bounds, stretch slopes, and both marches.
use super::harness;

use harness::*;
use ink_viewport::compiled::{Changing, Step};
use ink_viewport::grids::Grid;
use ink_viewport::shapes::Cross;

fn truth(code: &[Step], grids: &[ink_core::grid::GridData], t: f64, p: [f64; 3]) -> f64 {
    use ink_core::graph::{BinOp as B, UnOp as U, bin_f64, un_f64};
    let unary = [U::Neg, U::Abs, U::Sqrt, U::Square, U::Exp, U::Ln, U::Sin, U::Cos, U::Tan, U::Floor];
    let binary = [B::Add, B::Sub, B::Mul, B::Div, B::Min, B::Max, B::Atan2, B::Pow, B::Emax];
    let mut v: Vec<f64> = Vec::with_capacity(code.len());
    for s in code {
        let r = |i: u32| v[i as usize];
        let x = match s.op {
            0 => s.v,
            1..=3 => p[s.op as usize - 1],
            4 => t,
            5..=14 => un_f64(unary[s.op as usize - 5], r(s.a)),
            15..=23 => bin_f64(binary[s.op as usize - 15], r(s.a), r(s.b)),
            24 => {
                if r(s.a) < 0.0 {
                    r(s.b)
                } else {
                    r(s.c)
                }
            }
            25 => {
                let w = s.v as u64;
                grids[(w / 8) as usize].component([r(s.a), r(s.b), r(s.c)], (w % 8) as u8)
            }
            op => panic!("no step {op}"),
        };
        v.push(x);
    }
    *v.last().unwrap()
}

fn first_crossing(f: &dyn Fn([f64; 3]) -> f64, ray: &Ray) -> Option<f64> {
    let at = |s: f64| f(std::array::from_fn(|k| ray.p[k] as f64 + ray.md[k] as f64 * s));
    if at(0.0) <= 0.0 {
        return Some(0.0);
    }
    let n = (ray.span as f64 / 1e-4).ceil() as usize;
    for i in 1..=n {
        let s = (i as f64 * 1e-4).min(ray.span as f64);
        if at(s) <= 0.0 {
            let (mut lo, mut hi) = (s - 1e-4, s);
            for _ in 0..60 {
                let m = 0.5 * (lo + hi);
                if at(m) <= 0.0 { hi = m } else { lo = m }
            }
            return Some(hi);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn wrong_answers(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    name: &str,
    f: &Changing,
    code: &[Step],
    kg: &[ink_core::grid::GridData],
    pool: &std::sync::Arc<Vec<Grid>>,
    lip: f32,
    t: f64,
    rays: &[Ray],
) -> (Vec<String>, Vec<Answer>) {
    let truth_of = |r: &Ray| first_crossing(&|p| truth(code, kg, t, p), r);
    let mut bad = Vec::new();
    let mut all = Vec::new();
    for m in [Cross::Quick, Cross::Proof] {
        let answers = march_many(device, queue, std::slice::from_ref(f), pool, lip, t, m, rays);
        eprintln!("{name}, {m:?}: {answers:?}; kernel {:?}", rays.iter().map(truth_of).collect::<Vec<_>>());
        let (_, _, _, b) = judge(rays, &answers, &truth_of, 0.01);
        bad.extend(b.into_iter().map(|x| format!("{m:?}: {x}")));
        all.extend(answers);
    }
    (bad, all)
}

fn kernel_moment(f: &Changing, code: &[Step], t: f64) -> Vec<f32> {
    f.frontier
        .iter()
        .map(|&i| {
            let x = truth(&code[..=i as usize], &[], t, [0.0; 3]);
            if x.is_nan() {
                f32::MAX
            } else if x.abs() > 1e18f32 as f64 {
                f32::MAX.copysign(x as f32)
            } else {
                x as f32
            }
        })
        .collect()
}

fn st(op: u32, a: u32, b: u32, c: u32, v: f64) -> Step {
    Step { op, a, b, c, v }
}

fn down(p: [f32; 3], span: f32) -> Ray {
    Ray { p, md: [0.0, 0.0, -1.0], span, lamp: false, rec: 0, outside: true }
}

fn lamp(p: [f32; 3]) -> Ray {
    Ray { p, md: [0.0, 1.0, 0.0], span: 1.0, lamp: true, rec: 0, outside: true }
}

#[test]
fn kernel_moment_atan() {
    let code = vec![st(4, 0, 0, 0, 0.0), st(5, 0, 0, 0, 0.0), st(0, 0, 0, 0, -1.0), st(21, 1, 2, 0, 0.0), st(3, 0, 0, 0, 0.0), st(16, 4, 3, 0, 0.0)];
    let f = Changing::new(code.clone());
    assert_eq!(f.moment(0.0), kernel_moment(&f, &code, 0.0), "the moment's numbers are the kernel's (atan2(-0, -1) = +pi)");
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let (bad, _) = wrong_answers(&device, &queue, &name, &f, &code, &[], &Default::default(), 1.0, 0.0, &[down([0.0, 0.0, 4.0], 8.0), lamp([0.0, 0.0, 0.0])]);
    assert!(bad.is_empty(), "sure and wrong: {bad:?}");
}

#[test]
fn kernel_log_zero() {
    let _one = one_at_a_time();
    let gpu_dev = gpu();
    for input in [1u32, 4] {
        let code = vec![
            st(input, 0, 0, 0, 0.0),
            st(3, 0, 0, 0, 0.0),
            st(0, 0, 0, 0, 1.0),
            st(0, 0, 0, 0, 2.0),
            st(16, 1, 2, 0, 0.0),
            st(16, 1, 3, 0, 0.0),
            st(10, 0, 0, 0, 0.0),
            st(24, 6, 4, 5, 0.0),
        ];
        let f = Changing::new(code.clone());
        assert_eq!(f.moment(0.0), kernel_moment(&f, &code, 0.0), "input {input}: the moment's numbers are the kernel's (ln 0 = -infinity)");
        let Some((device, queue, name)) = &gpu_dev else {
            continue;
        };
        let (bad, answers) = wrong_answers(device, queue, name, &f, &code, &[], &Default::default(), f32::INFINITY, 0.0, &[down([0.0, 0.0, 3.0], 3.0), lamp([0.0, 0.0, 1.5])]);
        assert!(bad.is_empty(), "input {input}: sure and wrong: {bad:?}");
        let proof_eye = answers[2];
        assert!(!proof_eye.unsure && !proof_eye.defer && (proof_eye.s * 3.0 - 2.0).abs() < 0.01, "input {input}: proving march eye answer {proof_eye:?}");
    }
    if gpu_dev.is_none() {
        eprintln!("SKIPPED GPU half: no GPU here");
    }
}

#[test]
fn constant_pow() {
    let code = vec![
        st(0, 0, 0, 0, 2.0),
        st(0, 0, 0, 0, 1024.0),
        st(22, 0, 1, 0, 0.0),
        st(5, 2, 0, 0, 0.0),
        st(3, 0, 0, 0, 0.0),
        st(0, 0, 0, 0, 1.0),
        st(16, 4, 5, 0, 0.0),
        st(16, 4, 0, 0, 0.0),
        st(24, 3, 6, 7, 0.0),
    ];
    let f = Changing::new(code.clone());
    assert_eq!(f.code[3].v, f64::NEG_INFINITY, "the folded constant is the kernel's -pow(2, 1024) = -infinity");
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let (bad, _) = wrong_answers(&device, &queue, &name, &f, &code, &[], &Default::default(), 1.0, 0.0, &[down([0.0, 0.0, 3.0], 3.0)]);
    assert!(bad.is_empty(), "sure and wrong: {bad:?}");
}

#[test]
fn kernel_moment_pow() {
    let code = vec![
        st(4, 0, 0, 0, 0.0),
        st(0, 0, 0, 0, 1024.0),
        st(15, 0, 1, 0, 0.0),
        st(0, 0, 0, 0, 2.0),
        st(22, 3, 2, 0, 0.0),
        st(5, 4, 0, 0, 0.0),
        st(3, 0, 0, 0, 0.0),
        st(0, 0, 0, 0, 1.0),
        st(16, 6, 7, 0, 0.0),
        st(16, 6, 3, 0, 0.0),
        st(24, 5, 8, 9, 0.0),
    ];
    let f = Changing::new(code.clone());
    assert_eq!(f.moment(0.0), kernel_moment(&f, &code, 0.0), "the moment's numbers are the kernel's (-infinity)");
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let (bad, answers) = wrong_answers(&device, &queue, &name, &f, &code, &[], &Default::default(), 1.0, 0.0, &[down([0.0, 0.0, 3.0], 3.0)]);
    assert!(bad.is_empty(), "sure and wrong: {bad:?}");
    assert!(!answers[1].unsure && !answers[1].defer && (answers[1].s * 3.0 - 2.0).abs() < 0.01, "proving march answer {:?}", answers[1]);
}

#[test]
fn wide_grid() {
    let n = 16_777_218u32;
    let mut values = vec![0f32; n as usize];
    values[n as usize - 1] = 1.25;
    let kg = vec![ink_core::grid::GridData::new([0.0; 3], 1.0, [n as usize, 1, 1], values.clone())];
    let pool = std::sync::Arc::new(vec![Grid::new([0.0; 3], 1.0, [n, 1, 1], values)]);
    let code = vec![st(1, 0, 0, 0, 0.0), st(3, 0, 0, 0, 0.0), st(0, 0, 0, 0, 0.0), st(25, 0, 2, 2, 0.0), st(16, 1, 3, 0, 0.0)];
    let f = Changing::with_grids(code.clone(), pool.clone());
    eprintln!("wide grid: unprovable {:?}", f.unprovable());
    assert!(f.unprovable().is_some());
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let x = n as f32;
    let (bad, _) = wrong_answers(&device, &queue, &name, &f, &code, &kg, &pool, 2.0, 0.0, &[down([x, 0.0, 2.0], 2.0), lamp([x, 0.0, 1.0])]);
    assert!(bad.is_empty(), "sure and wrong: {bad:?}");
}

#[test]
fn large_constant_shader() {
    let code = vec![st(2, 0, 0, 0, 0.0), st(0, 0, 0, 0, -1.8258329e26), st(21, 0, 1, 0, 0.0), st(3, 0, 0, 0, 0.0), st(16, 3, 2, 0, 0.0)];
    let f = Changing::new(code.clone());
    let (head, prg) = compiled(&f, 0.0);
    let text =
        format!("@group(0) @binding(0) var<storage, read> prg: array<u32>;\nfn geo_word(i: u32) -> u32 {{ return prg[i]; }}\nfn fence_word() -> u32 {{ return prg[0]; }}\n{head}");
    let module = naga::front::wgsl::parse_str(&text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&text)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let o = run_with(
        &device,
        &queue,
        &head,
        "out[i] = vec4f(part_range(iv_exact(q.x), iv_exact(q.y), iv_exact(q.z), 0xffffffffu), part_slope(q.xyz, 0xffffffffu).yz);",
        &[[0.0, 1.0, 4.0, 0.0]],
        &prg,
    );
    let k = truth(&code, &[], 0.0, [0.0, 1.0, 4.0]);
    eprintln!("{name}: range {o:?}, kernel {k}");
    assert!(o[0][0] as f64 <= k && k <= o[0][1] as f64);
}

struct Rand(u64);
impl Rand {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn scale(&mut self) -> f64 {
        let e = self.pick(277) as i32 - 149;
        (1. + self.unit()) * 2f64.powi(e)
    }
}

#[derive(Default)]
struct Tape(Vec<Step>);
impl Tape {
    fn node(&mut self, op: u32, a: u32, b: u32, c: u32, v: f64) -> u32 {
        self.0.push(Step { op, a, b, c, v });
        self.0.len() as u32 - 1
    }
    fn kraw(&mut self, v: f64) -> u32 {
        self.node(0, 0, 0, 0, v)
    }
    fn tree(&mut self, r: &mut Rand, depth: usize) -> u32 {
        if depth == 0 || r.pick(5) == 0 {
            return match r.pick(4) {
                0 => 0,
                1 => 1,
                _ => {
                    let k = r.scale() * if r.pick(2) == 0 { -1. } else { 1. };
                    self.kraw(k)
                }
            };
        }
        let a = self.tree(r, depth - 1);
        let b = self.tree(r, depth - 1);
        let ops = [5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24];
        let op = ops[r.pick(ops.len() as u64) as usize];
        let c = if op == 24 { self.tree(r, depth - 1) } else { 0 };
        self.node(op, a, b, c, 0.)
    }
}

#[test]
fn independent_fuzz_with_literal_constants() {
    let _one = one_at_a_time();
    let Some((d, q, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut r = Rand(0x89112d3486270aae);
    let (mut stretches, mut known_stretches, mut wrong_stretches) = (0, 0, 0);
    let (mut bounds, mut finite, mut known, mut wrong_bound) = (0, 0, 0, 0);
    let (mut sure, mut doubt, mut wrong) = ([0; 2], [0; 2], [0; 2]);
    let mut first = Vec::new();
    for case in 0..112 {
        let mut tape = Tape::default();
        tape.node(1, 0, 0, 0, 0.);
        tape.node(2, 0, 0, 0, 0.);
        let z = tape.node(3, 0, 0, 0, 0.);
        let mut grids = vec![];
        let root = if case < 64 {
            tape.tree(&mut r, 3 + case % 3)
        } else {
            let h = if case % 3 == 0 { 2f64.powi((r.pick(277) as i32) - 149) } else { 10f64.powf(-6. + r.unit() * 12.) };
            let mag = r.scale();
            let vals: Vec<f32> = (0..27).map(|_| ((r.unit() * 2. - 1.) * mag) as f32).collect();
            grids.push(([0.; 3], h, [3u32; 3], vals));
            tape.node(25, 0, 1, 1, (case % 8) as f64)
        };
        let zero = tape.kraw(0.);
        let root = tape.node(15, root, zero, 0, 0.);
        let kg: Vec<_> = grids.iter().map(|g| ink_core::grid::GridData::new(g.0, g.1, g.2.map(|n| n as usize), g.3.clone())).collect();
        let pool = std::sync::Arc::new(grids.iter().map(|g| Grid::new(g.0, g.1, g.2, g.3.clone())).collect::<Vec<_>>());
        let base = Changing::with_grids(tape.0.clone(), pool.clone());
        let t = 0.;
        let points: Vec<[f32; 4]> = (0..32)
            .map(|i| {
                let h = if grids.is_empty() { 1. } else { grids[0].1 };
                let x = if i < 24 { ((r.unit() * 3. - 0.5) * h) as f32 } else { (r.scale() * if i % 2 == 0 { -1. } else { 1. }) as f32 };
                [x, ((r.unit() * 3. - 0.5) * h) as f32, 0., 0.]
            })
            .collect();
        let (head, prg) = compiled(&base, t);
        let outs = run_with(&d, &q, &head, "out[i]=vec4f(part_range(iv_exact(q.x),iv_exact(q.y),iv_exact(q.z),0xffffffffu),part_err(q.xyz,vec3f(0.),0xffffffffu));", &points, &prg);
        for (p, o) in points.iter().zip(&outs) {
            bounds += 1;
            let v = truth(&tape.0, &kg, t, [p[0] as f64, p[1] as f64, 0.]);
            if !v.is_finite() {
                let ok = if v == f64::INFINITY {
                    o[1] as f64 >= BIG
                } else if v == f64::NEG_INFINITY {
                    o[0] as f64 <= -BIG
                } else {
                    o[0] as f64 <= -BIG && o[1] as f64 >= BIG
                };
                if !ok {
                    wrong_bound += 1;
                    first.push(format!("BOUND case {case} p{p:?} got{o:?} kernel {v:e}"));
                }
                continue;
            }
            finite += 1;
            let (lo, hi) = (o[0] as f64, o[1] as f64);
            let slack = 1e-9 * v.abs() + 1e-300;
            if lo > -BIG && hi < BIG {
                known += 1;
            }
            if (lo > -BIG && v < lo - slack) || (hi < BIG && v > hi + slack) {
                wrong_bound += 1;
                first.push(format!("BOUND case {case} p{p:?} got{o:?} kernel {v:e} code{:?}", base.code));
            }
        }
        let width = if grids.is_empty() { 0.001f32 } else { (grids[0].1 * 0.01) as f32 };
        if width.is_finite() && width > 0. {
            let pp: Vec<_> = points.iter().take(8).map(|p| [p[0], p[1], 0., width]).collect();
            let oo = run_with(
                &d,
                &q,
                &head,
                "let hi=q.xy+vec2f(q.w); let rr=part_drange(iv_coord(q.x,hi.x),iv_coord(q.y,hi.y),iv_exact(0.),vec3f(1.,1.,0.),0xffffffffu); out[i]=vec4f(rr.zw,dr_jump,0.);",
                &pp,
                &prg,
            );
            for (p, o) in pp.iter().zip(oo) {
                stretches += 1;
                let a = [p[0] as f64, p[1] as f64, 0.];
                let b = [(p[0] + p[3]) as f64, (p[1] + p[3]) as f64, 0.];
                let w = b[0] - a[0];
                if w != b[1] - a[1] || w <= 0. {
                    continue;
                }
                let v0 = truth(&tape.0, &kg, t, a);
                let v1 = truth(&tape.0, &kg, t, b);
                let delta = v1 - v0;
                if !delta.is_finite() || o[0] as f64 <= -BIG || o[1] as f64 >= BIG || o[2] as f64 >= BIG {
                    continue;
                }
                known_stretches += 1;
                let slack = 1e-8 * (v0.abs() + v1.abs()) + 1e-290;
                if delta < o[0] as f64 * w - o[2] as f64 - slack || delta > o[1] as f64 * w + o[2] as f64 + slack {
                    wrong_stretches += 1;
                    first.push(format!("STRETCH {case} {p:?} got{o:?} delta{delta:e} w{w:e}"));
                }
            }
        }
        let v = truth(&tape.0, &kg, 0., [points[0][0] as f64, points[0][1] as f64, 0.]);
        if !v.is_finite() {
            continue;
        }
        let k = tape.kraw(0.5 / v.abs().max(1.));
        let g = tape.node(17, root, k, 0, 0.);
        let half = tape.kraw(0.5);
        let h = tape.node(15, g, half, 0, 0.);
        tape.node(16, z, h, 0, 0.);
        let original = tape.0.clone();
        let f = Changing::with_grids(tape.0, pool.clone());
        let rays: Vec<Ray> = points
            .iter()
            .take(24)
            .enumerate()
            .map(|(i, p)| Ray { p: [p[0], p[1], 2.], md: if i % 3 == 0 { [0., 0., 1.] } else { [0., 0., -1.] }, span: 4., lamp: i % 2 == 1, rec: 0, outside: true })
            .collect();
        for (mi, m) in [Cross::Quick, Cross::Proof].into_iter().enumerate() {
            let answers = march_many(&d, &q, std::slice::from_ref(&f), &pool, 1., t, m, &rays);
            for (ray, a) in rays.iter().zip(answers) {
                let hit = (0.0..=1.0).contains(&a.s);
                let distance = a.s as f64 * ray.span as f64;
                if a.unsure || a.defer || (a.band >= 0. && (!hit || (!ray.lamp && distance - a.band as f64 > 0.008))) {
                    doubt[mi] += 1;
                    continue;
                }
                let val = truth(&original, &kg, t, ray.p.map(|x| x as f64));
                if !val.is_finite() {
                    continue;
                }
                let depth = if val <= 0. {
                    Some(0.)
                } else if ray.md[2] < 0. && val <= ray.span as f64 {
                    Some(val)
                } else {
                    None
                };
                sure[mi] += 1;
                let ok = match (hit, depth) {
                    (false, None) => true,
                    (true, Some(w)) => ray.lamp || (w - distance).abs() <= 0.01,
                    _ => false,
                };
                if !ok {
                    wrong[mi] += 1;
                    first.push(format!("MARCH {case} {m:?} ray{ray:?} got{a:?} want{depth:?} code{:?}", f.code));
                }
            }
        }
    }
    eprintln!(
        "{name}: independent seed 0x89112d3486270aae, 112 tapes; {bounds} bounds ({finite} finite, {known} known, {wrong_bound} faults); {stretches} stretches ({known_stretches} known, {wrong_stretches} faults); Quick/Proof sure {sure:?}, doubt {doubt:?}, wrong {wrong:?}"
    );
    for x in first.iter().take(20) {
        eprintln!("{x}");
    }
    assert!(wrong_bound == 0 && wrong_stretches == 0 && wrong == [0, 0], "{} faults, first: {}", first.len(), first[0]);
}
