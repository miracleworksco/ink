use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

pub const MAX_RECTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub radius: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniform {
    step: [f32; 4],
    meta: [f32; 4],
    rects: [[f32; 4]; MAX_RECTS],
    radii: [[f32; 4]; MAX_RECTS],
}

const SHADER: &str = r#"
struct Uniforms {
    step: vec4<f32>,
    info: vec4<f32>,
    rects: array<vec4<f32>, 16>,
    radii: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var blur_tex: texture_2d<f32>;
@group(0) @binding(2) var lin_samp: sampler;
@group(0) @binding(3) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VsOut {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    var out: VsOut;
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let d = u.step.xy;
    var c = textureSample(src_tex, lin_samp, in.uv) * 0.227027;
    c += textureSample(src_tex, lin_samp, in.uv + d * 1.384615) * 0.316216;
    c += textureSample(src_tex, lin_samp, in.uv - d * 1.384615) * 0.316216;
    c += textureSample(src_tex, lin_samp, in.uv + d * 3.230769) * 0.070270;
    c += textureSample(src_tex, lin_samp, in.uv - d * 3.230769) * 0.070270;
    return c;
}

fn sd_rounded_box(p: vec2<f32>, r: vec4<f32>, rad: f32) -> f32 {
    let center = 0.5 * (r.xy + r.zw);
    let half = max(0.5 * (r.zw - r.xy), vec2<f32>(0.0));
    let rr = min(rad, min(half.x, half.y));
    let q = abs(p - center) - (half - vec2<f32>(rr));
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    let raw = textureSample(src_tex, lin_samp, in.uv);
    let n = u32(u.info.z + 0.5);
    if n == 0u {
        return raw;
    }
    let px = in.uv * u.info.xy;
    var best = 1e6;
    for (var i = 0u; i < n; i = i + 1u) {
        let d = sd_rounded_box(px, u.rects[i], u.radii[i].x);
        best = min(best, d);
    }
    let mask = 1.0 - smoothstep(-0.75, 0.75, best);
    if mask <= 0.001 {
        return raw;
    }
    let blurred = textureSample(blur_tex, lin_samp, in.uv);
    return mix(raw, blurred, mask);
}
"#;

struct Targets {
    size: (u32, u32),
    blur_size: (u32, u32),
    raw_view: wgpu::TextureView,
    blur_a: wgpu::TextureView,
    blur_b: wgpu::TextureView,
    blur_groups: [wgpu::BindGroup; 4],
    comp_buf: wgpu::Buffer,
    comp_group: wgpu::BindGroup,
    _raw_tex: wgpu::Texture,
    _blur_a_tex: wgpu::Texture,
    _blur_b_tex: wgpu::Texture,
}

pub struct GlassBlur {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    blur_pipe: wgpu::RenderPipeline,
    comp_pipe: wgpu::RenderPipeline,
    targets: Option<Targets>,
}

impl GlassBlur {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("ink-app glass blur"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glass blur bgl"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("glass blur layout"), bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let make_pipe = |entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glass blur sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        GlassBlur { blur_pipe: make_pipe("fs_blur"), comp_pipe: make_pipe("fs_composite"), device, queue, format, bgl, sampler, targets: None }
    }

    pub fn max_dim(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn size(&self) -> (u32, u32) {
        self.targets.as_ref().map_or((1, 1), |t| t.size)
    }

    pub fn ensure(&mut self, size: (u32, u32)) -> bool {
        let size = fit_size(size, self.max_dim());
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return false;
        }
        let make_tex = |w: u32, h: u32, label: &str| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };
        let blur_size = ((size.0 / 4).max(1), (size.1 / 4).max(1));
        let (_raw_tex, raw_view) = make_tex(size.0, size.1, "ink-app raw viewport");
        let (_blur_a_tex, blur_a) = make_tex(blur_size.0, blur_size.1, "ink-app blur a");
        let (_blur_b_tex, blur_b) = make_tex(blur_size.0, blur_size.1, "ink-app blur b");
        let make_bg = |src: &wgpu::TextureView, blur: &wgpu::TextureView, ubuf: &wgpu::Buffer| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("glass blur bg"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(blur) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 3, resource: ubuf.as_entire_binding() },
                ],
            })
        };
        let (bw, bh) = (blur_size.0 as f32, blur_size.1 as f32);
        let zero = BlurUniform::zeroed();
        let make_blur_bg = |src: &wgpu::TextureView, step: [f32; 4]| {
            // (Not `BlurUniform { step, ..zero }`: Rust 1.95 fails to compile that in this closure.)
            let mut uniform = zero;
            uniform.step = step;
            let ubuf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("glass blur uniform"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            make_bg(src, &raw_view, &ubuf)
        };
        let blur_groups = [
            make_blur_bg(&raw_view, [1.0 / bw, 0.0, 0.0, 0.0]),
            make_blur_bg(&blur_a, [0.0, 1.0 / bh, 0.0, 0.0]),
            make_blur_bg(&blur_b, [1.6 / bw, 0.0, 0.0, 0.0]),
            make_blur_bg(&blur_a, [0.0, 1.6 / bh, 0.0, 0.0]),
        ];
        let comp_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glass composite uniform"),
            size: std::mem::size_of::<BlurUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let comp_group = make_bg(&raw_view, &blur_b, &comp_buf);
        self.targets = Some(Targets { size, blur_size, raw_view, blur_a, blur_b, blur_groups, comp_buf, comp_group, _raw_tex, _blur_a_tex, _blur_b_tex });
        true
    }

    pub fn raw_view(&self) -> &wgpu::TextureView {
        &self.targets.as_ref().expect("ensure() before raw_view()").raw_view
    }

    pub fn composite(&self, target: &wgpu::TextureView, rects: &[BlurRect]) {
        let Some(t) = self.targets.as_ref() else { return };
        let count = rects.len().min(MAX_RECTS);
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("glass blur") });

        let scissors: Vec<[u32; 4]> = rects.iter().take(MAX_RECTS).filter_map(|r| quarter_scissor(r, t.blur_size)).collect();
        let run_pass = |enc: &mut wgpu::CommandEncoder, pipe: &wgpu::RenderPipeline, dst: &wgpu::TextureView, bg: &wgpu::BindGroup, only: Option<&[[u32; 4]]>| {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("glass blur pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: dst,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(pipe);
            rp.set_bind_group(0, bg, &[]);
            match only {
                Some(boxes) => {
                    for &[x, y, w, h] in boxes {
                        rp.set_scissor_rect(x, y, w, h);
                        rp.draw(0..3, 0..1);
                    }
                }
                None => rp.draw(0..3, 0..1),
            }
        };

        if count > 0 && !scissors.is_empty() {
            let only = Some(scissors.as_slice());
            let dsts = [&t.blur_a, &t.blur_b, &t.blur_a, &t.blur_b];
            for (dst, bg) in dsts.into_iter().zip(&t.blur_groups) {
                run_pass(&mut enc, &self.blur_pipe, dst, bg, only);
            }
        }

        let mut comp_u = BlurUniform { meta: [t.size.0 as f32, t.size.1 as f32, count as f32, 0.0], ..BlurUniform::zeroed() };
        for (i, r) in rects.iter().take(MAX_RECTS).enumerate() {
            comp_u.rects[i] = [r.x0, r.y0, r.x1, r.y1];
            comp_u.radii[i] = [r.radius, 0.0, 0.0, 0.0];
        }
        self.queue.write_buffer(&t.comp_buf, 0, bytemuck::bytes_of(&comp_u));
        run_pass(&mut enc, &self.comp_pipe, target, &t.comp_group, None);
        self.queue.submit(Some(enc.finish()));
    }
}

pub fn fit_size(size: (u32, u32), max: u32) -> (u32, u32) {
    let (w, h, max) = (size.0.max(1), size.1.max(1), max.max(1));
    if w <= max && h <= max {
        return (w, h);
    }
    let k = max as f64 / w.max(h) as f64;
    (((w as f64 * k).floor() as u32).clamp(1, max), ((h as f64 * k).floor() as u32).clamp(1, max))
}

fn quarter_scissor(r: &BlurRect, size: (u32, u32)) -> Option<[u32; 4]> {
    const PAD: f32 = 12.0;
    let x0 = (r.x0 / 4.0 - PAD).floor().max(0.0) as u32;
    let y0 = (r.y0 / 4.0 - PAD).floor().max(0.0) as u32;
    let x1 = ((r.x1 / 4.0 + PAD).ceil().max(0.0) as u32).min(size.0);
    let y1 = ((r.y1 / 4.0 + PAD).ceil().max(0.0) as u32).min(size.1);
    (x1 > x0 && y1 > y0).then(|| [x0, y0, x1 - x0, y1 - y0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_never_exceed_what_the_device_makes() {
        assert_eq!(fit_size((800, 600), 8192), (800, 600));
        assert_eq!(fit_size((0, 0), 8192), (1, 1));
        assert_eq!(fit_size((8720, 4320), 8192), (8192, 4058));
        let (w, h) = fit_size((9000, 4320), 8192);
        assert!(w == 8192 && h <= 8192 && (w as f64 / h as f64 - 9000.0 / 4320.0).abs() < 0.01);
        assert_eq!(fit_size((100, 20000), 8192), (40, 8192));
    }

    #[test]
    fn blur_runs_only_near_the_glass() {
        let r = |x0, y0, x1, y1| BlurRect { x0, y0, x1, y1, radius: 0.0 };
        assert_eq!(quarter_scissor(&r(0., 0., 520., 900.), (490, 225)), Some([0, 0, 142, 225]));
        assert_eq!(quarter_scissor(&r(800., 400., 1000., 440.), (490, 225)), Some([188, 88, 74, 34]));
        assert_eq!(quarter_scissor(&r(3000., 0., 3100., 50.), (490, 225)), None);
    }
}
