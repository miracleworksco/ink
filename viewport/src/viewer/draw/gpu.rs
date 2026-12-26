//! The GPU the viewport draws with: its device, queue and pipeline cache, and its loss.

use crate::readback;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

pub const PIPELINE_CACHE_MOST: u64 = 256 << 20;

pub fn pipeline_cache_file(info: &wgpu::AdapterInfo) -> Option<std::path::PathBuf> {
    let key = wgpu::util::pipeline_cache_key(info)?;
    let env = |key| std::env::var_os(key).filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
    let base = if cfg!(target_os = "windows") {
        env("LOCALAPPDATA").or_else(|| env("USERPROFILE").map(|h| h.join("AppData/Local")))
    } else {
        env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(if cfg!(target_os = "macos") { "Library/Caches" } else { ".cache" })))
    }?;
    Some(base.join("ink-viewport").join(key))
}

struct CacheSave {
    send: Option<mpsc::SyncSender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// How many saves were asked for, and how many of those are done.
    asked: Arc<AtomicU32>,
    done: Arc<AtomicU32>,
}

impl CacheSave {
    fn new(mut save: impl FnMut() + Send + 'static) -> Option<Self> {
        let (send, receive) = mpsc::sync_channel(1);
        let (asked, done) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (was_asked, is_done) = (asked.clone(), done.clone());
        let thread = std::thread::Builder::new()
            .name("ink pipeline cache".into())
            .spawn(move || {
                while receive.recv().is_ok() {
                    let asked = was_asked.load(Ordering::SeqCst);
                    save();
                    is_done.store(asked, Ordering::SeqCst);
                }
            })
            .ok()?;
        Some(Self { send: Some(send), thread: Some(thread), asked, done })
    }

    fn request(&self) {
        if let Some(send) = &self.send {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let _ = send.try_send(());
        }
    }

    /// Waits for the saves asked for, no longer than `most`: whether they are done.
    fn finish(&self, most: Duration) -> bool {
        let by = Instant::now() + most;
        loop {
            if self.done.load(Ordering::SeqCst) == self.asked.load(Ordering::SeqCst) {
                return true;
            }
            if Instant::now() >= by {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for CacheSave {
    fn drop(&mut self) {
        self.send.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn write_cache(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{id}.tmp", std::process::id()));
    let mut file = std::fs::File::create_new(&tmp)?;
    let written = file.write_all(data);
    drop(file);
    let saved = written.and_then(|()| std::fs::rename(&tmp, path));
    if saved.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    saved
}

fn open_pipeline_cache(device: &wgpu::Device, info: Option<&wgpu::AdapterInfo>) -> (Option<wgpu::PipelineCache>, Option<CacheSave>) {
    let Some(info) = info.filter(|_| device.features().contains(wgpu::Features::PIPELINE_CACHE)) else {
        return (None, None);
    };
    let Some(path) = pipeline_cache_file(info) else {
        return (None, None);
    };
    let data = std::fs::read(&path).ok().filter(|d| d.len() as u64 <= PIPELINE_CACHE_MOST);
    // SAFETY: the data is what `get_data` of a cache of this adapter
    // and driver wrote (the file is named by wgpu's key for them);
    // `fallback` makes an empty cache of data the driver refuses.
    let cache = unsafe { device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor { label: Some("pipelines"), data: data.as_deref(), fallback: true }) };
    let c = cache.clone();
    let cache_save = CacheSave::new(move || {
        if let Some(data) = c.get_data() {
            let _ = write_cache(&path, &data);
        }
    });
    (Some(cache), cache_save)
}

pub struct Gpu {
    pub adapter: Option<wgpu::Adapter>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: Option<wgpu::AdapterInfo>,
    pub timer: bool,
    pub(crate) memory: crate::memory::Source,
    cache_save: Option<CacheSave>,
    pub(crate) keeper: crate::frame::Keeper,
    lost: Arc<OnceLock<String>>,
    notices: Mutex<Vec<String>>,
    /// Make shaders beside the pictures: joined as a viewport on it closes, as the device must outlive them.
    pub(crate) workers: Mutex<crate::lit::Workers>,
}

pub struct SharedGpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: Option<wgpu::Adapter>,
    pub info: Option<wgpu::AdapterInfo>,
    pub pipeline_cache: Option<wgpu::PipelineCache>,
}

/// The wgpu instance a host that has none makes for the viewer: any of the platform's own backends,
/// and, but on Windows, wgpu's checks of an indirect dispatch's size off. The viewer's own shaders
/// write those, each at most 65,535 groups a side (lit/formula_walk.wgsl `f_args`,
/// lit/plan_sheets.wgsl); checked, each is a dispatch more with a barrier either side, 4 ms of a
/// moving picture of a printer's 16. On Windows the instance may draw through D3D12, where wgpu's
/// check is also what gives a shader `num_workgroups`: without it that reads 0, and what a dispatch
/// was sized for is left to later rounds (lit/common.wgsl `group_stride`). A host's own instance
/// draws the same.
pub fn instance_descriptor() -> wgpu::InstanceDescriptor {
    let mut d = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    d.backends = wgpu::Backends::PRIMARY;
    if cfg!(not(windows)) && std::env::var_os("WGPU_VALIDATION_INDIRECT_CALL").is_none() {
        d.flags.remove(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL);
    }
    d
}

impl Gpu {
    pub fn new(instance: &wgpu::Instance, surface: Option<&wgpu::Surface>) -> Result<Gpu, String> {
        let wanted = std::env::var("WGPU_ADAPTER_NAME").ok().map(|n| n.to_lowercase());
        let all = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY));
        let can = |a: &wgpu::Adapter| surface.is_none_or(|s| a.is_surface_supported(s));
        let adapter = match &wanted {
            Some(name) => all.iter().find(|a| a.get_info().name.to_lowercase().contains(name) && can(a)).cloned().ok_or(()),
            None => pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface,
                ..Default::default()
            }))
            .map_err(|_| ()),
        };
        let have = || {
            let each: Vec<String> =
                all.iter().map(|a| format!("{} ({})", a.get_info().name, if can(a) { "can draw to the window" } else { "cannot draw to the window" })).collect();
            if each.is_empty() { "this machine shows no GPU at all".to_string() } else { format!("this machine has: {}", each.join("; ")) }
        };
        let adapter = adapter.map_err(|_| format!("no GPU{} to draw with; {}", wanted.as_ref().map_or(String::new(), |n| format!(" named {n}")), have()))?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu && wanted.is_none() {
            return Err(format!("only {} can draw here, and it is not a GPU but a program standing in for one; {}", info.name, have()));
        }
        let desc = Gpu::device_descriptor(&adapter);
        let (device, queue) = pollster::block_on(adapter.request_device(&desc)).map_err(|e| format!("{}: {e}", info.name))?;
        let lost = Arc::new(OnceLock::new());
        let report_loss = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            let _ = report_loss.set(format!("the GPU device was lost ({reason:?}): {message}"));
        });
        let (cache, cache_save) = open_pipeline_cache(&device, Some(&info));
        let memory = crate::memory::Source::new(Some(&adapter));
        let keeper = crate::frame::Keeper::new(&device, cache);
        Ok(Gpu {
            timer: device.features().contains(wgpu::Features::TIMESTAMP_QUERY),
            adapter: Some(adapter),
            device,
            queue,
            info: Some(info),
            memory,
            cache_save,
            keeper,
            lost,
            notices: Mutex::default(),
            workers: Mutex::default(),
        })
    }

    pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
        let features = adapter.features() & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::PIPELINE_CACHE);
        // Vulkan's default allocator keeps at least 128 MiB of device memory and 64 MiB
        // of host memory even after unload. The viewer reuses its large buffers across frames.
        let memory_hints = match adapter.get_info().backend {
            wgpu::Backend::Vulkan => wgpu::MemoryHints::MemoryUsage,
            _ => wgpu::MemoryHints::default(),
        };
        wgpu::DeviceDescriptor { label: Some("ink-viewport"), required_features: features, required_limits: adapter.limits(), memory_hints, ..Default::default() }
    }

    pub fn needed_limits() -> wgpu::Limits {
        wgpu::Limits { max_storage_buffers_per_shader_stage: 8, max_compute_workgroup_storage_size: 16384, ..wgpu::Limits::default() }
    }

    pub fn check_limits(&self) -> Result<(), String> {
        let (have, need) = (self.device.limits(), Gpu::needed_limits());
        let mut short = Vec::new();
        if have.max_storage_buffers_per_shader_stage < need.max_storage_buffers_per_shader_stage {
            short.push(format!("{} storage buffers a shader stage (it allows {})", need.max_storage_buffers_per_shader_stage, have.max_storage_buffers_per_shader_stage));
        }
        if have.max_compute_workgroup_storage_size < need.max_compute_workgroup_storage_size {
            short.push(format!("{} bytes of a workgroup's memory (it allows {})", need.max_compute_workgroup_storage_size, have.max_compute_workgroup_storage_size));
        }
        if have.max_compute_invocations_per_workgroup < 64 || have.max_compute_workgroup_size_x < 64 {
            short.push(format!("workgroups of 64 (it allows {} threads, {} along x)", have.max_compute_invocations_per_workgroup, have.max_compute_workgroup_size_x));
        }
        match short.is_empty() {
            true => Ok(()),
            false => Err(format!(
                "{}: the device was made with limits too small for the viewport's passes, which need {} (make it with `Gpu::device_descriptor`)",
                self.name(),
                short.join(", ")
            )),
        }
    }

    pub fn from_shared(s: SharedGpu) -> Gpu {
        let info = s.info.or_else(|| s.adapter.as_ref().map(|a| a.get_info()));
        let (cache, cache_save) = match s.pipeline_cache {
            Some(c) => (Some(c), None),
            None => open_pipeline_cache(&s.device, info.as_ref()),
        };
        let memory = crate::memory::Source::new(s.adapter.as_ref());
        let keeper = crate::frame::Keeper::new(&s.device, cache);
        Gpu {
            timer: s.device.features().contains(wgpu::Features::TIMESTAMP_QUERY),
            adapter: s.adapter,
            device: s.device,
            queue: s.queue,
            info,
            memory,
            cache_save,
            keeper,
            lost: Arc::default(),
            notices: Mutex::default(),
            workers: Mutex::default(),
        }
    }

    pub fn name(&self) -> &str {
        self.info.as_ref().map_or("the GPU", |i| i.name.as_str())
    }

    /// Apple TBDR GPUs (M4, Metal 4) leave render-pass timestamps `[0, 0]`.
    pub(crate) fn render_pass_timestamps(&self) -> bool {
        render_pass_timestamps_supported(self.info.as_ref().map(|i| i.backend))
    }

    /// Metal's `MTLCounterSampleBuffer` is not hazard-tracked across command buffers: resolving at once can read `[0, 0]`.
    pub(crate) fn deferred_timestamp_resolve(&self) -> bool {
        !self.render_pass_timestamps()
    }

    /// Whether this program's shaders may be new to the driver: none are kept for it, or none since the program was made.
    /// (Metal keeps its own and says nothing of them: always. A driver changed since is taken for the one before, for one open.)
    pub(crate) fn new_to_shaders(&self) -> bool {
        let written = |p: std::path::PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let kept = self.info.as_ref().and_then(pipeline_cache_file).and_then(written);
        kept.is_none_or(|kept| std::env::current_exe().ok().and_then(written).is_some_and(|made| kept < made))
    }

    /// Sets `surface` up to be drawn on, as `config` has it. wgpu waits for the GPU to have nothing to do first, and refuses
    /// where another thread gave it something meanwhile (a model being opened, shaders being made), as an error nobody
    /// catches, which ends the program: so tried again, for a tenth of a second. Failed still, the surface is as it was: try
    /// again before the next picture.
    pub fn configure(&self, surface: &wgpu::Surface, config: &wgpu::SurfaceConfiguration) -> Result<(), String> {
        let began = Instant::now();
        loop {
            let set = readback::gpu_errors(&self.device, || {
                surface.configure(&self.device, config);
                Ok(())
            });
            if set.is_ok() || self.check_alive().is_err() || began.elapsed() > Duration::from_millis(100) {
                return set;
            }
        }
    }

    pub fn save_pipelines(&self) {
        if let Some(send) = &self.cache_save {
            send.request();
        }
    }

    /// Waits for the shaders being saved to be, no longer than `most`: for a program about to end where it stands.
    pub fn finish_saves(&self, most: Duration) {
        if let Some(save) = &self.cache_save {
            save.finish(most);
        }
    }

    pub fn wait(&self) {
        if let Err(why) = self.try_wait() {
            self.notice(why);
        }
    }

    pub fn try_wait(&self) -> Result<(), String> {
        self.wait_for(None)
    }

    pub(crate) fn wait_for(&self, submission: Option<wgpu::SubmissionIndex>) -> Result<(), String> {
        self.check_alive()?;
        readback::wait(&self.device, submission).map_err(|err| format!("GPU wait failed: {err}"))?;
        self.check_alive()
    }

    /// Why the device was lost, where it was: nothing is drawn with it again.
    pub fn loss(&self) -> Option<&str> {
        self.lost.get().map(String::as_str)
    }

    pub(crate) fn check_alive(&self) -> Result<(), String> {
        self.loss().map_or(Ok(()), |why| Err(why.to_owned()))
    }

    pub(crate) fn check_loss_after_failure(&self) {
        if self.loss().is_none() && readback::rejects_empty_submission(&self.device, &self.queue) {
            let _ = self.lost.set(format!("the GPU device was lost ({})", self.name()));
        }
    }

    pub(crate) fn notice(&self, notice: String) {
        self.notices.lock().unwrap_or_else(|err| err.into_inner()).push(notice);
    }

    pub(crate) fn take_notices(&self) -> Vec<String> {
        std::mem::take(&mut *self.notices.lock().unwrap_or_else(|err| err.into_inner()))
    }

    pub fn read(&self, src: &wgpu::Buffer, offset: u64, bytes: u64) -> Vec<u8> {
        self.try_read(src, offset, bytes).unwrap_or_else(|why| panic!("GPU readback failed: {why}"))
    }

    pub fn try_read(&self, src: &wgpu::Buffer, offset: u64, bytes: u64) -> Result<Vec<u8>, String> {
        self.check_alive()?;
        readback::try_read(&self.device, &self.queue, src, offset, bytes)
    }
}

fn render_pass_timestamps_supported(backend: Option<wgpu::Backend>) -> bool {
    !backend.map_or(cfg!(target_os = "macos"), |b| b == wgpu::Backend::Metal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metal_skips_render_pass_timestamp_writes() {
        assert!(!render_pass_timestamps_supported(Some(wgpu::Backend::Metal)));
        assert!(render_pass_timestamps_supported(Some(wgpu::Backend::Vulkan)));
        assert!(render_pass_timestamps_supported(Some(wgpu::Backend::Dx12)));
    }

    #[test]
    fn cache_save_requests_return_and_coalesce_while_the_writer_is_busy() {
        let (started, starts) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let (finished, finishes) = mpsc::channel();
        let save = CacheSave::new(move || {
            started.send(()).unwrap();
            if paused.recv().is_ok() {
                finished.send(()).unwrap();
            }
        })
        .unwrap();
        // Drop `resume` before `save` on unwind so `CacheSave::drop` cannot block on `paused.recv()`.
        let resume = resume;
        let limit = Duration::from_secs(5);
        save.request();
        starts.recv_timeout(limit).unwrap();
        assert!(!save.finish(Duration::from_millis(5)), "the save asked for is not done");
        let (requested, requests) = mpsc::channel();
        let requester = std::thread::spawn(move || {
            for _ in 0..16 {
                save.request();
            }
            requested.send(()).unwrap();
            assert!(save.finish(limit), "the last save asked for is waited for");
        });
        let while_paused = requests.recv_timeout(limit);
        if while_paused.is_err() {
            drop(resume);
            requester.join().unwrap();
            panic!("a save request waited for the writer");
        }
        resume.send(()).unwrap();
        starts.recv_timeout(limit).unwrap();
        resume.send(()).unwrap();
        finishes.recv_timeout(limit).unwrap();
        finishes.recv_timeout(limit).unwrap();
        requester.join().unwrap();
        assert!(matches!(starts.recv_timeout(limit), Err(mpsc::RecvTimeoutError::Disconnected)), "only two saves should run");
    }

    #[test]
    fn concurrent_cache_writers_publish_whole_files() {
        static RUN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let run_n = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ink-viewport-cache-test-{}-{nanos}-{run_n}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("pipelines");
        let run = || {
            let start = std::sync::Barrier::new(2);
            let data = [vec![0x13; 64 * 1024], vec![0x37; 64 * 1024]];
            std::thread::scope(|scope| {
                for bytes in &data {
                    let (start, path) = (&start, &path);
                    scope.spawn(move || {
                        start.wait();
                        for _ in 0..8 {
                            write_cache(path, bytes).unwrap();
                            let read = std::fs::read(path).unwrap();
                            assert_eq!(read.len(), bytes.len());
                            assert!(read.windows(2).all(|w| w[0] == w[1]));
                        }
                    });
                }
            });
            assert!(data.contains(&std::fs::read(&path).unwrap()));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        };
        run();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn from_shared_opens_pipeline_cache_when_supported() {
        let _gpu = crate::gpu_test_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let desc = Gpu::device_descriptor(&adapter);
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&desc)) else {
            return;
        };
        let info = adapter.get_info();
        let expect_cache = device.features().contains(wgpu::Features::PIPELINE_CACHE) && pipeline_cache_file(&info).is_some();
        let gpu = Gpu::from_shared(SharedGpu { device, queue, adapter: Some(adapter), info: None, pipeline_cache: None });
        assert_eq!(gpu.cache_save.is_some(), expect_cache);
    }
}
