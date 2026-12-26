//! Orbit changes six words of each instance. Write just those into queue
//! staging memory. Submit the scatter with the camera writes so even a host
//! that discards its frame encoder leaves the camera and instances in sync.

use super::Passes;
use crate::scene::{GpuInst, Scene, eye_in_body};
use std::mem::offset_of;

// eye_update.wgsl
const _: () = {
    assert!(size_of::<GpuInst>() == 44 * 4);
    assert!(offset_of!(GpuInst, m) == 0);
    assert!(offset_of!(GpuInst, s) == 24 * 4);
};
const ORIGIN_BYTES: usize = 24;

pub(super) struct EyeUpdate {
    pub(super) origins: wgpu::Buffer,
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    groups: u32,
}

impl Passes {
    pub(crate) fn prepare_eye_updates(&mut self) {
        let count = self.inst.size() as usize / size_of::<GpuInst>();
        // Avoid scheduling workers and a dispatch for small uploads.
        if count < 32_768 || count.div_ceil(64) as u64 > u64::from(self.device.limits().max_compute_workgroups_per_dimension) {
            return;
        }
        let device = &self.device;
        let pipeline = crate::frame::pipeline(device, "update_eye", include_str!("eye_update.wgsl"), self.checked, None, true);
        // Smaller than the instance binding. Neither buffer changes on resize.
        let origins = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("the eye in each body"),
            size: (count * ORIGIN_BYTES) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: origins.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: self.inst.as_entire_binding() }],
        });
        self.eye_update = Some(EyeUpdate { origins, pipeline, group, groups: count.div_ceil(64) as u32 });
        self.count_bytes();
    }
}

impl EyeUpdate {
    pub(super) fn write(&self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene, eye: [f64; 3]) -> bool {
        let Some(mut view) = queue.write_buffer_with(&self.origins, 0, self.origins.size().try_into().unwrap()) else { return false };
        let (out, _) = view.slice(..).into_chunks::<ORIGIN_BYTES>();
        pack(out, &scene.to_body, eye);
        drop(view);
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.dispatch_workgroups(self.groups, 1, 1);
        }
        queue.submit([enc.finish()]);
        true
    }
}

// Split the write-only mapping into disjoint spans. The last partial span
// stays on the calling thread. No CPU array to retain or copy to the queue.
fn pack(out: wgpu::WriteOnly<'_, [[u8; ORIGIN_BYTES]]>, bodies: &[([f64; 12], [f64; 3], [f64; 3])], eye: [f64; 3]) {
    const CHUNK: usize = 4096;
    assert_eq!(out.len(), bodies.len());
    let (blocks, last) = out.into_chunks::<CHUNK>();
    let (src, tail) = bodies.as_chunks::<CHUNK>();
    let origin = |body| bytemuck::cast(eye_in_body(body, eye));
    rayon::in_place_scope(|scope| {
        for (block, chunk) in blocks.into_iter().zip(src) {
            scope.spawn(move |_| wgpu::WriteOnly::from(block).write_iter(chunk.iter().map(origin)));
        }
        last.write_iter(tail.iter().map(origin));
    });
}

#[test]
fn packed_origins_keep_both_halves_across_worker_boundaries() {
    let eye = [1.0e9 + 0.125, -2.0, 3.0];
    let bodies: Vec<_> = (0..8195).map(|i| ([1., 0., 0., i as f64, 0., 0., -1., 0., 0., 1., 0., 0.], [2., 3., 5.], [1., 7., 3.])).collect();
    let mut bytes = vec![[0; ORIGIN_BYTES]; bodies.len()];
    pack(wgpu::WriteOnly::from_mut(&mut bytes[..]), &bodies, eye);
    for (i, packed) in bytes.into_iter().enumerate() {
        let want = [eye[0] + i as f64 - 2., -6. / 7., -7. / 3.].map(|v| [v as f32, (v - v as f32 as f64) as f32]);
        assert_eq!(packed, bytemuck::cast::<_, [u8; ORIGIN_BYTES]>(want));
    }
}
