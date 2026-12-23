//! The floor's ambient shade: a small map of the floor under the model, made when a part moves
//! (never per picture: it is the same from every eye) and read by the shade (shade.wgsl `//G:`).
//! Three passes: `ground_cast` (ground.wgsl: two rays a texel, the scene's own walk, so its pass
//! is the scene's and `Passes` makes it), then `ground_gather` and `ground_smooth` (ground_ao.wgsl:
//! no rays). Mirrors `viewport/web/src/ground.ts`, whose shaders these are.

pub(crate) const AO_WGSL: &str = include_str!("ground_ao.wgsl");

/// The map's side, texels: 256 x 256 of 8 bytes, twice (0.5 MiB each).
const GROUND_SIZE: u32 = 256;

pub(crate) struct GroundShade {
    _map_tex: wgpu::Texture,
    _rough_tex: wgpu::Texture,
    /// The map: what `ground_cast` writes (each texel's slab, binding 31) and, when `bake` is done,
    /// what the shade reads (the floor's shade there, 0 to 1, binding 30). One texture for both: the
    /// slabs are no use once gathered.
    pub(crate) map_view: wgpu::TextureView,
    /// The map's place on the floor (binding 33; ground.wgsl `Ground`).
    pub(crate) place_buf: wgpu::Buffer,
    /// How far each texel's rays went to the nearest body that never moves (binding 34; ground.wgsl
    /// `GroundHits`): a map made again as parts move walks those that do alone.
    pub(crate) hits: wgpu::Buffer,
    gather: wgpu::ComputePipeline,
    smooth: wgpu::ComputePipeline,
    gather_group: wgpu::BindGroup,
    smooth_group: wgpu::BindGroup,
    pub(crate) bytes: u64,
}

impl GroundShade {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let tex = |label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: GROUND_SIZE, height: GROUND_SIZE, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        // (A new texture reads as zeros: no shade until the first map is made.)
        let (map_tex, rough_tex) = (tex("ground-map"), tex("ground-rough"));
        let map_view = map_tex.create_view(&Default::default());
        let rough_view = rough_tex.create_view(&Default::default());
        let place_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ground-place"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // (A map of some size before the first is laid: the shade divides by it.)
        queue.write_buffer(&place_buf, 0, bytemuck::cast_slice(&[0.0f32, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]));
        let hits_bytes = u64::from(GROUND_SIZE).pow(2) * 12;
        let hits = device.create_buffer(&wgpu::BufferDescriptor { label: Some("ground-hits"), size: hits_bytes, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        let mut pipes = crate::frame::pipelines(device, &["ground_gather", "ground_smooth"], AO_WGSL, false, None, true).into_iter();
        let (gather, smooth) = (pipes.next().unwrap(), pipes.next().unwrap());
        let group = |pipeline: &wgpu::ComputePipeline, from: &wgpu::TextureView, to: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(from) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(to) },
                ],
            })
        };
        let gather_group = group(&gather, &map_view, &rough_view);
        let smooth_group = group(&smooth, &rough_view, &map_view);
        let bytes = 2 * u64::from(GROUND_SIZE).pow(2) * 8 + 32 + hits_bytes;
        Self { _map_tex: map_tex, _rough_tex: rough_tex, map_view, place_buf, hits, gather, smooth, gather_group, smooth_group, bytes }
    }

    /// The map laid over a model of bounds `lo`..`hi` (mm), its floor at `lo[2]`: the model's
    /// footprint and, each way beyond it, as far as its shade reaches (about its height, held
    /// between a quarter of the footprint and all of it). `reuse`: nothing but the bodies that move
    /// has changed since the last (`hits`).
    pub(crate) fn place(&self, queue: &wgpu::Queue, lo: [f32; 3], hi: [f32; 3], reuse: bool) {
        let side = 0.5 * (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-3);
        let tall = (hi[2] - lo[2]).max(0.0);
        let half = 1.05 * side + tall.max(0.25 * side).min(side);
        queue.write_buffer(&self.place_buf, 0, bytemuck::cast_slice(&[0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), half, lo[2], f32::from(reuse), 0.0, 0.0, 0.0]));
    }

    /// The map made again: `cast` is the scene's `ground_cast`, bound.
    pub(crate) fn bake<'a>(
        &self,
        enc: &mut wgpu::CommandEncoder,
        cast: &wgpu::ComputePipeline,
        cast_group: &wgpu::BindGroup,
        clock: &dyn Fn() -> Option<wgpu::ComputePassTimestampWrites<'a>>,
    ) {
        let groups = GROUND_SIZE.div_ceil(8);
        for (label, pipeline, group) in
            [("ground-cast", cast, cast_group), ("ground-gather", &self.gather, &self.gather_group), ("ground-smooth", &self.smooth, &self.smooth_group)]
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(label), timestamp_writes: clock() });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(groups, groups, 1);
        }
    }
}
