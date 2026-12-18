//! The shared engine handle: core state, overlays, background polling, and submodules for
//! loading (`loader`) and the live viewer MCP controller (`viewer`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ink_agent::viewer_mcp::CameraPose;
use ink_app_core::state::MassStatus;
use ink_app_core::{catalog, model_checks, model_mass};
use ink_viewport::ink_open::BodyCache;
use ink_viewport::viewer::watch;
use tokio::sync::{Notify, broadcast};

use crate::dto::{EngineEvent, EvidenceState};
use crate::inner::EngineInner;

mod loader;
mod viewer;

#[cfg(test)]
mod tests_api;
#[cfg(test)]
mod tests_open;

/// Background poll cadence for refreshing the project model catalog (20 * 100 ms = 2 s).
const CATALOG_POLL_STRIDE: u8 = 20;

#[derive(Clone)]
pub(crate) struct Engine {
    pub(crate) inner: Arc<Mutex<EngineInner>>,
    pub(crate) body_cache: Arc<BodyCache>,
    pub(crate) events: broadcast::Sender<EngineEvent>,
    pub(crate) build_notify: Arc<Notify>,
}

impl Engine {
    pub(crate) fn new(project: PathBuf, ink_cli: Option<PathBuf>) -> Self {
        Self::with_cache(project, ink_cli, Arc::new(BodyCache::persistent()))
    }

    pub(crate) fn with_cache(project: PathBuf, ink_cli: Option<PathBuf>, body_cache: Arc<BodyCache>) -> Self {
        let (events, _) = broadcast::channel(64);
        Self { inner: Arc::new(Mutex::new(EngineInner::new(project, ink_cli, String::new()))), body_cache, events, build_notify: Arc::new(Notify::new()) }
    }

    pub(crate) fn set_mcp_url(&self, url: String) {
        self.inner.lock().unwrap().mcp_url = url;
    }

    pub(crate) fn broadcast_state(&self) {
        self.broadcast_locked(&mut self.inner.lock().unwrap());
    }

    pub(crate) fn broadcast_locked(&self, g: &mut EngineInner) {
        g.revision = g.revision.wrapping_add(1);
        if self.events.receiver_count() > 0 {
            // Publish in revision order, including when a solve and reload finish together.
            let _ = self.events.send(EngineEvent::State { state: Box::new(g.snapshot_dto()) });
        }
    }

    pub(crate) fn resolve_path(&self, raw: &str) -> PathBuf {
        let p = PathBuf::from(raw);
        if p.is_absolute() {
            p
        } else {
            let g = self.inner.lock().unwrap();
            g.project.join(p)
        }
    }

    pub(crate) fn remove_overlay(&self, id: &str) -> bool {
        let removed = {
            let mut g = self.inner.lock().unwrap();
            let before = g.overlays.len();
            g.overlays.retain(|o| o.id != id);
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
        let pose = {
            let wit = g
                .visible_overlays()
                .iter()
                .find(|o| overlay_id.is_empty() || o.id == overlay_id)
                .and_then(|o| o.witnesses.iter().find(|w| w.id == witness_id).map(|w| (o.id.clone(), w.clone())))?;
            let focus = wit.1.camera_focus.unwrap_or(ink_viewport::FocusTarget { target_mm: wit.1.geometry.center(), radius_mm: wit.1.radius_mm.max(1.0), direction: None });
            let model_r = g.assembly.bounds.map_or(50.0, |(lo, hi)| {
                let d2: f64 = (0..3).map(|k| f64::from(hi[k] - lo[k]).powi(2)).sum();
                0.5 * d2.sqrt().max(1.0)
            });
            let current = g.camera.as_ref().and_then(|c| ink_viewport::CameraPose::look_at(c.eye, c.target, c.fov_deg.unwrap_or(35.0)));
            let vp_pose = ink_viewport::overlay::focus_camera_pose(&focus, current, model_r);
            let pose = CameraPose { eye: vp_pose.eye(), target: vp_pose.target, up: [0.0, 0.0, 1.0], projection: Default::default(), fov_deg: Some(vp_pose.fov) };
            g.focused_witness = Some((wit.0, witness_id.to_string()));
            g.pending_camera = None;
            g.camera = Some(pose.clone());
            pose
        };
        let _ = self.events.send(EngineEvent::CameraCommand { request_id: None, bundle_revision: None, focus: None, view: None, pose: Some(pose.clone()), origin: None });
        Some(pose)
    }

    /// Polls watched files, catalog updates, checks, and mass with all filesystem I/O kept off the
    /// engine state mutex so HTTP handlers never stall behind directory scans or file stats.
    pub(crate) fn poll_background(&self) {
        let (project_for_catalog, watched, case_files, load_gen) = {
            let mut g = self.inner.lock().unwrap();
            g.catalog_poll_tick = g.catalog_poll_tick.wrapping_add(1);
            let project = g.catalog_poll_tick.is_multiple_of(CATALOG_POLL_STRIDE).then(|| g.project.clone());
            (project, g.watched.clone(), g.case_files.clone(), g.load_gen)
        };

        let fresh_catalog = project_for_catalog.as_deref().map(catalog::list_project_models);
        let changed_on_disk = |(p, loaded, content): &watch::Entry| !watch::is_unchanged(p, *loaded, content);
        let disk_unchanged = !watched.iter().any(changed_on_disk);
        // A partial save can leave the case unreadable. Keep watching for its repair.
        let case_edit = case_files.iter().find(|f| changed_on_disk(f)).map(|(p, ..)| (p.clone(), watch::Loaded::Verified(watch::stamp(p)), watch::Content::Any));

        let mut reload_target: Option<(PathBuf, Option<String>)> = None;
        let mut changed = false;
        {
            let mut g = self.inner.lock().unwrap();
            if let (Some(proj), Some(fresh)) = (project_for_catalog.as_deref(), fresh_catalog)
                && g.project == proj
                && fresh != g.catalog
            {
                g.catalog = fresh;
                changed = true;
            }
            if g.load_gen == load_gen {
                if (!g.loading || g.refining)
                    && Arc::ptr_eq(&watched, &g.watched)
                    && !disk_unchanged
                    && let Some(f) = g.file.clone()
                {
                    reload_target = Some((f, g.target.clone()));
                }
                if disk_unchanged && !g.loading {
                    if let Some((path, due)) = g.deferred_evidence.as_ref()
                        && std::time::Instant::now() >= *due
                    {
                        let path = path.clone();
                        g.deferred_evidence = None;
                        g.checks_state = if g.model_checks.start(path) { EvidenceState::Pending } else { EvidenceState::Unavailable };
                        g.start_mass();
                    }
                    let assembly = g.assembly.clone();
                    let sources = assembly.sources;
                    if let Some(edited) = case_edit {
                        // Clear the full report in the browser viewer along with the automatic checks.
                        // The displayed geometry, pose and mass are unchanged.
                        g.case_revision = g.case_revision.wrapping_add(1);
                        self.build_notify.notify_waiters();
                        g.case_files = Arc::new(vec![edited]);
                        g.requirements.stop();
                        g.checks.clear();
                        g.set_check_metadata(None);
                        g.checks_retried = false;
                        g.checks_state = if g.model_checks.start(assembly.file.clone()) { EvidenceState::Pending } else { EvidenceState::Unavailable };
                        changed = true;
                    }
                    if let Some(done) = g.model_checks.poll()
                        && done.asked == g.assembly.file
                    {
                        let result = done.result.and_then(|run| model_checks::verify_sources(run.sources, sources).map(|_| run));
                        if result.is_err() && !g.checks_retried {
                            g.checks_retried = true;
                            g.model_checks.start(done.asked);
                            changed |= g.checks_meta.is_some();
                        } else {
                            g.checks_state = match &result {
                                Ok(run) if g.requirements.start_for(run, &assembly) => EvidenceState::Pending,
                                Ok(_) => EvidenceState::Ready,
                                Err(_) => EvidenceState::Failed,
                            };
                            g.checks = model_checks::results(&result, &g.assembly);
                            changed = true;
                        }
                        g.set_check_metadata(result.ok());
                    }
                    if let Some((result, files)) = g.requirements.poll_for(&assembly) {
                        g.watch_cases(files);
                        g.checks_state = if result.is_ok() { EvidenceState::Ready } else { EvidenceState::Failed };
                        if let Ok(run) = &result
                            && let Some(meta) = &mut g.checks_meta
                        {
                            meta.stopped |= run.stopped;
                        }
                        g.checks.extend(model_checks::results(&result, &assembly));
                        changed = true;
                    }
                    if let Some(done) = g.model_mass.poll()
                        && done.asked.model == g.assembly.file
                    {
                        match done.result.and_then(|run| model_checks::verify_sources(run.sources, sources).map(|_| run)) {
                            Err(_) if !g.mass_retried => {
                                g.mass_retried = true;
                                g.model_mass.start(done.asked);
                            }
                            Err(e) => {
                                g.mass_status = MassStatus::Failed(e);
                                g.part_masses.clear();
                                g.unbounded_parts.clear();
                                changed = true;
                            }
                            Ok(run) => {
                                g.mass_status = MassStatus::Done(done.asked.time);
                                (g.part_masses, g.unbounded_parts) = model_mass::part_masses(&run, &g.assembly);
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        if let Some((f, target)) = reload_target {
            self.start_reload(f, target, load_gen);
        } else if changed {
            self.broadcast_state();
        }
    }
}
