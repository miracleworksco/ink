#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub model: u64,
    pub picture: u64,
    pub held: u64,
    pub budget: Option<u64>,
    /// None where the backend keeps no count (Metal).
    pub device: Option<u64>,
}

pub(crate) enum Source {
    Set(u64),
    Driver(wgpu::Adapter, usize),
    Unknown,
}

#[cfg(all(not(target_vendor = "apple"), not(target_arch = "wasm32")))]
fn heaps(adapter: &wgpu::Adapter) -> Option<Vec<(bool, u64, u64)>> {
    // SAFETY: the hal adapter is only read (its instance and physical
    // device, for a properties query), while `adapter` is alive.
    let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
    // wgpu leaves VK_EXT_memory_budget off on RADV, whose budget is wrong (gfx-rs/wgpu#9742).
    if !hal.physical_device_capabilities().supports_extension(ash::ext::memory_budget::NAME) {
        return None;
    }
    let instance = hal.shared_instance().raw_instance();
    let mut budget = ash::vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    let mut props = ash::vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
    unsafe { instance.get_physical_device_memory_properties2(hal.raw_physical_device(), &mut props) };
    let m = props.memory_properties;
    Some(
        (0..m.memory_heap_count as usize)
            .map(|i| (m.memory_heaps[i].flags.contains(ash::vk::MemoryHeapFlags::DEVICE_LOCAL), budget.heap_budget[i], budget.heap_usage[i]))
            .collect(),
    )
}

#[cfg(target_vendor = "apple")]
fn heaps(adapter: &wgpu::Adapter) -> Option<Vec<(bool, u64, u64)>> {
    use objc2_metal::MTLDevice;
    // SAFETY: the hal adapter is only read (its device's two sizes), while
    // `adapter` is alive.
    let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Metal>() }?;
    let device = hal.raw_device();
    Some(vec![(true, device.recommendedMaxWorkingSetSize(), device.currentAllocatedSize() as u64)])
}

#[cfg(target_arch = "wasm32")]
fn heaps(_: &wgpu::Adapter) -> Option<Vec<(bool, u64, u64)>> {
    None
}

impl Source {
    pub(crate) fn new(adapter: Option<&wgpu::Adapter>) -> Self {
        if let Some(mb) = std::env::var("INK_VIEWPORT_MEMORY").ok().and_then(|v| v.parse::<u64>().ok()) {
            return Source::Set(mb.saturating_mul(1 << 20));
        }
        let Some(adapter) = adapter else { return Source::Unknown };
        let heap = heaps(adapter).and_then(|h| h.iter().enumerate().filter(|(_, h)| h.0 && h.1 > 0).max_by_key(|(_, h)| h.1).map(|(i, _)| i));
        heap.map_or(Source::Unknown, |i| Source::Driver(adapter.clone(), i))
    }

    pub(crate) fn budget(&self, held: u64) -> Option<u64> {
        match self {
            Source::Set(b) => Some(*b),
            Source::Driver(a, i) => {
                let (_, budget, usage) = *heaps(a)?.get(*i)?;
                Some(budget.saturating_sub(usage.saturating_sub(held)))
            }
            Source::Unknown => None,
        }
    }
}

pub fn device_bytes(device: &wgpu::Device) -> Option<u64> {
    let hal = device.get_internal_counters().hal;
    let n = hal.buffer_memory.read().max(0) as u64 + hal.texture_memory.read().max(0) as u64;
    (n > 0).then_some(n)
}
