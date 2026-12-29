use crate::ink_open;
use crate::shapes::March;
use crate::viewer::draw::{Gpu, Model};
use crate::viewer::watch;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Weak};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    pub path: PathBuf,
    pub stage: Stage,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    NoFile,
    Open,
    Gpu,
}

impl LoadError {
    pub fn summary(&self) -> &str {
        self.message.lines().next().unwrap_or("")
    }
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

impl std::error::Error for LoadError {}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelInfo {
    pub path: PathBuf,
    pub name: String,
    pub what: String,
    pub bodies: usize,
    pub boxes: usize,
    pub box_mm: f64,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub time_span: Option<(f64, f64)>,
    pub left_out: Vec<String>,
    pub undrawn: Vec<String>,
    /// `ink_open::Opened::said`: for the foot of a picture.
    pub said: Vec<String>,
    pub windowed: Vec<String>,
    pub load_s: f64,
    pub boxes_s: f64,
    pub motion_s: f64,
    pub open_s: f64,
    pub gpu_s: f64,
    pub model_bytes: u64,
    pub fitted_bodies: usize,
    pub fitted_boxes: usize,
    pub refused_boxes: usize,
    pub fit_mm: f64,
    pub fit_s: f64,
    pub unfit: Vec<String>,
    pub fit_pending: usize,
    /// The model is opened behind this picture, which is as it was last opened, its files unchanged since, or has a guess in it.
    pub checking: bool,
    /// How many runs of wire nobody has laid yet, left out of the picture until they are.
    pub guessed: usize,
    /// It is as another build of Ink last left it (`ink_open::Opened::older`).
    pub older: bool,
    pub reused_bodies: usize,
    pub made_bodies: usize,
    pub shaders_made: u32,
    pub interpreted: bool,
    pub watched: usize,
    pub sources: u128,
    pub parts: Vec<PartInfo>,
    /// `ink_open::studies`: what forces can be drawn from.
    pub studies: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartInfo {
    pub path: String,
    pub instance: u32,
    /// A tooth, a link or a stretch of a belt or chain that moves: the instance that stands for the whole of it, whose
    /// row a list of parts shows, if it is not this one. Picked, it is picked; selected, all of it is.
    pub piece_of: Option<u32>,
    pub body: u32,
    pub body_name: String,
    pub def_key: String,
    pub local_size: [f32; 3],
    pub material: Option<String>,
    pub density_kg_m3: Option<f64>,
    pub catalog: Option<crate::ink_open::CatalogPart>,
    pub frames: Vec<String>,
    pub placed_on: Vec<String>,
    pub product: Option<crate::ink_open::Product>,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub color: [f32; 3],
    pub transmission: f32,
}

#[derive(Clone)]
pub(crate) struct Revision {
    pub files: Vec<watch::Entry>,
    sources: u128,
    pub notes: Vec<String>,
}

impl PartialEq for Revision {
    fn eq(&self, o: &Revision) -> bool {
        self.sources == o.sources
            && self.files.len() == o.files.len()
            && self.files.iter().zip(&o.files).all(|((pa, sa, ca), (pb, sb, cb))| pa == pb && ca == cb && (*ca != watch::Content::Any || sa == sb))
    }
}

impl Eq for Revision {}

impl Revision {
    #[cfg(test)]
    pub(crate) fn empty_for_test() -> Self {
        Self { files: Vec::new(), sources: 0, notes: Vec::new() }
    }

    pub fn is_current(&self) -> bool {
        self.files.iter().all(|(path, read, content)| watch::is_unchanged(path, *read, content))
    }
}

pub(crate) type Loaded = (Model, Revision, ModelInfo);

#[derive(Debug)]
pub(crate) struct Failed {
    pub error: LoadError,
    pub files: Vec<watch::Entry>,
}

/// As this viewer draws a model: its belts and chains in pieces, which nothing is sent on.
fn drawn_here(options: &ink_open::Options) -> ink_open::Options {
    ink_open::Options { pieces: true, ..options.clone() }
}

/// What picture the model is opened behind.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Shown {
    /// The model, not all of it fitted.
    Part,
    /// What was kept of its last open.
    Kept,
    /// What another build of Ink kept: never the model, even where this one comes to what is kept of it already.
    Older,
    /// Without the wires nobody has laid yet.
    Guess,
}

impl ModelInfo {
    /// Nothing of it is still to come.
    pub fn whole(&self) -> bool {
        self.fit_pending == 0 && !self.checking
    }

    /// What is said beside its name while it is not to be answered from.
    pub(crate) fn provisional(&self) -> Option<&'static str> {
        match (self.guessed, self.older) {
            (1.., _) => Some("without the wires still being laid"),
            (0, true) => Some("as it was last drawn, until it is worked out again"),
            (0, false) => None,
        }
    }

    pub(crate) fn shown(&self) -> Shown {
        match (self.guessed, self.checking) {
            (1.., _) => Shown::Guess,
            (0, true) if self.older => Shown::Older,
            (0, true) => Shown::Kept,
            (0, false) => Shown::Part,
        }
    }
}

pub(crate) type OpenResult = Result<Loaded, Failed>;

#[allow(clippy::too_many_arguments)]
pub(crate) fn open(
    gpu: &Arc<Gpu>,
    path: &Path,
    options: &ink_open::Options,
    cache: &ink_open::BodyCache,
    now: ink_open::FitNow,
    march: March,
    pixels: u64,
    stop: &Arc<AtomicBool>,
) -> OpenResult {
    // Only a provisional open can leave work running after this blocking call.
    let cancel = matches!(now, ink_open::FitNow::For(_)).then_some(stop);
    open_with(cancel, || Some(gpu.clone()), path, options, cache, now, None, march, pixels)
}

/// A model being read while there is no GPU to draw it with yet: a window and a device take as long to come as most
/// models do to be read (`Viewport::opening`).
pub struct Opening {
    pub(crate) path: PathBuf,
    pub(crate) options: ink_open::Options,
    pub(crate) cache: Arc<ink_open::BodyCache>,
    pub(crate) stop: Stopper,
    pub(crate) read: Reading,
}

/// A read on its way, and since when.
pub(crate) struct Reading {
    began: Instant,
    thread: std::thread::JoinHandle<Result<ink_open::Opened, ink_open::OpenFailure>>,
}

/// Stops work that nobody took.
pub(crate) struct Stopper(Option<Arc<AtomicBool>>);

impl Stopper {
    pub fn new(stop: Arc<AtomicBool>) -> Self {
        Self(Some(stop))
    }

    pub fn take(mut self) -> Arc<AtomicBool> {
        self.0.take().expect("taken once")
    }
}

impl Drop for Stopper {
    fn drop(&mut self) {
        if let Some(stop) = &self.0 {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

impl Opening {
    /// As `Viewport::new` and `load_ink_in_background` open it.
    pub fn begin(path: &Path, options: ink_open::Options) -> Opening {
        Opening::begin_with(path, options, ink_open::BodyCache::persistent())
    }

    #[doc(hidden)]
    pub fn begin_with(path: &Path, options: ink_open::Options, cache: ink_open::BodyCache) -> Opening {
        let (cache, stop) = (Arc::new(cache), Arc::new(AtomicBool::new(false)));
        let (file, asked, with, cancel) = (path.to_path_buf(), drawn_here(&options), cache.clone(), stop.clone());
        let now = first_fit(&options);
        let read = Reading { began: Instant::now(), thread: std::thread::spawn(move || read(&file, &asked, &with, now, Some(&cancel))) };
        Opening { path: path.to_path_buf(), options, cache, stop: Stopper::new(stop), read }
    }
}

/// What a first open fits before its picture: nothing, where the fits may follow it.
pub(crate) fn first_fit(options: &ink_open::Options) -> ink_open::FitNow {
    if options.fit && options.fit_in_background { ink_open::FitNow::For(0.0) } else { ink_open::FitNow::All }
}

/// The model as it was kept, for a first open whose fits are to follow (any other wants the model itself); else opened.
fn read(
    path: &Path,
    options: &ink_open::Options,
    cache: &ink_open::BodyCache,
    now: ink_open::FitNow,
    cancel: Option<&Arc<AtomicBool>>,
) -> Result<ink_open::Opened, ink_open::OpenFailure> {
    if now == ink_open::FitNow::For(0.0)
        // (One an engine left with wires in it is a picture for who has no solver: here they are to settle, and to move.)
        && let Some(mut kept) = ink_open::open_kept(path, options, cache).filter(|o| o.hangs.is_none())
    {
        // (Here the model is loaded behind it in any case.)
        kept.checking = true;
        return Ok(kept);
    }
    ink_open::open_unless_tracking(path, options, Some(cache), now, cancel)
}

/// An open off the caller's thread. Each says, in `in_gpu`, while it is on the GPU: a host waits
/// for that before it lets the device go.
pub(crate) struct Job {
    pub gpu: Weak<Gpu>,
    pub path: PathBuf,
    pub options: ink_open::Options,
    pub cache: Arc<ink_open::BodyCache>,
    pub march: March,
    pub pixels: u64,
}

impl Job {
    fn enter_gpu(&self, cancel: &Arc<AtomicBool>, in_gpu: &AtomicBool) -> Option<Arc<Gpu>> {
        in_gpu.store(true, Ordering::SeqCst);
        if cancel.load(Ordering::SeqCst) { None } else { self.gpu.upgrade() }
    }

    /// `reading`: begun already (`Opening`), as this open would.
    pub fn open(&self, now: ink_open::FitNow, reading: Option<Reading>, cancel: &Arc<AtomicBool>, in_gpu: &AtomicBool) -> OpenResult {
        open_with(Some(cancel), || self.enter_gpu(cancel, in_gpu), &self.path, &self.options, &self.cache, now, reading, self.march, self.pixels)
    }

    /// Opens the model behind the picture shown, with what that was drawn without, for as long as it takes. `show`
    /// is given the model with what is fitted so far, unless the last one given has not been `taken`: where the
    /// picture is a guess, that with more fitted first, whose fits are the model's too. None where the
    /// picture was one kept and the model is just that.
    pub fn refine(
        &self,
        of: Shown,
        cancel: &Arc<AtomicBool>,
        in_gpu: &AtomicBool,
        taken: &(dyn Fn() -> bool + Sync),
        show: &(dyn Fn(Loaded) + Sync),
    ) -> Result<Option<Loaded>, Failed> {
        let t = Instant::now();
        let entry_target = self.path.canonicalize().ok();
        let model = |opened, read_files: &mut Vec<watch::Entry>| {
            let made = loaded(opened, || self.enter_gpu(cancel, in_gpu), &self.path, entry_target.as_deref(), self.march, self.pixels, t, read_files);
            in_gpu.store(false, Ordering::SeqCst);
            release_freed();
            made
        };
        let mut files = Vec::new();
        let offered = |opened| {
            if taken() {
                show(model(opened, &mut Vec::new()).map_err(|e| e.message)?);
            }
            Ok(())
        };
        let options = drawn_here(&self.options);
        // Set once there is some of the model itself: no guess is shown after it.
        let (settled, guessing) = (Arc::new(AtomicBool::new(false)), std::sync::Mutex::new(()));
        let opened = std::thread::scope(|s| {
            if of == Shown::Guess {
                let (settled, guessing, offered, options) = (&settled, &guessing, &offered, &options);
                // The parts first: till they are fitted the wires settle one job at a time.
                let hold = ink_open::ink::lang::HoldAhead::new();
                s.spawn(move || {
                    let _hold = hold;
                    let offered = |opened| {
                        let _one = guessing.lock();
                        if settled.load(Ordering::SeqCst) { Err("settled".into()) } else { offered(opened) }
                    };
                    // Without its wires, and with those that are kept.
                    for unwired in [true, false] {
                        let options = ink_open::Options { unwired, ..options.clone() };
                        match ink_open::open_refining(&self.path, &options, &self.cache, true, settled, offered) {
                            Ok(opened) if !unwired || opened.guessed > 0 => _ = offered(opened),
                            _ => break,
                        }
                    }
                });
            }
            let over = || {
                settled.store(true, Ordering::SeqCst);
                drop(guessing.lock());
            };
            let opened = ink_open::open_refining(&self.path, &options, &self.cache, false, cancel, |opened| {
                over();
                if matches!(of, Shown::Kept | Shown::Older) { Ok(()) } else { offered(opened) }
            });
            over();
            opened
        });
        let made = match opened {
            Ok(o) if of == Shown::Kept && o.kept == ink_open::Keeping::Same => return Ok(None),
            Ok(o) => model(o, &mut files).map(Some),
            Err(e) => {
                files = e.files;
                Err(LoadError { path: self.path.clone(), stage: Stage::Open, message: e.message })
            }
        };
        made.map_err(|error| Failed { error, files })
    }
}

#[allow(clippy::too_many_arguments)]
fn open_with(
    cancel: Option<&Arc<AtomicBool>>,
    enter_gpu: impl Fn() -> Option<Arc<Gpu>>,
    path: &Path,
    options: &ink_open::Options,
    cache: &ink_open::BodyCache,
    now: ink_open::FitNow,
    reading: Option<Reading>,
    march: March,
    pixels: u64,
) -> OpenResult {
    let mut files = Vec::new();
    let opened = open_model(cancel, enter_gpu, path, options, cache, now, reading, march, pixels, &mut files);
    release_freed();
    opened.map_err(|error| Failed { error, files })
}

/// Runs the calling thread behind whatever else wants a core, in this program or another, for as
/// long as it lasts.
pub fn give_way() {
    // SAFETY: each only sets the scheduling of the thread it is called on.
    #[cfg(target_os = "linux")]
    unsafe {
        unsafe extern "C" {
            fn setpriority(which: std::ffi::c_int, who: std::ffi::c_uint, nice: std::ffi::c_int) -> std::ffi::c_int;
        }
        // (PRIO_PROCESS of 0: on Linux the thread alone.)
        setpriority(0, 0, 19);
    }
    #[cfg(target_vendor = "apple")]
    unsafe {
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(class: std::ffi::c_uint, relative: std::ffi::c_int) -> std::ffi::c_int;
        }
        // (QOS_CLASS_UTILITY: work seen to go on, behind what the user waits on.)
        pthread_set_qos_class_self_np(0x11, 0);
    }
    #[cfg(windows)]
    unsafe {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> *mut std::ffi::c_void;
            fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
        }
        // (THREAD_PRIORITY_LOWEST. Under idle's, a busy machine would never fit.)
        SetThreadPriority(GetCurrentThread(), -2);
    }
}

/// Gives the pages freed so far back to the system, one trim at a time.
///
/// `malloc_trim` walks every arena; several at once (opens, previews and refits on
/// their own threads) fight over the arenas' locks and the process's page tables:
/// 16 opens at once spent 83 s in the kernel for 9 s of work.
pub(crate) fn release_freed() {
    static TRIM: AtomicU8 = AtomicU8::new(IDLE);
    one_at_a_time(&TRIM, || {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            unsafe extern "C" {
                fn malloc_trim(pad: usize) -> std::ffi::c_int;
            }
            // SAFETY: glibc's malloc_trim only returns free pages of its own
            // arenas to the system; it is safe from any thread at any time.
            unsafe {
                malloc_trim(0);
            }
        }
    });
}

const IDLE: u8 = 0;
const RUNNING: u8 = 1;
const AGAIN: u8 = 2;

/// Runs `trim` unless one runs already; a call made while it runs asks for one
/// more after it, which starts after the call, so no freed page is kept that a
/// trim of its own would have given back.
fn one_at_a_time(state: &AtomicU8, trim: impl Fn()) {
    let mut seen = state.load(Ordering::Acquire);
    loop {
        let (from, to) = match seen {
            IDLE => (IDLE, RUNNING),
            RUNNING => (RUNNING, AGAIN),
            _ => return,
        };
        match state.compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) if from == IDLE => break,
            Ok(_) => return,
            Err(now) => seen = now,
        }
    }
    loop {
        trim();
        if state.compare_exchange(RUNNING, IDLE, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return;
        }
        state.store(RUNNING, Ordering::Release);
    }
}

#[test]
fn trims_run_one_at_a_time_and_a_call_during_one_gets_another() {
    use std::sync::Barrier;
    use std::sync::atomic::AtomicUsize;
    let state = AtomicU8::new(IDLE);
    let (inside, most, trims) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let trim = || {
        most.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        trims.fetch_add(1, Ordering::SeqCst);
        std::thread::yield_now();
        inside.fetch_sub(1, Ordering::SeqCst);
    };
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| (0..500).for_each(|_| one_at_a_time(&state, trim)));
        }
    });
    assert_eq!(most.load(Ordering::SeqCst), 1, "two trims ran at once");
    assert!((1..=16 * 500).contains(&trims.load(Ordering::SeqCst)));
    assert_eq!(state.load(Ordering::SeqCst), IDLE);

    // A call while a trim runs returns at once, and the running one trims again for it.
    let (started, asked) = (Barrier::new(2), Barrier::new(2));
    let runs = AtomicUsize::new(0);
    std::thread::scope(|s| {
        s.spawn(|| {
            one_at_a_time(&state, || {
                if runs.fetch_add(1, Ordering::SeqCst) == 0 {
                    started.wait();
                    asked.wait();
                }
            })
        });
        started.wait();
        one_at_a_time(&state, || panic!("a second trim at once"));
        asked.wait();
    });
    assert_eq!(runs.load(Ordering::SeqCst), 2, "the call made during the trim was not trimmed for");
    assert_eq!(state.load(Ordering::SeqCst), IDLE);
}

#[allow(clippy::too_many_arguments)]
fn open_model(
    cancel: Option<&Arc<AtomicBool>>,
    enter_gpu: impl Fn() -> Option<Arc<Gpu>>,
    path: &Path,
    options: &ink_open::Options,
    cache: &ink_open::BodyCache,
    now: ink_open::FitNow,
    reading: Option<Reading>,
    march: March,
    pixels: u64,
    read_files: &mut Vec<watch::Entry>,
) -> Result<Loaded, LoadError> {
    let t = reading.as_ref().map_or_else(Instant::now, |r| r.began);
    let entry_target = path.canonicalize().ok();
    let options = &drawn_here(options);
    let mut failed = |e: ink_open::OpenFailure| {
        *read_files = e.files;
        LoadError { path: path.to_path_buf(), stage: Stage::Open, message: e.message }
    };
    let opened = match reading {
        Some(reading) => reading.thread.join().unwrap_or_else(|_| Err(ink_open::OpenFailure { message: "opening the model panicked (see stderr)".into(), files: Vec::new() })),
        None => read(path, options, cache, now, cancel),
    };
    let mut opened = opened.map_err(&mut failed)?;
    if opened.checking && opened.guessed == 0 {
        match loaded(opened, &enter_gpu, path, entry_target.as_deref(), march, pixels, t, read_files) {
            Ok(shown) => return Ok(shown),
            Err(e) => eprintln!("ink-viewport: the picture kept was not drawn ({}), so the model is loaded", e.message),
        }
        opened = ink_open::open_unless_tracking(path, options, Some(cache), now, cancel).map_err(|e| {
            *read_files = e.files;
            LoadError { path: path.to_path_buf(), stage: Stage::Open, message: e.message }
        })?;
    }
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(LoadError { path: path.to_path_buf(), stage: Stage::Open, message: "cancelled".into() });
    }
    loaded(opened, enter_gpu, path, entry_target.as_deref(), march, pixels, t, read_files)
}

/// What was opened (since `t`), on the GPU.
#[allow(clippy::too_many_arguments)]
fn loaded(
    mut opened: ink_open::Opened,
    enter_gpu: impl FnOnce() -> Option<Arc<Gpu>>,
    path: &Path,
    entry_target: Option<&Path>,
    march: March,
    pixels: u64,
    t: Instant,
    read_files: &mut Vec<watch::Entry>,
) -> Result<Loaded, LoadError> {
    let err = |stage, message: String| LoadError { path: path.to_path_buf(), stage, message };
    *read_files = watch::of(path, std::mem::take(&mut opened.files), &opened.file_keys, entry_target);
    read_files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let sources = opened.sources;
    let studies = std::mem::take(&mut opened.studies);
    let names = std::mem::take(&mut opened.labels);
    let mut placed_on = std::mem::take(&mut opened.placed_on);
    let mut products = std::mem::take(&mut opened.products);
    let (what, boxes, box_mm, bodies) = (opened.what.clone(), opened.boxes(), opened.box_mm, opened.dump.bodies.len());
    let (load_s, boxes_s, motion_s) = (opened.load_s, opened.boxes_s, opened.motion_s);
    let (left_out, windowed) = (std::mem::take(&mut opened.left_out), std::mem::take(&mut opened.windowed));
    let (undrawn, said) = (std::mem::take(&mut opened.undrawn), std::mem::take(&mut opened.said));
    let inst_body: Vec<u32> = opened.dump.instances.iter().map(|i| i.body).collect();
    let body_sizes: Vec<[f32; 3]> = opened.dump.bodies.iter().map(|b| [b.hi[0] - b.lo[0], b.hi[1] - b.lo[1], b.hi[2] - b.lo[2]]).collect();
    let body_looks = opened.looks.clone();
    let body_info = std::mem::take(&mut opened.body_info);
    let fit = std::mem::take(&mut opened.fit);
    let (checking, guessed, older) = (opened.checking, opened.guessed, opened.older);
    let open_notes = std::mem::take(&mut opened.notes);
    let strands = opened.strands.take();
    let scene_t = Instant::now();
    let (mut scene, tables, motion) = opened.scene().map_err(|e| err(Stage::Open, e))?;
    let piece_of = scene.piece_of.clone();
    let scene_s = scene_t.elapsed().as_secs_f64();
    let open_s = t.elapsed().as_secs_f64();
    let gpu = enter_gpu().ok_or_else(|| err(Stage::Open, "cancelled".into()))?;
    let notes: Vec<String> = open_notes.into_iter().chain(std::mem::take(&mut scene.notes)).collect();
    if std::env::var("WFH_OPEN_TIMES").is_ok() {
        gpu.notice(format!("ink_open: the scene built in {scene_s:.3} s"));
    }
    gpu.check_alive().map_err(|e| err(Stage::Gpu, e))?;
    gpu.check_limits().map_err(|e| err(Stage::Gpu, e))?;
    let rods: Vec<usize> = strands.iter().flat_map(|s| &s.slots).flat_map(|&s| s..s + crate::strands::PIECES).collect();
    let refused = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let short = gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let model = Model::new(&gpu, scene, tables, pixels, motion, march, (&rods, strands.as_ref().and_then(|s| s.span))).map(|mut model| {
        if let Some((t0, ..)) = model.span() {
            model.at_time(&gpu, t0, false);
        }
        model
    });
    let (short, refused) = (pollster::block_on(short.pop()), pollster::block_on(refused.pop()));
    if let Some(e) = short.or(refused) {
        return Err(err(Stage::Gpu, format!("{}: {e}", gpu.name())));
    }
    let mut model = model.map_err(|e| err(Stage::Gpu, e))?;
    let (bounds, origins) = (model.instance_bounds(), model.instance_origins());
    let parts = inst_body
        .iter()
        .enumerate()
        .map(|(i, &body)| {
            let look = body_looks.get(body as usize).copied().unwrap_or([0.5, 0.5, 0.5, 0.0, 0.5, 0.0]);
            let at = origins.get(i).copied().unwrap_or_default();
            let (lo, hi) = bounds.get(i).copied().flatten().unwrap_or((at, at));
            let info = body_info.get(body as usize);
            PartInfo {
                path: names.get(i).cloned().unwrap_or_else(|| format!("part {i}")),
                instance: i as u32,
                piece_of: piece_of[i].filter(|&of| of != i as u32),
                body,
                body_name: info.map_or_else(String::new, |b| b.name.clone()),
                def_key: info.map_or_else(String::new, |b| b.def_key.clone()),
                local_size: body_sizes.get(body as usize).copied().unwrap_or([0.0; 3]),
                material: info.and_then(|b| b.material.clone()),
                density_kg_m3: info.and_then(|b| b.density_kg_m3),
                catalog: info.and_then(|b| b.catalog.clone()),
                frames: info.map(|b| b.frames.clone()).unwrap_or_default(),
                placed_on: placed_on.get_mut(i).map(std::mem::take).unwrap_or_default(),
                product: products.get_mut(i).and_then(Option::take),
                lo,
                hi,
                color: [look[0], look[1], look[2]],
                transmission: look[5],
            }
        })
        .collect();
    model.names = names;
    model.piece_of = piece_of;
    model.strands = strands;
    let (lo, hi) = model.bounds();
    let revision = Revision { files: std::mem::take(read_files), sources, notes };
    let info = ModelInfo {
        path: path.to_path_buf(),
        name: name_of(path),
        what,
        bodies,
        boxes,
        box_mm,
        lo,
        hi,
        time_span: model.span().map(|(t0, t1, _)| (t0, t1)),
        left_out,
        undrawn,
        said,
        windowed,
        load_s,
        boxes_s,
        motion_s,
        open_s,
        gpu_s: model.ready_s,
        model_bytes: model.passes.robot_bytes,
        fitted_bodies: fit.bodies,
        fitted_boxes: fit.boxes,
        refused_boxes: fit.refused,
        fit_mm: fit.mm,
        fit_s: fit.seconds,
        unfit: fit.unfit,
        fit_pending: fit.pending,
        checking,
        guessed,
        older,
        reused_bodies: fit.cache.reused,
        made_bodies: fit.cache.made,
        shaders_made: model.shaders_made,
        interpreted: model.passes.interpreted(),
        watched: revision.files.len(),
        sources,
        parts,
        studies,
    };
    Ok((model, revision, info))
}

pub fn name_of(path: &Path) -> String {
    path.file_stem().map_or_else(|| path.to_string_lossy().into_owned(), |s| s.to_string_lossy().into_owned())
}
