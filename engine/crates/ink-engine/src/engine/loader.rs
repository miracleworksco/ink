//! Opening, reloading, reopening from the recent cache, and awaiting in-flight builds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ink_viewport::ink_open::{OpenFailure, OpenProgress, OpenStage};
use ink_viewport::viewer::watch;

use crate::dto::{BuildProgressDto, DroppedParamDto, EvidenceState};
use crate::engine::Engine;
use crate::inner::{EngineInner, Write};
use crate::load::{InputsKey, LoadedGeometry, OpenInputs, load_ink_exact, load_progressive};
use crate::model_mass::{self, MassStatus};
use crate::viewer_mcp::{BuildStatus, ViewerBuildingError};

const PREVIEW_SECONDS: f64 = 0.15;
/// A settling open (`POST /params` with `settle`) fits within this before it draws a preview: the
/// picture it replaces is already right, so a box proxy would flash.
pub(crate) const SETTLE_SECONDS: f64 = 120.0;
/// How often an arming sweep looks whether its open drew or was refused.
const ARM_POLL: Duration = Duration::from_millis(25);
/// Warm live-edit reloads already display the previous exact scene on screen; give typical
/// single-body refits enough time to finish exact in one hop (avoiding a proxy flash, double
/// build, and full `Scene` rebuild) while still falling back to progressive previews on heavy edits.
const RELOAD_PREVIEW_SECONDS: f64 = 0.75;

type Hook = Box<dyn FnOnce() + Send>;

/// One open asked of the engine, fixed when asked (`EngineInner::ask`): the document, the inputs
/// it is opened with, and the request that orders it against every other. A cache hit, a loader's
/// result, a refusal's retry and the evidence started on a scene all belong to one request, and
/// land only while it is still the latest.
#[derive(Clone, Debug)]
pub(crate) struct OpenRequest {
    pub(crate) seq: u64,
    pub(crate) path: PathBuf,
    pub(crate) target: Option<String>,
    pub(crate) inputs: OpenInputs,
}

/// What an open serves: a request already asked, or a reload of the file shown after an edit,
/// asked when it starts (only while load `generation` is still the latest load).
enum Ask {
    Open(OpenRequest),
    Reload { path: PathBuf, target: Option<String>, generation: u64 },
}

/// How arming a sweep ended (`Engine::arm_sweep`).
#[derive(Debug, PartialEq)]
pub(crate) enum Armed {
    /// Its open got past the kernel's load, which refuses a sweep, or drew: the sweep is the timeline.
    Accepted,
    /// The kernel refused the sweep, and the file is drawn again without it.
    Refused(String),
    /// A later change (another write, file or target, an edit) asked for another open first.
    Superseded,
    /// Its open failed for another reason, such as an edit that broke the file.
    Failed(String),
    /// Still parsing past the wait budget: the state says how it ends.
    Pending,
}

/// `POST /params/sweep`: `name` swept from `lo` to `hi`, starting at `value`, the routine's own
/// time held at `held_t`, and every other param at `values` when given.
pub(crate) struct ArmSweep {
    pub(crate) name: String,
    pub(crate) lo: f64,
    pub(crate) hi: f64,
    pub(crate) value: Option<f64>,
    pub(crate) held_t: Option<f64>,
    pub(crate) values: Option<(BTreeMap<String, f64>, BTreeMap<String, String>)>,
}

const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(120);

/// How long checks and mass wait after the viewer fetches the bundle. A cold viewer still
/// compiles shaders and uploads every buffer before its first frame; a warm one, reloading the
/// scene it shows, only uploads a delta.
pub(crate) const EVIDENCE_AFTER_COLD_BUNDLE: Duration = Duration::from_millis(900);
pub(crate) const EVIDENCE_AFTER_RELOAD_BUNDLE: Duration = Duration::from_millis(150);

fn phase_rank(phase: &str) -> u8 {
    match phase {
        "parsing" => 0,
        "compiling" => 1,
        _ => 2,
    }
}

/// Applies a finished `LoadedGeometry` into `EngineInner` and starts background checks/mass.
fn apply_loaded(engine: &Engine, g: &mut EngineInner, req: &OpenRequest, loaded: LoadedGeometry) {
    g.refining = !loaded.exact();
    g.recent.keep(&req.path, req.target.as_deref(), &req.inputs.key(), &loaded);
    // file and target already describe the request. Compare the two fitted scenes instead.
    let same_target = g.assembly.file == loaded.assembly.file && g.assembly.what == loaded.assembly.what;
    let edited = g.assembly.sources != loaded.assembly.sources;
    let warm = same_target && g.warm_target;
    g.before = g.before.take().filter(|_| g.refining && same_target).or_else(|| (g.refining && warm).then(|| g.as_shown(&loaded.path)).flatten());
    if !same_target || edited {
        g.clear_evidence(&engine.events);
    }
    g.assembly = loaded.assembly;
    g.studies = loaded.studies;
    g.part_bounds = loaded.part_bounds;
    g.sync_assembly_dtos();
    g.watched = loaded.watched;
    g.in_flight_stamps = None;
    g.boxes = loaded.boxes;
    g.load_ms = Some(loaded.load_ms);
    g.shown_inputs = req.inputs.clone();
    g.show(loaded.shown);
    g.last_build_error = None;
    if !same_target {
        g.selection_floor = g.bundle_revision;
        g.t = g.assembly.time_span.0;
        g.focus = None;
        g.selection = None;
        g.part_colors.clear();
        g.ghosting = false;
        g.keep_parts.clear();
    } else {
        g.follow_selection(edited);
        g.part_colors.retain(|id, _| g.part_bounds.contains_key(id));
    }
    // A preview is drawable, but snapshots, checks, mass, and Recent must wait for exact geometry.
    if g.refining {
        g.warm_target = warm;
        return;
    }
    g.warm_target = true;
    g.build = BuildStatus::Ok { checks_passed: 0, checks_failed: 0 };
    if !g.evidence_eligible() {
        // Checks and mass read the file's own values: of a model other than the one shown.
        g.clear_evidence(&engine.events);
        return;
    }
    g.checks_retried = false;
    if !g.evidence_defer.is_zero() && engine.events.receiver_count() > 0 {
        g.checks_state = if g.model_checks.enabled() { EvidenceState::Pending } else { EvidenceState::Unavailable };
        g.mass_retried = false;
        g.mass_status = if !g.model_mass.enabled() {
            MassStatus::NoCli
        } else if model_mass::ask(&g.assembly, g.mass_time()).is_some() {
            MassStatus::Weighing
        } else {
            MassStatus::Nothing
        };
        let after_bundle = if warm { EVIDENCE_AFTER_RELOAD_BUNDLE } else { EVIDENCE_AFTER_COLD_BUNDLE };
        g.deferred_evidence = Some((loaded.path, Instant::now() + g.evidence_defer, after_bundle));
    } else {
        g.deferred_evidence = None;
        g.start_checks(loaded.path);
        g.start_mass();
    }
}

impl EngineInner {
    /// Anchor rigid centres at an actual motion sample, even on a reload
    /// with the playhead between frames.
    fn mass_time(&self) -> f64 {
        if self.shown.as_ref().is_some_and(|s| !s.shape_reads_time()) { self.assembly.time_span.0 } else { self.t }
    }

    /// Weighs the scene shown, when evidence may describe it; else no mass, not the file's.
    pub(super) fn start_mass(&mut self) {
        self.mass_retried = false;
        if !self.evidence_eligible() {
            self.model_mass.stop();
            self.mass_status = MassStatus::Nothing;
            self.part_masses.clear();
            self.sync_part_masses_dto();
            self.unbounded_parts.clear();
            return;
        }
        let t = self.mass_time();
        self.mass_status = model_mass::weigh(&mut self.model_mass, &self.assembly, t);
    }
}

impl Engine {
    /// Opens `path` for `target`: hits the recent cache synchronously when unchanged (avoiding
    /// a `Building` flicker, thread spawn, and duplicate DTO broadcast), else spawns a loader thread.
    /// Another file or target opens at its own values: the viewer's inputs are the last one's.
    pub(crate) fn start_open(&self, path: PathBuf, target: Option<String>) {
        let req = self.ask_open(path, target);
        self.run(req, PREVIEW_SECONDS);
    }

    /// Asks for `path`'s `target`, at the file's own values when it is another document.
    fn ask_open(&self, path: PathBuf, target: Option<String>) -> OpenRequest {
        let mut g = self.inner.lock().unwrap();
        if g.asked.as_ref().is_none_or(|(p, t)| *p != path || *t != target) {
            g.inputs = OpenInputs::default();
            g.dropped_params.clear();
            g.sweep_refused = None;
            g.sweep_owner = None;
        }
        g.ask(path, target)
    }

    /// Opens what `req` asked, drawing a preview after `seconds`: from Recent when its files are
    /// unchanged, else loaded. Nothing, once a later request superseded it.
    pub(crate) fn run(&self, req: OpenRequest, seconds: f64) {
        if self.try_reopen_fast(&req) {
            return;
        }
        let _ = self.spawn_open_tracked(Ask::Open(req), None, seconds, None, None, &[]);
    }

    /// Gives the open file's params `values` (canonical, `units` naming a value's canonical unit
    /// where its param needs one) and opens it again, any sweep dropped: the latest wins. `settle`:
    /// the picture shown is right, so draw no preview before the exact one. `write`: who asks, and
    /// of which engine, document and target; a late one is refused (`EngineInner::admit`).
    pub(crate) fn set_params(&self, values: BTreeMap<String, f64>, units: BTreeMap<String, String>, settle: bool, write: &Write) -> Result<(), String> {
        let req = {
            let mut g = self.inner.lock().unwrap();
            let Some((path, target)) = g.asked.clone() else { return Err("no model is open: open one first".into()) };
            g.admit(write)?;
            if let Some(s) = g.inputs.sweep.take() {
                g.t = s.t;
            }
            g.sweep_owner = None;
            (g.inputs.params, g.inputs.units) = (values, units);
            g.dropped_params.clear();
            g.sweep_refused = None;
            g.ask(path, target)
        };
        self.run(req, if settle { SETTLE_SECONDS } else { PREVIEW_SECONDS });
        Ok(())
    }

    /// Opens the file again with `arm.name` swept from `lo` to `hi` as the timeline
    /// (`ink_open::Sweep`), the routine's own time held at `held_t` (else where it is), and waits
    /// for how that very open ends (`Armed`): refused, it is drawn again without the sweep, as a
    /// reload with values draws it. `value`: the param's value now, where the playhead starts.
    /// `values`: every other param's, given with the sweep so a write still on its way cannot undo it.
    pub(crate) async fn arm_sweep(&self, arm: ArmSweep, write: &Write) -> anyhow::Result<Armed> {
        let (req, budget) = {
            let mut g = self.inner.lock().unwrap();
            let Some((path, target)) = g.asked.clone() else { anyhow::bail!("no model is open: open one first") };
            g.admit(write).map_err(anyhow::Error::msg)?;
            if let Some((values, units)) = arm.values {
                (g.inputs.params, g.inputs.units) = (values, units);
                g.dropped_params.clear();
            }
            let held = arm.held_t.filter(|t| t.is_finite());
            let t = held.unwrap_or_else(|| g.inputs.sweep.as_ref().map_or(g.t, |s| s.t));
            let value = arm.value.or_else(|| g.inputs.params.get(&arm.name).copied());
            let (lo, hi) = (arm.lo, arm.hi);
            g.t = value.map_or(0.0, |v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0));
            g.inputs.sweep = Some(ink_viewport::ink_open::Sweep { name: arm.name, lo, hi, t });
            g.sweep_owner = write.writer.as_ref().map(|w| w.tab.clone());
            g.sweep_refused = None;
            (g.ask(path, target), g.build_wait_budget)
        };
        let (seq, sweep) = (req.seq, req.inputs.sweep.clone());
        self.run(req, PREVIEW_SECONDS);
        let began = Instant::now();
        loop {
            let notified = self.build_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut g = self.inner.lock().unwrap();
                if let Some((_, why)) = g.sweep_refused.take_if(|(asked, _)| *asked == seq) {
                    return Ok(Armed::Refused(why));
                }
                if g.request != seq {
                    return Ok(Armed::Superseded);
                }
                if g.load_request == seq {
                    if g.loading {
                        // Past the kernel's load, which refuses a sweep: drawing it.
                        if g.build_progress.as_ref().is_some_and(|p| p.phase != "parsing") {
                            return Ok(Armed::Accepted);
                        }
                    } else {
                        match &g.build {
                            BuildStatus::Ok { .. } if g.shown_inputs.sweep == sweep => return Ok(Armed::Accepted),
                            BuildStatus::Failed { message } => return Ok(Armed::Failed(message.clone())),
                            _ => {}
                        }
                    }
                }
            }
            if began.elapsed() >= budget {
                return Ok(Armed::Pending);
            }
            tokio::select! {
                _ = notified => {}
                _ = tokio::time::sleep(ARM_POLL) => {}
            }
        }
    }

    /// Drops the sweep, if any, and opens the file again at the viewer's values, its own time
    /// where it was held. Whether there was one to drop. A tab's write drops only a sweep it armed
    /// (or one no tab owns): a late cleanup from one tab never ends another's.
    pub(crate) fn disarm_sweep(&self, write: &Write) -> Result<bool, String> {
        let req = {
            let mut g = self.inner.lock().unwrap();
            let Some((path, target)) = g.asked.clone() else { return Err("no model is open: open one first".into()) };
            g.admit(write)?;
            if g.inputs.sweep.is_none() {
                return Ok(false);
            }
            if let (Some(owner), Some(writer)) = (&g.sweep_owner, &write.writer)
                && *owner != writer.tab
            {
                return Ok(false);
            }
            if let Some(s) = g.inputs.sweep.take() {
                g.t = s.t;
            }
            g.sweep_owner = None;
            g.ask(path, target)
        };
        self.run(req, SETTLE_SECONDS);
        Ok(true)
    }

    /// Reloads `path` after the watcher already observed a disk change: immediately evicts the
    /// stale `Recent` entry so the loader thread can take ownership of the previous `Scene` without
    /// cloning or re-checking `reopen()`.
    #[cfg(test)]
    pub(crate) fn start_reload(&self, path: PathBuf, target: Option<String>, generation: u64) {
        self.start_reload_with_stamps(path, target, generation, None, &[]);
    }

    /// Reloads `path` with observed disk stamps (for mid-load invalidation) and the list of
    /// modified paths (so any cached `Recent` model watching an edited helper is also evicted).
    pub(crate) fn start_reload_with_stamps(
        &self,
        path: PathBuf,
        target: Option<String>,
        generation: u64,
        in_flight_stamps: Option<Vec<(PathBuf, watch::Stamp)>>,
        changed_paths: &[PathBuf],
    ) {
        let has_scene = self.inner.lock().unwrap().shown.is_some();
        let preview_seconds = if has_scene { RELOAD_PREVIEW_SECONDS } else { PREVIEW_SECONDS };
        let _ = self.spawn_open_tracked(Ask::Reload { path, target, generation }, None, preview_seconds, None, in_flight_stamps, changed_paths);
    }

    #[cfg(test)]
    pub(crate) fn open_sync(&self, path: PathBuf, target: Option<String>) {
        let req = self.ask_open(path, target);
        if self.try_reopen_fast(&req) {
            return;
        }
        // Synchronous test clients expect the same revision count on restart,
        // independent of how long the scheduler pauses the worker.
        self.spawn_open_tracked(Ask::Open(req), None, 120., None, None, &[]).unwrap().join().unwrap();
    }

    /// Spawns a loader thread with an optional test hook (`before_load` runs once `Building` is
    /// broadcast and before the model is read).
    #[cfg(test)]
    pub(crate) fn start_open_with_hook(&self, path: PathBuf, target: Option<String>, before_load: Option<Hook>) -> std::thread::JoinHandle<()> {
        let req = self.ask_open(path, target);
        self.spawn_open_tracked(Ask::Open(req), before_load, PREVIEW_SECONDS, None, None, &[]).unwrap()
    }

    /// Fast warm-reopen path: if `req`'s file, target and inputs are in `Recent` and all of its
    /// watched files are unchanged on disk, installs the cached geometry immediately without
    /// spawning a loader thread. The disk check runs unlocked, so it installs only while `req` is
    /// still the latest request: an older hit resumed late never replaces a newer model. True when
    /// done: installed, or superseded (the later request opens instead).
    fn try_reopen_fast(&self, req: &OpenRequest) -> bool {
        let t0 = Instant::now();
        let key = req.inputs.key();
        let mut kept = {
            let g = self.inner.lock().unwrap();
            if g.request != req.seq {
                return true;
            }
            match g.recent.get(&req.path, req.target.as_deref(), &key) {
                Some(kept) => kept,
                None => return false,
            }
        };
        let unchanged = kept.unchanged();
        #[cfg(test)]
        {
            let hook = self.inner.lock().unwrap().before_reopen_install.clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        {
            let mut g = self.inner.lock().unwrap();
            if g.request != req.seq {
                return true;
            }
            if !unchanged {
                g.recent.forget(&req.path, req.target.as_deref(), &key);
                return false;
            }
            g.reopened += 1;
            kept.load_ms = t0.elapsed().as_millis() as u64;
            if let Some(prev) = g.cancel_load.take() {
                prev.store(true, Ordering::Relaxed);
            }
            g.begin_load();
            g.load_request = req.seq;
            g.loading = false;
            g.build_started = None;
            g.build_progress = None;
            g.file = Some(req.path.clone());
            g.target = req.target.clone();
            apply_loaded(self, &mut g, req, kept);
        }
        self.broadcast_state();
        self.build_notify.notify_waiters();
        self.watch_notify.notify_one();
        true
    }

    // A queued encode must neither retain an obsolete scene nor start work on one.
    // A new load can leave the previous revision visible, and one load can publish
    // several revisions. Check both under the same lock, then release it before encoding.
    fn queue_warm(&self, rt: &tokio::runtime::Handle, generation: u64, revision: u64) {
        let inner = Arc::downgrade(&self.inner);
        let events = self.events.clone();
        rt.spawn_blocking(move || {
            let Some(inner) = inner.upgrade() else { return };
            let (shown, reads) = {
                let g = inner.lock().unwrap();
                if g.load_gen != generation || g.bundle_revision != revision || events.receiver_count() == 0 {
                    return;
                }
                let Some(shown) = g.shown.clone() else { return };
                (shown, g.reads)
            };
            shown.warm(reads);
        });
    }

    /// Ignore a watch result if another open won the race while the poller was checking disk.
    #[cfg(test)]
    pub(super) fn spawn_open(
        &self,
        path: PathBuf,
        target: Option<String>,
        before_load: Option<Hook>,
        reload: Option<u64>,
        seconds: f64,
        after_preview: Option<Hook>,
    ) -> Option<std::thread::JoinHandle<()>> {
        let ask = match reload {
            Some(generation) => Ask::Reload { path, target, generation },
            None => Ask::Open(self.ask_open(path, target)),
        };
        self.spawn_open_tracked(ask, before_load, seconds, after_preview, None, &[])
    }

    fn spawn_open_tracked(
        &self,
        ask: Ask,
        before_load: Option<Hook>,
        seconds: f64,
        mut after_preview: Option<Hook>,
        in_flight_stamps: Option<Vec<(PathBuf, watch::Stamp)>>,
        changed_paths: &[PathBuf],
    ) -> Option<std::thread::JoinHandle<()>> {
        let skip_reopen = matches!(ask, Ask::Reload { .. });
        #[cfg(test)]
        let before_load = before_load.or_else(|| self.inner.lock().unwrap().before_load.clone().map(|hook| Box::new(move || hook()) as Hook));
        let cancel = Arc::new(AtomicBool::new(false));
        let build_started = Instant::now();
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        let (generation, prev, prev_watched, refresh_catalog_for, req) = {
            let mut g = self.inner.lock().unwrap();
            let req = match ask {
                // A later request opens instead.
                Ask::Open(req) if req.seq != g.request => return None,
                Ask::Open(req) => req,
                Ask::Reload { path, target, generation } => {
                    if generation != g.load_gen || g.asked.as_ref().is_none_or(|(p, t)| *p != path || *t != target) {
                        return None;
                    }
                    // An edit may move what the swept param reaches: the viewer arms it again on its next grab.
                    if let Some(s) = g.inputs.sweep.take() {
                        g.t = s.t;
                    }
                    g.sweep_owner = None;
                    g.ask(path, target)
                }
            };
            let path = req.path.clone();
            if let Some(prev) = g.cancel_load.replace(cancel.clone()) {
                prev.store(true, Ordering::Relaxed);
            }
            if skip_reopen {
                g.recent.forget_matching(&path, changed_paths);
            }
            g.begin_load();
            g.load_request = req.seq;
            g.in_flight_stamps = in_flight_stamps;
            g.loading = true;
            g.build_started = Some(build_started);
            g.build_progress = Some(BuildProgressDto { phase: "parsing", done: 0, total: 0, elapsed_ms: 0 });
            g.file = Some(path.clone());
            g.target = req.target.clone();
            g.build = BuildStatus::Building;
            // Only refresh the project catalog on explicit opens of unlisted files (never on live
            // reloads, and always after geometry loading finishes so directory scans never add latency).
            let need_catalog = !skip_reopen && !g.catalog.iter().any(|m| m.path == path);
            let refresh_catalog_for = need_catalog.then(|| g.project.clone());
            (g.load_gen, g.shown.clone(), g.watched.clone(), refresh_catalog_for, req)
        };
        let inputs_key = req.inputs.key();
        let (path, target_for_load) = (req.path.clone(), req.target.clone());
        self.build_notify.notify_waiters();
        self.broadcast_state();
        self.watch_notify.notify_one();

        let engine = self.clone();
        let cache = self.body_cache.clone();
        let err_engine = self.clone();
        let err_path = req.path.clone();
        let spawned = std::thread::Builder::new()
            .name("ink-open".into())
            // `ink_open` spawns its own 256 MiB scoped thread for deep SDF evaluation.
            .stack_size(8 << 20)
            .spawn(move || {
                // If anything in the loader unwinds unexpectedly, never leave `loading = true`
                // and `BuildStatus::Building` wedged forever.
                struct LoadPanicGuard {
                    engine: Engine,
                    generation: u64,
                    cancel: Arc<AtomicBool>,
                    disarmed: bool,
                }
                impl Drop for LoadPanicGuard {
                    fn drop(&mut self) {
                        if self.disarmed {
                            return;
                        }
                        let mut changed = false;
                        if let Ok(mut g) = self.engine.inner.lock()
                            && g.load_gen == self.generation
                            && !self.cancel.load(Ordering::Acquire)
                        {
                            g.loading = false;
                            g.refining = false;
                            g.build_started = None;
                            g.build_progress = None;
                            g.clear_evidence(&self.engine.events);
                            g.studies = Arc::default();
                            let msg = "internal error while building model".to_string();
                            g.last_build_error = Some(msg.clone());
                            g.build = BuildStatus::Failed { message: msg };
                            changed = true;
                        }
                        if changed {
                            self.engine.broadcast_state();
                        }
                        self.engine.build_notify.notify_waiters();
                    }
                }
                let mut panic_guard = LoadPanicGuard { engine: engine.clone(), generation, cancel: cancel.clone(), disarmed: false };

                if let Some(hook) = before_load {
                    hook();
                }
                let last_emit = Mutex::new((build_started, "parsing", 0usize, 0usize));
                let on_progress = |p: OpenProgress| {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let phase = match p.stage {
                        OpenStage::Parsing => "parsing",
                        OpenStage::Compiling => "compiling",
                    };
                    let (mut done, total) = (p.done, p.total);
                    let now = Instant::now();
                    {
                        let mut last = last_emit.lock().unwrap();
                        let next_rank = phase_rank(phase);
                        let prev_rank = phase_rank(last.1);
                        if next_rank < prev_rank {
                            return;
                        }
                        if total > 0 && last.3 == total && done < last.2 {
                            // Never let out-of-order parallel worker callbacks move the part
                            // counter backwards.
                            if next_rank == prev_rank {
                                return;
                            }
                            done = last.2;
                        }
                        if last.1 == phase && last.2 == done && last.3 == total {
                            return;
                        }
                        let phase_changed = last.1 != phase;
                        let count_discovered = last.3 == 0 && total > 0;
                        let stage_finished = total > 0 && done >= total && last.2 < total;
                        let due = now.duration_since(last.0) >= PROGRESS_MIN_INTERVAL;
                        if !phase_changed && !count_discovered && !stage_finished && !due {
                            return;
                        }
                        *last = (now, phase, done, total);
                    }
                    let elapsed_ms = build_started.elapsed().as_millis() as u64;
                    let updated = {
                        let mut g = engine.inner.lock().unwrap();
                        if g.load_gen == generation && !cancel.load(Ordering::Relaxed) {
                            g.build_progress = Some(BuildProgressDto { phase, done, total, elapsed_ms });
                            true
                        } else {
                            false
                        }
                    };
                    if updated {
                        engine.broadcast_state();
                    }
                };
                let target = target_for_load.as_deref();
                let res = match (!skip_reopen).then(|| engine.reopen(&path, target, &inputs_key)).flatten() {
                    Some(loaded) => Ok(loaded),
                    None => load_progressive(&path, target, &req.inputs, &cache, &cancel, prev.as_ref(), &prev_watched, &on_progress, seconds, |loaded| {
                        let shown = {
                            let mut g = engine.inner.lock().unwrap();
                            if g.load_gen != generation || g.request != req.seq || cancel.load(Ordering::Relaxed) {
                                return Err("cancelled".into());
                            }
                            if g.refining {
                                g.boxes = loaded.boxes;
                                g.show(loaded.shown);
                            } else {
                                apply_loaded(&engine, &mut g, &req, loaded);
                            }
                            engine.broadcast_locked(&mut g);
                            g.shown.clone().unwrap()
                        };
                        engine.watch_notify.notify_one();
                        if let Some(rt) = &tokio_handle
                            && engine.events.receiver_count() > 0
                        {
                            engine.queue_warm(rt, generation, shown.revision);
                        }
                        if let Some(hook) = after_preview.take() {
                            hook();
                        }
                        Ok(shown)
                    }),
                };
                drop(prev);
                let fallback_failed_watched = if matches!(&res, Err(OpenFailure { files, .. }) if files.is_empty()) && !cancel.load(Ordering::Relaxed) {
                    // Degrade existing Content::Key watches to Content::Any with fresh disk stamps
                    // so undoing back to last-good bytes still triggers a recovery reload.
                    let mut entries: Vec<watch::Entry> = prev_watched.iter().map(|(p, ..)| (p.clone(), watch::Loaded::Verified(watch::stamp(p)), watch::Content::Any)).collect();
                    if !entries.iter().any(|(p, ..)| p == &path) {
                        entries.insert(0, (path.clone(), watch::Loaded::Verified(watch::stamp(&path)), watch::Content::Any));
                    }
                    Some(entries)
                } else {
                    None
                };
                let mut changed = false;
                let mut prewarm = None;
                let mut retry = None;
                {
                    let mut g = engine.inner.lock().unwrap();
                    // Only the latest request's open lands: a newer one asked meanwhile opens instead.
                    if g.load_gen == generation && g.request == req.seq && !cancel.load(Ordering::Relaxed) {
                        g.loading = false;
                        g.in_flight_stamps = None;
                        g.build_started = None;
                        g.build_progress = None;
                        let refused = match &res {
                            Err(OpenFailure { message, .. }) => refused_input(&req.inputs, message),
                            _ => None,
                        };
                        match (res, refused) {
                            (Ok(loaded), _) => {
                                apply_loaded(&engine, &mut g, &req, loaded);
                                if engine.events.receiver_count() > 0 {
                                    prewarm = Some(g.bundle_revision);
                                }
                            }
                            // What the viewer gave that this open refused is dropped, and the file opened again without it.
                            (Err(OpenFailure { message, .. }), Some(Refused::Sweep)) => {
                                eprintln!("[ink-engine] sweep_refused file={} error={message}", path.display());
                                if let Some(s) = g.inputs.sweep.take() {
                                    g.t = s.t;
                                }
                                g.sweep_owner = None;
                                g.sweep_refused = Some((req.seq, message));
                                // Asked here, under the same lock: a later switch supersedes the retry.
                                retry = Some(g.ask(req.path.clone(), req.target.clone()));
                            }
                            (Err(OpenFailure { message, .. }), Some(Refused::Param(name))) => {
                                eprintln!("[ink-engine] param_dropped file={} param={name} error={message}", path.display());
                                g.inputs.params.remove(&name);
                                g.inputs.units.remove(&name);
                                g.dropped_params.push(DroppedParamDto { name, reason: message });
                                retry = Some(g.ask(req.path.clone(), req.target.clone()));
                            }
                            (Err(OpenFailure { message: msg, files }), None) => {
                                eprintln!("[ink-engine] build_failed file={} error={msg}", path.display());
                                g.clear_evidence(&engine.events);
                                g.studies = Arc::default();
                                g.last_build_error = Some(msg.clone());
                                g.build = BuildStatus::Failed { message: msg };
                                // A preview already installed its watches. Before that first frame
                                // use this attempt's reads, including imports that don't exist yet.
                                if !g.refining {
                                    if !files.is_empty() {
                                        g.watched = Arc::new(files);
                                    } else if let Some(fallback) = fallback_failed_watched {
                                        g.watched = Arc::new(fallback);
                                    }
                                }
                                // Its guess is taken back: the error stands over the model as it was.
                                g.show_before();
                                g.refining = false;
                            }
                        }
                        changed = true;
                    }
                }
                panic_guard.disarmed = true;
                if let Some(retry) = retry {
                    #[cfg(test)]
                    {
                        let hook = engine.inner.lock().unwrap().before_retry.clone();
                        if let Some(hook) = hook {
                            hook();
                        }
                    }
                    engine.run(retry, seconds);
                }
                if changed {
                    engine.broadcast_state();
                }
                engine.build_notify.notify_waiters();
                engine.watch_notify.notify_one();
                // Pre-encode the bundle or INKD delta, as the last client read one, while connected
                // clients process the SSE state event and request `/bundle`, freeing `GeoPatch`
                // memory right away.
                if let (Some(rt), Some(revision)) = (tokio_handle, prewarm) {
                    engine.queue_warm(&rt, generation, revision);
                }
                // Refresh project catalog off the load critical path after the scene is published.
                if let Some(project) = refresh_catalog_for {
                    engine.refresh_catalog(project);
                }
            });
        match spawned {
            Ok(worker) => Some(worker),
            Err(err) => {
                let msg = format!("failed to spawn loader thread for {}: {err}", err_path.display());
                eprintln!("[ink-engine] {msg}");
                {
                    let mut g = err_engine.inner.lock().unwrap();
                    if g.load_gen == generation {
                        g.loading = false;
                        g.refining = false;
                        g.build_started = None;
                        g.build_progress = None;
                        g.last_build_error = Some(msg.clone());
                        g.build = BuildStatus::Failed { message: msg };
                    }
                }
                err_engine.broadcast_state();
                err_engine.build_notify.notify_waiters();
                None
            }
        }
    }

    /// `path` opened for `target` with `inputs` lately, fitted whole, and every file it read
    /// unchanged: shown again as it was, not loaded.
    pub(crate) fn reopen(&self, path: &Path, target: Option<&str>, inputs: &InputsKey) -> Option<LoadedGeometry> {
        let t0 = Instant::now();
        let mut kept = self.inner.lock().unwrap().recent.get(path, target, inputs)?;
        let unchanged = kept.unchanged();
        let mut g = self.inner.lock().unwrap();
        if !unchanged {
            g.recent.forget(path, target, inputs);
            return None;
        }
        g.reopened += 1;
        kept.load_ms = t0.elapsed().as_millis() as u64;
        Some(kept)
    }

    /// An exact `INKB` bundle of `path`'s `target` (an assembly, scene or body), the main scene
    /// undisturbed: from one opened lately where what it read is unchanged, else loaded.
    pub(crate) fn target_bundle(&self, path: &Path, target: &str) -> Result<axum::body::Bytes, String> {
        let own = InputsKey::default();
        if let Some(kept) = self.reopen(path, Some(target), &own) {
            return kept.shown.whole();
        }
        let loaded = load_ink_exact(path, Some(target), &self.body_cache)?;
        self.inner.lock().unwrap().recent.keep(path, Some(target), &own, &loaded);
        loaded.shown.whole()
    }

    /// Waits for any in-flight build to settle before snapping.
    /// Returns the settled `bundle_revision`, or `ViewerBuildingError` if still building past budget.
    pub(crate) async fn wait_for_build(&self) -> anyhow::Result<u64> {
        let wait_started = Instant::now();
        loop {
            let notified = self.build_notify.notified();
            tokio::pin!(notified);
            // Register before inspecting locked state so a completion between lock drop and await cannot be lost.
            notified.as_mut().enable();
            let pending = {
                let g = self.inner.lock().unwrap();
                if g.loading || matches!(g.build, BuildStatus::Building) {
                    let remaining = g.build_wait_budget.saturating_sub(wait_started.elapsed());
                    if remaining.is_zero() {
                        let elapsed_s = g.build_started.map_or_else(|| wait_started.elapsed().as_secs(), |s| s.elapsed().as_secs()).max(1);
                        return Err(ViewerBuildingError::new(elapsed_s, g.relative_file(), g.target.clone(), g.refining).into());
                    }
                    Some(remaining)
                } else {
                    match &g.build {
                        BuildStatus::Ok { .. } => return Ok(g.bundle_revision),
                        BuildStatus::Failed { message } => anyhow::bail!("model failed to build: {message}"),
                        BuildStatus::Empty => anyhow::bail!("no model is open in the Ink viewer; call viewer_open first"),
                        BuildStatus::Building => unreachable!(),
                    }
                }
            };
            if let Some(remaining) = pending {
                tokio::select! {
                    _ = notified => {}
                    _ = tokio::time::sleep(remaining) => {}
                }
            }
        }
    }
}

/// What the viewer gave that an open's error refuses.
#[derive(Debug, PartialEq)]
enum Refused {
    /// The sweep (`ink_open::Sweep`'s `sweep: ...`).
    Sweep,
    /// The value given this param: the one the error names first.
    Param(String),
}

fn refused_input(inputs: &OpenInputs, message: &str) -> Option<Refused> {
    if inputs.sweep.is_some() && message.starts_with("sweep:") {
        return Some(Refused::Sweep);
    }
    inputs.params.keys().filter_map(|k| Some((refuses_value(message, k)?, k))).min().map(|(_, k)| Refused::Param(k.clone()))
}

/// Whether a character can continue an Ink name (`wall-thickness`, `w2`, `r?`).
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || "-_?!*+/<>".contains(c)
}

/// Where `message` refuses the value given param `k`, in the kernel's own words for a given value:
/// `--param k: ...`, `param k is written ...`, `unknown param 'k'`, `'k' is (limits ...)`, `'k' is
/// solved by ...`. Each names `k` whole, never a param whose name `k` begins (`w` in `wall`), nor
/// a name some other diagnostic only mentions (`unknown name 'w'`).
fn refuses_value(message: &str, k: &str) -> Option<usize> {
    let ends_name = |at: usize| message[at..].chars().next().is_none_or(|c| !name_char(c));
    let starts_name = |at: usize| message[..at].chars().next_back().is_none_or(|c| !name_char(c) || c == '-');
    let bare = |prefix: &str| {
        let needle = format!("{prefix}{k}");
        message.match_indices(&needle).map(|(i, _)| i).find(|&i| starts_name(i) && ends_name(i + needle.len()))
    };
    let quoted = format!("'{k}' is ");
    let quoted = message.match_indices(&quoted).map(|(i, _)| i).find(|&i| {
        let rest = &message[i + quoted.len()..];
        ["(limits ", "(ranged ", "solved by ", "another name for ", "a value its file defines"].iter().any(|p| rest.starts_with(p))
            // A box found at load: `'k' is 9, beyond 2..8`.
            || rest.split_once(", beyond ").is_some_and(|(v, _)| v.parse::<f64>().is_ok())
    });
    [bare("--param "), bare("param "), message.find(&format!("unknown param '{k}'")), quoted].into_iter().flatten().min()
}

#[test]
fn an_error_naming_a_given_param_refuses_that_one() {
    let inputs = OpenInputs { params: [("wall".to_string(), 9.0), ("gap".to_string(), 1.0), ("w".to_string(), 1.0)].into(), ..Default::default() };
    let refused = |m: &str| refused_input(&inputs, m);
    assert_eq!(refused("m.ink:3:1: 'wall' is (limits 2 8): a value of it lies in [2, 8], not 9 ('gap' too)"), Some(Refused::Param("wall".into())));
    assert_eq!(refused("unknown param 'gap'. Its params: wall"), Some(Refused::Param("gap".into())));
    assert_eq!(refused("param w is written 2in; give w=1 a unit"), Some(Refused::Param("w".into())));
    assert_eq!(refused("m.ink:2:5: unclosed '(' opened at 2:5"), None);
    // A sweep refusal names no given value: with no sweep asked, it refuses none.
    assert_eq!(refused("sweep: 'wall' is read at load"), None, "no sweep was asked");
    let swept = OpenInputs { sweep: Some(ink_viewport::ink_open::Sweep { name: "wall".into(), lo: 2.0, hi: 8.0, t: 0.0 }), ..inputs.clone() };
    assert_eq!(refused_input(&swept, "sweep: 'wall' is read at load"), Some(Refused::Sweep));
}

#[test]
fn a_refusal_names_its_param_whole_not_one_whose_name_it_begins() {
    // `w` valid, `wall` given in the wrong unit: the kernel's `--param wall` refuses wall alone.
    let inputs = OpenInputs { params: [("w".to_string(), 1.0), ("wall".to_string(), 5.0)].into(), ..Default::default() };
    let refused = |m: &str| refused_input(&inputs, m);
    assert_eq!(refused("--param wall: wall is a length, written m.ink:1, but s is a time"), Some(Refused::Param("wall".into())));
    assert_eq!(refused("--param wall=5: a range is lo:hi"), Some(Refused::Param("wall".into())));
    assert_eq!(refused("--param w: w is a length, written m.ink:1, but s is a time"), Some(Refused::Param("w".into())));
    assert_eq!(refused("param wall is written 2in; give wall=1 a unit"), Some(Refused::Param("wall".into())));
    assert_eq!(refused("m.ink:3:1: 'wall' is 9, beyond 2..8, the values a box found at load at m.ink:4 holds over"), Some(Refused::Param("wall".into())));
    assert_eq!(refused("'wall' is solved by 'fit'; override its inputs instead"), Some(Refused::Param("wall".into())));
    // A diagnostic that only mentions a given name refuses no value: the build fails as it is.
    assert_eq!(refused("m.ink:4:9: unknown name 'w'"), None);
    assert_eq!(refused("m.ink:4:9: 'w' is a built-in name"), None);
    assert_eq!(refused("m.ink:4:9: 'wall' is a body, not a value"), None);
    assert_eq!(refused("m.ink:5:1: the wall-param wall2 clashes"), None);
}
