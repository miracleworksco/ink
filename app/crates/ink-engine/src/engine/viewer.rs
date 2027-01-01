//! `ViewerController` (live viewer MCP server) implementation for `Engine`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::sync::oneshot;

use crate::answers::inspect_colors;
use crate::dto::{EngineEvent, PlaybackIntent};
use crate::engine::Engine;
use crate::inner::{CheckRetry, EngineInner, NO_VIEWER, PendingCommand};
use crate::viewer_mcp::{BuildStatus, CameraPose, CameraRequest, InspectRequest, OpenRequest, PlaybackAction, Snapshot, SnapshotRequest, ViewerController, ViewerState};

/// Why a seek waits: a geometry slider holds the timeline.
pub(crate) const SWEEP_HOLDS_TIMELINE: &str = "a geometry slider holds the timeline: seek once it is let go";

async fn await_command<T>(name: &str, reply: oneshot::Receiver<anyhow::Result<T>>) -> anyhow::Result<T> {
    tokio::time::timeout(std::time::Duration::from_secs(30), reply)
        .await
        .map_err(|_| anyhow::anyhow!("Sent {name}, but the live view did not confirm it. Check that the 3D view is open in this chat."))?
        .map_err(|_| anyhow::anyhow!("{name} superseded before confirmation"))?
}

fn current_target_matches(g: &EngineInner, requested: &str) -> bool {
    if g.target.as_deref().is_some_and(|t| t == requested) {
        return true;
    }
    let shown = g.assembly.what.as_str();
    if shown == requested {
        return true;
    }
    shown.strip_prefix("assembly ").or_else(|| shown.strip_prefix("body ")).is_some_and(|name| name == requested)
}

fn clean_list(items: Option<Vec<String>>) -> Option<Vec<String>> {
    items.map(|v| v.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>()).filter(|v| !v.is_empty())
}

struct SnapshotCleanup {
    inner: Arc<Mutex<EngineInner>>,
    request_id: String,
}

impl Drop for SnapshotCleanup {
    fn drop(&mut self) {
        let mut g = self.inner.lock().unwrap();
        g.pending_snapshots.remove(&self.request_id);
        g.snapshot_bundles.remove(&self.request_id);
    }
}

struct PlayheadCleanup {
    inner: Arc<Mutex<EngineInner>>,
    id: String,
}

impl Drop for PlayheadCleanup {
    fn drop(&mut self) {
        if let Ok(mut g) = self.inner.lock() {
            g.playhead_reads.retain(|read| read.id != self.id);
        }
    }
}

#[async_trait]
impl ViewerController for Engine {
    async fn state(&self) -> anyhow::Result<ViewerState> {
        Ok(self.inner.lock().unwrap().viewer_state())
    }

    async fn live_state(&self, origin: Option<String>) -> anyhow::Result<ViewerState> {
        let _attending = self.attend().await;
        // Ask only on demand. Streaming clock ticks into the model would make every
        // connected client seek and would invalidate checks on every frame.
        const UNAVAILABLE: &str = "Live playhead unavailable. t is the last committed pose, playback status unknown.";
        let (revision, id, reply) = {
            let mut g = self.inner.lock().unwrap();
            let revision = g.bundle_revision;
            if !matches!(g.build, BuildStatus::Ok { .. }) || g.assembly.playback_span().is_none() {
                return Ok(g.viewer_state());
            }
            let Ok((pending, reply)) = PendingCommand::send(&self.events, |request_id| EngineEvent::PlayheadRequest { request_id, bundle_revision: revision, origin }) else {
                let mut state = g.viewer_state();
                state.notes.push(UNAVAILABLE.into());
                return Ok(state);
            };
            let id = pending.id.clone();
            g.playhead_reads.retain(|read| !read.reply.is_closed());
            g.playhead_reads.push(pending);
            (revision, id, reply)
        };
        let _cleanup = PlayheadCleanup { inner: self.inner.clone(), id: id.clone() };
        let sample = tokio::time::timeout(std::time::Duration::from_secs(1), reply).await;
        drop(_cleanup);
        let g = self.inner.lock().unwrap();
        let mut state = g.viewer_state();
        if let Ok(Ok(Ok((playing, t)))) = sample
            && revision == g.bundle_revision
            && state.time_span.is_some()
        {
            state.playing = Some(playing);
            state.t = t;
        } else if state.time_span.is_some() {
            state.notes.push(UNAVAILABLE.into());
        }
        Ok(state)
    }

    async fn snapshot(&self, req: SnapshotRequest) -> anyhow::Result<Snapshot> {
        anyhow::ensure!(req.markup_id.is_none(), "The browser viewer cannot retrieve annotated snapshots by markup_id. Omit markup_id to capture the live view.");
        let generation = self.inner.lock().unwrap().load_gen;
        let settled_rev = self.wait_for_build().await?;
        if self.events.receiver_count() == 0 {
            anyhow::bail!("no browser viewer client is connected to capture a snapshot");
        }

        let req_target = req.target.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let req_only = clean_list(req.only);
        let req_hide = clean_list(req.hide);

        let request_id = uuid::Uuid::new_v4().simple().to_string();
        let _cleanup = SnapshotCleanup { inner: self.inner.clone(), request_id: request_id.clone() };

        let (need_alt_file, capture_timeout) = {
            let g = self.inner.lock().unwrap();
            anyhow::ensure!(g.load_gen == generation, "model changed before snapshot");
            let need_alt = req_target.as_deref().filter(|t| !current_target_matches(&g, t)).map(|t| (g.file.clone(), t.to_string()));
            (need_alt, g.snapshot_capture_timeout)
        };
        let bundle = if let Some((file, target_name)) = need_alt_file {
            let path = file.ok_or_else(|| anyhow::anyhow!("no model file is open in the Ink viewer to capture target '{target_name}'"))?;
            let engine = self.clone();
            let target_for_build = target_name.clone();
            let bytes = tokio::task::spawn_blocking(move || engine.target_bundle(&path, &target_for_build))
                .await
                .map_err(|e| anyhow::anyhow!("building snapshot target '{target_name}': {e}"))?
                .map_err(|msg| anyhow::anyhow!("cannot build snapshot target '{target_name}': {msg}"))?;
            Some(bytes)
        } else {
            None
        };

        let (tx, rx) = oneshot::channel();
        let receivers = {
            let mut g = self.inner.lock().unwrap();
            anyhow::ensure!(g.load_gen == generation, "model changed before snapshot");
            let min_bundle_revision = bundle.is_none().then_some(settled_rev);
            let bundle_url = bundle.map(|bytes| {
                g.snapshot_bundles.insert(request_id.clone(), bytes);
                format!("/snapshot-bundle/{request_id}")
            });
            g.pending_snapshots.insert(request_id.clone(), tx);
            self.events.send(EngineEvent::SnapshotRequest {
                request_id: request_id.clone(),
                view: req.view,
                camera: req.camera,
                focus: req.focus,
                slice: req.slice,
                t: req.t,
                target: req_target,
                only: req_only,
                hide: req_hide,
                bundle_url,
                min_bundle_revision,
                width: req.width,
                height: req.height,
            })
        };
        if receivers.is_err() {
            anyhow::bail!("no browser viewer client is connected to capture a snapshot");
        }
        match tokio::time::timeout(capture_timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => anyhow::bail!("snapshot request cancelled"),
            Err(_) => anyhow::bail!("The browser viewer did not answer snapshot within {}s", capture_timeout.as_secs()),
        }
    }

    async fn camera(&self, req: CameraRequest) -> anyhow::Result<Option<CameraPose>> {
        anyhow::ensure!(req.focus.is_some() || req.view.is_some() || req.pose.is_some(), "choose a view, a part to focus, or a pose");
        if let Some(pose) = &req.pose {
            anyhow::ensure!(pose.eye.iter().zip(pose.target).any(|(a, b)| (a - b).abs() >= 1e-6), "camera eye and target must differ");
        }
        let generation = self.command_generation()?;
        let revision = self.wait_for_build().await?;
        let reply = {
            let mut g = self.inner.lock().unwrap();
            anyhow::ensure!(g.load_gen == generation && g.bundle_revision == revision && g.shown.is_some(), "model changed before camera move");
            let (pending, reply) = PendingCommand::send(&self.events, |id| EngineEvent::CameraCommand {
                request_id: Some(id),
                bundle_revision: Some(revision),
                focus: req.focus,
                view: req.view,
                pose: req.pose,
                origin: req.origin,
            })?;
            g.pending_camera = Some(pending);
            reply
        };
        Ok(Some(await_command("camera", reply).await?))
    }

    async fn playback(&self, action: PlaybackAction, origin: Option<String>) -> anyhow::Result<Option<f64>> {
        let generation = self.command_generation()?;
        let revision = self.wait_for_build().await?;
        let reply = {
            let mut g = self.inner.lock().unwrap();
            anyhow::ensure!(g.load_gen == generation && g.bundle_revision == revision && g.shown.is_some(), "model changed before playback");
            anyhow::ensure!(g.assembly.playback_span().is_some(), "the open model has no motion study; use viewer_open on a moving assembly");
            let (pending, reply) = PendingCommand::send(&self.events, |id| EngineEvent::PlaybackCommand {
                request_id: Some(id),
                intent: PlaybackIntent::Control { action },
                bundle_revision: revision,
                origin,
            })?;
            g.pending_playback = Some(pending);
            reply
        };
        let (playing, time) = await_command("playback", reply).await?;
        anyhow::ensure!(playing == (action != PlaybackAction::Pause), "playback changed before confirmation");
        Ok(Some(time))
    }

    async fn inspect(&self, req: InspectRequest) -> anyhow::Result<ViewerState> {
        let _attending = self.attend().await;
        self.inspect_with_read(req, true, |path| std::fs::read(path))
    }

    async fn open(&self, req: OpenRequest) -> anyhow::Result<ViewerState> {
        let _attending = self.attend().await;
        let path = self.resolve_path(&req.file);
        anyhow::ensure!(path.is_file(), "file not found: {}", path.display());
        self.start_open(path, req.target);
        Ok(self.inner.lock().unwrap().viewer_state())
    }
}

impl Engine {
    fn command_generation(&self) -> anyhow::Result<u64> {
        let g = self.inner.lock().unwrap();
        if g.loading || matches!(g.build, BuildStatus::Building) {
            anyhow::ensure!(self.events.receiver_count() > 0, NO_VIEWER);
        }
        Ok(g.load_gen)
    }

    /// HTTP time updates report a playhead that has already moved. Never echo them as seeks.
    pub(crate) fn report_inspection(&self, req: InspectRequest) -> anyhow::Result<ViewerState> {
        self.inspect_with_read(req, false, |path| std::fs::read(path))
    }

    pub(super) fn inspect_with_read(&self, req: InspectRequest, issue_seek: bool, read: impl FnOnce(&std::path::Path) -> std::io::Result<Vec<u8>>) -> anyhow::Result<ViewerState> {
        anyhow::ensure!(
            req.forces.is_none() && req.force_study.is_none(),
            "The browser viewer cannot show force arrows through viewer_inspect. Omit forces and force_study, or use the desktop viewer."
        );
        anyhow::ensure!(!(req.slice.is_some() && req.clear_slice == Some(true)), "cannot set slice and clear_slice in the same viewer_inspect call");
        if let Some(s) = &req.slice {
            anyhow::ensure!(s.origin.iter().chain(&s.normal).all(|v| v.is_finite()), "slice plane requires a finite origin and a finite non-zero normal");
            anyhow::ensure!(s.origin.iter().all(|v| v.abs() <= 1e20), "slice plane origin is too large to represent accurately");
            let max_abs = s.normal.map(f64::abs).into_iter().fold(0.0, f64::max);
            anyhow::ensure!(max_abs > 0.0, "slice plane requires a finite origin and a finite non-zero normal");
        }
        // Reading and decoding can fail or outlive the scene. Prepare without holding
        // the state lock, then validate and publish the whole inspection together.
        let prepared = if let Some(raw_path) = &req.overlay_path {
            let (project, revision) = {
                let g = self.inner.lock().unwrap();
                (g.project.clone(), g.bundle_revision)
            };
            // Overlay inputs belong to this project. Resolve parent components
            // and symlinks before checking containment and reading the file.
            let path = project.join(raw_path).canonicalize()?;
            anyhow::ensure!(path.starts_with(project.canonicalize()?) && path.is_file(), "expected an overlay file inside the project");
            let bytes = read(&path).map_err(|e| anyhow::anyhow!("reading overlay {}: {e}", path.display()))?;
            let pre_encoded = bytes.starts_with(&ink_viewport::overlay::INKV_MAGIC).then(|| axum::body::Bytes::from(bytes.clone()));
            let overlay = ink_viewport::overlay::decode_overlay(&bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
            Some((project, revision, overlay, pre_encoded))
        } else {
            None
        };

        let mut g = self.inner.lock().unwrap();
        if let Some((project, revision, _, _)) = &prepared {
            anyhow::ensure!(g.current_sources().is_some() && g.bundle_revision == *revision && g.project == *project, "model changed while reading overlay");
        }
        // A sweep owns the timeline: `t` is a place along it, and the routine's own time is held
        // where the sweep was armed (`POST /params/sweep`'s `heldT`). A seek, a moment of the
        // routine, would land on the sweep's clock instead, so it waits until the sweep ends.
        anyhow::ensure!(req.t.is_none() || (g.inputs.sweep.is_none() && g.shown_inputs.sweep.is_none()), "{SWEEP_HOLDS_TIMELINE}");
        let shown = matches!(g.build, BuildStatus::Ok { .. }).then_some(g.assembly.as_ref());
        if let Some(colors) = inspect_colors(&req, shown)? {
            g.part_colors = colors.into_iter().collect();
        }
        // Local playback can advance while the last reported time stays fixed. An explicit
        // agent seek must therefore pause even when it asks for that exact reported time.
        if issue_seek
            && let Some(t) = req.t
            && matches!(g.build, BuildStatus::Ok { .. })
            && g.assembly.playback_span().is_some()
        {
            g.pending_playback = None;
            let _ = self.events.send(EngineEvent::PlaybackCommand { request_id: None, intent: PlaybackIntent::Seek { t }, bundle_revision: g.bundle_revision, origin: req.origin });
        }
        if let Some(t) = req.t
            && t != g.t
        {
            g.t = t;
            // The occurrence survives a scrub, but its world-space hit belongs to the old pose.
            if let Some(pick) = &mut g.selection {
                pick.point = None;
                pick.normal = None;
            }
            // Deferred weighing reads the latest playhead. During timeout recovery
            // the check needs the wire solve already in progress, even after a seek.
            if g.deferred_evidence.is_none()
                && !matches!(g.check_retry, CheckRetry::AfterMass(_))
                && matches!(g.build, BuildStatus::Ok { .. })
                && g.assembly.playback_span().is_some()
                && g.shown.as_ref().is_some_and(|s| s.shape_reads_time())
            {
                // Keep the last measurement on screen until a complete replacement arrives.
                g.start_mass();
            }
        }
        if req.clear_slice == Some(true) {
            g.slice = None;
        }
        if let Some(slice) = req.slice {
            g.slice = Some(slice);
        }
        if let Some(ghost) = req.ghost {
            g.ghosting = ghost;
        }
        if let Some(keep) = req.keep {
            g.keep_parts = keep;
        }
        if req.clear_overlays == Some(true) {
            g.overlays.clear();
            g.focused_witness = None;
        }
        if let Some((_, _, overlay, pre_encoded)) = prepared {
            g.upsert_overlay(overlay, pre_encoded);
        }
        if let Some(spec) = req.focus_witness {
            let (oid, wid) = spec.split_once('/').unwrap_or(("", spec.as_str()));
            self.focus_witness_locked(&mut g, oid, wid);
        }
        self.broadcast_locked(&mut g);
        Ok(g.viewer_state())
    }
}
