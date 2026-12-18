//! HTTP handlers for the engine's local API.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::header::{ACCEPT, ACCESS_CONTROL_EXPOSE_HEADERS, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderName, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use futures::stream::Stream;
use ink_agent::viewer_mcp::{CameraPose, InspectRequest, OpenRequest, Snapshot, Vec3, ViewPreset};
use ink_app_core::catalog;
use ink_viewport::SimOverlay;
use ink_viewport::viewer::watch;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::dto::{CatalogEntryDto, ENGINE_PROTOCOL_VERSION, EngineEvent};
use crate::engine::Engine;
use crate::inner::{NO_VIEWER, PendingCommand, Pick};
use crate::load::{BundleResult, Reads};
use ink_viewport::ink_open::{clean_path, count_ink_files_bounded, import_dirs_for};

fn json_ok<T: Serialize>(value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(bytes) => (StatusCode::OK, [(CONTENT_TYPE, "application/json")], bytes).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
}

pub(crate) fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    let body = serde_json::json!({ "error": msg.into() });
    (status, [(CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

fn build_state_name(build: &ink_agent::viewer_mcp::BuildStatus) -> &'static str {
    match build {
        ink_agent::viewer_mcp::BuildStatus::Empty => "empty",
        ink_agent::viewer_mcp::BuildStatus::Building => "building",
        ink_agent::viewer_mcp::BuildStatus::Ok { .. } => "ok",
        ink_agent::viewer_mcp::BuildStatus::Failed { .. } => "failed",
    }
}

fn canonical_clean(path: &std::path::Path) -> PathBuf {
    clean_path(&path.canonicalize().unwrap_or_else(|_| path.to_path_buf()))
}

fn discover_catalog_info(project: &std::path::Path, binary: Option<&std::path::Path>) -> (Option<String>, usize) {
    let mut dirs = import_dirs_for(project);
    let mut push_dir = |cand: PathBuf| {
        let c = canonical_clean(&cand);
        if !dirs.contains(&c) {
            dirs.push(c);
        }
    };
    if let Some(bin_dir) = binary.and_then(|b| b.parent()) {
        for cand in [bin_dir.join("catalog"), bin_dir.parent().map(|p| p.join("catalog")).unwrap_or_default()] {
            if cand.is_dir() {
                push_dir(cand);
            }
        }
    }
    for anc in project.ancestors().take(4) {
        let cand = anc.join("ink").join("catalog");
        if cand.join("parts").is_dir() {
            push_dir(cand);
        }
    }
    let Some(first) = dirs.into_iter().next() else {
        return (None, 0);
    };
    let parts_root = if first.join("parts").is_dir() { first.join("parts") } else { first.clone() };
    let (count, _) = count_ink_files_bounded(&parts_root, 20_000);
    (Some(first.to_string_lossy().into_owned()), count)
}

pub(crate) async fn handle_health(State(engine): State<Engine>) -> Response {
    let payload = {
        let g = engine.inner.lock().unwrap();
        serde_json::json!({
            "ok": true,
            "instanceId": g.instance_id,
            "version": env!("CARGO_PKG_VERSION"),
            "engineProtocol": ENGINE_PROTOCOL_VERSION,
            "pid": std::process::id(),
            "uptimeMs": g.started_at.elapsed().as_millis() as u64,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "buildState": build_state_name(&g.build),
            "lastBuildError": g.last_build_error,
        })
    };
    json_ok(&payload)
}

pub(crate) async fn handle_diagnostics(State(engine): State<Engine>) -> Response {
    let snapshot = {
        let g = engine.inner.lock().unwrap();
        (
            g.instance_id.clone(),
            g.started_at.elapsed().as_millis() as u64,
            g.binary_path.clone(),
            g.ink_cli_path.clone(),
            g.project.clone(),
            g.relative_file(),
            build_state_name(&g.build),
            g.load_ms,
            g.last_build_error.clone(),
            g.shown.as_ref().map_or(0, |shown| shown.revision),
            g.recent.len(),
            g.reopened,
            g.catalog.len(),
            g.examples.len(),
            g.mcp_url.clone(),
        )
    };
    let (
        instance_id,
        uptime_ms,
        binary_path,
        ink_cli_path,
        project,
        file,
        build_state,
        load_ms,
        last_build_error,
        bundle_revision,
        recent_cached_models,
        reopened_count,
        project_model_count,
        example_count,
        mcp_url,
    ) = snapshot;
    let project_for_scan = project.clone();
    let binary_for_scan = binary_path.clone();
    let (catalog_path, catalog_part_count, plugins) = tokio::task::spawn_blocking(move || {
        let (cat_path, cat_count) = discover_catalog_info(&project_for_scan, binary_for_scan.as_deref());
        let plugins: Vec<String> = ink_app_core::live_agent::find_ink_plugins().into_iter().map(|p| clean_path(&p).to_string_lossy().into_owned()).collect();
        (cat_path, cat_count, plugins)
    })
    .await
    .unwrap_or((None, 0, Vec::new()));

    json_ok(&serde_json::json!({
        "ok": true,
        "instanceId": instance_id,
        "version": env!("CARGO_PKG_VERSION"),
        "engineProtocol": ENGINE_PROTOCOL_VERSION,
        "pid": std::process::id(),
        "uptimeMs": uptime_ms,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "binaryPath": binary_path.map(|p| p.to_string_lossy().into_owned()),
        "inkCliPath": ink_cli_path.map(|p| p.to_string_lossy().into_owned()),
        "projectPath": project.to_string_lossy(),
        "projectExists": project.is_dir(),
        "catalog": {
            "projectModelCount": project_model_count,
            "exampleCount": example_count,
            "catalogPath": catalog_path,
            "catalogPartCount": catalog_part_count,
        },
        "plugins": {
            "count": plugins.len(),
            "manifests": plugins,
        },
        "build": {
            "state": build_state,
            "file": file,
            "loadMs": load_ms,
            "bundleRevision": bundle_revision,
            "recentCachedModels": recent_cached_models,
            "reopenedCount": reopened_count,
            "lastBuildError": last_build_error,
        },
        "mcpUrl": mcp_url,
    }))
}

pub(crate) async fn handle_state(State(engine): State<Engine>) -> Response {
    let dto = engine.inner.lock().unwrap().snapshot_dto();
    json_ok(&dto)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckScene {
    instance_id: String,
    bundle_revision: u64,
    case_revision: u64,
}

/// A full check can load cases the automatic run never reached. Run it on
/// the open file so only the engine's own CLI can add files to its watch.
pub(crate) async fn handle_require(State(engine): State<Engine>, body: Bytes) -> Response {
    use ink_agent::checks::{case_sources, run_ink, sources_of};
    let Ok(scene) = serde_json::from_slice::<CheckScene>(&body) else { return json_err(StatusCode::BAD_REQUEST, "expected the current scene") };
    let sources_for_scene = |g: &crate::inner::EngineInner| {
        g.current_sources().filter(|_| !g.loading && g.instance_id == scene.instance_id && g.bundle_revision == scene.bundle_revision && g.case_revision == scene.case_revision)
    };
    let stale = || json_err(StatusCode::CONFLICT, "the files changed during analysis");
    let (ink, file, sources) = {
        let g = engine.inner.lock().unwrap();
        let Some(sources) = sources_for_scene(&g) else { return stale() };
        let Some(ink) = g.ink_cli_path.clone() else { return json_err(StatusCode::SERVICE_UNAVAILABLE, "ink is unavailable") };
        (ink, g.assembly.file.clone(), sources)
    };
    let dirs = ink_viewport::ink_open::cli_import_dirs(&file);
    let args = ["require".as_ref(), "--timeout=100".as_ref()];
    // Dropping the run stops its child. Only viewer tabs subscribe to events:
    // each subscriber must answer camera, playback and snapshot requests.
    let check = run_ink(&ink, &args, &file, &dirs, ink_app_core::model_checks::TIMEOUT);
    tokio::pin!(check);
    let result = loop {
        let changed = engine.build_notify.notified();
        if sources_for_scene(&engine.inner.lock().unwrap()) != Some(sources) {
            return stale();
        }
        tokio::select! {
            result = &mut check => break result,
            _ = changed => {}
        }
    };
    let (stdout, stderr, status) = match result {
        Ok(r) => r,
        Err(e) => return json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let report = matches!(status.code(), Some(0 | 3));
    if !report && stdout.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, stderr);
    }
    let verified = tokio::task::spawn_blocking(move || {
        let files = serde_json::from_str::<serde_json::Value>(&stdout)
            .ok()
            .filter(|doc| sources_of(&doc["sources"]) == Some(sources))
            .and_then(|doc| case_sources(&doc).ok())
            .map(|files| files.into_iter().map(|f| watch::as_read(f, !report)).collect::<Vec<_>>());
        (stdout, files)
    })
    .await;
    let Ok((stdout, files)) = verified else { return stale() };
    let mut g = engine.inner.lock().unwrap();
    if sources_for_scene(&g) != Some(sources) {
        return stale();
    }
    if let Some(files) = files {
        if files.iter().any(|(_, loaded, _)| *loaded == watch::Loaded::Stale) {
            return stale();
        }
        g.watch_cases(files);
    } else if report {
        return stale();
    }
    let status = if report { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY };
    (status, [(CONTENT_TYPE, "application/json")], stdout).into_response()
}

/// The bundle now shown (`INKB`); with `?base=<revision>`, the delta from that revision (`INKD`)
/// where the one shown patched it, else the bundle. Its revision in `x-ink-bundle-revision`.
/// With `plain=1`, its frame plain (a reader on this machine); with `keep_motion=1`, a delta that
/// leaves the motion's tables as they were says `motion_kept` and carries none (`load::Reads`).
pub(crate) async fn handle_bundle(State(engine): State<Engine>, uri: Uri) -> Response {
    let query: Vec<&str> = uri.query().into_iter().flat_map(|q| q.split('&')).collect();
    let base = query.iter().find_map(|kv| kv.strip_prefix("base=")?.parse::<u64>().ok());
    let reads = Reads { plain: query.contains(&"plain=1"), keeps_motion: query.contains(&"keep_motion=1") };
    for _ in 0..8 {
        let notified = engine.build_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let shown = {
            let mut g = engine.inner.lock().unwrap();
            // (What the next build warms: `Shown::warm`.)
            g.reads = reads;
            g.shown.clone()
        };
        let Some(shown) = shown else {
            return json_err(StatusCode::NOT_FOUND, "no scene bundle loaded");
        };
        let rev = shown.revision;
        // (Encoding a whole bundle takes tens of milliseconds: off the async workers.)
        let outcome = tokio::task::spawn_blocking(move || match base.and_then(|b| shown.delta_from(b, reads)) {
            Some(res) => res,
            None => shown.whole_or_superseded(reads),
        })
        .await;
        match outcome {
            Ok(BundleResult::Ready(Ok(bytes))) => {
                // Once the viewer fetches the bundle, shorten the evidence grace window so
                // checks/mass start right after browser GPU upload + first frame render.
                {
                    let mut g = engine.inner.lock().unwrap();
                    if g.shown.as_ref().is_some_and(|s| s.revision == rev)
                        && let Some((_, due)) = &mut g.deferred_evidence
                    {
                        let after_frame = std::time::Instant::now() + Duration::from_millis(900);
                        if after_frame < *due {
                            *due = after_frame;
                        }
                    }
                }
                return (
                    StatusCode::OK,
                    [
                        (CONTENT_TYPE, "application/octet-stream".to_string()),
                        (CACHE_CONTROL, "no-store".to_string()),
                        (BUNDLE_REVISION, rev.to_string()),
                        (ACCESS_CONTROL_EXPOSE_HEADERS, BUNDLE_REVISION.as_str().to_string()),
                    ],
                    bytes,
                )
                    .into_response();
            }
            Ok(BundleResult::Ready(Err(e))) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
            Ok(BundleResult::Superseded) => {
                let (still_same, still_loading) = {
                    let g = engine.inner.lock().unwrap();
                    (g.shown.as_ref().is_some_and(|s| s.revision == rev), g.loading)
                };
                if still_same && still_loading {
                    let _ = tokio::time::timeout(Duration::from_secs(5), notified).await;
                } else if still_same {
                    break;
                }
            }
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
        }
    }
    json_err(StatusCode::SERVICE_UNAVAILABLE, "scene bundle temporarily superseded; retry")
}

/// The header a bundle's revision is in (`EngineStateDto::bundle_revision`).
const BUNDLE_REVISION: HeaderName = HeaderName::from_static("x-ink-bundle-revision");

pub(crate) async fn handle_events(State(engine): State<Engine>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (initial, rx) = {
        let g = engine.inner.lock().unwrap();
        (EngineEvent::State { state: Box::new(g.snapshot_dto()) }, engine.events.subscribe())
    };
    let stream = futures::stream::unfold((Some(initial), rx, engine.inner), |(first, mut rx, inner)| async move {
        let ev = match first {
            Some(ev) => ev,
            None => loop {
                let mut ev = match rx.recv().await {
                    Ok(ev) => ev,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                };
                // One reply ID per delivery. A slow stream must skip requests
                // that expired or were superseded while waiting in its queue.
                let deliver = match &mut ev {
                    EngineEvent::CameraCommand { request_id: Some(id), .. } => inner.lock().unwrap().pending_camera.iter_mut().any(|p| p.issue(id)),
                    EngineEvent::PlaybackCommand { request_id: Some(id), .. } => inner.lock().unwrap().pending_playback.iter_mut().any(|p| p.issue(id)),
                    EngineEvent::PlayheadRequest { request_id: id, .. } => inner.lock().unwrap().playhead_reads.iter_mut().any(|p| p.issue(id)),
                    _ => true,
                };
                if deliver {
                    break ev;
                }
            },
        };
        let payload = serde_json::to_string(&ev).unwrap_or_default();
        Some((Ok(Event::default().event("ink").data(payload)), (None, rx, inner)))
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

pub(crate) async fn handle_examples(State(engine): State<Engine>) -> Response {
    let examples: Vec<CatalogEntryDto> = {
        let g = engine.inner.lock().unwrap();
        g.examples.iter().map(|c| CatalogEntryDto { name: c.name.clone(), path: c.path.to_string_lossy().into_owned() }).collect()
    };
    json_ok(&serde_json::json!({ "examples": examples }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectBody {
    project: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    auto_open: Option<bool>,
}

fn path_is_inside_dir(dir: &std::path::Path, file: &std::path::Path) -> bool {
    canonical_clean(file).starts_with(canonical_clean(dir))
}

pub(crate) async fn handle_project(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<ProjectBody>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    let dir = PathBuf::from(&req.project);
    if !dir.is_dir() {
        return json_err(StatusCode::BAD_REQUEST, format!("project directory not found: {}", dir.display()));
    }
    let auto_open_path = {
        let mut g = engine.inner.lock().unwrap();
        let project_changed = canonical_clean(&g.project) != canonical_clean(&dir);
        g.project = dir.clone();
        g.catalog = catalog::list_project_models(&dir);
        if g.examples.is_empty() {
            g.examples = catalog::list_examples(&[dir.as_path()]);
        }
        if project_changed {
            let file_in_project = g.file.as_deref().is_some_and(|f| path_is_inside_dir(&dir, f));
            if !file_in_project {
                g.clear_loaded_model(&engine.events);
            }
        }
        if let Some(explicit) = req.model.as_deref().filter(|s| !s.trim().is_empty()) {
            let p = PathBuf::from(explicit);
            let resolved = if p.is_absolute() { p } else { dir.join(p) };
            resolved.is_file().then_some(resolved)
        } else if project_changed && req.auto_open.unwrap_or(true) && g.file.is_none() {
            g.catalog.first().map(|m| m.path.clone())
        } else {
            None
        }
    };
    if let Some(model_path) = auto_open_path {
        engine.start_open(model_path, None);
    } else {
        engine.broadcast_state();
        engine.build_notify.notify_waiters();
    }
    let dto = engine.inner.lock().unwrap().snapshot_dto();
    json_ok(&dto)
}

pub(crate) async fn handle_open(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<OpenRequest>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    let path = engine.resolve_path(&req.file);
    if !path.is_file() {
        return json_err(StatusCode::NOT_FOUND, format!("file not found: {}", path.display()));
    }
    engine.start_open(path, req.target);
    let dto = engine.inner.lock().unwrap().snapshot_dto();
    json_ok(&dto)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum CommandResult {
    Declined,
    Camera { camera: CameraPose, focus: Option<String>, view: Option<ViewPreset> },
    MissingFocus,
    CameraInterrupted,
    Playback { playing: bool, t: f64 },
}

#[derive(Deserialize)]
struct CommandReply {
    request_id: String,
    bundle_revision: u64,
    #[serde(flatten)]
    result: CommandResult,
}

fn decline<T>(slot: &mut Option<PendingCommand<T>>, id: &str) -> bool {
    let Some(p) = slot.as_mut().filter(|p| p.accepts(id)) else { return false };
    if !p.decline(id) {
        return false;
    }
    if let Some(p) = slot.take_if(|p| p.all_declined()) {
        let _ = p.reply.send(Err(anyhow::anyhow!(NO_VIEWER)));
    }
    true
}

pub(crate) async fn handle_command_reply(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<CommandReply>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid command reply: {e}")),
    };
    let mut g = engine.inner.lock().unwrap();
    let stale = || json_err(StatusCode::CONFLICT, "command expired or model changed");
    if req.bundle_revision != g.bundle_revision {
        return stale();
    }
    match req.result {
        CommandResult::Declined => {
            if let Some(i) = g.playhead_reads.iter().position(|p| p.accepts(&req.request_id)) {
                if !g.playhead_reads[i].decline(&req.request_id) {
                    return stale();
                }
                if g.playhead_reads[i].all_declined() {
                    // The read falls back to the committed pose, as on timeout.
                    g.playhead_reads.swap_remove(i);
                }
            } else if !decline(&mut g.pending_camera, &req.request_id) && !decline(&mut g.pending_playback, &req.request_id) {
                return stale();
            }
        }
        CommandResult::Playback { playing, t } => {
            let Some([start, end]) = g.assembly.playback_span() else { return stale() };
            if !(start..=end).contains(&t) {
                return json_err(StatusCode::BAD_REQUEST, "time outside the current motion study");
            }
            let (pending, command) = if let Some(i) = g.playhead_reads.iter().position(|p| p.accepts(&req.request_id)) {
                (g.playhead_reads.swap_remove(i), false)
            } else if let Some(p) = g.pending_playback.take_if(|p| p.accepts(&req.request_id)) {
                (p, true)
            } else {
                return stale();
            };
            if pending.reply.send(Ok((playing, t))).is_err() {
                return stale();
            }
            // Only confirmed playback moves the selection away from its old pose.
            // A declined command or a playhead read must leave the hit intact.
            if command
                && playing
                && let Some(pick) = &mut g.selection
                && (pick.point.is_some() || pick.normal.is_some())
            {
                pick.point = None;
                pick.normal = None;
                engine.broadcast_locked(&mut g);
            }
        }
        result => {
            let Some(p) = g.pending_camera.take_if(|p| p.accepts(&req.request_id)) else { return stale() };
            if let CommandResult::Camera { camera, focus, view } = result {
                if p.reply.send(Ok(camera.clone())).is_err() {
                    return stale();
                }
                g.camera = Some(camera);
                g.focus = focus;
                g.view = view;
                engine.broadcast_locked(&mut g);
            } else if matches!(result, CommandResult::CameraInterrupted) {
                let _ = p.reply.send(Err(anyhow::anyhow!("Camera move interrupted by user navigation. Leave the view with the user.")));
            } else {
                let _ = p.reply.send(Err(anyhow::anyhow!("no visible part or subsystem matches focus; check the instance path")));
            }
        }
    }
    json_ok(&serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CameraUpdateBody {
    camera: Option<CameraPose>,
    view: Option<ViewPreset>,
    focus: Option<String>,
}

pub(crate) async fn handle_camera(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<CameraUpdateBody>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    {
        let mut g = engine.inner.lock().unwrap();
        if req.camera.is_some() {
            g.camera = req.camera;
        }
        if req.view.is_some() {
            g.view = req.view;
        }
        if req.focus.is_some() {
            g.focus = req.focus;
        }
    }
    json_ok(&serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectBody {
    instance_id: Option<String>,
    bundle_revision: Option<u64>,
    part: Option<String>,
    point: Option<Vec3>,
    normal: Option<Vec3>,
}

pub(crate) async fn handle_select(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<SelectBody>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    let mut g = engine.inner.lock().unwrap();
    if req.instance_id.is_some_and(|id| id != g.instance_id) || req.bundle_revision.is_some_and(|r| g.shown.is_none() || !(g.selection_floor..=g.bundle_revision).contains(&r)) {
        return json_err(StatusCode::CONFLICT, "selection does not match the current model");
    }
    g.selection = req.part.map(|part| Pick { part, point: req.point, normal: req.normal });
    if let Some(revision) = req.bundle_revision {
        g.selection_floor = revision;
        if revision != g.bundle_revision {
            g.follow_selection(true);
        }
    }
    engine.broadcast_locked(&mut g);
    json_ok(&serde_json::json!({ "ok": true }))
}

pub(crate) async fn handle_inspect(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<InspectRequest>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    match engine.report_inspection(req) {
        Ok(state) => json_ok(&state),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotReplyBody {
    request_id: String,
    png_base64: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    error: Option<String>,
}

/// Serve an on-demand temporary `INKB` bundle built for an isolated `viewer_snapshot(target=...)`.
pub(crate) async fn handle_snapshot_bundle(State(engine): State<Engine>, Path(request_id): Path<String>) -> Response {
    let Some(bytes) = engine.inner.lock().unwrap().snapshot_bundles.get(&request_id).cloned() else {
        return json_err(StatusCode::NOT_FOUND, "unknown or expired snapshot bundle");
    };
    (StatusCode::OK, [(CONTENT_TYPE, "application/octet-stream"), (CACHE_CONTROL, "no-store")], bytes).into_response()
}

pub(crate) async fn handle_snapshot_reply(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<SnapshotReplyBody>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    let tx = engine.inner.lock().unwrap().pending_snapshots.remove(&req.request_id);
    let Some(tx) = tx else {
        return json_err(StatusCode::NOT_FOUND, "unknown or expired snapshot request");
    };
    let result = if let Some(err) = req.error {
        Err(anyhow::anyhow!("{err}"))
    } else if let Some(b64) = req.png_base64 {
        base64::engine::general_purpose::STANDARD.decode(b64.trim()).context("decoding snapshot base64").map(|png| Snapshot {
            png,
            width: req.width.unwrap_or(800),
            height: req.height.unwrap_or(600),
        })
    } else {
        Err(anyhow::anyhow!("missing pngBase64 in snapshot reply"))
    };
    let _ = tx.send(result);
    json_ok(&serde_json::json!({ "ok": true }))
}

/// Fetch one simulation/verification overlay payload by ID (`.inkv` binary by default, or JSON if requested).
pub(crate) async fn handle_get_overlay(State(engine): State<Engine>, Path(id): Path<String>, headers: axum::http::HeaderMap) -> Response {
    let overlay = {
        let g = engine.inner.lock().unwrap();
        g.visible_overlays().iter().find(|o| o.id == id).cloned()
    };
    let Some(overlay) = overlay else {
        return json_err(StatusCode::NOT_FOUND, format!("overlay not found: {id}"));
    };
    let wants_json = headers.get(ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("application/json"));
    if wants_json {
        return json_ok(&overlay);
    }
    match ink_viewport::overlay::encode_inkv(&overlay) {
        Ok(bytes) => (StatusCode::OK, [(CONTENT_TYPE, "application/octet-stream"), (CACHE_CONTROL, "no-store")], bytes).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostedOverlay {
    source_fingerprint: Option<String>,
    target: Option<String>,
    bundle_revision: Option<u64>,
    instance_id: Option<String>,
    #[serde(flatten)]
    overlay: SimOverlay,
}

/// JSON reports can carry the scene guards alongside the existing SimOverlay fields.
pub(crate) async fn handle_post_overlay(State(engine): State<Engine>, body: Bytes) -> Response {
    let report = if body.starts_with(&ink_viewport::overlay::INKV_MAGIC) {
        match ink_viewport::overlay::decode_inkv(&body) {
            Ok(overlay) => PostedOverlay { source_fingerprint: None, target: None, bundle_revision: None, instance_id: None, overlay },
            Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
        }
    } else {
        match serde_json::from_slice::<PostedOverlay>(&body) {
            Ok(report) => report,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid overlay: {e}")),
        }
    };
    let summary = report.overlay.summary();
    {
        let mut g = engine.inner.lock().unwrap();
        // A source fingerprint covers files, not which target was built, so a fingerprint-only
        // guard cannot safely authorize an overlay unless paired with `target` or `bundleRevision`.
        let partial_fingerprint_guard = report.source_fingerprint.is_some() && report.target.is_none() && report.bundle_revision.is_none();
        // External tools (like `ink-verify`) read directly from disk; reject guarded reports if any
        // watched file has already changed on disk before the file watcher reloads the scene.
        let disk_changed =
            report.source_fingerprint.is_some() && (g.watched.is_empty() || !g.watched.iter().all(|(path, loaded, content)| watch::is_unchanged(path, *loaded, content)));
        if g.loading
            || partial_fingerprint_guard
            || disk_changed
            || report.source_fingerprint.is_some_and(|s| Some(s) != g.source_fingerprint())
            || report.target.is_some_and(|t| Some(t) != g.resolved_target())
            || report.bundle_revision.is_some_and(|r| r != g.bundle_revision || g.current_sources().is_none())
            || report.instance_id.is_some_and(|id| id != g.instance_id)
        {
            return json_err(StatusCode::CONFLICT, "overlay does not match the current model");
        }
        g.upsert_overlay(report.overlay);
        engine.broadcast_locked(&mut g);
    }
    json_ok(&summary)
}

/// Remove a single overlay by ID.
pub(crate) async fn handle_delete_overlay(State(engine): State<Engine>, Path(id): Path<String>) -> Response {
    let removed = engine.remove_overlay(&id);
    if !removed {
        return json_err(StatusCode::NOT_FOUND, format!("overlay not found: {id}"));
    }
    json_ok(&serde_json::json!({ "ok": true }))
}

/// Remove all active overlays.
pub(crate) async fn handle_clear_overlays(State(engine): State<Engine>) -> Response {
    engine.clear_overlays();
    json_ok(&serde_json::json!({ "ok": true }))
}

/// Focus a check/simulation witness by `(overlay_id, witness_id)` and fly the camera there.
pub(crate) async fn handle_focus_witness(State(engine): State<Engine>, Path((overlay_id, witness_id)): Path<(String, String)>) -> Response {
    match engine.focus_witness(&overlay_id, &witness_id) {
        Some(pose) => json_ok(&serde_json::json!({ "ok": true, "camera": pose })),
        None => json_err(StatusCode::NOT_FOUND, format!("witness not found: {overlay_id}/{witness_id}")),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SolveOverlayBody {
    study: Option<String>,
    flow: Option<String>,
    field: Option<String>,
    colormap: Option<String>,
}

/// Start solving a `(study ...)` or `(flow ...)` in the open `.ink` file asynchronously via
/// the simulation packages' `ink` and return `202 Accepted { jobId }` immediately so long solves never time out
/// behind reverse proxies or tunnels. Progress and completion arrive on `/events` as
/// `overlay_progress`, `overlay_ready`, and `overlay_failed`.
pub(crate) async fn handle_solve_overlay(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = if body.is_empty() {
        SolveOverlayBody::default()
    } else {
        match serde_json::from_slice::<SolveOverlayBody>(&body) {
            Ok(req) => req,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
        }
    };
    let field = match req.field.as_deref() {
        Some(f) => match ink_viewport::sim_bridge::FlowOverlayField::from_name(f) {
            Some(parsed) => parsed,
            None => return json_err(StatusCode::BAD_REQUEST, format!("unknown flow field {f:?} (expected velocity or pressure)")),
        },
        None => ink_viewport::sim_bridge::FlowOverlayField::Velocity,
    };
    let colormap = match req.colormap.as_deref() {
        Some(c) => match ink_viewport::Colormap::from_name(c) {
            Some(parsed) => Some(parsed),
            None => return json_err(StatusCode::BAD_REQUEST, format!("unknown colormap {c:?} (expected viridis, inferno, coolwarm, or turbo)")),
        },
        None => None,
    };
    let target = req.study.or(req.flow);
    let label = target.as_deref().unwrap_or("overlay").to_owned();
    let (job_id, _) = match start_solve(engine, &label, move |file| ink_viewport::sim_bridge::solve_overlays_for_file(file, target.as_deref(), field, colormap)) {
        Ok(job) => job,
        Err((status, message)) => return json_err(status, message),
    };
    let payload = serde_json::json!({ "jobId": job_id, "status": "accepted" });
    (StatusCode::ACCEPTED, [(CONTENT_TYPE, "application/json")], payload.to_string()).into_response()
}

pub(crate) fn start_solve(
    engine: Engine,
    label: &str,
    solve: impl FnOnce(&std::path::Path) -> Result<Vec<SimOverlay>, String> + Send + 'static,
) -> Result<(String, tokio::task::JoinHandle<()>), (StatusCode, &'static str)> {
    let job_id = uuid::Uuid::new_v4().simple().to_string();
    let cancel = Arc::new(AtomicBool::new(false));
    let (file, target, sources, watched) = {
        let mut g = engine.inner.lock().unwrap();
        if g.file.is_none() {
            return Err((StatusCode::NOT_FOUND, "no model open"));
        }
        let Some(sources) = g.current_sources() else {
            return Err((StatusCode::CONFLICT, "model is not ready"));
        };
        g.solve_jobs.insert(job_id.clone(), cancel.clone());
        let _ = engine.events.send(EngineEvent::OverlayProgress { job_id: job_id.clone(), stage: "solving".into(), message: Some(format!("Solving {label}…")), fraction: None });
        (g.assembly.file.clone(), g.assembly.what.clone(), sources, g.watched.clone())
    };

    let id = job_id.clone();
    let task = tokio::spawn(async move {
        let input = file.clone();
        let result = tokio::task::spawn_blocking(move || {
            if cancel.load(Ordering::Relaxed) {
                return Err("solve cancelled".into());
            }
            // The viewport solver reopens the path and returns no Doc. Check the fitted
            // document's inputs before it opens, then reject any stamp change during the solve.
            let stamps: Vec<_> = watched.iter().map(|(path, ..)| watch::stamp(path)).collect();
            if watched.is_empty() || !watched.iter().all(|(path, loaded, content)| watch::is_unchanged(path, *loaded, content)) {
                return Err("model changed before solve".into());
            }
            let overlays = solve(&input)?;
            if watched.iter().zip(stamps).any(|((path, ..), stamp)| watch::stamp(path) != stamp) {
                return Err("model changed during solve".into());
            }
            Ok(overlays)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        {
            let mut g = engine.inner.lock().unwrap();
            // A cancelled job already emitted its terminal event. Commit all fields together.
            let Some(flag) = g.solve_jobs.remove(&id) else { return };
            if flag.load(Ordering::Relaxed) || g.assembly.file != file || g.assembly.what != target || g.current_sources() != Some(sources) {
                let _ = engine.events.send(EngineEvent::OverlayFailed { job_id: id, error: "model changed".into(), cancelled: true });
                return;
            }
            let overlays = match result {
                Ok(overlays) if !overlays.is_empty() => overlays,
                other => {
                    let error = other.err().unwrap_or_else(|| "solve produced no overlays".into());
                    let _ = engine.events.send(EngineEvent::OverlayFailed { job_id: id, error, cancelled: false });
                    return;
                }
            };
            let overlay = overlays.iter().find(|o| o.visible).unwrap_or(&overlays[0]).summary();
            for ov in overlays {
                g.upsert_overlay(ov);
            }
            engine.broadcast_locked(&mut g);
            let _ = engine.events.send(EngineEvent::OverlayReady { job_id: id, overlay });
        }
    });
    Ok((job_id, task))
}

/// Cancel an in-flight async overlay solve job by ID.
pub(crate) async fn handle_cancel_solve(State(engine): State<Engine>, Path(job_id): Path<String>) -> Response {
    let cancel = engine.inner.lock().unwrap().solve_jobs.remove(&job_id);
    let Some(flag) = cancel else {
        return json_err(StatusCode::NOT_FOUND, format!("solve job not found: {job_id}"));
    };
    flag.store(true, Ordering::Relaxed);
    let _ = engine.events.send(EngineEvent::OverlayFailed { job_id, error: "solve cancelled".into(), cancelled: true });
    json_ok(&serde_json::json!({ "ok": true, "cancelled": true }))
}
