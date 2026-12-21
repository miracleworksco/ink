//! This machine's GPU as a host app opens it; none on a CPU adapter.
#![allow(dead_code)]
use ink_viewport::{Gpu, SharedGpu};
use std::sync::Arc;

pub fn hardware_adapter() -> Option<wgpu::Adapter> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
    (adapter.get_info().device_type != wgpu::DeviceType::Cpu).then_some(adapter)
}

/// A new device each call.
pub fn host_gpu() -> Option<Arc<Gpu>> {
    let adapter = hardware_adapter()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Gpu::device_descriptor(&adapter))).ok()?;
    Some(Arc::new(Gpu::from_shared(SharedGpu { device, queue, adapter: Some(adapter), info: None, pipeline_cache: None })))
}
