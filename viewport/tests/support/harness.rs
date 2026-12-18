//! Shared GPU harness for interval-bound and raymarch soundness tests.
#![allow(dead_code)]
use ink_viewport::compiled::{Changing, PRELUDE};
use ink_viewport::grids::Grid;
use ink_viewport::shapes::{Cross, Moving, MovingPart, cross_wgsl_for};
use std::sync::{Mutex, MutexGuard, OnceLock};
use wgpu::util::DeviceExt;

pub fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn request_hardware_adapter() -> Option<(wgpu::Adapter, wgpu::AdapterInfo)> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
    let info = adapter.get_info();
    if info.device_type == wgpu::DeviceType::Cpu {
        return None;
    }
    Some((adapter, info))
}

pub fn gpu() -> Option<(wgpu::Device, wgpu::Queue, String)> {
    static GPU: OnceLock<Option<(wgpu::Device, wgpu::Queue, String)>> = OnceLock::new();
    GPU.get_or_init(|| {
        let (adapter, info) = request_hardware_adapter()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .unwrap_or_else(|e| panic!("failed to create wgpu device on hardware adapter {}: {e}", info.name));
        Some((device, queue, info.name))
    })
    .clone()
}

pub fn gpu_with_limits() -> Option<(wgpu::Device, wgpu::Queue, String)> {
    static GPU: OnceLock<Option<(wgpu::Device, wgpu::Queue, String)>> = OnceLock::new();
    GPU.get_or_init(|| {
        let (adapter, info) = request_hardware_adapter()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&ink_viewport::Gpu::device_descriptor(&adapter)))
            .unwrap_or_else(|e| panic!("failed to create wgpu device on hardware adapter {}: {e}", info.name));
        Some((device, queue, info.name))
    })
    .clone()
}

/// Run `body` once per input element: `inp` (vec4f each) in, `out` (vec4f each) out;
/// `prg` word 0 must be 0 (`fence_word`), followed by any grid words.
pub fn run_with(device: &wgpu::Device, queue: &wgpu::Queue, head: &str, body: &str, inp: &[[f32; 4]], prg: &[u32]) -> Vec<[f32; 4]> {
    use wgpu::BufferUsages as U;
    assert_eq!(prg[0], 0);
    let n = inp.len() as u64;
    let text = format!(
        "{head}\n@group(0) @binding(0) var<storage, read> inp: array<vec4f>;\n@group(0) @binding(1) var<storage, read_write> out: array<vec4f>;\n\
         @group(0) @binding(2) var<storage, read> prg: array<u32>;\nfn geo_word(i: u32) -> u32 {{ return prg[i]; }}\nfn fence_word() -> u32 {{ return prg[0]; }}\n\
         @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) {{\n  let i = id.y * 4194240u + id.x;\n  if i >= arrayLength(&inp) || prg[0] == 7u {{ return; }}\n  let q = inp[i];\n{body}\n}}\n"
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(text.into()) });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let a = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(inp), usage: U::STORAGE });
    let b = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: n * 16, usage: U::STORAGE | U::COPY_SRC, mapped_at_creation: false });
    let c = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(prg), usage: U::STORAGE });
    let entries = [(0, &a), (1, &b), (2, &c)].map(|(k, x)| wgpu::BindGroupEntry { binding: k, resource: x.as_entire_binding() });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &entries });
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut c = enc.begin_compute_pass(&Default::default());
        c.set_pipeline(&pipeline);
        c.set_bind_group(0, &group, &[]);
        let groups = n.div_ceil(64) as u32;
        c.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
    }
    queue.submit([enc.finish()]);
    let bytes = ink_viewport::readback::read(device, queue, &b, 0, n * 16);
    bytemuck::cast_slice(&bytes).to_vec()
}

/// A formula's shader text (`PRELUDE`, its grids at word 1, its functions named `part`)
/// and the `prg` words it reads.
pub fn compiled(f: &Changing, t: f64) -> (String, Vec<u32>) {
    let moment = f.moment(t);
    let mut head = PRELUDE.to_string();
    let mut prg = vec![0u32];
    if !f.grids.is_empty() {
        head += &ink_viewport::grids::wgsl(1);
        prg.extend(ink_viewport::grids::words(&f.grids, 1));
    }
    head += &f.wgsl("part", &|k| format!("bitcast<f32>({}u)", moment[k].to_bits()));
    (head, prg)
}

/// Past this a bound or range end is unknown (`PRELUDE`'s `IV_BIG`).
pub const BIG: f64 = 1e18f32 as f64;

/// A ray into a box: entry point, direction, stretch length, lamp flag, record index,
/// and whether it enters from outside material.
#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub p: [f32; 3],
    pub md: [f32; 3],
    pub span: f32,
    pub lamp: bool,
    pub rec: u32,
    pub outside: bool,
}

/// A march's answer: crossing fraction (2: none), unsure, deferred to proving march,
/// and where a near-zero band began (-1: none).
#[derive(Clone, Copy, Debug)]
pub struct Answer {
    pub s: f32,
    pub unsure: bool,
    pub defer: bool,
    pub band: f32,
}

/// March `rays` with `march` through one box of `formulas[ray.rec]` with slope bound `lip` at `t`.
#[allow(clippy::too_many_arguments)]
pub fn march_many(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    formulas: &[Changing],
    grids: &std::sync::Arc<Vec<Grid>>,
    lip: f32,
    t: f64,
    march: Cross,
    rays: &[Ray],
) -> Vec<Answer> {
    use wgpu::BufferUsages as U;
    let parts: Vec<MovingPart> = formulas
        .iter()
        .enumerate()
        .map(|(k, f)| MovingPart { body: k as u32, bodies: vec![k as u32], formula: f.clone(), name: format!("probe{k}"), paint: None, own: vec![], first: k as u32 })
        .collect();
    let moving = Moving { t0: 0.0, t1: 1.0, parts, grids: grids.clone(), boxed: vec![] };
    let mut prg = Vec::new();
    for (k, f) in formulas.iter().enumerate() {
        prg.extend([512 | ink_viewport::shapes::steps_code(f.steps(u32::MAX)) << 16, 0x8000_0000 | k as u32, u32::MAX, lip.to_bits()]);
    }
    let at = prg.len() as u32;
    prg.extend(moving.moment(t));
    let fence_at = prg.len() as u32;
    prg.push(0);
    prg.extend(ink_viewport::grids::words(grids, fence_at + 1));
    let text = format!(
        "@group(0) @binding(0) var<storage, read> prg: array<u32>;\n@group(0) @binding(1) var<storage, read> inp: array<vec4f>;\n@group(0) @binding(2) var<storage, read_write> out: array<vec4f>;\n\
         fn geo_word(i: u32) -> u32 {{ return prg[i]; }}\n\
         fn changing_pay(n: u32) -> bool {{ return true; }}\n{}\n{}\n\
         @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) {{\n  let i = id.x;\n  if i >= arrayLength(&inp) / 2u {{ return; }}\n  let a = inp[2u * i];\n  let b = inp[2u * i + 1u];\n  cross_any = (u32(b.w) & 1u) == 1u;\n  let s = changing_cross(4u * (u32(b.w) >> 2u), a.xyz, b.xyz, a.w, (u32(b.w) & 2u) == 0u, 1e30);\n  out[i] = vec4f(s, select(0.0, 1.0, changing_unsure), select(0.0, 1.0, changing_defer), cross_band);\n}}\n",
        moving.wgsl(at, fence_at + 1, fence_at),
        cross_wgsl_for(march)
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(text.into()) });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let inp: Vec<[f32; 4]> =
        rays.iter().flat_map(|r| [[r.p[0], r.p[1], r.p[2], r.span], [r.md[0], r.md[1], r.md[2], (4 * r.rec + 2 * (!r.outside) as u32 + r.lamp as u32) as f32]]).collect();
    let m = rays.len() as u64;
    let a = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&prg), usage: U::STORAGE });
    let b = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&inp), usage: U::STORAGE });
    let c = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: m * 16, usage: U::STORAGE | U::COPY_SRC, mapped_at_creation: false });
    let entries = [(0, &a), (1, &b), (2, &c)].map(|(k, x)| wgpu::BindGroupEntry { binding: k, resource: x.as_entire_binding() });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &entries });
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut p = enc.begin_compute_pass(&Default::default());
        p.set_pipeline(&pipeline);
        p.set_bind_group(0, &group, &[]);
        p.dispatch_workgroups(m.div_ceil(64) as u32, 1, 1);
    }
    queue.submit([enc.finish()]);
    let bytes = ink_viewport::readback::read(device, queue, &c, 0, m * 16);
    let out: &[[f32; 4]] = bytemuck::cast_slice(&bytes);
    out.iter().map(|o| Answer { s: o[0], unsure: o[1] != 0.0, defer: o[2] != 0.0, band: o[3] }).collect()
}

/// Returns `(right_and_sure, unsure_or_deferred, sure_and_wrong, first_errors)`.
/// Applies the band rule (`shader.wgsl` `band_unsure`, `BAND_EXCUSE = 0.008` mm).
pub fn judge(rays: &[Ray], answers: &[Answer], truth: &dyn Fn(&Ray) -> Option<f64>, tol: f64) -> (usize, usize, usize, Vec<String>) {
    let (mut right, mut doubt, mut wrong, mut bad) = (0, 0, 0, Vec::new());
    for (r, a) in rays.iter().zip(answers) {
        let len = r.md.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt();
        let hit = a.s >= 0.0 && a.s <= 1.0;
        let band = a.band >= 0.0 && (!hit || (!r.lamp && (a.s as f64 * r.span as f64 - a.band as f64) * len > 0.008));
        if a.unsure || a.defer || band {
            doubt += 1;
            continue;
        }
        let got = hit.then_some(a.s as f64 * r.span as f64);
        let want = truth(r);
        let ok = match (got, want) {
            (None, None) => true,
            (Some(g), Some(w)) => r.lamp || ((g - w) * len).abs() <= tol,
            _ => false,
        };
        if ok {
            right += 1;
        } else {
            wrong += 1;
            bad.push(format!("ray {r:?}: {a:?}, truth {want:?}"));
        }
    }
    (right, doubt, wrong, bad)
}
