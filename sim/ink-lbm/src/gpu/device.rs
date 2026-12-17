//! The adapters and devices: choosing one, opening it, losing it, and the kernels' pipelines.

use super::*;

/// The process's adapters, discrete GPUs first: one wgpu instance (instances
/// made and dropped one after another lose the NVIDIA adapter after about
/// ten, on NVIDIA's driver 595), enumerated once. (Enumerated by every solve, from
/// several threads at once, the NVIDIA driver crashed in its adapter query:
/// a test binary whose tests each asked for the GPU died at its start, 3
/// runs in 16.) INK_GPU, a part of an adapter's name (any case), keeps only
/// the adapters it names.
pub(super) fn adapters() -> &'static [wgpu::Adapter] {
    &enumerated().1
}

/// Every adapter, and those INK_GPU keeps (`adapters`).
fn enumerated() -> &'static (Vec<wgpu::Adapter>, Vec<wgpu::Adapter>) {
    static ADAPTERS: std::sync::OnceLock<(Vec<wgpu::Adapter>, Vec<wgpu::Adapter>)> = std::sync::OnceLock::new();
    ADAPTERS.get_or_init(|| {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        desc.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(desc);
        let rank = |t: wgpu::DeviceType| match t {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            wgpu::DeviceType::VirtualGpu => 2,
            wgpu::DeviceType::Other => 3,
            wgpu::DeviceType::Cpu => 4,
        };
        let mut all: Vec<wgpu::Adapter> = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY));
        all.sort_by_key(|a| rank(a.get_info().device_type));
        let kept = match std::env::var("INK_GPU") {
            Ok(want) => all.iter().filter(|a| a.get_info().name.to_lowercase().contains(&want.to_lowercase())).cloned().collect(),
            Err(_) => all.clone(),
        };
        (all, kept)
    })
}

/// The NVIDIA ATS GPUs (their memory coherent with the CPU's: a GB300 or
/// GH200 beside its Grace CPU) the driver has (Linux:
/// /proc/driver/nvidia/gpus, an ATS GPU's entry with `numa_status`) that
/// this process cannot see. On a machine with ATS and non-ATS GPUs
/// (a GB300 beside an RTX PRO 2000) NVIDIA's Vulkan driver shows
/// one kind only, chosen by an application profile's DeviceModalityPreference
/// (1: the ATS GPUs) matched to the executable's file name, and by default
/// the non-ATS: any program a profile does not name (cargo's test binaries,
/// the examples) ran on the small card, 23 times slower, the GB300 idle, and
/// nothing in the process can show it the other.
pub fn hidden() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir("/proc/driver/nvidia/gpus") else { return vec![] };
    let gpus: Vec<(String, bool)> =
        dir.flatten().filter_map(|d| Some((std::fs::read_to_string(d.path().join("information")).ok()?, d.path().join("numa_status").exists()))).collect();
    let seen: Vec<String> = enumerated().0.iter().map(|a| a.get_info().name).collect();
    unseen(&gpus, &seen)
}

/// Of the driver's GPUs (each its information file, and whether it is ATS),
/// the ATS ones' models not among the adapters seen, as many of a model as
/// are seen taken off.
pub(super) fn unseen(gpus: &[(String, bool)], seen: &[String]) -> Vec<String> {
    let model = |t: &str| t.lines().find_map(|l| l.strip_prefix("Model:").map(|m| m.trim().to_string()));
    let mut models: Vec<(String, bool)> = gpus.iter().filter_map(|(t, ats)| Some((model(t)?, *ats))).collect();
    for name in seen {
        if let Some(i) = models.iter().position(|m| &m.0 == name) {
            models.remove(i);
        }
    }
    models.into_iter().filter(|m| m.1).map(|m| m.0).collect()
}

/// Lavapipe's threads for `cpus` CPUs: two a CPU, at most Mesa's 32.
/// Lavapipe splits every dispatch into one even run of workgroups a
/// thread, so with a thread a CPU, a thread kept off its CPU (by the
/// queue's own thread, ours, or anything else's) held its whole run
/// while the others waited: 6 pinned x86 cores kept 3.5 busy. Twice as
/// many threads halve what such a wait holds: a manifold's 15,600 steps
/// 10.4 s to 7.8, a heatsink duct's 17.5 to 13.2 (best of 6 to 32).
pub fn lavapipe_thread_count(cpus: usize) -> usize {
    (2 * cpus).clamp(1, 32)
}

/// Starts lavapipe, if flow runs on it, with `lavapipe_thread_count` of
/// the CPUs this process may use, unless `LP_NUM_THREADS` says otherwise.
///
/// # Safety
/// It sets the environment: call it before the process starts a thread.
pub unsafe fn lavapipe_threads() {
    if std::env::var_os("LP_NUM_THREADS").is_none() {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        // SAFETY: the caller's: no other thread yet
        unsafe { std::env::set_var("LP_NUM_THREADS", lavapipe_thread_count(cpus).to_string()) };
    }
}

/// The adapter to run on, and the plan of its buffers: a GPU if one holds
/// them (discrete before integrated), else a software adapter (Mesa's
/// lavapipe: the same kernels on the CPU, slower). `cap` lowers the
/// binding limit planned for (a test's, to split the buffers).
pub fn adapter(n: usize, nrec: usize, rorder: usize, nports: usize, pieces: (usize, usize), order: usize, cap: Option<u64>) -> Result<(&'static wgpu::Adapter, Plan), Error> {
    let mut why = vec![];
    for a in adapters() {
        let l = a.limits();
        let name = a.get_info().name;
        // a kernel's buffers, the uniform among them
        let most = l.max_storage_buffers_per_shader_stage.min(l.max_buffers_and_acceleration_structures_per_shader_stage.saturating_sub(1));
        let limit = l.max_storage_buffer_binding_size.min(l.max_buffer_size);
        match plan(n, nrec, rorder, nports, pieces, order, limit, cap) {
            Ok(p) if bindings(p.chunks, p.sets) <= most => return Ok((a, p)),
            Ok(p) => why.push(format!("{name}: binds {most} storage buffers per kernel, {} needed", bindings(p.chunks, p.sets))),
            Err(e) => why.push(format!("{name}: {e}")),
        }
    }
    if let Ok(want) = std::env::var("INK_GPU") {
        let names: Vec<String> = enumerated().0.iter().map(|a| a.get_info().name).collect();
        why.push(format!("INK_GPU={want} keeps only the adapters it names, of: {}", names.join(", ")));
    }
    Err(Error::NoGpu(if why.is_empty() {
        "no Vulkan, Metal or DX12 adapter: install the GPU's driver, or Mesa's lavapipe to run on the CPU".into()
    } else {
        format!("no adapter holds this lattice ({})", why.join("; "))
    }))
}

/// The process's device on an adapter, opened once with the adapter's
/// limits and kept: every lattice on that adapter shares it. (A device per
/// lattice, dropped while other threads ended, hung NVIDIA's driver:
/// vkDestroyDevice joined a driver thread spinning in its thread-exit
/// cleanup, the ending threads waiting on the driver's lock, until stopped:
/// the ink-lbm tests, 1 run in 2 on an RTX 3090, driver 595.91.07.)
///
/// A device the driver loses (out of memory, a reset) is never used again:
/// its loss is recorded (`losses`), and the next lattice on its adapter
/// opens another.
pub(super) fn device(a: &'static wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue, Lost, Arc<Turn>), Error> {
    let k = adapters().iter().position(|x| std::ptr::eq(x, a)).unwrap();
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    open.retain(|o| !o.3.is());
    if let Some(p) = PIPES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        p.retain(|(d, _), _| open.iter().any(|o| &o.1 == d));
    }
    if let Some((_, d, q, l, t)) = open.iter().find(|o| o.0 == k) {
        SOLVING.with(|s| s.borrow_mut().as_mut().map(|v| v.push(l.clone())));
        return Ok((d.clone(), q.clone(), l.clone(), t.clone()));
    }
    let name = a.get_info().name;
    let (d, q) = pollster::block_on(a.request_device(&wgpu::DeviceDescriptor { required_limits: a.limits(), ..Default::default() }))
        .map_err(|e| Error::Gpu(format!("cannot open {name}: {e}")))?;
    let lost = Lost(std::sync::Arc::new(std::sync::Mutex::new(None)), name);
    let flag = lost.clone();
    d.set_device_lost_callback(move |reason, message| flag.lose(&format!("{reason:?}, {message}")));
    // the adapter's turn, kept past a lost device: a thread with the lost
    // one's turn holds the other processes' too (`Turn::across`), and
    // another turn of this process's on the adapter waited for it forever
    let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
    let turn = match turns.iter().find(|t| t.0 == k) {
        Some(t) => t.1.clone(),
        None => {
            let t = Arc::new(Turn::of(&a.get_info()));
            turns.push((k, t.clone()));
            t
        }
    };
    open.push((k, d.clone(), q.clone(), lost.clone(), turn.clone()));
    SOLVING.with(|s| s.borrow_mut().as_mut().map(|v| v.push(lost.clone())));
    Ok((d, q, lost, turn))
}

/// The open devices: adapter index, device, queue, whether it is lost, and
/// whose turn it is.
pub(super) type Open = Vec<(usize, wgpu::Device, wgpu::Queue, Lost, Arc<Turn>)>;
pub(super) static OPEN: std::sync::Mutex<Open> = std::sync::Mutex::new(Vec::new());

/// Each adapter's turn (`Turn`), by adapter index: its devices' in turn.
static TURNS: std::sync::Mutex<Vec<(usize, Arc<Turn>)>> = std::sync::Mutex::new(Vec::new());

/// NVIDIA's PCI vendor id.
pub(super) const NVIDIA: u32 = 0x10de;

/// Ends the process at `exit` before the exit handlers NVIDIA's driver
/// had registered run: registered once an NVIDIA device's first kernel is
/// built (`pipeline`), when the driver's compiler has loaded, so `exit`
/// (last registered, first run) runs it before theirs; it flushes C's
/// buffers (Rust's are flushed by then) and ends the process with the
/// status `exit` was given.
///
/// NVIDIA's driver (615.78.08, an RTX 3080) recompiles kernels in use on
/// a thread of its own (from what it measured of them: every 50 ms to
/// 1.3 s once a lattice has run a few seconds), and the exit handlers
/// freed what that thread was using (libGLX_nvidia's and libLLVM's were
/// the ones running in the cores): a process exiting as it compiled died
/// by SIGSEGV or SIGABRT after its answer (`ink flow`, the flow tests), 24
/// in 250 of a probe that ran four kernels 2-5 s and exited; ended here,
/// 0 in 100. Closing the devices here instead, so the driver's
/// vkDestroyDevice waited for the compile, died 0 in 150 but hung: the
/// compile ran on past 150 s, 2 in 6 runs of ink-ext's tests/cli
/// (and registered before the first kernel, it ran after the compiler's
/// own exit handlers: 9 in 40 died).
///
/// Because NVIDIA's compiling thread registers more `libnvidia-gpucomp`
/// handlers as it goes (4 in each of three refined flows' 22 s on an RTX 3080;
/// 1 to 5 in review probes), `refresh_end_at_exit` re-pushes `end` onto the
/// top of glibc's LIFO `on_exit` stack on each NVIDIA pipeline build and on
/// `Gpu::drop` (capped at `MAX_EXIT_REGISTRATIONS`), preempting those late
/// handlers at normal exit (`nvidia_exit_handler_refresh_preempts_late_handlers`).
///
/// The handlers registered before it are not run: 7768 by a pipe's first
/// kernel, 2957 of them libnvidia-gpucomp's, 2846 libLLVM's and 1621
/// libnvidia-rtcore's; ink registers none. So it is registered only where
/// NVIDIA's driver compiles: on another vendor's GPU, and on lavapipe,
/// `exit` runs every handler (registered there too, as at first, it kept
/// a handler registered before the driver loaded from running on an AMD
/// GPU, where nothing had faulted).
/// Maximum number of LIFO `on_exit` refreshes per process (`refresh_end_at_exit`).
/// Each glibc `on_exit` slot is ~32 bytes, so 256 caps overhead at ~8 KiB while
/// keeping `end` on top of any late `libnvidia-gpucomp` handlers registered
/// during shader compilation or stepping across a CLI run or test binary.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const MAX_EXIT_REGISTRATIONS: usize = 256;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
static EXIT_REGISTRATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Pushes `end` onto the top of glibc's LIFO `on_exit` stack (up to
/// `MAX_EXIT_REGISTRATIONS` times per process). Called on NVIDIA pipeline
/// builds and on `Gpu::drop` so late `libnvidia-gpucomp` handlers registered
/// while stepping sit below `end` and never run during `exit`.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(super) fn refresh_end_at_exit() {
    use std::sync::atomic::Ordering;
    let mut n = EXIT_REGISTRATIONS.load(Ordering::Relaxed);
    while n < MAX_EXIT_REGISTRATIONS {
        match EXIT_REGISTRATIONS.compare_exchange_weak(n, n + 1, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => {
                end_at_exit();
                return;
            }
            Err(cur) => n = cur,
        }
    }
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(super) fn refresh_end_at_exit() {}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn end_at_exit() {
    unsafe extern "C" {
        fn on_exit(f: extern "C" fn(std::ffi::c_int, *mut std::ffi::c_void), arg: *mut std::ffi::c_void) -> std::ffi::c_int;
        fn fflush(f: *mut std::ffi::c_void) -> std::ffi::c_int;
        fn _exit(status: std::ffi::c_int) -> !;
    }
    extern "C" fn end(status: std::ffi::c_int, _: *mut std::ffi::c_void) {
        // SAFETY: both may be called from an exit handler
        unsafe {
            fflush(std::ptr::null_mut());
            _exit(status)
        }
    }
    // SAFETY: `end` is a plain function, there for the process's life
    unsafe { on_exit(end, std::ptr::null_mut()) };
}

/// Every kernel built in this process, by device and source: its pipeline
/// and bind group layout. A flow's lattices (its placements, its coarser
/// runs, a refined flow's levels) run the same kernels, their sizes the
/// uniform's (`shader::UNIFORM`), so each is compiled once a device (but
/// a refined flow's ledger's last part, which holds its lattice's
/// weights, a lattice): a shroud's
/// band, 12 lattices, built 40 kernels and 7 so, and took 69.0 s on
/// lavapipe (6 cores, a fresh shader cache) and 58 s on an RTX 3080 (no
/// shader cache) against 53.0 and 25 s.
type Pipes = HashMap<(wgpu::Device, String), (wgpu::ComputePipeline, wgpu::BindGroupLayout)>;
static PIPES: std::sync::Mutex<Option<Pipes>> = std::sync::Mutex::new(None);

/// A kernel's pipeline and bind group layout (`pipeline`): whether it was
/// built now, and why it is invalid, if it is (it is then not kept).
pub(crate) struct Built {
    pub pipe: wgpu::ComputePipeline,
    pub layout: wgpu::BindGroupLayout,
    pub new: bool,
    pub error: Option<String>,
}

/// The pipeline and bind group layout of kernel `k` on `device`, built
/// once (`PIPES`): kept only once it validates, so a kernel that failed is
/// built again (and fails again, saying why) rather than reused invalid.
// (a device hashes and compares as itself, whatever its state)
#[allow(clippy::mutable_key_type)]
pub(crate) fn pipeline(device: &wgpu::Device, k: &Kernel) -> Built {
    let mut pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
    let pipes = pipes.get_or_insert_default();
    let key = (device.clone(), k.src.clone());
    if let Some((p, l)) = pipes.get(&key) {
        return Built { pipe: p.clone(), layout: l.clone(), new: false, error: None };
    }
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let entries: Vec<_> = k
        .bindings
        .iter()
        .enumerate()
        .map(|(i, (_, ty, rw))| wgpu::BindGroupLayoutEntry {
            binding: i as u32,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: if *ty == "uniform" { wgpu::BufferBindingType::Uniform } else { wgpu::BufferBindingType::Storage { read_only: !rw } },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        })
        .collect();
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(k.src.as_str().into()) });
    let p = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: Some(&layout),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let error = pollster::block_on(scope.pop()).map(|e| e.to_string());
    if error.is_none() {
        if device.adapter_info().vendor == NVIDIA {
            refresh_end_at_exit();
        }
        pipes.insert(key, (p.clone(), bgl.clone()));
    }
    Built { pipe: p, layout: bgl, new: true, error }
}
pub(crate) fn bind_group<'a>(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, k: &Kernel, buffer: impl Fn(&str) -> &'a wgpu::Buffer) -> wgpu::BindGroup {
    let entries: Vec<_> = k.bindings.iter().enumerate().map(|(i, (name, ..))| wgpu::BindGroupEntry { binding: i as u32, resource: buffer(name).as_entire_binding() }).collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
}

pub(crate) fn dispatch(pass: &mut wgpu::ComputePass, pipe: &wgpu::ComputePipeline, group: &wgpu::BindGroup, (x, y): (u32, u32)) {
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, group, &[]);
    pass.dispatch_workgroups(x, y, 1);
}

pub(super) fn buffer(device: &wgpu::Device, label: Option<&str>, size: u64, usage: B) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label, size, usage, mapped_at_creation: false })
}

pub(super) static LOSSES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Every device lost in this process so far, why, in order. wgpu panics
/// at a lost device's next use; `solve_with` answers such a panic with
/// the loss.
pub fn losses() -> Vec<String> {
    LOSSES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Loses every open device, as a driver's loss does (for tests): wgpu
/// calls the lost callback at once when the driver reports a loss, but
/// only once its queue drains when the device is destroyed, so its loss
/// is recorded here first.
#[doc(hidden)]
pub fn lose_devices() {
    for o in OPEN.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        o.3.lose("lost for a test");
        o.1.destroy();
    }
}
