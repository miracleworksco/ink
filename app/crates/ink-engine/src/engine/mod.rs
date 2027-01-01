//! The shared engine handle: core state, overlays, background polling, and submodules for
//! loading (`loader`), file watching (`watcher`) and the live viewer MCP controller (`viewer`).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ink_viewport::ink_open::BodyCache;
use ink_viewport::viewer::watch;
use tokio::sync::{Notify, broadcast};

use crate::dto::{EngineEvent, EvidenceState};
use crate::inner::{CheckRetry, EngineInner};
use crate::model_mass::MassStatus;
use crate::viewer_mcp::CameraPose;
use crate::{catalog, model_checks, model_mass};

pub(crate) mod loader;
mod viewer;
pub(crate) use loader::{ArmSweep, Armed, OpenRequest};
pub(crate) use viewer::SWEEP_HOLDS_TIMELINE;
pub(crate) mod watcher;

#[cfg(test)]
mod tests_api;
#[cfg(test)]
mod tests_open;
#[cfg(test)]
mod tests_params;

/// Background poll cadence for refreshing the project model catalog in synchronous tests.
#[cfg(test)]
const CATALOG_POLL_STRIDE: u8 = 20;

#[derive(Clone)]
pub(crate) struct Engine {
    pub(crate) inner: Arc<Mutex<EngineInner>>,
    pub(crate) body_cache: Arc<BodyCache>,
    pub(crate) library: Option<Arc<crate::load::history::Library>>,
    pub(crate) events: broadcast::Sender<EngineEvent>,
    pub(crate) build_notify: Arc<Notify>,
    pub(crate) watch_notify: Arc<Notify>,
    pub(crate) evidence_notify: Arc<Notify>,
    /// False while the file poll is slowed (`doze`). Its receivers are the requests being answered.
    pub(crate) fresh: tokio::sync::watch::Sender<bool>,
    pub(crate) shutdown: tokio::sync::watch::Sender<bool>,
}

// A no-op save changes the metadata but not the model. Verify the bytes once,
// then remember the new stamp only if both the file and the watch list stayed put.
fn probe(entry: &watch::Entry, index: usize, promotions: &mut Vec<(usize, watch::Stamp)>) -> Option<watch::Stamp> {
    let (path, loaded, content) = entry;
    let now = watch::stamp(path);
    if *loaded == watch::Loaded::Verified(now) {
        return None;
    }
    if !watch::is_unchanged(path, *loaded, content) {
        return Some(now);
    }
    if matches!(content, watch::Content::Key { .. }) && watch::stamp(path) == now {
        promotions.push((index, now));
    }
    None
}

fn promote(current: &mut Arc<Vec<watch::Entry>>, observed: Arc<Vec<watch::Entry>>, promotions: Vec<(usize, watch::Stamp)>) {
    if !promotions.is_empty() && Arc::ptr_eq(current, &observed) {
        drop(observed);
        let entries = Arc::make_mut(current);
        for (idx, stamp) in promotions {
            entries[idx].1 = watch::Loaded::Verified(stamp);
        }
    }
}

impl Engine {
    pub(crate) fn new(project: PathBuf, ink_cli: Option<PathBuf>) -> Self {
        Self::with_cache(project, ink_cli, Arc::new(BodyCache::persistent()))
    }

    pub(crate) fn with_cache(project: PathBuf, ink_cli: Option<PathBuf>, body_cache: Arc<BodyCache>) -> Self {
        let (events, _) = broadcast::channel(64);
        let mut inner = EngineInner::new(project, ink_cli);
        let evidence_notify = inner.model_checks.ready.clone();
        inner.model_mass.ready = evidence_notify.clone();
        inner.requirements.ready = evidence_notify.clone();
        Self {
            evidence_notify,
            inner: Arc::new(Mutex::new(inner)),
            body_cache,
            library: crate::load::history::Library::installed().map(Arc::new),
            events,
            build_notify: Arc::new(Notify::new()),
            watch_notify: Arc::new(Notify::new()),
            fresh: tokio::sync::watch::Sender::new(true),
            shutdown: tokio::sync::watch::Sender::new(false),
        }
    }

    /// Whether the file poll may slow down: no viewer and no request.
    pub(crate) fn doze(&self) -> bool {
        let unattended = || self.events.receiver_count() == 0 && self.fresh.receiver_count() == 0;
        if !unattended() {
            return false;
        }
        // A request is counted before it reads `fresh`, so one that still read true is seen here.
        self.fresh.send_replace(false);
        unattended()
    }

    /// Waits until edits made while the poll was slowed are noticed, then keeps it quick while the answer is held.
    pub(crate) async fn attend(&self) -> tokio::sync::watch::Receiver<bool> {
        let mut fresh = self.fresh.subscribe();
        // An open viewer keeps the poll quick and hears of edits itself, so its requests never wait.
        if self.events.receiver_count() == 0 && !*fresh.borrow() {
            self.watch_notify.notify_one();
            // A disk that stops answering must not take the engine with it: answer with the scene it has.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), fresh.wait_for(|fresh| *fresh)).await;
        }
        fresh
    }

    pub(crate) fn set_mcp_url(&self, url: String) {
        let mut g = self.inner.lock().unwrap();
        g.mcp_url = url;
        g.invalidate_state_cache();
    }

    pub(crate) fn broadcast_state(&self) {
        self.broadcast_locked(&mut self.inner.lock().unwrap());
    }

    pub(crate) fn broadcast_locked(&self, g: &mut EngineInner) {
        g.revision = g.revision.wrapping_add(1);
        g.invalidate_state_cache();
        if self.events.receiver_count() > 0 {
            // Publish in revision order, including when a solve and reload finish together.
            let _ = self.events.send(EngineEvent::State { state: Arc::new(g.snapshot_dto()) });
        }
    }

    pub(crate) fn resolve_path(&self, raw: &str) -> PathBuf {
        let p = PathBuf::from(raw);
        let joined = if p.is_absolute() {
            p
        } else {
            let g = self.inner.lock().unwrap();
            g.project.join(p)
        };
        crate::clean_path(&joined)
    }

    pub(crate) fn remove_overlay(&self, id: &str) -> bool {
        let removed = {
            let mut g = self.inner.lock().unwrap();
            let before = g.overlays.len();
            g.overlays.retain(|o| o.overlay.id != id);
            if g.focused_witness.as_ref().is_some_and(|(oid, _)| oid == id) {
                g.focused_witness = None;
            }
            g.overlays.len() != before
        };
        if removed {
            self.broadcast_state();
        }
        removed
    }

    pub(crate) fn clear_overlays(&self) {
        {
            let mut g = self.inner.lock().unwrap();
            g.overlays.clear();
            g.focused_witness = None;
        }
        self.broadcast_state();
    }

    pub(crate) fn focus_witness(&self, overlay_id: &str, witness_id: &str) -> Option<CameraPose> {
        let mut g = self.inner.lock().unwrap();
        let pose = self.focus_witness_locked(&mut g, overlay_id, witness_id)?;
        self.broadcast_locked(&mut g);
        Some(pose)
    }

    fn focus_witness_locked(&self, g: &mut EngineInner, overlay_id: &str, witness_id: &str) -> Option<CameraPose> {
        let (oid, wit) = g
            .visible_overlays()
            .iter()
            .find(|o| overlay_id.is_empty() || o.overlay.id == overlay_id)
            .and_then(|o| o.overlay.witnesses.iter().find(|w| w.id == witness_id).map(|w| (o.overlay.id.clone(), w.clone())))?;
        let focus = wit.camera_focus.unwrap_or(ink_viewport::FocusTarget { target_mm: wit.geometry.center(), radius_mm: wit.radius_mm.max(1.0), direction: None });
        let model_r = g.assembly.bounds.map_or(50.0, |(lo, hi)| {
            let d2: f64 = (0..3).map(|k| f64::from(hi[k] - lo[k]).powi(2)).sum();
            0.5 * d2.sqrt().max(1.0)
        });
        let current = g.camera.as_ref().and_then(|c| ink_viewport::CameraPose::look_at(c.eye, c.target, c.fov_deg.unwrap_or(35.0)));
        let vp_pose = ink_viewport::overlay::focus_camera_pose(&focus, current, model_r);
        let pose = CameraPose { eye: vp_pose.eye(), target: vp_pose.target, up: [0.0, 0.0, 1.0], projection: Default::default(), fov_deg: Some(vp_pose.fov) };
        g.focused_witness = Some((oid, witness_id.to_string()));
        g.pending_camera = None;
        g.camera = Some(pose.clone());
        let _ = self.events.send(EngineEvent::CameraCommand { request_id: None, bundle_revision: None, focus: None, view: None, pose: Some(pose.clone()), origin: None });
        Some(pose)
    }

    /// A permit survives a wake between checking the deadline and waiting. Every wake
    /// drains all three queues, so simultaneous finishes need only one permit.
    pub(crate) async fn run_evidence(self) {
        loop {
            let due = self.inner.lock().unwrap().deferred_evidence.as_ref().map(|(_, due, _)| *due);
            if let Some(due) = due {
                tokio::select! {
                    _ = self.evidence_notify.notified() => {}
                    _ = tokio::time::sleep_until(due.into()) => {}
                }
            } else {
                self.evidence_notify.notified().await;
            }
            let engine = self.clone();
            let _ = tokio::task::spawn_blocking(move || engine.poll_evidence()).await;
        }
    }

    /// Refreshes the project model catalog off the engine mutex.
    pub(crate) fn poll_catalog(&self) {
        let project = self.inner.lock().unwrap().project.clone();
        self.refresh_catalog(project);
    }

    /// Lists `project`'s models off the engine mutex, kept if it is still the project.
    fn refresh_catalog(&self, project: PathBuf) {
        let fresh = catalog::list_project_models(&project);
        let changed = {
            let mut g = self.inner.lock().unwrap();
            if g.project == project && fresh != g.catalog {
                g.catalog = fresh;
                g.sync_catalog_dto();
                true
            } else {
                false
            }
        };
        if changed {
            self.broadcast_state();
        }
    }

    /// Record changed inputs so polling can distinguish another save from the same pending edit.
    fn dirty_stamps(&self) -> Vec<(PathBuf, watch::Stamp)> {
        let (watched, in_flight, case_files, loading, refining) = {
            let g = self.inner.lock().unwrap();
            (g.watched.clone(), g.in_flight_stamps.clone(), g.case_files.clone(), g.loading, g.refining)
        };
        if loading && !refining {
            return in_flight
                .iter()
                .flatten()
                .filter_map(|(p, st)| {
                    let now = watch::stamp(p);
                    (now != *st).then(|| (p.clone(), now))
                })
                .collect();
        }
        let mut dirty = Vec::new();
        for (entries, cases) in [(watched, false), (case_files, true)] {
            let mut promotions = Vec::new();
            for (idx, entry) in entries.iter().enumerate() {
                if let Some(stamp) = probe(entry, idx, &mut promotions) {
                    dirty.push((entry.0.clone(), stamp));
                }
            }
            if !promotions.is_empty() {
                let mut g = self.inner.lock().unwrap();
                promote(if cases { &mut g.case_files } else { &mut g.watched }, entries, promotions);
            }
        }
        dirty
    }

    /// Checks watched files and case files on disk (optionally narrowed to `only_paths` reported by
    /// the OS file watcher), promotes verified stamps after no-op saves, and starts (or supersedes)
    /// a reload when any tracked input changed.
    pub(crate) fn check_watched_disk(&self, only_paths: Option<&HashSet<PathBuf>>) -> bool {
        let (watched, in_flight, case_files, load_gen, loading, refining) = {
            let g = self.inner.lock().unwrap();
            (g.watched.clone(), g.in_flight_stamps.clone(), g.case_files.clone(), g.load_gen, g.loading, g.refining)
        };
        let relevant = |p: &PathBuf| only_paths.is_none_or(|set| set.is_empty() || set.contains(p));

        let mut changed_paths: Vec<PathBuf> = Vec::new();
        let mut promoted_stamps: Vec<(usize, watch::Stamp)> = Vec::new();
        let mut next_in_flight: Option<Vec<(PathBuf, watch::Stamp)>> = None;

        if loading && !refining {
            // Even while a build is in flight, if a newer save changes disk away from the stamps
            // captured at launch, supersede the obsolete build immediately.
            if let Some(stamps) = in_flight {
                for (p, prev_st) in &stamps {
                    if !relevant(p) {
                        continue;
                    }
                    if watch::stamp(p) != *prev_st {
                        changed_paths.push(p.clone());
                    }
                }
                if !changed_paths.is_empty() {
                    next_in_flight = Some(stamps.iter().map(|(p, _)| (p.clone(), watch::stamp(p))).collect());
                }
            }
        } else {
            for (idx, entry) in watched.iter().enumerate() {
                if relevant(&entry.0) && probe(entry, idx, &mut promoted_stamps).is_some() {
                    changed_paths.push(entry.0.clone());
                }
            }
            if !changed_paths.is_empty() {
                next_in_flight = Some(watched.iter().map(|(p, ..)| (p.clone(), watch::stamp(p))).collect());
            }
        }

        // A partial save can leave the case unreadable. Keep watching for its repair.
        let case_edit = if changed_paths.is_empty() && !loading {
            case_files
                .iter()
                .filter(|(p, ..)| relevant(p))
                .find(|(p, loaded, content)| !watch::is_unchanged(p, *loaded, content))
                .map(|(p, ..)| (p.clone(), watch::Loaded::Verified(watch::stamp(p)), watch::Content::Any))
        } else {
            None
        };

        let mut reload_target: Option<(PathBuf, Option<String>)> = None;
        let mut changed = false;
        let mut notify_watch = false;
        {
            let mut g = self.inner.lock().unwrap();
            let same_watched = Arc::ptr_eq(&watched, &g.watched);
            if g.load_gen == load_gen {
                if !changed_paths.is_empty()
                    && (same_watched || (loading && !refining))
                    && let Some(f) = g.file.clone()
                {
                    reload_target = Some((f, g.target.clone()));
                } else if changed_paths.is_empty() {
                    promote(&mut g.watched, watched, promoted_stamps);
                    if let Some(edited) = case_edit
                        && !g.loading
                    {
                        // Clear the full report in the browser viewer along with the automatic checks.
                        // The displayed geometry, pose and mass are unchanged.
                        g.case_revision = g.case_revision.wrapping_add(1);
                        self.build_notify.notify_waiters();
                        g.case_files = Arc::new(vec![edited]);
                        notify_watch = true;
                        g.restart_checks();
                        changed = true;
                    }
                }
            }
        }
        if notify_watch {
            self.watch_notify.notify_one();
        }
        if let Some((f, target)) = reload_target {
            self.start_reload_with_stamps(f, target, load_gen, next_in_flight, &changed_paths);
            return true;
        }
        if changed {
            self.broadcast_state();
        }
        false
    }

    /// Advances deferred evidence timers and polls active `ink check` / `ink require` / `ink mass` jobs.
    pub(crate) fn poll_evidence(&self) {
        let mut changed = false;
        let mut notify_watch = false;
        {
            let mut g = self.inner.lock().unwrap();
            if g.loading {
                return;
            }
            // An answer lands only on a scene it may describe: the file's own values, asked and shown.
            if !g.evidence_eligible() {
                if g.deferred_evidence.is_some() || g.checks_state == EvidenceState::Pending || matches!(g.mass_status, MassStatus::Weighing) {
                    g.withhold_evidence();
                    changed = true;
                }
            } else if let Some((path, due, _)) = g.deferred_evidence.as_ref()
                && std::time::Instant::now() >= *due
            {
                let path = path.clone();
                g.deferred_evidence = None;
                g.start_checks(path);
                g.start_mass();
            }
            let assembly = g.assembly.clone();
            let sources = assembly.sources;
            let eligible = g.evidence_eligible();
            if let Some(done) = g.model_checks.poll().filter(|_| eligible)
                && done.asked == g.assembly.file
            {
                // A stale answer can race a save. A timed-out wire load can still
                // finish in the mass process, which keeps the same motion solve.
                let answered = done.result.is_ok();
                let mut process = None;
                let result = done.result.and_then(|(run, next)| {
                    process = next;
                    model_checks::verify(run, sources)
                });
                let can_retry = matches!(g.check_retry, CheckRetry::Available);
                if answered && result.is_err() && can_retry {
                    g.check_retry = CheckRetry::Spent;
                    g.start_checks(done.asked);
                    changed |= g.checks_meta.is_some();
                } else {
                    // Only a first attempt on changed sources can tell us that
                    // holding mass back on the next edit is worthwhile again.
                    if g.mass_after_check || g.timed_out_sources.is_some() {
                        match &result {
                            Ok(run) if run.stopped => g.timed_out_sources = sources,
                            Err(error) if error.contains("timed out") => g.timed_out_sources = sources,
                            Ok(run) if can_retry && !run.reported_error && g.timed_out_sources != sources => g.timed_out_sources = None,
                            _ => {}
                        }
                    }
                    if std::mem::take(&mut g.mass_after_check) {
                        g.start_mass();
                    }
                    if let Err(error) = &result
                        && error.contains("timed out")
                        && can_retry
                        && g.shown.as_ref().is_some_and(|s| s.has_moving_wires())
                    {
                        g.check_retry = CheckRetry::AfterMass(error.clone());
                    } else {
                        let watched = g.watched.clone();
                        g.checks_state = match &result {
                            Ok(run) if run.reported_error => EvidenceState::Failed,
                            Ok(run) if g.requirements.start_for(run, &assembly, process.take(), watched.clone()) => EvidenceState::Pending,
                            Ok(_) => EvidenceState::Ready,
                            Err(_) => EvidenceState::Failed,
                        };
                        g.checks = model_checks::results(&result, &g.assembly);
                    }
                    changed = true;
                }
                g.set_check_metadata(result.ok().filter(|run| !run.reported_error));
            }
            if let Some((result, files)) = g.requirements.poll_for(&assembly).filter(|_| eligible) {
                if !files.is_empty() {
                    notify_watch = true;
                }
                g.watch_cases(files);
                g.checks_state = if result.is_ok() { EvidenceState::Ready } else { EvidenceState::Failed };
                if let Ok(run) = &result
                    && let Some(meta) = &mut g.checks_meta
                {
                    meta.stopped |= run.stopped;
                    meta.unfinished_requirements = run.unfinished_requirements;
                }
                g.checks.extend(model_checks::results(&result, &assembly));
                changed = true;
            }
            let mut solved = matches!(g.mass_status, MassStatus::Done(_));
            if let Some(done) = g.model_mass.poll().filter(|_| eligible)
                && done.asked.model == g.assembly.file
            {
                let answered = done.result.is_ok();
                let result = done.result.and_then(|run| model_checks::verify_sources(run.sources, sources).map(|_| run));
                solved = result.is_ok();
                match result {
                    // A verified solve covers the motion. Its weight and centre
                    // belong only to the pose at which they were measured.
                    Ok(_) if done.asked.time != assembly.moment(g.mass_time()) => g.start_mass(),
                    Err(_) if answered && !g.mass_retried => {
                        g.start_mass();
                        g.mass_retried = true;
                    }
                    Err(e) => {
                        g.mass_status = MassStatus::Failed(e);
                        g.part_masses.clear();
                        g.sync_part_masses_dto();
                        g.unbounded_parts.clear();
                        changed = true;
                    }
                    Ok(run) => {
                        g.mass_status = MassStatus::Done(done.asked.time);
                        (g.part_masses, g.unbounded_parts, g.parts_without_mass) = model_mass::part_masses(&run, &assembly);
                        g.sync_part_masses_dto();
                        changed = true;
                    }
                }
            }
            // Only a verified mass on this revision can release the retry.
            if let CheckRetry::AfterMass(timeout) = &g.check_retry
                && eligible
                && (solved || !matches!(g.mass_status, MassStatus::Weighing))
            {
                if solved {
                    g.start_checks(assembly.file.clone());
                } else {
                    g.checks = model_checks::results(&Err(timeout.clone()), &assembly);
                    g.checks_state = EvidenceState::Failed;
                }
                g.check_retry = CheckRetry::Spent;
                changed = true;
            }
        }
        if notify_watch {
            self.watch_notify.notify_one();
        }
        if changed {
            self.broadcast_state();
        }
    }

    /// Polls watched files, catalog updates, checks, and mass synchronously with all filesystem I/O
    /// kept off the engine state mutex. Used directly by unit tests and benchmarks.
    #[cfg(test)]
    pub(crate) fn poll_background(&self) {
        let should_poll_catalog = {
            let mut g = self.inner.lock().unwrap();
            g.catalog_poll_tick = g.catalog_poll_tick.wrapping_add(1);
            g.catalog_poll_tick.is_multiple_of(CATALOG_POLL_STRIDE)
        };
        if should_poll_catalog {
            self.poll_catalog();
        }
        if !self.check_watched_disk(None) {
            self.poll_evidence();
        }
    }
}

#[cfg(test)]
async fn post_overlay(engine: &Engine, body: axum::body::Bytes) -> axum::response::Response {
    let request = axum::http::Request::post("/overlay").body(axum::body::Body::from(body)).unwrap();
    crate::http::handle_post_overlay(axum::extract::State(engine.clone()), request).await
}
