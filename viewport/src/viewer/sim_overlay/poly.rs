//! 3D polylines (streamlines, swept paths, witness calipers) as 4x MSAA lit tubes: a depth
//! prepass, the equal-depth colour, then a premultiplied composite over the picture.

use super::POLYLINES_WGSL;
use crate::viewer::arrows::{DEPTH, buffer_entry, tube_pipelines, tube_view};
use crate::viewer::shade::Axes;

const COMPOSITE_WGSL: &str = r#"
@group(0) @binding(0) var poly_tex: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  return textureLoad(poly_tex, vec2i(pos.xy), 0);
}
"#;

const MSAA: u32 = 4;
const SEGMENTS: usize = 16;

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug)]
struct PolyInstance {
    p0: [f32; 4],
    p1: [f32; 4],
    c0: [f32; 4],
    c1: [f32; 4],
}

/// One tube segment from `a` to `b` (mm), coloured `c0` to `c1`, at arc length `s0..s1` along its line.
#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub c0: [f32; 3],
    pub c1: [f32; 3],
    pub radius: f32,
    pub s0: f32,
    pub s1: f32,
    pub flags: u32,
}

fn mesh() -> Vec<[f32; 4]> {
    let at = |i: usize| {
        let a = std::f32::consts::TAU * i as f32 / SEGMENTS as f32;
        (a.cos(), a.sin())
    };
    let mut m = Vec::with_capacity(SEGMENTS * 6);
    for i in 0..SEGMENTS {
        let (a, b) = (at(i), at(i + 1));
        m.extend([[a.0, a.1, 0.0, 0.0], [b.0, b.1, 0.0, 0.0], [a.0, a.1, 1.0, 0.0], [b.0, b.1, 0.0, 0.0], [b.0, b.1, 1.0, 0.0], [a.0, a.1, 1.0, 0.0]]);
    }
    m
}

/// The window-sized targets: 4x depth, 4x colour, and the 1x colour they resolve to (and its
/// binding for the composite).
struct Targets {
    depth: wgpu::TextureView,
    msaa: wgpu::TextureView,
    resolve: wgpu::TextureView,
    composite: wgpu::BindGroup,
    size: wgpu::Extent3d,
}

pub(super) struct Polylines {
    nearest: wgpu::RenderPipeline,
    pipeline: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    view: wgpu::Buffer,
    mesh: wgpu::Buffer,
    vertices: u32,
    records: Option<wgpu::Buffer>,
    group: Option<wgpu::BindGroup>,
    targets: Option<Targets>,
    written: Option<[f64; 3]>,
    format: wgpu::TextureFormat,
    wants_light: bool,
    pub segments: Vec<Segment>,
}

impl Polylines {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Polylines {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("polylines"), source: wgpu::ShaderSource::Wgsl(POLYLINES_WGSL.into()) });
        let (uniform, storage) = (wgpu::BufferBindingType::Uniform, wgpu::BufferBindingType::Storage { read_only: true });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("polylines"),
            entries: &[
                buffer_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform),
                buffer_entry(1, wgpu::ShaderStages::FRAGMENT, uniform),
                buffer_entry(2, wgpu::ShaderStages::FRAGMENT, storage),
                buffer_entry(3, wgpu::ShaderStages::FRAGMENT, uniform),
                buffer_entry(4, wgpu::ShaderStages::FRAGMENT, storage),
            ],
        });
        let [nearest, pipeline] = tube_pipelines(device, "polylines", &module, &layout, MSAA, format, None);
        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let composite = crate::viewer::shade::fullscreen(device, "polylines-comp", COMPOSITE_WGSL, wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL });
        let m = mesh();
        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("poly-view"),
            size: 80,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Polylines {
            nearest,
            pipeline,
            composite,
            layout,
            view,
            mesh: crate::readback::upload(device, queue, "poly-mesh", bytemuck::cast_slice(&m), wgpu::BufferUsages::VERTEX),
            vertices: m.len() as u32,
            records: None,
            group: None,
            targets: None,
            written: None,
            format,
            wants_light: format.is_srgb(),
            segments: Vec::new(),
        }
    }

    pub fn bytes(&self) -> u64 {
        // 4x depth + 4x color + 1x resolve = 9 * 4 bytes per pixel
        let targets = self.targets.as_ref().map_or(0, |t| 9 * 4 * u64::from(t.size.width) * u64::from(t.size.height));
        self.records.as_ref().map_or(0, wgpu::Buffer::size) + targets
    }

    /// Drop the segments and what holds them on the GPU.
    pub fn clear(&mut self) {
        self.segments.clear();
        (self.records, self.targets) = (None, None);
    }

    /// The segments changed: write them again before the next draw.
    pub fn rewrite(&mut self) {
        self.written = None;
    }

    pub fn bind(&mut self, device: &wgpu::Device, cam: &wgpu::Buffer, seen: &wgpu::Buffer, lit: &wgpu::Buffer, veil: &wgpu::Buffer, again: bool) {
        if !again && self.group.is_some() {
            return;
        }
        self.group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("polylines"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.view.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: cam.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: seen.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: lit.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: veil.as_entire_binding() },
            ],
        }));
    }

    pub fn unbind(&mut self) {
        self.group = None;
    }

    fn make_room(&mut self, device: &wgpu::Device, size: wgpu::Extent3d) {
        let bytes = (self.segments.len() * size_of::<PolyInstance>()) as u64;
        if self.records.as_ref().is_none_or(|b| b.size() < bytes) {
            self.records = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("poly-records"),
                size: bytes.next_power_of_two().max(64),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.written = None;
        }
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let texture = |label, sample_count, format, usage| {
            let desc =
                wgpu::TextureDescriptor { label: Some(label), size, mip_level_count: 1, sample_count, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] };
            device.create_texture(&desc).create_view(&Default::default())
        };
        let target = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let resolve = texture("poly-resolve", 1, self.format, target | wgpu::TextureUsages::TEXTURE_BINDING);
        self.targets = Some(Targets {
            depth: texture("poly-depth", MSAA, DEPTH, target),
            msaa: texture("poly-msaa", MSAA, self.format, target),
            composite: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("polylines-comp"),
                layout: &self.composite.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&resolve) }],
            }),
            resolve,
            size,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        (w, h): (u32, u32),
        now: Axes,
        scale: f64,
        seen_jitter: (f64, f64),
        time_s: f64,
    ) {
        if self.segments.is_empty() || self.group.is_none() || w == 0 || h == 0 {
            return;
        }
        self.make_room(device, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
        let bytes = (self.segments.len() * size_of::<PolyInstance>()) as u64;
        let records = self.records.as_ref().unwrap();
        let eye = now[0];
        if self.written != Some(eye) {
            let rel = |p: [f32; 3], w: f32| [(f64::from(p[0]) - eye[0]) as f32, (f64::from(p[1]) - eye[1]) as f32, (f64::from(p[2]) - eye[2]) as f32, w];
            let insts: Vec<PolyInstance> = self
                .segments
                .iter()
                .map(|s| PolyInstance { p0: rel(s.a, s.radius), p1: rel(s.b, s.s0), c0: [s.c0[0], s.c0[1], s.c0[2], s.s1], c1: [s.c1[0], s.c1[1], s.c1[2], s.flags as f32] })
                .collect();
            queue.write_buffer(records, 0, bytemuck::cast_slice(&insts));
            self.written = Some(eye);
        }
        queue.write_buffer(&self.view, 0, bytemuck::cast_slice(&tube_view((w, h), self.wants_light, now, scale, seen_jitter, time_s)));

        let t = self.targets.as_ref().unwrap();
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("polylines"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &t.msaa,
                depth_slice: None,
                resolve_target: Some(&t.resolve),
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Discard },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &t.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, self.group.as_ref().unwrap(), &[]);
        pass.set_vertex_buffer(0, self.mesh.slice(..));
        pass.set_vertex_buffer(1, records.slice(..bytes));
        for pipe in [&self.nearest, &self.pipeline] {
            pass.set_pipeline(pipe);
            pass.draw(0..self.vertices, 0..self.segments.len() as u32);
        }
        drop(pass);
        let mut comp = crate::viewer::shade::over(enc, target, "polylines-comp", wgpu::LoadOp::Load, None);
        comp.set_pipeline(&self.composite);
        comp.set_bind_group(0, &t.composite, &[]);
        comp.draw(0..3, 0..1);
    }
}
