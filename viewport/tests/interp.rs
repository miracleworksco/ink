use ink_viewport::frame::Seen;
use ink_viewport::ink_open::{Options, open};
use ink_viewport::lit::shots::{self, CLEAR, Cam, GROUND, LOOKS, QUICK, SHADOW, Shot};
use ink_viewport::lit::{PIPELINES_MADE, Passes, looks::Tables};
use ink_viewport::scene::Scene;
use ink_viewport::shapes::March;

fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() }))
    else {
        eprintln!("SKIPPED: no GPU here");
        return None;
    };
    Some(pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).expect("a device"))
}

struct Opened {
    s: Scene,
    tables: Tables,
    placed: Vec<([f32; 12], ink_viewport::compiled::Changing)>,
}

fn opened(path: &std::path::Path) -> Opened {
    let o = open(path, &Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() }).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let placed = o.dump.instances.iter().map(|i| (i.xf, o.shapes.parts.iter().find(|p| p.body == i.body).expect("every body drawn from its formula").formula.clone())).collect();
    let (s, tables, _) = o.scene().unwrap();
    assert!(s.interp.is_ok(), "{}: {:?}", path.display(), s.interp);
    Opened { s, tables, placed }
}

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink").join(name)
}

/// The models a checkout adds to a test in the environment variable VAR: paths as PATH separates
/// them, relative to this crate.
fn more_models(var: &str) -> Vec<std::path::PathBuf> {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    std::env::var_os(var).map(|v| std::env::split_paths(&v).map(|p| here.join(p)).collect()).unwrap_or_default()
}

#[test]
fn parallel_bytecode_keeps_formula_and_moment_order() {
    use ink_viewport::compiled::{Changing, Step};
    use ink_viewport::interp::{program, runs, table};
    use ink_viewport::paint::Paint;
    use ink_viewport::shapes::{Moving, MovingPart};

    let step = |op, a, b, v| Step { op, a, b, c: 0, v };
    let timed = |v| vec![step(4, 0, 0, 0.0), step(1, 0, 0, 0.0), step(0, 0, 0, v), step(15, 0, 2, 0.0), step(15, 1, 3, 0.0)];
    let parts = (0..8)
        .map(|k| {
            let mut paint = timed(k as f64);
            if k % 2 == 0 {
                paint.push(step(25, 1, 1, ((1 << 21) * 8) as f64));
            }
            let root = paint.len() as i32 - 1;
            MovingPart {
                body: k,
                bodies: vec![],
                formula: Changing::new(timed(k as f64)),
                name: format!("body {k}"),
                paint: Some(Paint { f: Changing::new(paint), roots: [0, root, -1, -1, -1, -1], cells: None }),
                own: (0..7).map(|j| Changing::new(timed((k * 7 + j) as f64))).collect(),
                first: k * 8,
            }
        })
        .collect();
    let moving = Moving { t0: 0.0, t1: 1.0, parts, grids: Default::default(), boxed: vec![] };
    let make = |threads| {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
            let mut notes = Vec::new();
            let bytes = table(&moving, 1000, &mut notes).unwrap();
            (bytes, notes)
        })
    };
    let (words, notes) = make(1);
    let (parallel_words, parallel_notes) = make(4);
    assert_eq!((&words, &notes), (&parallel_words, &parallel_notes));
    // (The tail after the table: its moments, the fence, then its grids.)
    let tail = moving.tail_at(1000 + words.len() as u32);
    assert_eq!(&words[..4], &[0, tail.grids, 64, 8]);
    assert_eq!(notes, [0, 2, 4, 6].map(|k| format!("a paint left out, its part its own colour: body {k}: a grid past the 2^21 an instruction names")));

    let (mut offset, mut moment) = (4 + 3 * 64 + 2 * 8, tail.moments);
    for (k, p) in moving.parts.iter().enumerate() {
        for (j, f) in std::iter::once(&p.formula).chain(&p.own).enumerate() {
            let slot = 4 + 3 * (p.first as usize + j);
            assert_eq!(&words[slot..slot + 3], &[1000 + offset as u32, p.first, p.formula.steps(u32::MAX) as u32]);
            let code = program(f, moment, None, j > 0).unwrap();
            assert_eq!(&words[offset..offset + code.len()], code);
            offset += code.len();
            moment += f.frontier.len() as u32;
        }
        let slot = 4 + 3 * 64 + 2 * k;
        let Paint { f: paint, roots, .. } = p.paint.as_ref().unwrap();
        if k % 2 == 0 {
            assert_eq!(&words[slot..slot + 2], &[u32::MAX, 0]);
        } else {
            // (An unsplit paint is a tree of one leaf: its node, then its program.)
            let code = program(paint, moment, Some(roots), false).unwrap();
            assert_eq!(&words[slot..slot + 2], &[1000 + offset as u32, runs(&code, u32::MAX) as u32]);
            assert_eq!(&words[offset..offset + 2], &[3, 1000 + offset as u32 + 2]);
            offset += 2;
            assert_eq!(&words[offset..offset + code.len()], code);
            offset += code.len();
        }
        moment += paint.moment_paint(0.5, roots).len() as u32;
    }
    assert_eq!(offset, words.len());
    assert_eq!(moment - tail.moments, moving.moment_words() as u32);
}

const SIZE: (u32, u32) = (320, 200);

fn picture(device: &wgpu::Device, queue: &wgpu::Queue, m: &mut Opened, passes: &mut Passes, yaw: f64) -> Picture {
    let (lo, hi) = (m.s.lo, m.s.hi);
    let c: [f64; 3] = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]) as f64);
    let r = (0..3).map(|k| (hi[k] - lo[k]) as f64).map(|e| e * e).sum::<f64>().sqrt();
    let (y, p) = (yaw.to_radians(), 25f64.to_radians());
    let back = [y.cos() * p.cos(), y.sin() * p.cos(), p.sin()];
    let eye: [f64; 3] = std::array::from_fn(|k| c[k] + 0.9 * r * back[k]);
    let fwd = back.map(|v| -v);
    let right = {
        let x = [fwd[1], -fwd[0], 0.0];
        let n = (x[0] * x[0] + x[1] * x[1]).sqrt();
        [x[0] / n, x[1] / n, 0.0]
    };
    let up = [right[1] * fwd[2] - right[2] * fwd[1], right[2] * fwd[0] - right[0] * fwd[2], right[0] * fwd[1] - right[1] * fwd[0]];
    let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
    let scale = 20f32.to_radians().tan();
    let aspect = SIZE.0 as f32 / SIZE.1 as f32;
    let cam = Cam { eye: v4(eye), right: v4(right), up: v4(up), fwd: v4(fwd), scale, aspect, width: SIZE.0, height: SIZE.1 };
    let pixels = (SIZE.0 * SIZE.1) as u64;
    passes.make_room(device, queue, pixels).unwrap();
    let shot = Shot { flags: LOOKS | CLEAR | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let light = shots::light(&shot, m.s.lo, m.s.hi, yaw as f32, 0, m.tables.roots);
    passes.set(queue, &mut m.s, eye, &cam, &light);
    let mut enc = device.create_command_encoder(&Default::default());
    passes.encode(&mut enc, SIZE.0, SIZE.1, &light, true, &mut |_, _, _| None);
    queue.submit([enc.finish()]);
    let seen: Vec<Seen> = bytemuck::cast_slice(&ink_viewport::readback::read(device, queue, &passes.gbuf, 0, pixels * size_of::<Seen>() as u64)).to_vec();
    let image: Vec<u32> = bytemuck::cast_slice(&ink_viewport::readback::read(device, queue, &passes.image, 0, pixels * 4)).to_vec();
    let dirs = (0..pixels as u32)
        .map(|i| {
            let (x, y) = (i % SIZE.0, i / SIZE.0);
            let px = (2.0 * (x as f64 + 0.5) / SIZE.0 as f64 - 1.0) * aspect as f64 * scale as f64;
            let py = (1.0 - 2.0 * (y as f64 + 0.5) / SIZE.1 as f64) * scale as f64;
            let d: [f64; 3] = std::array::from_fn(|k| fwd[k] + right[k] * px + up[k] * py);
            let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            d.map(|v| v / n)
        })
        .collect();
    (seen, image, eye, dirs)
}

fn in_body(xf: &[f32; 12], p: [f64; 3]) -> [f64; 3] {
    let m = |r: usize, c: usize| xf[r * 4 + c] as f64;
    let q: [f64; 3] = std::array::from_fn(|r| p[r] - m(r, 3));
    let det = m(0, 0) * (m(1, 1) * m(2, 2) - m(1, 2) * m(2, 1)) - m(0, 1) * (m(1, 0) * m(2, 2) - m(1, 2) * m(2, 0)) + m(0, 2) * (m(1, 0) * m(2, 1) - m(1, 1) * m(2, 0));
    let inv = |r: usize, c: usize| {
        let (r1, r2, c1, c2) = ((c + 1) % 3, (c + 2) % 3, (r + 1) % 3, (r + 2) % 3);
        (m(r1, c1) * m(r2, c2) - m(r1, c2) * m(r2, c1)) / det
    };
    std::array::from_fn(|r| (0..3).map(|c| inv(r, c) * q[c]).sum())
}

fn off_surface(m: &Opened, t: f64, eye: [f64; 3], d: [f64; 3], g: &Seen) -> f64 {
    let (xf, f) = &m.placed[g.inst as usize];
    let p = in_body(xf, std::array::from_fn(|k| eye[k] + d[k] * g.t as f64));
    let h = 1e-4;
    let grad: f64 = (0..3)
        .map(|a| {
            let (mut u, mut v) = (p, p);
            u[a] += h;
            v[a] -= h;
            ((f.at(t, u) - f.at(t, v)) / (2.0 * h)).powi(2)
        })
        .sum::<f64>()
        .sqrt();
    f.at(t, p).abs() / grad.max(1e-9)
}

type Picture = (Vec<Seen>, Vec<u32>, [f64; 3], Vec<[f64; 3]>);

fn judge(name: &str, m: &Opened, t: f64, a: &Picture, b: &Picture) -> String {
    let (mut hits, mut other, mut deeper, mut turned, mut colour) = (0, 0, 0, 0, 0);
    let (mut off, mut off_was, mut worst) = (0, 0, 0f64);
    for (p, (x, y)) in a.0.iter().zip(&b.0).enumerate() {
        let channels = |w: u32| [w & 255, w >> 8 & 255, w >> 16 & 255];
        if channels(a.1[p]).iter().zip(channels(b.1[p])).any(|(u, v)| u.abs_diff(v) > 2) {
            colour += 1;
        }
        if x.inst != y.inst {
            other += 1;
            continue;
        }
        if x.inst < 0 {
            continue;
        }
        hits += 1;
        if (x.t - y.t).abs() > 1e-3 + 1e-6 * x.t {
            deeper += 1;
        }
        if x.n[0] * y.n[0] + x.n[1] * y.n[1] + x.n[2] * y.n[2] < 0.999 {
            turned += 1;
        }
        let e = off_surface(m, t, a.2, a.3[p], x);
        worst = worst.max(e);
        off += (e > 0.01) as usize;
        off_was += (off_surface(m, t, b.2, b.3[p], y) > 0.01) as usize;
    }
    let n = a.0.len();
    let line = format!(
        "{name}: {hits} hits; against the compiled: {other} pixels see another body, {deeper} deeper by over 1 µm, {turned} normals turned, {colour} colours over 2/255; {off} hits over 0.01 mm off the kernel's surface by its slope (the compiled {off_was}; the most {worst:.2e} mm)"
    );
    assert!(hits > n / 20, "{line}: too little drawn");
    assert!(other * 1000 <= n && deeper * 1000 <= hits && turned * 200 <= hits && colour * 200 <= n && off <= off_was + hits / 1000, "{line}");
    line
}

#[test]
fn models_read_again_make_no_pipeline_and_draw_the_compiled_picture() {
    let Some((device, queue)) = gpu() else { return };
    ink_viewport::frame::keep_pipelines();
    let mut report = Vec::new();
    // (With the models INK_TEST_INTERP_MODELS adds, each neither wide nor spilled.)
    let more = more_models("INK_TEST_INTERP_MODELS");
    let paths: Vec<std::path::PathBuf> =
        ["assembly.ink", "moving.ink", "grows.ink", "arm.ink", "wide-paint.ink", "spill.ink", "pieces.ink"].iter().map(|n| fixture(n)).chain(more).collect();
    let names: Vec<String> = paths.iter().map(|p| p.strip_prefix(fixture("")).unwrap_or(p).to_string_lossy().into_owned()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut models: Vec<Opened> = paths.iter().map(|p| opened(p)).collect();
    let made = || PIPELINES_MADE.load(std::sync::atomic::Ordering::Relaxed);
    let (mut first, mut wide, mut again) = (None, Vec::new(), Vec::new());
    for round in 0..2 {
        for (k, m) in models.iter_mut().enumerate() {
            let before = made();
            let t0 = std::time::Instant::now();
            let mut passes = Passes::new_as(&device, &queue, &m.s, &m.tables, 64, 1 << 16, false, March::Sampling, true).unwrap();
            let secs = t0.elapsed().as_secs_f64();
            assert!(passes.interpreted(), "{}", names[k]);
            assert_eq!(m.s.interp_text.wide, names[k].contains("wide") || names[k] == "spill.ink", "{}", names[k]);
            assert_eq!(m.s.interp_text.slots > 0 && m.s.interp_text.slope_slots > 0, names[k] == "spill.ink", "{}: {:?}", names[k], m.s.interp_text);
            let n = made() - before;
            if first.is_none() {
                first = Some(n);
            } else if round == 0 && (names[k] == "wide-paint.ink" || names[k] == "spill.ink") {
                wide.push(n);
            } else {
                again.push((names[k], round, n, secs));
            }
            let t = if names[k] == "moving.ink" { 0.6 } else { 0.0 };
            m.s.set_time(t);
            let interp = picture(&device, &queue, m, &mut passes, 35.0);
            drop(passes);
            if round == 0 {
                let mut compiled = Passes::new_as(&device, &queue, &m.s, &m.tables, 64, 1 << 16, false, March::Sampling, false).unwrap();
                assert!(!compiled.interpreted());
                let shader = picture(&device, &queue, m, &mut compiled, 35.0);
                report.push(judge(names[k], m, t, &interp, &shader));
            }
        }
    }
    report.push(format!(
        "the first model made {} pipelines, the first wide one and the first spilled {wide:?}; then {again:?} (model, round, pipelines made, seconds)",
        first.unwrap()
    ));
    eprintln!("{}", report.join("\n"));
    assert!(first.unwrap() > 0);
    assert!(wide.len() == 2 && wide.iter().all(|&n| n > 0), "{}", report.join("\n"));
    assert!(again.iter().all(|a| a.2 == 0), "{}", report.join("\n"));
}

#[test]
fn compiled_and_interpreted_paint_agree_on_shared_timed_channels() {
    use wgpu::util::DeviceExt;

    let source = r#"
        (import "std")
        (t-span 0 1s)
        (def g (sqrt (/ t 1s)))
        (body shared (shape (box 4 4 4)) (attr color (vec g (* 0.5 g) 0)))
        (body following (shape (box 4 4 4)) (attr color (vec 0 g 0)))
        (assembly root (instance shared shared) (instance following following (at (move 10 0 0))))
    "#;
    let here = fixture("timed-paint.ink");
    let doc = ink::load_str(source, "timed-paint", here.parent().unwrap()).unwrap();
    let options = Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() };
    let (mut scene, _, _) = ink_viewport::ink_open::open_doc(doc, &here, &options).unwrap().scene().unwrap();
    assert!(scene.interp.is_ok(), "{:?}", scene.interp);
    let moving = scene.moving.as_ref().unwrap();
    let index = |name: &str| moving.parts.iter().position(|p| p.name == name).unwrap();
    let (shared, following) = (index("shared"), index("following"));
    assert!(shared < following);
    let Some((device, queue)) = gpu() else { return };
    let prg = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&scene.meta),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    });
    let out = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 12 * size_of::<f32>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let prg_len = scene.meta.len() as u32;
    let compiled_wgsl = scene.changing_wgsl();
    let pipelines = [compiled_wgsl.as_str(), ink_viewport::interp::wgsl(scene.interp_text).as_str()].map(|paint| {
        let source = format!(
            "struct Lay {{ prg_len: u32 }}
             const lay = Lay({prg_len}u);
             @group(0) @binding(0) var<storage, read> prg: array<u32>;
             @group(0) @binding(1) var<storage, read_write> out: array<array<f32, 6>>;
             fn geo_word(i: u32) -> u32 {{ return prg[i]; }}
             var<private> f_lane: u32;
             const BOUNDED: bool = false;
             {paint}
             @compute @workgroup_size(1) fn main() {{
                 out[0] = changing_paint({shared}u, vec3f(0.0));
                 out[1] = changing_paint({following}u, vec3f(0.0));
             }}"
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("timed paint"), source: wgpu::ShaderSource::Wgsl(source.into()) });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: prg.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: out.as_entire_binding() }],
        });
        (pipeline, group)
    });
    for (t, g) in [(0.25, 0.5), (1.0, 1.0)] {
        scene.set_time(t);
        queue.write_buffer(&prg, 0, bytemuck::cast_slice(&scene.meta));
        let expected = [[g, 0.5 * g, -1e30, -1e30, -1e30, -1e30], [-1e30, g, -1e30, -1e30, -1e30, -1e30]];
        for (mode, (pipeline, group)) in ["compiled", "interpreted"].into_iter().zip(&pipelines) {
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            queue.submit([enc.finish()]);
            let bytes = ink_viewport::readback::read(&device, &queue, &out, 0, out.size());
            assert_eq!(bytemuck::cast_slice::<_, [f32; 6]>(&bytes), expected, "{mode} paint at t = {t}");
        }
    }
}
