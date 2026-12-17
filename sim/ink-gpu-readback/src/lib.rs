//! Reading back what the GPU wrote: the barrier wgpu leaves out.
//!
//! In Vulkan, waiting for a fence or semaphore does not make the device's
//! writes visible to the host: a memory barrier to the host's reads
//! (destination stage HOST, access HOST_READ) must come first. The
//! specification says so in its Synchronization chapter (Fences: "Signaling
//! a fence and waiting on the host does not guarantee that the results of
//! memory accesses will be visible to the host ... A memory barrier or other
//! memory dependency must be used to guarantee this"). wgpu 30 records no
//! such barrier when a buffer is mapped for reading (gfx-rs/wgpu#9306), and
//! NVIDIA's driver on a GB10 (DGX Spark) then lets the first words the host
//! reads be what the buffer held before the copy. Most drivers make the
//! writes visible anyway; Metal's mapping needs nothing, and there this
//! records nothing.
//!
//! The barrier goes in a submission of its own, made just before the map,
//! which also uses each buffer to be mapped (a clear of no bytes): wgpu
//! completes a map only once the last submission using its buffer is done,
//! so a completed map has had the barrier, whichever submission wrote the
//! buffer. (wgpu lets raw Vulkan commands into an encoder of their own
//! only, never after a copy in the same one.)
//!
//! Remove this, and its calls, once the wgpu used here records the barrier
//! itself (gfx-rs/wgpu#9306 fixed).

use std::cell::Cell;

thread_local! {
    /// Barriers recorded into a Vulkan command buffer by `make_host_visible`
    /// on this thread.
    static RECORDED: Cell<u64> = const { Cell::new(0) };
}

/// Makes everything submitted to `queue` so far visible to the host's reads
/// of `buffers`, to be mapped for reading next: their maps complete only
/// after the barrier has run. On a backend other than Vulkan, only the
/// buffers' (empty) use.
pub fn make_host_visible(device: &wgpu::Device, queue: &wgpu::Queue, buffers: &[&wgpu::Buffer]) {
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("the host reads next") });
    for b in buffers {
        enc.clear_buffer(b, 0, Some(0));
    }
    queue.submit(std::iter::once(enc.finish()).chain(barrier(device)));
}

/// The barriers `make_host_visible` has recorded into a Vulkan command
/// buffer on this thread (for tests: the fault the barrier prevents takes a
/// GB10 and about a million reads to show).
pub fn barriers_recorded() -> u64 {
    RECORDED.with(|r| r.get())
}

/// Whether `device` runs on wgpu's Vulkan backend: the one that needs the
/// barrier.
#[cfg(not(target_vendor = "apple"))]
pub fn is_vulkan(device: &wgpu::Device) -> bool {
    unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }.is_some()
}

/// Whether `device` runs on wgpu's Vulkan backend: never on Apple's.
#[cfg(target_vendor = "apple")]
pub fn is_vulkan(_: &wgpu::Device) -> bool {
    false
}

#[cfg(not(target_vendor = "apple"))]
fn barrier(device: &wgpu::Device) -> Option<wgpu::CommandBuffer> {
    use ash::vk;
    use wgpu::hal::api::Vulkan;
    // (the device's raw handle, cloned: the hal device's guard is not held
    // while the encoder's is)
    let raw = unsafe { device.as_hal::<Vulkan>() }?.raw_device().clone();
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("host-read barrier") });
    unsafe {
        enc.as_hal_mut::<Vulkan, _, _>(|e| {
            let e = e?;
            // A barrier's first scope is every command submitted to the
            // queue before it, in this submission or an earlier one.
            raw.cmd_pipeline_barrier(
                e.raw_handle(),
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::MEMORY_WRITE).dst_access_mask(vk::AccessFlags::HOST_READ)],
                &[],
                &[],
            );
            RECORDED.with(|r| r.set(r.get() + 1));
            Some(())
        })
    }?;
    Some(enc.finish())
}

#[cfg(target_vendor = "apple")]
fn barrier(_: &wgpu::Device) -> Option<wgpu::CommandBuffer> {
    None
}
