use crate::viewer::nav;
use crate::viewer::shade::Axes;

pub const ARROWS: &str = include_str!("arrows.wgsl");

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrow {
    pub origin: [f64; 3],
    pub vector: [f64; 3],
    pub color: [f32; 3],
}

pub fn sanitize(arrows: &[Arrow]) -> Vec<Arrow> {
    let single = |v: f64| (v as f32).is_finite();
    arrows
        .iter()
        .filter(|a| a.origin.iter().chain(&a.vector).all(|&v| single(v)) && a.color.iter().all(|c| c.is_finite()))
        .filter(|a| (0..3).all(|k| single(a.origin[k] + a.vector[k])))
        .filter(|a| {
            let len = nav::len(a.vector);
            single(len) && ((0.01 * len) as f32).is_normal()
        })
        .map(|a| Arrow { color: a.color.map(|c| c.clamp(0.0, 1.0)), ..*a })
        .collect()
}

fn four(v: [f64; 3], w: f64) -> [f32; 4] {
    [v[0] as f32, v[1] as f32, v[2] as f32, w as f32]
}

/// A tube renderer's view (arrows.wgsl, polylines.wgsl): the window, its eye's axes and lens, the
/// picture's jitter; `fwd`'s fourth word is `time_s`.
pub(crate) fn tube_view((w, h): (u32, u32), wants_light: bool, [_, right, up, fwd]: Axes, scale: f64, seen_jitter: (f64, f64), time_s: f64) -> [[f32; 4]; 5] {
    let aspect = w as f64 / h as f64;
    [[w as f32, h as f32, wants_light as u32 as f32, NEAR], four(right, aspect * scale), four(up, scale), four(fwd, time_s), [seen_jitter.0 as f32, seen_jitter.1 as f32, 0.0, 0.0]]
}

pub(crate) fn buffer_entry(binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None }
}

/// A tube renderer's two pipelines: the nearest depth of each pixel, then the colour of the tube
/// nearest there. Vertices are a ring's (one `vec4f`), instances four `vec4f`s.
pub(crate) fn tube_pipelines(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    samples: u32,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> [wgpu::RenderPipeline; 2] {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
    let attr = |offset: u64, shader_location: u32| wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset, shader_location };
    let ring = [attr(0, 0)];
    let record = [attr(0, 1), attr(16, 2), attr(32, 3), attr(48, 4)];
    let buffers = [
        Some(wgpu::VertexBufferLayout { array_stride: 16, step_mode: wgpu::VertexStepMode::Vertex, attributes: &ring }),
        Some(wgpu::VertexBufferLayout { array_stride: size_of::<Instance>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &record }),
    ];
    let make = |label: &str, writes: bool, compare: wgpu::CompareFunction, target: wgpu::ColorTargetState| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &buffers },
            primitive: wgpu::PrimitiveState { cull_mode: Some(wgpu::Face::Back), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(writes),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
            fragment: Some(wgpu::FragmentState { module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(target)] }),
            multiview_mask: None,
            cache: None,
        })
    };
    [
        make(&format!("{label}' depth"), true, wgpu::CompareFunction::Greater, wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::empty() }),
        make(label, false, wgpu::CompareFunction::Equal, wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL }),
    ]
}

const SEGMENTS: usize = 16;
pub const NEAR: f32 = 1e-3;
pub(crate) const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const VIEW_BYTES: u64 = 80;

fn mesh() -> Vec<[f32; 4]> {
    let at = |i: usize| {
        let a = std::f32::consts::TAU * i as f32 / SEGMENTS as f32;
        (a.cos(), a.sin())
    };
    let v = |(x, y): (f32, f32), ring: u32| [x, y, ring as f32, 0.0];
    let mut m = Vec::with_capacity(SEGMENTS * 15);
    for i in 0..SEGMENTS {
        let (a, b) = (at(i), at(i + 1));
        let h = std::f32::consts::TAU * (i as f32 + 0.5) / SEGMENTS as f32;
        let mid = (h.cos(), h.sin());
        m.extend([v(a, 0), v(b, 0), v(a, 1), v(b, 0), v(b, 1), v(a, 1)]);
        m.extend([v((0.0, 0.0), 2), v(b, 2), v(a, 2)]);
        m.extend([v((0.0, 0.0), 3), v(b, 3), v(a, 3)]);
        m.extend([v(a, 4), v(b, 4), v(mid, 5)]);
    }
    m
}

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug, PartialEq)]
struct Instance {
    tail: [f32; 4],
    dir: [f32; 4],
    side: [f32; 4],
    color: [f32; 4],
}

fn instances(arrows: &[Arrow], eye: [f64; 3]) -> Vec<Instance> {
    let longest = arrows.iter().map(|a| nav::len(a.vector)).fold(0.0, f64::max);
    arrows
        .iter()
        .map(|a| {
            let len = nav::len(a.vector);
            let dir = a.vector.map(|v| v / len);
            let r = (0.035 * len).clamp(0.010 * longest, 0.022 * longest).min(0.25 * len);
            let head = (4.5 * r).min(0.5 * len);
            let k = (0..3).min_by(|&i, &j| dir[i].abs().total_cmp(&dir[j].abs())).unwrap();
            let mut axis = [0.0; 3];
            axis[k] = 1.0;
            let c = [dir[1] * axis[2] - dir[2] * axis[1], dir[2] * axis[0] - dir[0] * axis[2], dir[0] * axis[1] - dir[1] * axis[0]];
            let side = c.map(|v| v / nav::len(c));
            let i = Instance { tail: four(nav::sub(a.origin, eye), len), dir: four(dir, r), side: four(side, head), color: [a.color[0], a.color[1], a.color[2], (2.2 * r) as f32] };
            let all = [i.tail, i.dir, i.side, i.color];
            if all.iter().flatten().all(|v| v.is_finite()) { i } else { bytemuck::Zeroable::zeroed() }
        })
        .collect()
}

pub struct Arrows {
    nearest: wgpu::RenderPipeline,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    view: wgpu::Buffer,
    mesh: wgpu::Buffer,
    vertices: u32,
    list: Vec<Arrow>,
    records: Option<wgpu::Buffer>,
    written: Option<[f64; 3]>,
    group: Option<wgpu::BindGroup>,
    depth: Option<wgpu::TextureView>,
    refused: Option<String>,
    wants_light: bool,
}

impl Arrows {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Arrows {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("arrows"), source: wgpu::ShaderSource::Wgsl(ARROWS.into()) });
        let entry = buffer_entry;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("arrows"),
            entries: &[
                entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Uniform),
                entry(2, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Storage { read_only: true }),
            ],
        });
        let [nearest, pipeline] = tube_pipelines(device, "arrows", &module, &layout, 1, format, Some(wgpu::BlendState::ALPHA_BLENDING));
        let m = mesh();
        let mesh = crate::readback::upload(device, queue, "arrow", bytemuck::cast_slice(&m), wgpu::BufferUsages::VERTEX);
        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arrows' view"),
            size: VIEW_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Arrows {
            nearest,
            pipeline,
            layout,
            view,
            mesh,
            vertices: m.len() as u32,
            list: Vec::new(),
            records: None,
            written: None,
            group: None,
            depth: None,
            refused: None,
            wants_light: format.is_srgb(),
        }
    }

    pub fn list(&self) -> &[Arrow] {
        &self.list
    }

    pub fn set(&mut self, arrows: &[Arrow]) -> bool {
        let list = sanitize(arrows);
        if list == self.list {
            return false;
        }
        if list.is_empty() {
            (self.records, self.depth) = (None, None);
        }
        (self.list, self.written, self.refused) = (list, None, None);
        true
    }

    pub fn bytes(&self) -> u64 {
        let depth = self.depth.as_ref().map_or(0, |d| {
            let s = d.texture().size();
            4 * s.width as u64 * s.height as u64
        });
        self.records.as_ref().map_or(0, wgpu::Buffer::size) + depth
    }

    pub fn shown(&self) -> bool {
        !self.list.is_empty() && self.group.is_some()
    }

    pub fn bind(&mut self, device: &wgpu::Device, cam: &wgpu::Buffer, seen: &wgpu::Buffer, buffers_changed: bool) {
        if !buffers_changed && self.group.is_some() {
            return;
        }
        self.group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("arrows"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.view.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: cam.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: seen.as_entire_binding() },
            ],
        }));
    }

    pub fn unbind(&mut self) {
        self.group = None;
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
    ) -> Option<String> {
        if !self.shown() || w == 0 || h == 0 {
            return None;
        }
        if let Err(why) = self.make_room(device, (w, h)) {
            let new = self.refused.as_ref() != Some(&why);
            self.refused = Some(why.clone());
            return new.then_some(why);
        }
        self.refused = None;
        let bytes = (self.list.len() * size_of::<Instance>()) as u64;
        let records = self.records.as_ref().unwrap();
        let eye = now[0];
        if self.written != Some(eye) {
            queue.write_buffer(records, 0, bytemuck::cast_slice(&instances(&self.list, eye)));
            self.written = Some(eye);
        }
        queue.write_buffer(&self.view, 0, bytemuck::cast_slice(&tube_view((w, h), self.wants_light, now, scale, seen_jitter, 0.0)));
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("arrows"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: self.depth.as_ref().unwrap(),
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
        for pipeline in [&self.nearest, &self.pipeline] {
            pass.set_pipeline(pipeline);
            pass.draw(0..self.vertices, 0..self.list.len() as u32);
        }
        None
    }

    fn make_room(&mut self, device: &wgpu::Device, (w, h): (u32, u32)) -> Result<(), String> {
        let bytes = (self.list.len() * size_of::<Instance>()) as u64;
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let grow = self.records.as_ref().is_none_or(|b| b.size() < bytes);
        let resize = self.depth.as_ref().is_none_or(|d| d.texture().size() != size);
        if !grow && !resize {
            return Ok(());
        }
        let limits = device.limits();
        if grow && bytes > limits.max_buffer_size {
            return Err(format!("{} arrows: {bytes} bytes of records exceed max_buffer_size ({})", self.list.len(), limits.max_buffer_size));
        }
        if resize && w.max(h) > limits.max_texture_dimension_2d {
            return Err(format!("the arrows' depth, {w} by {h}, exceeds max_texture_dimension_2d ({})", limits.max_texture_dimension_2d));
        }
        let (records, depth) = crate::readback::gpu_errors(device, || {
            let records = grow.then(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("arrows"),
                    size: bytes,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            });
            let depth = resize.then(|| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("arrows' depth"),
                        size,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: DEPTH,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            });
            Ok((records, depth))
        })
        .map_err(|why| format!("making room for {} arrows at {w} by {h}: {why}", self.list.len()))?;
        if records.is_some() {
            (self.records, self.written) = (records, None);
        }
        if depth.is_some() {
            self.depth = depth;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrow(origin: [f64; 3], vector: [f64; 3], color: [f32; 3]) -> Arrow {
        Arrow { origin, vector, color }
    }

    #[test]
    fn arrows_that_cannot_be_drawn_are_dropped_and_colours_clamped() {
        let good = arrow([1.0, 2.0, 3.0], [0.0, 0.0, 5.0], [0.2, 0.4, 0.6]);
        let given = [
            good,
            arrow([f64::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0; 3]),
            arrow([0.0; 3], [f64::INFINITY, 0.0, 0.0], [1.0; 3]),
            arrow([0.0; 3], [1.0, 0.0, 0.0], [f32::NAN, 0.0, 0.0]),
            arrow([0.0; 3], [0.0, 0.0, 0.0], [1.0; 3]),
            arrow([0.0; 3], [-0.0, 0.0, 0.0], [1.0; 3]),
            arrow([1e300, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0; 3]),
            arrow([0.0; 3], [3e38, 3e38, 0.0], [1.0; 3]),
            arrow([0.0; 3], [1e-50, 0.0, 0.0], [1.0; 3]),
            arrow([0.0; 3], [1e-44, 0.0, 0.0], [1.0; 3]),
            arrow([3e38, 0.0, 0.0], [1e38, 0.0, 0.0], [1.0; 3]),
            arrow([0.0; 3], [0.0, -2.0, 0.0], [-1.0, 0.5, 7.0]),
        ];
        assert_eq!(sanitize(&given), [good, arrow([0.0; 3], [0.0, -2.0, 0.0], [0.0, 0.5, 1.0])]);
    }

    fn placed(m: [f32; 4], i: &Instance) -> [f32; 3] {
        let (len, r, head, hr) = (i.tail[3], i.dir[3], i.side[3], i.color[3]);
        let (z, rad) = match m[2] as u32 {
            0 | 2 => (0.0, r),
            1 => (len - head, r),
            3 | 4 => (len - head, hr),
            _ => (len, 0.0),
        };
        let (d, s) = ([i.dir[0], i.dir[1], i.dir[2]], [i.side[0], i.side[1], i.side[2]]);
        let a = cross(d, s);
        std::array::from_fn(|k| i.tail[k] + s[k] * m[0] * rad + a[k] * m[1] * rad + d[k] * z)
    }

    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    }

    #[test]
    fn every_face_turns_outwards_so_culling_keeps_the_near_ones() {
        let m = mesh();
        assert_eq!(m.len(), SEGMENTS * 15);
        for vector in [[0.0, 0.0, 10.0], [3.0, -4.0, 1.0], [-1.0, 0.0, 0.0]] {
            let i = instances(&[arrow([5.0, 5.0, 5.0], vector, [1.0; 3])], [0.0; 3])[0];
            let centre: [f32; 3] = std::array::from_fn(|k| i.tail[k] + i.dir[k] * 0.5 * (i.tail[3] - i.side[3]));
            let tip_side: [f32; 3] = std::array::from_fn(|k| i.tail[k] + i.dir[k] * (i.tail[3] - 0.5 * i.side[3]));
            for t in m.chunks(3) {
                let [a, b, c] = [placed(t[0], &i), placed(t[1], &i), placed(t[2], &i)];
                let n = cross(std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
                let inside = if t[0][2] >= 4.0 || (t[0][2] == 3.0) { tip_side } else { centre };
                let mid: [f32; 3] = std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0 - inside[k]);
                assert!((0..3).map(|k| n[k] * mid[k]).sum::<f32>() > 0.0, "{vector:?}: {t:?}");
            }
        }
    }

    #[test]
    fn a_short_arrow_among_long_ones_keeps_a_shaft_and_a_head() {
        let long = arrow([0.0; 3], [100.0, 0.0, 0.0], [1.0; 3]);
        let short = arrow([0.0; 3], [0.0, 5.0, 0.0], [1.0; 3]);
        let alone = instances(&[long], [0.0; 3])[0];
        let [l, s] = instances(&[long, short], [0.0; 3])[..] else { panic!() };
        assert_eq!(l, alone, "the longest arrow's shape is its own");
        assert!((l.dir[3] - 2.2).abs() < 1e-4 && (l.side[3] - 9.9).abs() < 1e-3);
        assert!((s.dir[3] - 1.0).abs() < 1e-5 && s.side[3] <= 2.5 && s.color[3] > s.dir[3]);
        let far = instances(&[arrow([1e9 + 0.25, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0; 3])], [1e9, 0.0, 0.0])[0];
        assert_eq!(far.tail[0], 0.25);
        let beyond = instances(&[arrow([3e38, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0; 3])], [-3e38, 0.0, 0.0])[0];
        assert_eq!(beyond, bytemuck::Zeroable::zeroed());
    }
}
