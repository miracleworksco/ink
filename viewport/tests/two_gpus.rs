//! wgpu gives the first device of each instance the same id. Skipped (said on stderr) where this machine shows no GPU.
//! One test per program: shaders are counted per process.
use ink_viewport::{Gpu, OpenOptions, SharedGpu, Viewport};
use std::path::Path;
use std::sync::Arc;

fn host_gpu() -> Option<Arc<Gpu>> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        return None;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&Gpu::device_descriptor(&adapter))).ok()?;
    Some(Arc::new(Gpu::from_shared(SharedGpu { device, queue, adapter: Some(adapter), info: None, pipeline_cache: None })))
}

#[test]
fn two_gpus_each_keep_their_pipelines() {
    let (Some(a), Some(b)) = (host_gpu(), host_gpu()) else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/moving.ink");
    let options = OpenOptions { fit: false, ..Default::default() };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut vps = [Viewport::new_in_memory(a, format, (160, 100), 1.0), Viewport::new_in_memory(b, format, (160, 100), 1.0)];
    let mut made = Vec::new();
    for round in 0..2 {
        for vp in vps.iter_mut() {
            let info = if round == 0 { vp.load_ink_with(&file, options.clone()).unwrap() } else { vp.reload().unwrap() };
            let (_, f) = vp.snapshot(4).unwrap();
            assert!(f.is_some());
            let t = std::time::Instant::now();
            while vp.upgrading() {
                assert!(t.elapsed().as_secs() < 60, "the formulas' shader code never came");
                vp.tick(0.0);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            made.push(info.shaders_made);
        }
    }
    assert!(made[0] > 0 && made[1] > 0 && made[2] == 0 && made[3] == 0, "shaders made by open and viewport: {made:?}");
}
