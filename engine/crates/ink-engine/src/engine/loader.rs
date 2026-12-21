//! Opening, reloading, reopening from the recent cache, and awaiting in-flight builds.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ink_agent::viewer_mcp::{BuildStatus, ViewerBuildingError};
use ink_app_core::model_mass;
use ink_app_core::state::MassStatus;
use ink_viewport::ink_open::{OpenFailure, OpenProgress, OpenStage};
use ink_viewport::viewer::watch;

use crate::dto::{BuildProgressDto, EvidenceState};
use crate::engine::Engine;
use crate::inner::EngineInner;
use crate::load::{LoadedGeometry, load_ink_exact, load_progressive};

const PREVIEW_SECONDS: f64 = 0.15;
/// Warm live-edit reloads already display the previous exact scene on screen; give typical
/// single-body refits enough time to finish exact in one hop (avoiding a proxy flash, double
/// build, and full `Scene` rebuild) while still falling back to progressive previews on heavy edits.
const RELOAD_PREVIEW_SECONDS: f64 = 0.75;

type Hook = Box<dyn FnOnce() + Send>;

const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(120);

fn phase_rank(phase: &str) -> u8 {
    match phase {
        "parsing" => 0,
        "compiling" => 1,
        _ => 2,
    }
}

/// Applies a finished `LoadedGeometry` into `EngineInner` and starts background checks/mass.
fn apply_loaded(engine: &Engine, g: &mut EngineInner, path: &Path, target: Option<&str>, loaded: LoadedGeometry) {
    g.refining = !loaded.exact();
    g.recent.keep(path, target, &loaded);
    // file and target already describe the request. Compare the two fitted scenes instead.
    let same_target = g.assembly.file == loaded.assembly.file && g.assembly.what == loaded.assembly.what;
    let edited = g.assembly.sources != loaded.assembly.sources;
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
        return;
    }
    g.build = BuildStatus::Ok { checks_passed: 0, checks_failed: 0 };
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
        g.deferred_evidence = Some((loaded.path, Instant::now() + g.evidence_defer));
    } else {
        g.deferred_evidence = None;
        g.checks_state = if g.model_checks.start(loaded.path) { EvidenceState::Pending } else { EvidenceState::Unavailable };
        g.start_mass();
    }
}

impl EngineInner {
    /// Anchor rigid centres at an actual motion sample, even on a reload
    /// with the playhead between frames.
    fn mass_time(&self) -> f64 {
        if self.shown.as_ref().is_some_and(|s| !s.shape_reads_time()) { self.assembly.time_span.0 } else { self.t }
    }

    pub(super) fn start_mass(&mut self) {
        self.mass_retried = false;
        let t = self.mass_time();
        self.mass_status = model_mass::weigh(&mut self.model_mass, &self.assembly, t);
    }
}

impl Engine {
    /// Opens `path` for `target`: hits the recent cache synchronously when unchanged (avoiding
    /// a `Building` flicker, thread spawn, and duplicate DTO broadcast), else spawns a loader thread.
    pub(crate) fn start_open(&self, path: PathBuf, target: Option<String>) {
        if self.try_reopen_fast(&path, target.as_deref()) {
            return;
        }
        let _ = self.spawn_open_tracked(path, target, None, None, PREVIEW_SECONDS, None, None, &[]);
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
        let _ = self.spawn_open_tracked(path, target, None, Some(generation), preview_seconds, None, in_flight_stamps, changed_paths);
    }

    #[cfg(test)]
    pub(crate) fn open_sync(&self, path: PathBuf, target: Option<String>) {
        if self.try_reopen_fast(&path, target.as_deref()) {
            return;
        }
        // Synchronous test clients expect the same revision count on restart,
        // independent of how long the scheduler pauses the worker.
        self.spawn_open_tracked(path, target, None, None, 120., None, None, &[]).unwrap().join().unwrap();
    }

    /// Spawns a loader thread with an optional test hook (`before_load` runs once `Building` is
    /// broadcast and before the model is read).
    #[cfg(test)]
    pub(crate) fn start_open_with_hook(&self, path: PathBuf, target: Option<String>, before_load: Option<Hook>) -> std::thread::JoinHandle<()> {
        self.spawn_open_tracked(path, target, before_load, None, PREVIEW_SECONDS, None, None, &[]).unwrap()
    }

    /// Fast warm-reopen path: if `(path, target)` is in `Recent` and all of its watched files are
    /// unchanged on disk, installs the cached geometry immediately without spawning a loader thread.
    fn try_reopen_fast(&self, path: &Path, target: Option<&str>) -> bool {
        let Some(kept) = self.reopen(path, target) else {
            return false;
        };
        {
            let mut g = self.inner.lock().unwrap();
            if let Some(prev) = g.cancel_load.take() {
                prev.store(true, Ordering::Relaxed);
            }
            g.begin_load();
            g.loading = false;
            g.build_started = None;
            g.build_progress = None;
            g.file = Some(path.to_path_buf());
            g.target = target.map(str::to_string);
            apply_loaded(self, &mut g, path, target, kept);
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
        self.spawn_open_tracked(path, target, before_load, reload, seconds, after_preview, None, &[])
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_open_tracked(
        &self,
        path: PathBuf,
        target: Option<String>,
        before_load: Option<Hook>,
        reload: Option<u64>,
        seconds: f64,
        mut after_preview: Option<Hook>,
        in_flight_stamps: Option<Vec<(PathBuf, watch::Stamp)>>,
        changed_paths: &[PathBuf],
    ) -> Option<std::thread::JoinHandle<()>> {
        let skip_reopen = reload.is_some();
        let cancel = Arc::new(AtomicBool::new(false));
        let target_for_load = target.clone();
        let build_started = Instant::now();
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        let (generation, prev, prev_watched, refresh_catalog_for) = {
            let mut g = self.inner.lock().unwrap();
            if reload.is_some_and(|generation| generation != g.load_gen) {
                return None;
            }
            if let Some(prev) = g.cancel_load.replace(cancel.clone()) {
                prev.store(true, Ordering::Relaxed);
            }
            if skip_reopen {
                g.recent.forget_matching(&path, changed_paths);
            }
            g.begin_load();
            g.in_flight_stamps = in_flight_stamps;
            g.loading = true;
            g.build_started = Some(build_started);
            g.build_progress = Some(BuildProgressDto { phase: "parsing", done: 0, total: 0, elapsed_ms: 0 });
            g.file = Some(path.clone());
            g.target = target;
            g.build = BuildStatus::Building;
            // Only refresh the project catalog on explicit opens of unlisted files (never on live
            // reloads, and always after geometry loading finishes so directory scans never add latency).
            let need_catalog = !skip_reopen && !g.catalog.iter().any(|m| m.path == path);
            let refresh_catalog_for = need_catalog.then(|| g.project.clone());
            (g.load_gen, g.shown.clone(), g.watched.clone(), refresh_catalog_for)
        };
        self.build_notify.notify_waiters();
        self.broadcast_state();
        self.watch_notify.notify_one();

        let engine = self.clone();
        let cache = self.body_cache.clone();
        let err_engine = self.clone();
        let err_path = path.clone();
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
                let res = match (!skip_reopen).then(|| engine.reopen(&path, target)).flatten() {
                    Some(loaded) => Ok(loaded),
                    None => load_progressive(&path, target, &cache, &cancel, prev.as_ref(), &prev_watched, &on_progress, seconds, |loaded| {
                        let shown = {
                            let mut g = engine.inner.lock().unwrap();
                            if g.load_gen != generation || cancel.load(Ordering::Relaxed) {
                                return Err("cancelled".into());
                            }
                            if g.refining {
                                g.boxes = loaded.boxes;
                                g.show(loaded.shown);
                            } else {
                                apply_loaded(&engine, &mut g, &path, target, loaded);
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
                {
                    let mut g = engine.inner.lock().unwrap();
                    if g.load_gen == generation && !cancel.load(Ordering::Relaxed) {
                        g.loading = false;
                        g.in_flight_stamps = None;
                        g.build_started = None;
                        g.build_progress = None;
                        match res {
                            Ok(loaded) => {
                                apply_loaded(&engine, &mut g, &path, target_for_load.as_deref(), loaded);
                                if engine.events.receiver_count() > 0 {
                                    prewarm = Some(g.bundle_revision);
                                }
                            }
                            Err(OpenFailure { message: msg, files }) => {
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
                                g.refining = false;
                            }
                        }
                        changed = true;
                    }
                }
                panic_guard.disarmed = true;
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

    /// `path` opened for `target` lately, fitted whole, and every file it read unchanged: shown
    /// again as it was, not loaded.
    pub(crate) fn reopen(&self, path: &Path, target: Option<&str>) -> Option<LoadedGeometry> {
        let t0 = Instant::now();
        let mut kept = self.inner.lock().unwrap().recent.get(path, target)?;
        let unchanged = kept.unchanged();
        let mut g = self.inner.lock().unwrap();
        if !unchanged {
            g.recent.forget(path, target);
            return None;
        }
        g.reopened += 1;
        kept.load_ms = t0.elapsed().as_millis() as u64;
        Some(kept)
    }

    /// An exact `INKB` bundle of `path`'s `target` (an assembly, scene or body), the main scene
    /// undisturbed: from one opened lately where what it read is unchanged, else loaded.
    pub(crate) fn target_bundle(&self, path: &Path, target: &str) -> Result<axum::body::Bytes, String> {
        if let Some(kept) = self.reopen(path, Some(target)) {
            return kept.shown.whole();
        }
        let loaded = load_ink_exact(path, Some(target), &self.body_cache)?;
        self.inner.lock().unwrap().recent.keep(path, Some(target), &loaded);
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
