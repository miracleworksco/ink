//! HTTP handlers for the engine's local API.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Context;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::header::{ACCEPT, ACCESS_CONTROL_EXPOSE_HEADERS, CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use futures::stream::{Stream, StreamExt};
use ink_viewport::SimOverlay;
use ink_viewport::ink_open::{count_ink_files_bounded, import_dirs_for};
use ink_viewport::viewer::watch;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::catalog;
use crate::clean_path;
use crate::dto::{ENGINE_PROTOCOL_VERSION, EngineEvent};
use crate::engine::Armed;
use crate::engine::Engine;
use crate::inner::{EngineInner, Expect, NO_VIEWER, PendingCommand, Pick, Write, Writer};
use crate::load::{BundleResult, Reads, all_unchanged};
use crate::viewer_mcp::{BuildStatus, CameraPose, InspectRequest, OpenRequest, Snapshot, Vec3, ViewPreset};

fn json_ok<T: Serialize>(value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(bytes) => (StatusCode::OK, [(CONTENT_TYPE, "application/json")], bytes).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
}

/// Why checks, studies and verify reports wait: the view previews values the file does not say.
pub(crate) const PREVIEWING: &str = "checks describe the file's own values: reset or apply the previewed values to check them";

pub(crate) fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    let body = serde_json::json!({ "error": msg.into() });
    (status, [(CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

/// RFC 9110 weak ETag comparison for `If-None-Match`.
fn etag_matches(headers: &HeaderMap, current: &str) -> bool {
    fn strip_weak(s: &str) -> &str {
        let trimmed = s.trim();
        trimmed.strip_prefix("W/").unwrap_or(trimmed)
    }
    let Some(raw) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let target = strip_weak(current);
    raw.split(',').any(|cand| {
        let c = cand.trim();
        c == "*" || strip_weak(c) == target
    })
}

fn build_state_name(build: &BuildStatus) -> &'static str {
    match build {
        BuildStatus::Empty => "empty",
        BuildStatus::Building => "building",
        BuildStatus::Ok { .. } => "ok",
        BuildStatus::Failed { .. } => "failed",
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
    ) = {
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
    let project_for_scan = project.clone();
    let binary_for_scan = binary_path.clone();
    let (catalog_path, catalog_part_count, plugins) = tokio::task::spawn_blocking(move || {
        let (cat_path, cat_count) = discover_catalog_info(&project_for_scan, binary_for_scan.as_deref());
        let plugins: Vec<String> = crate::find_ink::find_ink_plugins().into_iter().map(|p| clean_path(&p).to_string_lossy().into_owned()).collect();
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

#[cfg(test)]
pub(crate) async fn handle_state(State(engine): State<Engine>) -> Response {
    handle_state_with_headers(State(engine), HeaderMap::new()).await
}

pub(crate) async fn handle_state_with_headers(State(engine): State<Engine>, headers: HeaderMap) -> Response {
    let mut g = engine.inner.lock().unwrap();
    let Some(etag) = g.state_etag() else { return state_response(&mut g) };
    if etag_matches(&headers, &etag) {
        return (StatusCode::NOT_MODIFIED, [(ETAG, etag), (CACHE_CONTROL, "no-cache".to_string())]).into_response();
    }
    match g.state_json_bytes() {
        Ok(bytes) => (StatusCode::OK, [(CONTENT_TYPE, "application/json".to_string()), (ETAG, etag), (CACHE_CONTROL, "no-cache".to_string())], bytes).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
}

/// `GET /state`'s body, without its cache headers.
fn state_response(g: &mut EngineInner) -> Response {
    match g.state_json_bytes() {
        Ok(bytes) => (StatusCode::OK, [(CONTENT_TYPE, "application/json")], bytes).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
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
    use crate::checks::{case_sources, run_ink, sources_of};
    let Ok(scene) = serde_json::from_slice::<CheckScene>(&body) else { return json_err(StatusCode::BAD_REQUEST, "expected the current scene") };
    // Checks describe the file's own values: never a preview of others.
    let sources_for_scene = |g: &EngineInner| {
        g.current_sources().filter(|_| {
            !g.loading && g.evidence_eligible() && g.instance_id == scene.instance_id && g.bundle_revision == scene.bundle_revision && g.case_revision == scene.case_revision
        })
    };
    let stale = || json_err(StatusCode::CONFLICT, "the files changed during analysis");
    let (ink, file, sources) = {
        let g = engine.inner.lock().unwrap();
        if !g.evidence_eligible() {
            return json_err(StatusCode::CONFLICT, PREVIEWING);
        }
        let Some(sources) = sources_for_scene(&g) else { return stale() };
        let Some(ink) = g.ink_cli_path.clone() else { return json_err(StatusCode::SERVICE_UNAVAILABLE, "ink is unavailable") };
        (ink, g.assembly.file.clone(), sources)
    };
    let dirs = ink_viewport::ink_open::cli_import_dirs(&file);
    let args = ["require".as_ref(), "--timeout=100".as_ref()];
    // Dropping the run stops its child. Only viewer tabs subscribe to events:
    // each subscriber must answer camera, playback and snapshot requests.
    let check = run_ink(&ink, &args, &file, &dirs, crate::model_checks::TIMEOUT);
    tokio::pin!(check);
    let result = loop {
        let changed = engine.build_notify.notified();
        tokio::pin!(changed);
        // Register before inspecting locked state so a build/case change between lock drop and await cannot be lost.
        changed.as_mut().enable();
        {
            let g = engine.inner.lock().unwrap();
            if g.ink_cli_path.is_none() || sources_for_scene(&g) != Some(sources) {
                return stale();
            }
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
    if !report && stdout.trim().is_empty() {
        let reason = if stderr.trim().is_empty() { "ink require failed without a diagnostic".into() } else { stderr };
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, reason);
    }
    let verified = tokio::task::spawn_blocking(move || {
        let doc = serde_json::from_str::<serde_json::Value>(&stdout).ok()?;
        if report && (doc["ok"] != true || !doc["requirements"].is_array()) {
            return None;
        }
        let files =
            if sources_of(&doc["sources"]) == Some(sources) { Some(case_sources(&doc).ok()?.into_iter().map(|f| watch::as_read(f, !report)).collect::<Vec<_>>()) } else { None };
        Some((stdout, files))
    })
    .await;
    let Ok(Some((stdout, files))) = verified else {
        return json_err(StatusCode::BAD_GATEWAY, "ink require returned an unreadable report");
    };
    let mut added_case_files = false;
    {
        let mut g = engine.inner.lock().unwrap();
        if sources_for_scene(&g) != Some(sources) {
            return stale();
        }
        if let Some(files) = files {
            if files.iter().any(|(_, loaded, _)| *loaded == watch::Loaded::Stale) {
                return stale();
            }
            added_case_files = !files.is_empty();
            g.watch_cases(files);
        } else if report {
            return stale();
        }
    }
    if added_case_files {
        engine.watch_notify.notify_one();
    }
    let status = if report { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY };
    (status, [(CONTENT_TYPE, "application/json")], stdout).into_response()
}

#[cfg(test)]
pub(crate) async fn handle_bundle(State(engine): State<Engine>, uri: Uri) -> Response {
    handle_bundle_with_headers(State(engine), uri, HeaderMap::new()).await
}

/// The bundle now shown (`INKB`); with `?base=<revision>`, the delta from that revision (`INKD`)
/// where the one shown patched it, else the bundle. Its revision in `x-ink-bundle-revision`.
/// With `plain=1`, its frame plain (a reader on this machine); with `keep_motion=1`, a delta that
/// leaves the motion's tables as they were says `motion_kept` and carries none (`load::Reads`).
pub(crate) async fn handle_bundle_with_headers(State(engine): State<Engine>, uri: Uri, headers: HeaderMap) -> Response {
    let query: Vec<&str> = uri.query().into_iter().flat_map(|q| q.split('&')).collect();
    let base = query.iter().find_map(|kv| kv.strip_prefix("base=")?.parse::<u64>().ok());
    let reads = Reads { plain: query.contains(&"plain=1"), keeps_motion: query.contains(&"keep_motion=1") };
    for _ in 0..8 {
        let notified = engine.build_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let (shown, instance_id) = {
            let mut g = engine.inner.lock().unwrap();
            // Whole `/bundle` requests never carry `keep_motion=1` (that flag only applies to
            // `?base=` deltas); preserve `keeps_motion` across whole fetches so the first live
            // edit's pre-warmed INKD delta still matches delta clients.
            g.reads.plain = reads.plain;
            if base.is_some() {
                g.reads.keeps_motion = reads.keeps_motion;
            }
            (g.shown.clone(), g.instance_id.clone())
        };
        let Some(shown) = shown else {
            return json_err(StatusCode::NOT_FOUND, "no scene bundle loaded");
        };
        let rev = shown.revision;
        let bundle_headers = |etag: String| {
            [(CACHE_CONTROL, "no-store".to_string()), (ETAG, etag), (BUNDLE_REVISION, rev.to_string()), (ACCESS_CONTROL_EXPOSE_HEADERS, BUNDLE_REVISION.as_str().to_string())]
        };
        let whole_etag = format!("\"{instance_id}-b{rev}-p{}\"", usize::from(reads.plain));
        if base.is_none() && etag_matches(&headers, &whole_etag) {
            return (StatusCode::NOT_MODIFIED, bundle_headers(whole_etag)).into_response();
        }
        // (Encoding a whole bundle takes tens of milliseconds: off the async workers.)
        let outcome = tokio::task::spawn_blocking(move || match base.and_then(|b| shown.delta_from(b, reads)) {
            Some(res) => res,
            None => shown.whole_or_superseded(reads),
        })
        .await;
        match outcome {
            Ok(BundleResult::Ready(Ok(bytes))) => {
                // A saved picture may be fetched before the same revision is confirmed.
                {
                    let mut g = engine.inner.lock().unwrap();
                    if g.shown.as_ref().is_some_and(|s| s.revision == rev) && g.bundle_fetched.is_none() {
                        let fetched = std::time::Instant::now();
                        g.bundle_fetched = Some(fetched);
                        if let Some((_, due, after_bundle)) = &mut g.deferred_evidence {
                            *due = (*due).min(fetched + *after_bundle);
                            engine.evidence_notify.notify_one();
                        }
                    }
                }
                let etag = if bytes.starts_with(b"INKD")
                    && let Some(b) = base
                {
                    format!("\"{instance_id}-d{b}-{rev}-p{}-m{}\"", usize::from(reads.plain), usize::from(reads.keeps_motion))
                } else {
                    whole_etag
                };
                if etag_matches(&headers, &etag) {
                    return (StatusCode::NOT_MODIFIED, bundle_headers(etag)).into_response();
                }
                return (StatusCode::OK, [(CONTENT_TYPE, "application/octet-stream")], bundle_headers(etag), bytes).into_response();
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

/// Let a background job wait for its scene to expire without becoming a viewer on /events.
pub(crate) async fn handle_bundle_retired(State(engine): State<Engine>, Path(revision): Path<u64>) -> StatusCode {
    let mut shutdown = engine.shutdown.subscribe();
    loop {
        // Register before checking, including when the edit raced the initial request.
        let changed = engine.build_notify.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        {
            let g = engine.inner.lock().unwrap();
            // A rebuild (even a failed one) can leave the last good picture on screen.
            if !matches!(g.build, BuildStatus::Ok { .. }) || g.shown.as_ref().is_none_or(|s| s.revision != revision) {
                return StatusCode::NO_CONTENT;
            }
        }
        tokio::select! {
            _ = changed => {}
            _ = shutdown.wait_for(|stopping| *stopping) => return StatusCode::NO_CONTENT,
        }
    }
}

pub(crate) async fn handle_events(State(engine): State<Engine>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (initial, rx) = {
        let g = engine.inner.lock().unwrap();
        let dto = Arc::new(g.snapshot_dto());
        if let Some(bytes) = g.cached_state()
            && let Ok(text) = std::str::from_utf8(bytes)
        {
            dto.seed_sse_json(text);
        }
        (EngineEvent::State { state: dto }, engine.events.subscribe())
    };
    let stream = futures::stream::unfold((Some(initial), rx, engine.inner), |(first, mut rx, inner)| async move {
        let ev = match first {
            Some(ev) => ev,
            None => loop {
                let mut ev = match rx.recv().await {
                    Ok(ev) => ev,
                    // A slow tab that fell behind the broadcast ring buffer must immediately
                    // resynchronize to the latest state rather than silently dropping updates.
                    Err(broadcast::error::RecvError::Lagged(_)) => break EngineEvent::State { state: Arc::new(inner.lock().unwrap().snapshot_dto()) },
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
        let event = match &ev {
            EngineEvent::State { state } => {
                let shared = state.sse_event_json();
                Event::default().event("ink").data(shared.as_str())
            }
            _ => {
                let payload = serde_json::to_string(&ev).unwrap_or_default();
                Event::default().event("ink").data(payload)
            }
        };
        Some((Ok(event), (None, rx, inner)))
    });
    let mut shutdown = engine.shutdown.subscribe();
    let stream = stream.take_until(async move {
        let _ = shutdown.wait_for(|stopping| *stopping).await;
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

pub(crate) async fn handle_examples(State(engine): State<Engine>) -> Response {
    let examples = engine.inner.lock().unwrap().examples_dto.clone();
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

fn project_model(project: &std::path::Path, model: &str) -> Result<PathBuf, String> {
    let path = clean_path(std::path::Path::new(model));
    let resolved = project.join(&path);
    if !crate::is_inside::is_inside(project, &path) {
        return Err(format!("model is outside the project or unresolved: {}", resolved.display()));
    }
    match resolved.metadata() {
        Ok(meta) if meta.is_file() => Ok(resolved),
        Ok(_) => Err(format!("project model is not a file: {}", resolved.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!("project model not found: {}", resolved.display())),
        Err(e) => Err(format!("cannot read project model {}: {e}", resolved.display())),
    }
}

pub(crate) async fn handle_project(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<ProjectBody>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    let dir = clean_path(&PathBuf::from(&req.project));
    let (prev_project, prev_file, need_examples) = {
        let g = engine.inner.lock().unwrap();
        (g.project.clone(), g.file.clone(), g.examples.is_empty())
    };
    let explicit_model = req.model;
    let scan_dir = dir.clone();
    let scan = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let fresh_catalog = catalog::try_list_project_models(&scan_dir).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("project directory not found: {}", scan_dir.display()),
            std::io::ErrorKind::NotADirectory => format!("project path is not a directory: {}", scan_dir.display()),
            _ => format!("cannot read project directory {}: {error}", scan_dir.display()),
        })?;
        let explicit_resolved = explicit_model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|model| project_model(&scan_dir, model)).transpose()?;
        let explicit_resolved = explicit_resolved.map(|model| {
            let stamp = catalog::parts_stamp(&model);
            (model, stamp)
        });
        let project_changed = canonical_clean(&prev_project) != canonical_clean(&scan_dir);
        let fresh_examples = need_examples.then(|| catalog::list_examples(&[scan_dir.as_path()]));
        let file_in_project = prev_file.as_deref().is_some_and(|f| path_is_inside_dir(&scan_dir, f));
        Ok((project_changed, fresh_catalog, fresh_examples, file_in_project, explicit_resolved))
    })
    .await;
    let (project_changed, fresh_catalog, fresh_examples, file_in_project, explicit_resolved) = match scan {
        Ok(Ok(result)) => result,
        Ok(Err(message)) => return json_err(StatusCode::BAD_REQUEST, message),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("scanning project {} failed: {e}", dir.display())),
    };
    let auto_open_path = {
        let mut g = engine.inner.lock().unwrap();
        if g.project != dir {
            g.evidence_origin = None;
        }
        g.project = dir.clone();
        g.catalog = fresh_catalog;
        g.sync_catalog_dto();
        if let Some(examples) = fresh_examples
            && g.examples.is_empty()
        {
            g.examples = examples;
            g.sync_examples_dto();
        }
        if project_changed && !file_in_project {
            g.clear_loaded_model(&engine.events);
        }
        if let Some((resolved, stamp)) = explicit_resolved {
            let same_parts = stamp.is_some() && g.project_parts_stamp == stamp;
            g.project_parts_stamp = stamp;
            if same_parts && g.already_showing_project_model(&resolved) {
                g.retire_view_commands();
                g.retry_unfinished_evidence();
                None
            } else {
                Some(resolved)
            }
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
        engine.watch_notify.notify_one();
    }
    state_response(&mut engine.inner.lock().unwrap())
}

pub(crate) async fn handle_open(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<OpenRequest>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    if req.file.trim().is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "file path must not be empty");
    }
    let path = engine.resolve_path(&req.file);
    if !path.is_file() {
        return json_err(StatusCode::NOT_FOUND, format!("file not found: {}", path.display()));
    }
    engine.start_open(path, req.target);
    state_response(&mut engine.inner.lock().unwrap())
}

/// `POST /params`: values for the open file's params, canonical (as `ink check` reports them);
/// `{}` is the file's own. `units` names a value's canonical unit where its param needs one (one
/// written in another unit, or of a quantity besides length and angle). `settle`: the picture
/// shown is right (a slider let go), so no preview flashes before the exact one. `writer` and
/// `expect` (`EngineInner::admit`): a write a tab made before its later one, or against an engine,
/// file or target no longer open, is refused (409, `stale`) rather than undoing what came after.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParamsRequest {
    values: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    units: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    settle: bool,
    #[serde(default)]
    writer: Option<Writer>,
    #[serde(default)]
    expect: Option<Expect>,
}

/// Values for params, canonical, and the canonical unit named for some of them (`/params`).
type Values = (std::collections::BTreeMap<String, f64>, std::collections::BTreeMap<String, String>);

/// `values` and `units` checked as `/params` takes them, or why not (a 400).
fn checked_values(values: std::collections::BTreeMap<String, f64>, units: std::collections::BTreeMap<String, String>) -> Result<Values, String> {
    if let Some(k) = units.keys().find(|k| !values.contains_key(*k)) {
        return Err(format!("units names {k}, which values gives no value"));
    }
    let inputs = crate::load::OpenInputs { params: values, units, sweep: None };
    inputs.given()?;
    Ok((inputs.params, inputs.units))
}

/// A write refused: late (`stale`), or with no model open.
fn refused_write(e: String) -> Response {
    let stale = e.starts_with("stale:");
    let body = serde_json::json!({ "error": e, "stale": stale });
    (StatusCode::CONFLICT, [(CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

pub(crate) async fn handle_params(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<ParamsRequest>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    let (values, units) = match checked_values(req.values, req.units) {
        Ok(checked) => checked,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let write = Write { writer: req.writer, expect: req.expect };
    if let Err(e) = engine.set_params(values, units, req.settle, &write) {
        return refused_write(e);
    }
    state_response(&mut engine.inner.lock().unwrap())
}

/// `POST /params/sweep`: `name` swept from `lo` to `hi` (canonical) as the timeline, at the
/// values `/params` gives the rest (or `values`, given with it); `value`, its value now, where the
/// playhead starts; `heldT`, the routine's own time (seconds) it holds while the sweep lasts.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SweepRequest {
    name: String,
    lo: f64,
    hi: f64,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    held_t: Option<f64>,
    #[serde(default)]
    values: Option<std::collections::BTreeMap<String, f64>>,
    #[serde(default)]
    units: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    writer: Option<Writer>,
    #[serde(default)]
    expect: Option<Expect>,
}

/// The state, with how a write to it ended (`arm`: `accepted`, `pending`).
fn state_with_arm(g: &mut EngineInner, status: StatusCode, arm: &str) -> Response {
    let mut state = match serde_json::to_value(g.snapshot_dto()) {
        Ok(state) => state,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    };
    state["arm"] = serde_json::json!(arm);
    (status, [(CONTENT_TYPE, "application/json")], state.to_string()).into_response()
}

/// Answers with how this very sweep's open ended: `200` and the state once it draws (`arm:
/// "accepted"`), `202` still parsing past the wait budget (`arm: "pending"`: the state says how it
/// ends), or `409`: `{"arm": "refused", "fallback": "rebuild", "why"}` when the kernel refuses it
/// (a param read at load, by a solve, or drawn nowhere: `/params` shows it), `arm: "superseded"`
/// when a later change opened first, `arm: "failed"` when the open failed otherwise.
pub(crate) async fn handle_arm_sweep(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<SweepRequest>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    if req.name.trim().is_empty() || req.lo >= req.hi || req.value.is_some_and(|v| !v.is_finite()) || req.held_t.is_some_and(|t| !t.is_finite()) {
        return json_err(StatusCode::BAD_REQUEST, "a sweep names a param and runs from lo to hi, lo < hi");
    }
    let values = match req.values.map(|values| checked_values(values, req.units)).transpose() {
        Ok(values) => values,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e),
    };
    let write = Write { writer: req.writer, expect: req.expect };
    let arm = crate::engine::ArmSweep { name: req.name, lo: req.lo, hi: req.hi, value: req.value, held_t: req.held_t, values };
    let ended = |arm: &str, error: &str| {
        let body = serde_json::json!({ "error": error, "arm": arm });
        (StatusCode::CONFLICT, [(CONTENT_TYPE, "application/json")], body.to_string()).into_response()
    };
    match engine.arm_sweep(arm, &write).await {
        Err(e) => refused_write(e.to_string()),
        Ok(Armed::Refused(why)) => {
            let body = serde_json::json!({ "error": why, "fallback": "rebuild", "why": why, "arm": "refused" });
            (StatusCode::CONFLICT, [(CONTENT_TYPE, "application/json")], body.to_string()).into_response()
        }
        Ok(Armed::Superseded) => ended("superseded", "a later change opened the model first"),
        Ok(Armed::Failed(message)) => ended("failed", &message),
        Ok(Armed::Pending) => state_with_arm(&mut engine.inner.lock().unwrap(), StatusCode::ACCEPTED, "pending"),
        Ok(Armed::Accepted) => state_with_arm(&mut engine.inner.lock().unwrap(), StatusCode::OK, "accepted"),
    }
}

/// `DELETE /params/sweep`: the timeline is the file's own again, at the values `/params` gives.
/// A body's `writer` drops only a sweep its tab armed, and is ordered with that tab's other writes.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct DisarmRequest {
    #[serde(default)]
    writer: Option<Writer>,
    #[serde(default)]
    expect: Option<Expect>,
}

pub(crate) async fn handle_disarm_sweep(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = if body.iter().all(u8::is_ascii_whitespace) {
        DisarmRequest::default()
    } else {
        match serde_json::from_slice::<DisarmRequest>(&body) {
            Ok(req) => req,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
        }
    };
    if let Err(e) = engine.disarm_sweep(&Write { writer: req.writer, expect: req.expect }) {
        return refused_write(e);
    }
    state_response(&mut engine.inner.lock().unwrap())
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
            if let CommandResult::Camera { camera, .. } = &result
                && let Err(error) = validate_camera(camera)
            {
                return json_err(StatusCode::BAD_REQUEST, error);
            }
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

fn validate_camera(pose: &CameraPose) -> Result<(), &'static str> {
    if !pose.eye.iter().zip(pose.target).any(|(a, b)| (a - b).abs() >= 1e-6) {
        return Err("camera eye and target must differ");
    }
    if pose.fov_deg.is_some_and(|fov| !fov.is_finite() || fov <= 0.0 || fov >= 180.0) {
        return Err("camera fov_deg must be finite and in (0, 180)");
    }
    Ok(())
}

pub(crate) async fn handle_camera(State(engine): State<Engine>, body: Bytes) -> Response {
    let req = match serde_json::from_slice::<CameraUpdateBody>(&body) {
        Ok(req) => req,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    if let Some(pose) = &req.camera
        && let Err(error) = validate_camera(pose)
    {
        return json_err(StatusCode::BAD_REQUEST, error);
    }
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
        g.invalidate_state_cache();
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
    let result = if req.overlay_path.is_some() {
        match tokio::task::spawn_blocking(move || engine.report_inspection(req)).await {
            Ok(res) => res,
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
        }
    } else {
        engine.report_inspection(req)
    };
    match result {
        Ok(state) => json_ok(&state),
        Err(e) => {
            let msg = format!("{e:#}");
            let status = if msg.contains("model changed") || msg.contains(crate::engine::SWEEP_HOLDS_TIMELINE) { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
            json_err(status, msg)
        }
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
pub(crate) async fn handle_get_overlay(State(engine): State<Engine>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    enum Found {
        NotModified,
        Json(SimOverlay),
        Inkv(Result<Bytes, String>),
        Encode(SimOverlay, Arc<OnceLock<Result<Bytes, String>>>),
    }
    let wants_json = headers.get(ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("application/json"));
    let found = {
        let g = engine.inner.lock().unwrap();
        let instance_id = &g.instance_id;
        g.visible_overlays().iter().find(|o| o.overlay.id == id).map(|o| {
            let etag = format!("\"{instance_id}-ov-{}-{}\"", o.version, if wants_json { "json" } else { "inkv" });
            let found = if etag_matches(&headers, &etag) {
                Found::NotModified
            } else if wants_json {
                Found::Json(o.overlay.clone())
            } else if let Some(cached) = o.inkv.get() {
                Found::Inkv(cached.clone())
            } else {
                Found::Encode(o.overlay.clone(), o.inkv.clone())
            };
            (etag, found)
        })
    };
    let Some((etag, found)) = found else {
        return json_err(StatusCode::NOT_FOUND, format!("overlay not found: {id}"));
    };
    let encoded = match found {
        Found::NotModified => return (StatusCode::NOT_MODIFIED, [(ETAG, etag), (CACHE_CONTROL, "no-store".to_string())]).into_response(),
        Found::Json(overlay) => {
            return match serde_json::to_vec(&overlay) {
                Ok(bytes) => (StatusCode::OK, [(CONTENT_TYPE, "application/json".to_string()), (ETAG, etag), (CACHE_CONTROL, "no-store".to_string())], bytes).into_response(),
                Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
            };
        }
        Found::Inkv(cached) => cached,
        Found::Encode(overlay, cell) => {
            let encode = move || cell.get_or_init(|| ink_viewport::overlay::encode_inkv(&overlay).map(Bytes::from)).clone();
            tokio::task::spawn_blocking(encode).await.unwrap_or_else(|e| Err(format!("{e}")))
        }
    };
    match encoded {
        Ok(bytes) => (StatusCode::OK, [(CONTENT_TYPE, "application/octet-stream".to_string()), (ETAG, etag), (CACHE_CONTROL, "no-store".to_string())], bytes).into_response(),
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
pub(crate) async fn handle_post_overlay(State(engine): State<Engine>, request: axum::extract::Request) -> Response {
    use axum::extract::FromRequest;
    // Binary overlays carry no scene guards. Pin the scene before reading even
    // the first chunk, and keep Axum's normal body limit and rejection response.
    let generation = {
        let g = engine.inner.lock().unwrap();
        if g.loading {
            return json_err(StatusCode::CONFLICT, "overlay does not match the current model");
        }
        g.load_gen
    };
    let body = match Bytes::from_request(request, &engine).await {
        Ok(bytes) => bytes,
        Err(err) => return err.into_response(),
    };
    let decoded = tokio::task::spawn_blocking(move || {
        if body.starts_with(&ink_viewport::overlay::INKV_MAGIC) {
            ink_viewport::overlay::decode_inkv(&body)
                .map(|overlay| (PostedOverlay { source_fingerprint: None, target: None, bundle_revision: None, instance_id: None, overlay }, Some(body)))
        } else {
            serde_json::from_slice::<PostedOverlay>(&body).map(|report| (report, None)).map_err(|e| format!("invalid overlay: {e}"))
        }
    })
    .await;
    let (report, pre_encoded) = match decoded {
        Ok(Ok(ok)) => ok,
        Ok(Err(e)) => return json_err(StatusCode::BAD_REQUEST, e),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    };
    // External tools (like `ink-verify`) read directly from disk; check watched files off the
    // engine mutex before rejecting/committing guarded reports.
    let watched_check = if report.source_fingerprint.is_some() {
        let watched = engine.inner.lock().unwrap().watched.clone();
        let w = watched.clone();
        let unchanged = tokio::task::spawn_blocking(move || all_unchanged(&w)).await.unwrap_or(false);
        Some((watched, unchanged))
    } else {
        None
    };
    let summary = report.overlay.summary();
    {
        let mut g = engine.inner.lock().unwrap();
        // A source fingerprint covers files, not which target was built, so a fingerprint-only
        // guard cannot safely authorize an overlay unless paired with `target` or `bundleRevision`.
        let partial_fingerprint_guard = report.source_fingerprint.is_some() && report.target.is_none() && report.bundle_revision.is_none();
        let disk_changed = watched_check.is_some_and(|(watched, unchanged)| !unchanged || !Arc::ptr_eq(&watched, &g.watched));
        let guarded = report.source_fingerprint.is_some();
        if g.load_gen != generation
            || g.loading
            || partial_fingerprint_guard
            || disk_changed
            || report.source_fingerprint.is_some_and(|s| Some(s) != g.source_fingerprint())
            || report.target.is_some_and(|t| Some(t) != g.resolved_target())
            || report.bundle_revision.is_some_and(|r| r != g.bundle_revision || g.current_sources().is_none())
            || report.instance_id.is_some_and(|id| id != g.instance_id)
        {
            return json_err(StatusCode::CONFLICT, "overlay does not match the current model");
        }
        // A guarded report checked the file's own values: it says nothing of a preview of others.
        if guarded && !g.evidence_eligible() {
            return json_err(StatusCode::CONFLICT, PREVIEWING);
        }
        g.upsert_overlay(report.overlay, pre_encoded);
        engine.broadcast_locked(&mut g);
    }
    json_ok(&summary)
}

/// Remove a single overlay by ID.
pub(crate) async fn handle_delete_overlay(State(engine): State<Engine>, Path(id): Path<String>) -> Response {
    if !engine.remove_overlay(&id) {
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
    if req.study.is_some() && req.flow.is_some() {
        return json_err(StatusCode::BAD_REQUEST, "choose either a study or a flow");
    }
    let target = req.study.or(req.flow);
    if target.as_ref().is_some_and(|name| name.trim().is_empty()) {
        return json_err(StatusCode::BAD_REQUEST, "the study or flow name cannot be blank");
    }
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
        // A study solves the file's own values, so its field would lie on a preview of others.
        if !g.evidence_eligible() {
            return Err((StatusCode::CONFLICT, PREVIEWING));
        }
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
            if !all_unchanged(&watched) {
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
            if flag.load(Ordering::Relaxed) || !g.evidence_eligible() || g.assembly.file != file || g.assembly.what != target || g.current_sources() != Some(sources) {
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
                g.upsert_overlay(ov, None);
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
