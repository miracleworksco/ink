use crate::lit::studio::StudioPreset;
use crate::load::{self, LoadError, ModelInfo, Stage};
use crate::memory::{self, Memory};
use crate::shapes::March;
use crate::viewer::draw::Gpu;
use crate::viewer::view::{self, Viewer};
use crate::viewer::watch::{self, Watch};
use crate::{OpenOptions, ink_open, lit, viewer};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

mod scene_ctl;
mod snapshot;
mod types;

#[cfg(test)]
mod tests;

pub use types::{CameraPose, Drag, Event, FrameInfo, FrameSubmission, Image, Input, LookMode, SlicePlane, ViewPreset, path_matches};

use crate::strands::{self, Strands};
use snapshot::{SNAPSHOT_POLL, Snapshot};
use types::{Shown, dpi, render_scale, say_once};

struct Pending<T = load::Loaded> {
    reload: bool,
    began: Instant,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<T, load::Failed>>,
    worker: OpenWorker,
}

/// How long after a reload begins what else is saved begins it again: files saved one after another are one change. Later
/// ones wait for it, so a model saved again and again is still shown.
const SAVES: Duration = Duration::from_millis(400);

struct OpenWorker {
    thread: std::thread::JoinHandle<()>,
    in_gpu: Arc<AtomicBool>,
}

/// What a host gave to be woken by (`Viewport::set_wake`).
#[derive(Clone, Default)]
struct Waker(Arc<Mutex<Option<Wake>>>);
type Wake = Arc<dyn Fn() + Send + Sync>;

impl Waker {
    fn wake(&self) {
        // (Not called with the lock held: a host may wait on the thread that sets it.)
        let wake = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    fn set(&self, wake: Option<Wake>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = wake;
    }
}

impl<T: Send + 'static> Pending<T> {
    fn spawn(wake: &Waker, stop: Arc<AtomicBool>, reload: bool, open: impl FnOnce(&Arc<AtomicBool>, &AtomicBool) -> Result<T, load::Failed> + Send + 'static) -> Self {
        Self::following(wake, stop, reload, move |stop, in_gpu, _| open(stop, in_gpu))
    }

    /// `spawn`, `open` giving what it has on the way too. Whoever polls for either is woken as it comes.
    fn following(
        wake: &Waker,
        stop: Arc<AtomicBool>,
        reload: bool,
        open: impl FnOnce(&Arc<AtomicBool>, &AtomicBool, &(dyn Fn(T) + Sync)) -> Result<T, load::Failed> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let in_gpu = Arc::new(AtomicBool::new(false));
        let (cancel, phase, wake) = (stop.clone(), in_gpu.clone(), wake.clone());
        let thread = std::thread::spawn(move || {
            let last = open(&cancel, &phase, &|it| {
                let _ = tx.send(Ok(it));
                wake.wake();
            });
            let _ = tx.send(last);
            // (Done with the GPU before it wakes anyone: a viewport let go of waits for that, and not for its host.)
            phase.store(false, Ordering::Release);
            wake.wake();
        });
        Self { reload, began: Instant::now(), stop, rx, worker: OpenWorker { thread, in_gpu } }
    }

    /// What else is saved now begins it again.
    fn saving(&self) -> bool {
        self.reload && self.began.elapsed() < SAVES
    }

    fn retire(self) -> OpenWorker {
        self.stop.store(true, Ordering::SeqCst);
        self.worker
    }
}

pub struct Viewport {
    pub(crate) v: Viewer,
    file: Option<PathBuf>,
    options: OpenOptions,
    info: Option<ModelInfo>,
    watch: Option<Watch>,
    looked: Instant,
    pending: Option<Pending>,
    retired: Vec<OpenWorker>,
    /// Makes shaders before a model asks (`make_shaders_ahead`).
    ahead: Option<OpenWorker>,
    march: March,
    format: wgpu::TextureFormat,
    shown: Shown,
    focus: Option<String>,
    selection: Vec<u32>,
    pending_colors: Vec<Option<[f32; 3]>>,
    cache: Arc<ink_open::BodyCache>,
    /// The fits the model shown was drawn without, going on: each model they give is shown in turn. Or the
    /// load a kept picture is checked by, which gives none where it comes to the same.
    refine: Option<(Pending<Option<load::Loaded>>, load::Revision)>,
    /// How many of those are waiting to be shown.
    unshown: Arc<AtomicUsize>,
    eye: Arc<ink_open::Eye>,
    fit_workers: Arc<()>,
    speed_up_ready: bool,
    snapshot: Option<Result<Snapshot, String>>,
    said: Vec<String>,
    strands: Option<Strands>,
    /// The model was opened to be drawn as it is, by a host that waits: so are its strands.
    strands_waited: bool,
    last_revision: Option<load::Revision>,
    closed: Arc<AtomicBool>,
    wake: Waker,
}

impl Drop for Viewport {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        self.wake.set(None);
        self.retire_opens();
        self.retired.extend(self.ahead.take());
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            self.reap_opens();
            let left = deadline.saturating_duration_since(Instant::now());
            if self.retired.is_empty() || left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(1)));
        }
        for worker in self.retired.drain(..) {
            if worker.in_gpu.load(Ordering::SeqCst) {
                let _ = worker.thread.join();
            }
        }
        drop(std::mem::take(&mut *self.v.gpu.workers.lock().unwrap_or_else(|e| e.into_inner())));
    }
}

/// `lit::make_ahead`, off this thread. (One that fails says nothing, and is not kept: whoever wants the shader makes it again, and is told.)
fn make_shaders_ahead(gpu: &Arc<Gpu>, closed: Arc<AtomicBool>) -> Option<OpenWorker> {
    if crate::frame::compiles_in_turn(&gpu.device) {
        return None;
    }
    let (gpu, in_gpu) = (gpu.clone(), Arc::new(AtomicBool::new(true)));
    let phase = in_gpu.clone();
    let make = move || {
        {
            let new = gpu.new_to_shaders();
            let _within = gpu.keeper.enter_ahead();
            let _ = crate::readback::gpu_errors(&gpu.device, || lit::make_ahead(&gpu.device, &gpu.queue, &closed, new));
            gpu.save_pipelines();
        }
        drop(gpu);
        phase.store(false, Ordering::Release);
    };
    let thread = std::thread::Builder::new().name("ink-shaders".into()).spawn(make).ok()?;
    Some(OpenWorker { thread, in_gpu })
}

impl Viewport {
    /// Fitted bodies and formulas are kept on disk (`BodyCache::persistent`): a restart reuses them.
    pub fn new(gpu: Arc<Gpu>, format: wgpu::TextureFormat, size: (u32, u32), scale: f64) -> Viewport {
        Viewport::with_cache(gpu, format, size, scale, Arc::new(ink_open::BodyCache::persistent()))
    }

    /// `new`, of a model whose reading was begun before there was a GPU: as `load_ink_in_background` after it.
    pub fn opening(gpu: Arc<Gpu>, format: wgpu::TextureFormat, size: (u32, u32), scale: f64, model: load::Opening) -> Viewport {
        let load::Opening { path, options, cache, stop, read } = model;
        let mut vp = Viewport::with_cache(gpu, format, size, scale, cache);
        vp.begin(&path, options);
        let (job, now) = (vp.job(&path, vp.march), vp.fit_now(false));
        vp.pending = Some(Pending::spawn(&vp.wake, stop.take(), false, move |stop, in_gpu| job.open(now, Some(read), stop, in_gpu)));
        vp
    }

    /// `new`, its cache in memory alone: what it fits, and reuses, its own (tests, cold timings).
    #[doc(hidden)]
    pub fn new_in_memory(gpu: Arc<Gpu>, format: wgpu::TextureFormat, size: (u32, u32), scale: f64) -> Viewport {
        Viewport::with_cache(gpu, format, size, scale, Arc::new(ink_open::BodyCache::new()))
    }

    fn with_cache(gpu: Arc<Gpu>, format: wgpu::TextureFormat, size: (u32, u32), scale: f64, cache: Arc<ink_open::BodyCache>) -> Viewport {
        let closed = Arc::new(AtomicBool::new(false));
        let ahead = make_shaders_ahead(&gpu, closed.clone());
        let mut v = Viewer::new(gpu, format, (size.0.max(1), size.1.max(1)), render_scale(scale).unwrap_or(1.0));
        v.overlay = false;
        v.loading = false;
        Viewport {
            v,
            file: None,
            options: OpenOptions::default(),
            info: None,
            watch: None,
            looked: Instant::now(),
            pending: None,
            retired: Vec::new(),
            ahead,
            march: March::Sampling,
            format,
            shown: Shown::All,
            focus: None,
            selection: Vec::new(),
            pending_colors: Vec::new(),
            cache,
            refine: None,
            unshown: Default::default(),
            eye: Default::default(),
            fit_workers: Arc::new(()),
            speed_up_ready: false,
            snapshot: None,
            said: Vec::new(),
            strands: None,
            strands_waited: false,
            last_revision: None,
            closed,
            wake: Default::default(),
        }
    }

    pub fn gpu(&self) -> &Arc<Gpu> {
        &self.v.gpu
    }

    /// Off by default: a host draws its own.
    pub fn set_overlay(&mut self, on: bool) {
        self.v.set_overlay(on);
    }

    /// Blocks. The model shown before is dropped first; the file and its imports are watched for saves. Where its fits may
    /// follow (`fit_in_background`) this may be a picture for the while, which `snapshot` refuses until it is the model
    /// itself: see `ModelInfo::whole` and `refining`.
    pub fn load_ink(&mut self, path: &Path) -> Result<ModelInfo, LoadError> {
        self.load_ink_with(path, OpenOptions::default())
    }

    pub fn load_ink_with(&mut self, path: &Path, options: OpenOptions) -> Result<ModelInfo, LoadError> {
        self.begin(path, options);
        let info = self.open_now(path, self.march, false);
        // (It is drawn whole, and is as large as its strands make it.)
        self.strands_waited = !self.options.fit_in_background;
        self.place_now();
        info
    }

    /// `load_ink_with` off this thread; `poll_watch` reports `Event::Loaded` or `LoadFailed`.
    pub fn load_ink_in_background(&mut self, path: &Path, options: OpenOptions) {
        self.begin(path, options);
        let (job, now) = (self.job(path, self.march), self.fit_now(false));
        self.pending = Some(Pending::spawn(&self.wake, Default::default(), false, move |stop, in_gpu| job.open(now, None, stop, in_gpu)));
    }

    fn open_now(&mut self, path: &Path, march: March, save: bool) -> Result<ModelInfo, LoadError> {
        let (fw, fh) = self.v.full();
        let stop = Arc::default();
        let r = load::open(&self.v.gpu, path, &self.options, &self.cache, self.fit_now(save), march, fw as u64 * fh as u64, &stop);
        self.opened(r, save, stop)
    }

    fn job(&self, path: &Path, march: March) -> load::Job {
        let (fw, fh) = self.v.full();
        let options = OpenOptions { eye: Some(self.eye.clone()), ..self.options.clone() };
        load::Job { gpu: Arc::downgrade(&self.v.gpu), path: path.to_path_buf(), options, cache: self.cache.clone(), march, pixels: fw as u64 * fh as u64 }
    }

    fn retire_opens(&mut self) {
        self.retired.extend(self.pending.take().map(Pending::retire));
        self.retire_refine();
    }

    fn retire_refine(&mut self) {
        self.retired.extend(self.refine.take().map(|(pending, _)| pending.retire()));
    }

    fn forget_model(&mut self, why: &str, name: &str) {
        self.stop_snapshot(why);
        self.retire_opens();
        self.speed_up_ready = false;
        self.set_selected_instances(&[]);
        self.pending_colors.clear();
        self.v.set_arrows(&[]);
        self.v.set_sim_overlays(Vec::new());
        self.v.unload(name);
        (self.strands, self.v.estimated, self.strands_waited) = (None, None, false);
        self.v.set_slice(None);
        self.last_revision = None;
        (self.shown, self.focus) = (Shown::All, None);
    }

    fn begin(&mut self, path: &Path, options: OpenOptions) {
        self.forget_model("another model was opened", &load::name_of(path));
        (self.file, self.options, self.info, self.watch) = (Some(path.to_path_buf()), options, None, Some(Watch::file(path)));
        self.looked = Instant::now();
    }

    fn opened(&mut self, r: load::OpenResult, reload: bool, stop: Arc<AtomicBool>) -> Result<ModelInfo, LoadError> {
        let reload = reload && self.v.model.is_some();
        match r {
            Ok((mut model, mut revision, info)) => {
                self.restore_instance_colors(&mut model, &info);
                let fresh = !reload || self.last_revision.as_ref() != Some(&revision);
                self.string(model.strands.take());
                if reload {
                    self.v.reloaded(model);
                } else {
                    self.v.loaded(model);
                }
                self.say(std::mem::take(&mut revision.notes), fresh);
                self.last_revision = Some(revision.clone());
                self.watch = Some(Watch::new(revision.files.clone()));
                if !reload {
                    self.looked = Instant::now();
                }
                self.show_opened_model(&info);
                self.speed_up_ready = info.whole();
                if self.speed_up_ready || !self.start_refine(revision, stop.clone()) {
                    stop.store(true, Ordering::SeqCst);
                    self.start_speed_up_if_ready();
                }
                Ok(info)
            }
            Err(load::Failed { error: e, files }) => {
                stop.store(true, Ordering::SeqCst);
                if let Some(watch) = &mut self.watch {
                    watch.extend(files);
                }
                if !reload {
                    self.v.loading = false;
                }
                self.v.reload_failed(e.message.clone());
                if reload {
                    self.speed_up_ready = true;
                    self.start_speed_up_if_ready();
                }
                Err(e)
            }
        }
    }

    fn fit_now(&self, save: bool) -> ink_open::FitNow {
        match (self.options.fit && self.options.fit_in_background, save) {
            (false, _) | (_, false) => load::first_fit(&self.options),
            (true, true) => ink_open::FitNow::For(self.options.save_fit_seconds),
        }
    }

    fn say(&mut self, notes: Vec<String>, fresh: bool) {
        say_once(&mut self.said, &mut self.v.warnings, notes, fresh);
    }

    fn start_refine(&mut self, revision: load::Revision, stop: Arc<AtomicBool>) -> bool {
        let Some(path) = self.file.clone() else {
            return false;
        };
        self.look_for_fits();
        let job = self.job(&path, self.v.march().unwrap_or(self.march));
        self.unshown = Default::default();
        let (worker, unshown) = (self.fit_workers.clone(), self.unshown.clone());
        let of = self.info.as_ref().map_or(load::Shown::Part, ModelInfo::shown);
        let pending = Pending::following(&self.wake, stop, true, move |stop, in_gpu, give| {
            let show = |model| {
                unshown.fetch_add(1, Ordering::SeqCst);
                give(Some(model));
            };
            let result = job.refine(of, stop, in_gpu, &|| unshown.load(Ordering::SeqCst) == 0, &show);
            drop(worker);
            result
        });
        self.refine = Some((pending, revision));
        true
    }

    fn start_speed_up_if_ready(&mut self) {
        if self.speed_up_ready && self.pending.is_none() && self.refine.is_none() && Arc::strong_count(&self.fit_workers) == 1 {
            self.speed_up_ready = false;
            self.v.start_speed_up();
        }
    }

    /// The fits are told where the eye is: what is largest from there is fitted first.
    fn look_for_fits(&self) {
        if let Some(n) = &self.v.nav {
            let corner = (n.lens.scale * (1.0 + (n.lens.w / n.lens.h).powi(2)).sqrt()).atan();
            self.eye.set(n.pose.eye, n.pose.axes().2, corner);
        }
    }

    /// The model shown is not whole yet (`ModelInfo::whole`): `Event::Refined` comes with each one that shows more of it, the last whole.
    pub fn refining(&self) -> bool {
        self.refine.is_some()
    }

    /// Blocks. On failure the last model stays shown and `last_error` says why.
    pub fn reload(&mut self) -> Result<ModelInfo, LoadError> {
        let Some(path) = self.file.clone() else {
            return Err(LoadError { path: PathBuf::new(), stage: Stage::NoFile, message: "no .ink file was opened".into() });
        };
        self.retire_opens();
        self.open_now(&path, self.v.march().unwrap_or(self.march), true)
    }

    fn reap_opens(&mut self) {
        let mut i = 0;
        while i < self.retired.len() {
            if self.retired[i].thread.is_finished() {
                let _ = self.retired.swap_remove(i).thread.join();
            } else {
                i += 1;
            }
        }
    }

    fn panicked(&self) -> load::Failed {
        let error = LoadError { path: self.file.clone().unwrap_or_default(), stage: Stage::Open, message: "opening the model panicked (see stderr)".into() };
        load::Failed { error, files: Vec::new() }
    }

    /// Never waits. Call each turn of the host's loop and at `next_wake`.
    pub fn poll_watch(&mut self) -> Option<Event> {
        self.reap_opens();
        if let Some((p, original)) = &self.refine {
            match p.rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                Ok(Ok(None)) if original.is_current() => {
                    self.retire_refine();
                    self.speed_up_ready = true;
                    self.start_speed_up_if_ready();
                    let info = self.info.as_mut()?;
                    info.checking = false;
                    return Some(Event::Refined(info.clone()));
                }
                // (What another build kept is let go of whole: that read a std of its own, and nothing picked on it is on this.)
                Ok(Ok(Some(made))) if self.info.as_ref().is_some_and(|i| i.older) && original.is_current() => {
                    self.retire_refine();
                    return self.opened(Ok(made), true, Default::default()).ok().map(Event::Refined);
                }
                Ok(Ok(Some((mut model, mut revision, info)))) if revision == *original && original.is_current() => {
                    self.unshown.fetch_sub(usize::from(!info.whole()), Ordering::SeqCst);
                    if info.whole() {
                        self.retire_refine();
                    }
                    self.restore_instance_colors(&mut model, &info);
                    match (&mut self.strands, &model.strands) {
                        (Some(s), Some(of)) => s.moved_to(of),
                        // (What was kept of it has none.)
                        _ => self.string(model.strands.take()),
                    }
                    self.v.refined(model);
                    self.say(std::mem::take(&mut revision.notes), false);
                    self.show_opened_model(&info);
                    self.speed_up_ready = info.whole();
                    self.start_speed_up_if_ready();
                    return Some(Event::Refined(info));
                }
                // What its author is to mend, and all there is of it to show is a guess, or another build's.
                r @ (Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected)) if self.v.provisional.is_some() && original.is_current() => {
                    let e = r.map_or_else(|_| self.panicked(), |r| r.err().expect("it failed"));
                    self.retire_refine();
                    return self.opened(Err(e), true, Default::default()).err().map(Event::ReloadFailed);
                }
                r => {
                    match r {
                        Ok(Err(e)) => self.v.warnings.push(format!("the fitted boxes were not made: {}", e.error)),
                        Err(_) => self.v.warnings.push("the background fit stopped before returning a model".into()),
                        Ok(Ok(_)) => {}
                    }
                    self.speed_up_ready = original.is_current();
                    self.retire_refine();
                }
            }
        }
        let mut began = None;
        if let Some(p) = &self.pending {
            let r = match p.rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Empty) if p.saving() => None,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(self.panicked())),
            };
            began = Some(p.began);
            if let Some(r) = r {
                // On a save the first picture can still have proofs running. They and the refinement
                // belong to the same open, stopped together when the model goes away.
                let Pending { reload, worker, stop, .. } = self.pending.take().unwrap();
                self.retired.push(worker);
                self.looked = Instant::now();
                return Some(match self.opened(r, reload, stop) {
                    Ok(i) if reload => Event::Reloaded(i),
                    Ok(i) => Event::Loaded(i),
                    // A save can fail again before the first model is visible.
                    Err(e) if self.v.model.is_some() => Event::ReloadFailed(e),
                    Err(e) => Event::LoadFailed(e),
                });
            }
        }
        if self.looked.elapsed() < self.watch.as_ref().map_or(watch::EVERY, Watch::every) {
            self.start_speed_up_if_ready();
            return None;
        }
        self.looked = Instant::now();
        let (Some(w), Some(path)) = (&mut self.watch, &self.file) else { return None };
        if !w.poll() {
            self.start_speed_up_if_ready();
            return None;
        }
        let (job, now) = (self.job(path, self.v.march().unwrap_or(self.march)), self.fit_now(true));
        self.retire_opens();
        let mut pending = Pending::spawn(&self.wake, Default::default(), true, move |stop, in_gpu| job.open(now, None, stop, in_gpu));
        // (Begun again, it is the same change's: `SAVES` from its first.)
        pending.began = began.unwrap_or(pending.began);
        self.pending = Some(pending);
        self.v.reading_again();
        Some(Event::Reloading)
    }

    pub fn unload(&mut self) {
        self.forget_model("the model was unloaded", "");
        self.v.loading = false;
        (self.file, self.info, self.watch) = (None, None, None);
        self.cache.clear();
    }

    pub fn cached_bodies(&self) -> usize {
        let (a, b) = self.cache.len();
        a + b
    }

    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    /// Shaders that draw the model faster, or a ghost's formula in place of its film, are being made.
    pub fn upgrading(&self) -> bool {
        self.v.speeding() || self.v.films()
    }

    pub fn model(&self) -> Option<&ModelInfo> {
        self.info.as_ref()
    }

    /// Also after a failed load.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.v.stale.as_deref()
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn input(&mut self, input: Input) {
        let v = &mut self.v;
        let i = match input {
            Input::Cursor { x, y } => view::Input::Cursor(x, y),
            Input::Press(d) => view::Input::Press { slide: d == Drag::Pan },
            Input::Release => view::Input::Release,
            Input::CancelClick => return v.cancel_click(),
            Input::Wheel(n) => view::Input::Wheel(n),
            Input::Pinch(d) if d.is_finite() && d > -1.0 => view::Input::Wheel(-(1.0 + d).ln() / (1.0 - viewer::nav::NOTCH).ln()),
            Input::Pinch(_) => return,
            Input::Fit => view::Input::Fit,
            Input::Home => view::Input::Home,
            Input::Resize { width, height } => view::Input::Resize(width, height),
            Input::Dpi(d) => match dpi(d) {
                Some(d) => view::Input::Dpi(d),
                None => return,
            },
            Input::RenderScale(s) => {
                let Some(s) = render_scale(s) else { return };
                v.scale = s;
                view::Input::Resize(v.size.0, v.size.1)
            }
            Input::Look(m) => {
                v.input(view::Input::Moving(Some(match m {
                    LookMode::DraftWhileMoving => view::Moving::Draft,
                    LookMode::Draft => view::Moving::Always,
                    LookMode::Real | LookMode::Plain => view::Moving::Real,
                })));
                view::Input::Lit(Some(m != LookMode::Plain))
            }
            Input::SpaceMouse(a) => view::Input::Cap(a),
            Input::SpaceMouseButton(b) => view::Input::CapButton(b),
            Input::Play(p) => view::Input::Play(p),
            Input::Time(t) => view::Input::Time(t),
            Input::March(m) => view::Input::March(m),
            Input::Unselect => {
                self.set_selected_instances(&[]);
                view::Input::Unpick
            }
        };
        let size = self.v.size;
        self.v.input(i);
        if self.v.size != size {
            self.stop_snapshot("the viewport was resized");
        }
    }

    pub fn tick(&mut self, dt: f64) {
        self.start_speed_up_if_ready();
        if self.refine.is_some() {
            self.look_for_fits();
        }
        // (A picture asked for while it plays is of the moment its strands are waited for at.)
        let waits = matches!(&self.snapshot, Some(Ok(shot)) if !shot.under_way()) && self.strands_behind();
        self.v.tick(if waits { 0.0 } else { dt });
        self.follow_strands(self.v.time, Some(strands::SOON));
        self.v.poll();
    }

    /// The strands of a model just opened, in place of the last one's.
    fn string(&mut self, of: Option<strands::Opened>) {
        self.strands = of.and_then(|of| {
            let wake = self.wake.clone();
            Strands::new(of, Arc::new(move || wake.wake())).unwrap_or_else(|e| {
                self.v.warnings.push(e);
                None
            })
        });
        self.v.estimated = self.strands.as_ref().map(|_| true);
    }

    /// The one place a strand's settle is taken in: the shapes at moment `t`, waited for `wait` at most (none: till they are there).
    fn follow_strands(&mut self, t: f64, wait: Option<Duration>) {
        let Some(s) = &mut self.strands else { return };
        if let Some(rods) = s.follow(t, wait) {
            self.v.set_rods(s.slots(), rods);
            self.v.warnings.extend(s.newly_failed());
        }
        self.v.estimated = Some(s.behind(t));
    }

    /// Where everything is at the moment shown, for who asks: strands as they are there where the host waits for them, else
    /// as near as they are known.
    pub(super) fn place_now(&mut self) {
        self.follow_strands(self.v.time, if self.strands_waited { None } else { Some(Duration::ZERO) });
        self.v.place_now();
    }

    /// The next picture of a film is to be drawn, or the `first` of a shot, `fps` of them a second.
    pub fn next_picture(&mut self, first: bool, fps: f64) {
        if let Some(s) = &mut self.strands {
            s.next_picture(first, (strands::EASE.as_secs_f64() * fps).round() as usize);
        }
    }

    pub fn has_strands(&self) -> bool {
        self.strands.is_some()
    }

    /// Values of the model's params for its strands to follow, the rest as it was opened; `tick` settles them.
    pub fn pose_strands(&mut self, values: &[(&str, f64)]) -> Result<(), String> {
        self.strands.as_mut().ok_or("the model has no strands")?.give(values)
    }

    /// Whether the strands drawn are of a pose before the one shown. They are an estimate in any case.
    pub fn strands_behind(&self) -> bool {
        self.strands.as_ref().is_some_and(|s| s.behind(self.v.time))
    }

    pub fn set_time(&mut self, t: f64) {
        self.input(Input::Time(t));
    }

    pub fn time(&self) -> f64 {
        self.v.time
    }

    pub fn time_span(&self) -> Option<(f64, f64)> {
        self.v.model.as_ref()?.span().map(|(t0, t1, _)| (t0, t1))
    }

    pub fn playing(&self) -> bool {
        self.v.plays()
    }

    pub fn look(&self) -> LookMode {
        match (self.v.lit, self.v.moving_look) {
            (false, _) => LookMode::Plain,
            (true, view::Moving::Draft) => LookMode::DraftWhileMoving,
            (true, view::Moving::Always) => LookMode::Draft,
            (true, view::Moving::Real) => LookMode::Real,
        }
    }

    pub fn set_ao(&mut self, on: bool) {
        self.v.set_ao(on);
    }

    pub fn ao(&self) -> bool {
        self.v.ao
    }

    pub fn set_studio(&mut self, preset: StudioPreset) {
        self.v.set_studio(preset);
    }

    pub fn studio(&self) -> StudioPreset {
        self.v.studio
    }

    /// Moving pictures are sized to fit a frame of `fps` (30 to 240; default 60).
    pub fn set_target_fps(&mut self, fps: f64) {
        let fps = if fps.is_finite() { fps.clamp(30.0, 240.0) } else { 60.0 };
        self.v.moving_ms = 1000.0 / fps;
    }

    /// The most share of the window's pixels each way a moving picture draws, in (0, 1]
    /// (1: as many as the frame budget allows); the window gathers the rest over frames. (Of one with ghosts, as much as
    /// that costs: its solid parts are drawn at more, `pace::with_ghosts`.)
    pub fn set_moving_scale(&mut self, most: f64) {
        if let Some(s) = render_scale(most) {
            self.v.moving_share_most = s;
        }
    }

    pub fn target_fps(&self) -> f64 {
        1000.0 / self.v.moving_ms
    }

    pub fn size(&self) -> (u32, u32) {
        self.v.size
    }

    /// Blocks until the GPU is done. None where nothing new was drawn.
    pub fn render_to(&mut self, target: &wgpu::TextureView) -> Result<Option<FrameInfo>, String> {
        Ok(self.v.frame(target)?.map(|f| FrameInfo::of(&f)))
    }

    /// Present only `Submitted` and `Ready`; poll while `frame_pending` before acquiring another target.
    pub fn submit_frame(&mut self, target: &wgpu::TextureView) -> Result<FrameSubmission, String> {
        if self.v.frame_pending() {
            return Ok(FrameSubmission::Pending);
        }
        let frame = self.v.submit_frame(target)?;
        Ok(if self.v.resting_in_progress() {
            FrameSubmission::Pending
        } else if self.v.frame_pending() {
            FrameSubmission::Submitted
        } else {
            FrameSubmission::Ready(frame.as_ref().map(FrameInfo::of))
        })
    }

    /// Never waits; gives each queued picture's timings once.
    pub fn poll_frame(&mut self) -> Result<Option<FrameInfo>, String> {
        Ok(self.v.poll_frame()?.as_ref().map(FrameInfo::of))
    }

    pub fn frame_pending(&self) -> bool {
        self.v.frame_pending()
    }

    pub fn take_warnings(&mut self) -> Vec<String> {
        self.v.take_warnings()
    }

    /// Draw while true; otherwise sleep until an input or `next_wake`.
    pub fn wants_frame(&self) -> bool {
        self.v.wants_redraw() || self.v.wants_corner() || self.strands.as_ref().is_some_and(|s| s.due(self.v.time))
    }

    /// `wake` is called, on another thread, as a model opened off this one, read again or fitted further is there for
    /// `poll_watch`: a host asleep till `next_wake` would find it up to a quarter of a second late.
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake.set(Some(Arc::new(wake)));
    }

    /// When to call `poll_watch` and `tick` again with no input. None: nothing waits.
    pub fn next_wake(&self) -> Option<Instant> {
        let soon = Instant::now() + Duration::from_millis(250);
        let at = [
            (self.pending.is_some() || self.refine.is_some() || self.v.preparing().is_some() || self.v.speeding() || self.v.films()).then_some(soon),
            self.watch.as_ref().filter(|_| self.pending.as_ref().is_none_or(Pending::saving)).map(|w| self.looked + w.every()),
            (self.snapshot.is_some() || self.strands_behind()).then(|| Instant::now() + SNAPSHOT_POLL),
        ];
        at.into_iter().flatten().min()
    }

    pub fn memory(&self) -> Memory {
        let model = self.v.model.as_ref().map_or(0, |m| m.passes.robot_bytes);
        let picture = self.v.model.as_ref().map_or(0, |m| m.passes.frame_bytes(m.passes.gbuf.size() / lit::GBUF_BYTES)) + self.v.window_bytes();
        let held = model + picture;
        Memory { model, picture, held, budget: self.v.gpu.memory.budget(held), device: memory::device_bytes(&self.v.gpu.device) }
    }

    pub fn status(&self) -> String {
        self.v.title()
    }
}

/// A 3Dconnexion CAD mouse (Linux evdev with focus-gated EVIOCGRAB + joydev fallback; macOS IOKit with focus-gated device seize).
/// `wake` is called on every report or connection status change.
pub struct SpaceMouse {
    shared: Arc<Mutex<viewer::spacemouse::Shared>>,
    was: [f64; 6],
}

impl SpaceMouse {
    pub fn spawn(wake: impl Fn() + Send + 'static) -> SpaceMouse {
        SpaceMouse { shared: viewer::spacemouse::spawn(wake), was: [0.0; 6] }
    }

    /// Updates window focus immediately, acquiring exclusive device grab while focused and releasing it on blur.
    pub fn set_focused(&mut self, focused: bool) {
        if let Ok(s) = self.shared.lock() {
            s.set_focused(focused);
        }
    }

    /// Current native connection and exclusive-grab status.
    pub fn status(&self) -> viewer::spacemouse::Status {
        self.shared.lock().map(|s| s.status).unwrap_or_default()
    }

    /// Whether this platform has a native focus-gated SpaceMouse reader.
    pub const fn native_supported() -> bool {
        viewer::spacemouse::native_supported()
    }

    /// Not `focused`: the cap at rest, no buttons, and exclusive device grab released.
    pub fn inputs(&mut self, focused: bool) -> Vec<Input> {
        let (axes, pressed) = {
            let mut s = self.shared.lock().unwrap();
            s.set_focused(focused);
            (s.axes, std::mem::take(&mut s.pressed))
        };
        let axes = if focused { axes } else { [0.0; 6] };
        let mut out = Vec::new();
        if axes != self.was {
            out.push(Input::SpaceMouse(axes));
            self.was = axes;
        }
        out.extend(pressed.into_iter().filter(|_| focused).map(Input::SpaceMouseButton));
        out
    }
}
