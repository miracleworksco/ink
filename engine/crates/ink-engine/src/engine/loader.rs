//! Opening, reloading, reopening from the recent cache, and awaiting in-flight builds.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ink_agent::viewer_mcp::{BuildStatus, ViewerBuildingError};
use ink_app_core::{catalog, model_mass};
use ink_viewport::ink_open::{OpenFailure, OpenProgress, OpenStage};

use crate::dto::{BuildProgressDto, EvidenceState};
use crate::engine::Engine;
use crate::inner::EngineInner;
use crate::load::{LoadedGeometry, load_ink_exact, load_progressive};

const PREVIEW_SECONDS: f64 = 0.15;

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
    g.watched = loaded.watched;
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
        let t = if g.shown.as_ref().is_some_and(|s| !s.shape_reads_time()) { g.assembly.time_span.0 } else { g.t };
        g.mass_status = if !g.model_mass.enabled() {
            ink_app_core::state::MassStatus::NoCli
        } else if model_mass::ask(&g.assembly, t).is_some() {
            ink_app_core::state::MassStatus::Weighing
        } else {
            ink_app_core::state::MassStatus::Nothing
        };
        g.deferred_evidence = Some((loaded.path, Instant::now() + g.evidence_defer));
    } else {
        g.deferred_evidence = None;
        g.checks_state = if g.model_checks.start(loaded.path) { EvidenceState::Pending } else { EvidenceState::Unavailable };
        g.start_mass();
    }
}

impl EngineInner {
    pub(super) fn start_mass(&mut self) {
        self.mass_retried = false;
        // Anchor rigid centres at an actual motion sample, even on a reload
        // with the playhead between frames.
        let t = if self.shown.as_ref().is_some_and(|s| !s.shape_reads_time()) { self.assembly.time_span.0 } else { self.t };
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
        let _ = self.spawn_open(path, target, None, None, PREVIEW_SECONDS, None);
    }

    /// Reloads `path` after the watcher already observed a disk change: immediately evicts the
    /// stale `Recent` entry so the loader thread can take ownership of the previous `Scene` without
    /// cloning or re-checking `reopen()`.
    pub(crate) fn start_reload(&self, path: PathBuf, target: Option<String>, generation: u64) {
        let _ = self.spawn_open(path, target, None, Some(generation), PREVIEW_SECONDS, None);
    }

    #[cfg(test)]
    pub(crate) fn open_sync(&self, path: PathBuf, target: Option<String>) {
        if self.try_reopen_fast(&path, target.as_deref()) {
            return;
        }
        // Synchronous test clients expect the same revision count on restart,
        // independent of how long the scheduler pauses the worker.
        self.spawn_open(path, target, None, None, 120., None).unwrap().join().unwrap();
    }

    /// Spawns a loader thread with an optional test hook (`before_load` runs once `Building` is
    /// broadcast and before the model is read).
    #[cfg(test)]
    pub(crate) fn start_open_with_hook(&self, path: PathBuf, target: Option<String>, before_load: Option<Box<dyn FnOnce() + Send>>) -> std::thread::JoinHandle<()> {
        self.spawn_open(path, target, before_load, None, PREVIEW_SECONDS, None).unwrap()
    }

    /// Fast warm-reopen path: if `(path, target)` is in `Recent` and all of its watched files are
    /// unchanged on disk, installs the cached geometry immediately without spawning a loader thread.
    fn try_reopen_fast(&self, path: &Path, target: Option<&str>) -> bool {
        let t0 = Instant::now();
        let Some(mut kept) = self.inner.lock().unwrap().recent.get(path, target) else {
            return false;
        };
        if !kept.unchanged() {
            self.inner.lock().unwrap().recent.forget(path, target);
            return false;
        }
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
            g.reopened += 1;
            kept.load_ms = t0.elapsed().as_millis() as u64;
            apply_loaded(self, &mut g, path, target, kept);
        }
        self.broadcast_state();
        self.build_notify.notify_waiters();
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
    pub(super) fn spawn_open(
        &self,
        path: PathBuf,
        target: Option<String>,
        before_load: Option<Hook>,
        reload: Option<u64>,
        seconds: f64,
        mut after_preview: Option<Hook>,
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
                g.recent.forget(&path, target_for_load.as_deref());
            }
            g.begin_load();
            g.loading = true;
            g.build_started = Some(build_started);
            g.build_progress = Some(BuildProgressDto { phase: "parsing", done: 0, total: 0, elapsed_ms: 0 });
            g.file = Some(path.clone());
            g.target = target;
            g.build = BuildStatus::Building;
            let need_catalog = !g.catalog.iter().any(|m| m.path == path);
            let refresh_catalog_for = need_catalog.then(|| g.project.clone());
            (g.load_gen, g.shown.clone(), g.watched.clone(), refresh_catalog_for)
        };
        self.build_notify.notify_waiters();
        self.broadcast_state();

        let engine = self.clone();
        let cache = self.body_cache.clone();
        let worker = std::thread::Builder::new()
            .name("ink-open".into())
            // `ink_open` spawns its own 256 MiB scoped thread for deep SDF evaluation.
            .stack_size(8 << 20)
            .spawn(move || {
                if let Some(hook) = before_load {
                    hook();
                }
                let fresh_catalog = refresh_catalog_for.as_deref().map(catalog::list_project_models);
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
                    None => load_progressive(&path, target, &cache, &cancel, prev.as_deref(), &prev_watched, &on_progress, seconds, |loaded| {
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
                let mut changed = false;
                let mut prewarm = None;
                {
                    let mut g = engine.inner.lock().unwrap();
                    if let (Some(proj), Some(fresh)) = (refresh_catalog_for.as_deref(), fresh_catalog)
                        && g.project == proj
                        && fresh != g.catalog
                    {
                        g.catalog = fresh;
                    }
                    if g.load_gen == generation && !cancel.load(Ordering::Relaxed) {
                        g.loading = false;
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
                                    g.watched = Arc::new(files);
                                }
                                g.refining = false;
                            }
                        }
                        changed = true;
                    }
                }
                if changed {
                    engine.broadcast_state();
                }
                engine.build_notify.notify_waiters();
                // Pre-encode the bundle or INKD delta, as the last client read one, while connected
                // clients process the SSE state event and request `/bundle`, freeing `GeoPatch`
                // memory right away.
                if let (Some(rt), Some(revision)) = (tokio_handle, prewarm) {
                    engine.queue_warm(&rt, generation, revision);
                }
            })
            .expect("spawn ink-open thread");
        Some(worker)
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
