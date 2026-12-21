//! GPU-generated prefiltered HDR Studio Softbox IBL (an `rgba16float` cubemap, 6 roughness mips).
//! Shares `studio_env.wgsl` and preset lighting parameters with `viewport/web/src/studio.ts`.

pub(crate) const ENV_WGSL: &str = include_str!("studio_env.wgsl");

/// A cube face's side at mip 0: mips 128, 64, 32, 16, 8, 4, 2 (`shade.wgsl` `mirrored`'s `r * 6`).
const ENV_SIZE: u32 = 128;
const ENV_MIPS: u32 = 7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum StudioPreset {
    #[default]
    Lightbox = 0,
    Dark = 1,
    Workshop = 2,
}

impl StudioPreset {
    pub const ALL: [StudioPreset; 3] = [StudioPreset::Lightbox, StudioPreset::Dark, StudioPreset::Workshop];

    pub fn id(self) -> u32 {
        self as u32
    }

    pub fn name(self) -> &'static str {
        match self {
            StudioPreset::Lightbox => "Lightbox",
            StudioPreset::Dark => "Dark Studio",
            StudioPreset::Workshop => "Workshop",
        }
    }

    /// Matching parameters for `viewport/web/src/studio.ts` `STUDIO_PRESETS`:
    /// `(sun_az_deg, sun_el_deg, sun_e, exposure, sky_diffuse)`.
    pub fn lighting(self) -> (f32, f32, f32, f32, [f32; 3]) {
        match self {
            StudioPreset::Lightbox => (-48.0, 50.0, 3.7, 0.68, [1.95, 2.02, 2.12]),
            StudioPreset::Dark => (-45.0, 46.0, 3.5, 0.74, [0.62, 0.68, 0.80]),
            StudioPreset::Workshop => (-40.0, 54.0, 3.5, 0.68, [2.02, 1.96, 1.85]),
        }
    }
}

pub(crate) struct StudioEnv {
    _texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) sampler: wgpu::Sampler,
    pipeline: wgpu::ComputePipeline,
    uniform: wgpu::Buffer,
    param_stride: u64,
    pub(crate) preset: StudioPreset,
    pub(crate) bytes: u64,
}

impl StudioEnv {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, preset: StudioPreset) -> Self {
        let pipeline = crate::frame::pipeline(device, "build_env", ENV_WGSL, false, None, true);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio-hdr-ibl"),
            size: wgpu::Extent3d { width: ENV_SIZE, height: ENV_SIZE, depth_or_array_layers: 6 },
            mip_level_count: ENV_MIPS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::Cube), array_layer_count: Some(6), ..Default::default() });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("studio-ibl-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(16);
        let param_stride = 16u64.div_ceil(align) * align;
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("studio-env-params"),
            size: param_stride * ENV_MIPS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bytes = (0..ENV_MIPS).map(|m| ((ENV_SIZE >> m).max(1) as u64).pow(2) * 6 * 8).sum::<u64>() + param_stride * ENV_MIPS as u64;
        let mut env = Self { _texture: texture, view, sampler, pipeline, uniform, param_stride, preset, bytes };
        env.rebuild(device, queue, preset);
        env
    }

    pub(crate) fn rebuild(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, preset: StudioPreset) {
        self.preset = preset;
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rebuild-studio-env") });
        let layout = self.pipeline.get_bind_group_layout(0);
        for mip in 0..ENV_MIPS {
            let w = (ENV_SIZE >> mip).max(1);
            let rough = mip as f32 / (ENV_MIPS - 1) as f32;
            let params: [u32; 4] = [w, w, preset.id(), rough.to_bits()];
            let offset = mip as u64 * self.param_stride;
            queue.write_buffer(&self.uniform, offset, bytemuck::cast_slice(&params));
            let mip_view = self._texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_mip_level: mip,
                mip_level_count: Some(1),
                array_layer_count: Some(6),
                ..Default::default()
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.uniform, offset, size: wgpu::BufferSize::new(16) }),
                    },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&mip_view) },
                ],
            });
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(w.div_ceil(8), w.div_ceil(8), 6);
        }
        queue.submit([enc.finish()]);
    }
}

#[cfg(test)]
mod tests {
    /// `studio_env.wgsl`'s `cube_dir` is the exact inverse of the hardware's
    /// cube lookup: the built mip 0, sampled at many directions, is the studio
    /// there (a face flipped or swapped would mirror its softboxes elsewhere).
    #[test]
    fn the_cubemap_reads_back_the_studio_where_it_was_written() {
        let _gpu = crate::gpu_test_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            eprintln!("SKIPPED: no GPU here");
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        const N: u32 = 4096;
        let check = r#"
@group(0) @binding(2) var env: texture_cube<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var<storage, read_write> out: array<vec4f>;
@compute @workgroup_size(64)
fn check(@builtin(global_invocation_id) id: vec3u) {
  // (A Fibonacci sphere: every direction's neighbourhood alike.)
  let z = 1.0 - (f32(id.x) + 0.5) * (2.0 / 4096.0);
  let r = sqrt(1.0 - z * z);
  let a = f32(id.x) * 2.39996323;
  let d = vec3f(r * cos(a), r * sin(a), z);
  out[2u * id.x] = vec4f(textureSampleLevel(env, samp, d, 0.0).rgb, 0.0);
  out[2u * id.x + 1u] = vec4f(eval_studio(d, 0u), 0.0);
}
"#;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl((super::ENV_WGSL.to_string() + check).into()) });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("check"),
            compilation_options: Default::default(),
            cache: None,
        });
        let env = super::StudioEnv::new(&device, &queue, super::StudioPreset::Lightbox);
        let bytes = u64::from(N) * 32;
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&env.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&env.sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: out.as_entire_binding() },
            ],
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(N / 64, 1, 1);
        }
        queue.submit([enc.finish()]);
        let v: Vec<[f32; 4]> = bytemuck::cast_slice(&crate::readback::read(&device, &queue, &out, 0, bytes)).to_vec();
        // Off by the texels' blur only: a sharp softbox edge a texel wide.
        let (mut off, mut all) = (0.0f64, 0.0f64);
        for p in v.chunks(2) {
            off += (0..3).map(|k| f64::from((p[0][k] - p[1][k]).abs())).sum::<f64>();
            all += (0..3).map(|k| f64::from(p[1][k])).sum::<f64>();
        }
        assert!(off / all < 0.02, "the cubemap reads back {:.1}% off the studio", 100.0 * off / all);
    }
}
