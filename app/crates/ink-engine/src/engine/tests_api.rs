//! Unit tests for the HTTP API, overlays, solve jobs, snapshots, project scoping, and diagnostics.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use base64::Engine as _;
use ink_viewport::ink_open::BodyCache;
use ink_viewport::{FocusTarget, SimOverlay, WitnessGeometry, WitnessOverlay, WitnessSeverity};
use serde_json::json;

use crate::dto::{EngineEvent, EvidenceState};
use crate::engine::Engine;
use crate::viewer_mcp::{BuildStatus, CameraRequest, SnapshotRequest, ViewerBuildingError, ViewerController};

fn witness_overlay() -> SimOverlay {
    SimOverlay {
        id: "verify:clashes".into(),
        title: "Clearance".into(),
        visible: true,
        scalar: None,
        vectors: Vec::new(),
        polylines: Vec::new(),
        witnesses: vec![WitnessOverlay {
            id: "clash-0".into(),
            label: "a ↔ b (−0.500 mm)".into(),
            detail: "Interference".into(),
            severity: WitnessSeverity::Error,
            geometry: WitnessGeometry::Segment { a_mm: [1.0, 2.0, 3.0], b_mm: [2.0, 2.0, 3.0] },
            radius_mm: 2.0,
            parts: vec!["a".into(), "b".into()],
            camera_focus: Some(FocusTarget { target_mm: [1.5, 2.0, 3.0], radius_mm: 4.0, direction: None }),
        }],
    }
}

async fn command_reply(engine: &Engine, event: &serde_json::Value, mut result: serde_json::Value) -> axum::http::StatusCode {
    result["request_id"] = event["request_id"].clone();
    result["bundle_revision"] = event["bundle_revision"].clone();
    crate::http::handle_command_reply(State(engine.clone()), result.to_string().into()).await.status()
}

async fn tab(engine: &Engine) -> axum::body::BodyDataStream {
    use axum::response::IntoResponse;
    let mut stream = crate::http::handle_events(State(engine.clone())).await.into_response().into_body().into_data_stream();
    assert_eq!(next_event(&mut stream).await["type"], "state");
    stream
}

async fn next_event(stream: &mut axum::body::BodyDataStream) -> serde_json::Value {
    use futures::StreamExt;
    let bytes = tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().unwrap().unwrap();
    let data = std::str::from_utf8(&bytes).unwrap().lines().find_map(|line| line.strip_prefix("data:")).unwrap();
    serde_json::from_str(data).unwrap()
}

#[tokio::test]
async fn viewer_commands_fail_fast_only_when_no_tab_can_display_the_thread() {
    use crate::viewer_mcp::PlaybackAction::Play;
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let camera = || engine.camera(CameraRequest { focus: Some("slider/carriage".into()), origin: Some("worker".into()), ..Default::default() });
    let play = || engine.playback(Play, Some("worker".into()));
    let limit = Duration::from_secs(1);
    let message = "No open browser viewer tab is displaying this thread";
    assert!(tokio::time::timeout(limit, camera()).await.unwrap().unwrap_err().to_string().contains(message));
    assert!(tokio::time::timeout(limit, play()).await.unwrap().unwrap_err().to_string().contains(message));

    let mut a = tab(&engine).await;
    let mut b = tab(&engine).await;
    let declined = json!({"kind":"declined"});
    tokio::time::timeout(limit, async {
        let mut call = camera();
        assert!(futures::poll!(&mut call).is_pending());
        let first = next_event(&mut a).await;
        let second = next_event(&mut b).await;
        assert_eq!(first["origin"], "worker");
        assert_ne!(first["request_id"], second["request_id"]);
        assert!(command_reply(&engine, &first, declined.clone()).await.is_success());
        assert!(futures::poll!(&mut call).is_pending());
        assert!(command_reply(&engine, &second, declined.clone()).await.is_success());
        assert!(call.await.unwrap_err().to_string().contains(message));
    })
    .await
    .unwrap();

    // A hidden tab declines, retries and reconnects while the visible tab is still drawing.
    let mut call = play();
    assert!(futures::poll!(&mut call).is_pending());
    let hidden = next_event(&mut a).await;
    assert!(command_reply(&engine, &hidden, declined.clone()).await.is_success());
    drop(a);
    let mut reconnected = tab(&engine).await;
    assert_eq!(command_reply(&engine, &hidden, declined.clone()).await, axum::http::StatusCode::CONFLICT);
    let visible = next_event(&mut b).await;
    let mut stale = visible.clone();
    stale["bundle_revision"] = json!(visible["bundle_revision"].as_u64().unwrap() + 1);
    assert_eq!(command_reply(&engine, &stale, declined.clone()).await, axum::http::StatusCode::CONFLICT);
    assert!(futures::poll!(&mut call).is_pending());
    assert!(command_reply(&engine, &visible, json!({"kind":"playback","playing":true,"t":0.5})).await.is_success());
    assert_eq!(call.await.unwrap(), Some(0.5));

    let mut old = camera();
    assert!(futures::poll!(&mut old).is_pending());
    let superseded = next_event(&mut reconnected).await;
    let mut replacement = engine.camera(CameraRequest { focus: Some("slider".into()), origin: Some("worker".into()), ..Default::default() });
    assert!(futures::poll!(&mut replacement).is_pending());
    assert!(old.await.unwrap_err().to_string().contains("superseded"));
    assert_eq!(command_reply(&engine, &superseded, declined.clone()).await, axum::http::StatusCode::CONFLICT);
    let current = next_event(&mut reconnected).await;
    let delayed = next_event(&mut b).await;
    assert_eq!(delayed["focus"], "slider", "the superseded move must never reach a slow tab");
    assert!(command_reply(&engine, &delayed, declined).await.is_success());
    assert!(futures::poll!(&mut replacement).is_pending());
    let pose = json!({"eye":[0,-50,0],"target":[0,0,0]});
    assert!(command_reply(&engine, &current, json!({"kind":"camera","camera":pose})).await.is_success());
    assert_eq!(replacement.await.unwrap().unwrap().eye, [0.0, -50.0, 0.0]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn viewer_declines_use_the_original_audience_and_keep_the_playhead_fallback() {
    use crate::viewer_mcp::PlaybackAction::Play;
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let pick = json!({"part":"slider/carriage", "point":[-32,0,4], "normal":[0,0,1]});
    assert!(crate::http::handle_select(State(engine.clone()), pick.to_string().into()).await.status().is_success());
    let offline = engine.live_state(None).await.unwrap();
    assert!(offline.selection.as_ref().unwrap().point.is_some());
    let mut a = tab(&engine).await;
    let mut b = tab(&engine).await;
    let mut call = engine.playback(Play, Some("worker".into()));
    assert!(futures::poll!(&mut call).is_pending());
    let first = next_event(&mut a).await;
    let second = next_event(&mut b).await;
    drop(b);
    let declined = json!({"kind":"declined"});
    assert!(command_reply(&engine, &first, declined.clone()).await.is_success());
    assert!(futures::poll!(&mut call).is_pending(), "disconnect is not a decline");
    let new_tab = tab(&engine).await;
    let another_tab = tab(&engine).await;
    assert!(command_reply(&engine, &second, declined.clone()).await.is_success());
    assert!(call.await.unwrap_err().to_string().contains("No open browser viewer tab"));
    drop((new_tab, another_tab));
    let mut read = engine.live_state(Some("worker".into()));
    assert!(futures::poll!(&mut read).is_pending());
    let request = next_event(&mut a).await;
    assert_eq!(request["type"], "playhead_request");
    assert!(command_reply(&engine, &request, declined).await.is_success());
    assert_eq!(futures::poll!(&mut read).map(|result| result.unwrap()), std::task::Poll::Ready(offline));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn viewer_unsupported_options_fail_before_changing_the_view() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let before = state_json(&engine).await;
    let mut events = engine.events.subscribe();
    for (key, value) in [("forces", json!(true)), ("forces", json!(false)), ("force_study", json!("loads"))] {
        let args = json!({(key): value, "ghost":true, "t":0.75, "overlay_path":"missing.inkv"});
        let error = engine.inspect(serde_json::from_value(args).unwrap()).await.unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
    let req = SnapshotRequest { markup_id: Some(0), target: Some("missing".into()), ..Default::default() };
    assert!(engine.snapshot(req).await.unwrap_err().to_string().contains("markup_id"));
    assert_eq!(before, state_json(&engine).await);
    assert!(events.try_recv().is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn camera_reply_never_substitutes_a_previous_pose() {
    let (engine, dir, file) = moving_slider();
    let focus = CameraRequest { focus: Some("slider/carriage".into()), ..Default::default() };
    assert!(engine.camera(focus.clone()).await.unwrap_err().to_string().contains("no model"));
    engine.open_sync(file, None);
    assert!(engine.camera(focus.clone()).await.unwrap_err().to_string().contains("connected"));
    let mut events = engine.events.subscribe();
    let requested = crate::viewer_mcp::CameraPose { eye: [0.0, -50.0, 0.0], target: [0.0; 3], up: [0.0, 0.0, 1.0], projection: Default::default(), fov_deg: None };
    let mut observed = requested.clone();
    observed.eye[1] = -51.0;
    let view = CameraRequest { view: Some(crate::viewer_mcp::ViewPreset::Top), ..Default::default() };
    let exact = CameraRequest { pose: Some(requested), ..Default::default() };
    for (req, origin) in [(exact, Some("first")), (focus.clone(), Some("second")), (view, None)] {
        let mut call = engine.camera(CameraRequest { origin: origin.map(String::from), ..req.clone() });
        assert!(futures::poll!(&mut call).is_pending());
        let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
        assert_eq!(event["type"], "camera_command");
        assert_eq!(event["focus"], json!(req.focus));
        assert_eq!(event.get("origin"), origin.map(|s| json!(s)).as_ref());
        assert!(event["request_id"].is_string());
        let answer = json!({"kind":"camera", "camera":observed, "focus":req.focus, "view":req.view});
        assert!(command_reply(&engine, &event, answer.clone()).await.is_success());
        assert_eq!(call.await.unwrap(), Some(observed.clone()));
        assert_eq!(engine.state().await.unwrap().camera.as_ref(), Some(&observed));
        assert_eq!(command_reply(&engine, &event, answer).await, axum::http::StatusCode::CONFLICT);
        assert!(matches!(events.try_recv(), Ok(EngineEvent::State { .. })));
    }
    let mut interrupted = engine.camera(focus.clone());
    assert!(futures::poll!(&mut interrupted).is_pending());
    let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert!(command_reply(&engine, &event, json!({"kind":"camera_interrupted"})).await.is_success());
    assert!(interrupted.await.unwrap_err().to_string().contains("interrupted"));
    let mut call = engine.camera(focus);
    assert!(futures::poll!(&mut call).is_pending());
    let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert!(command_reply(&engine, &event, json!({"kind":"missing_focus"})).await.is_success());
    assert!(call.await.unwrap_err().to_string().contains("no visible part"));
    assert_eq!(engine.state().await.unwrap().camera.as_ref(), Some(&observed));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn live_playhead_reads_are_scoped_and_never_commit_a_seek_or_replace_a_command() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file.clone(), None);
    let offline = engine.live_state(None).await.unwrap();
    assert_eq!(offline.playing, None);
    assert!(offline.notes.iter().any(|note| note.contains("last committed")));
    let mut events = engine.events.subscribe();
    let mut play = engine.playback(crate::viewer_mcp::PlaybackAction::Play, None);
    assert!(futures::poll!(&mut play).is_pending());
    let command = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    let mut read = engine.live_state(Some("thread-b".into()));
    assert!(futures::poll!(&mut read).is_pending());
    let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert_eq!(event["type"], "playhead_request");
    assert_eq!(event["origin"], "thread-b");
    let sample = json!({"kind":"playback","playing":true,"t":0.75});
    assert!(command_reply(&engine, &event, sample.clone()).await.is_success());
    let state = read.await.unwrap();
    assert_eq!((state.playing, state.t), (Some(true), 0.75));
    assert_eq!(engine.state().await.unwrap().t, offline.t);
    assert!(futures::poll!(&mut play).is_pending());
    assert!(command_reply(&engine, &command, sample.clone()).await.is_success());
    assert_eq!(play.await.unwrap(), Some(0.75));

    let mut read = engine.live_state(None);
    assert!(futures::poll!(&mut read).is_pending());
    let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    engine.open_sync(file, None);
    assert_eq!(command_reply(&engine, &event, sample).await, axum::http::StatusCode::CONFLICT);
    assert_eq!(read.await.unwrap().playing, None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn late_commands_cannot_confirm_a_replacement_or_a_new_scene() {
    use crate::viewer_mcp::PlaybackAction::{Pause, Play};
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file.clone(), None);
    let mut events = engine.events.subscribe();
    let mut first = engine.playback(Play, None);
    assert!(futures::poll!(&mut first).is_pending());
    let old = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    let mut second = engine.playback(Pause, None);
    assert!(futures::poll!(&mut second).is_pending());
    let latest = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert!(first.await.unwrap_err().to_string().contains("superseded"));
    let reply = json!({"kind":"playback","playing":true,"t":0.5});
    assert_eq!(command_reply(&engine, &old, reply.clone()).await, axum::http::StatusCode::CONFLICT);
    assert!(futures::poll!(&mut second).is_pending());
    engine.open_sync(file, None);
    assert_eq!(command_reply(&engine, &latest, reply).await, axum::http::StatusCode::CONFLICT);
    assert!(second.await.unwrap_err().to_string().contains("superseded"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn overlay_http_roundtrip_serves_inkv_and_focuses_witness() {
    let dir = std::env::temp_dir().join(format!("ink-engine-overlay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();

    let ov = witness_overlay();
    let bytes = ink_viewport::overlay::encode_inkv(&ov).unwrap();
    let post_res = super::post_overlay(&engine, axum::body::Bytes::from(bytes)).await;
    assert_eq!(post_res.status(), axum::http::StatusCode::OK);
    assert_eq!(engine.inner.lock().unwrap().snapshot_dto().overlays.len(), 1);

    let get_res = crate::http::handle_get_overlay(State(engine.clone()), Path("verify:clashes".into()), axum::http::HeaderMap::new()).await;
    assert_eq!(get_res.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(get_res.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&body[..4], &ink_viewport::overlay::INKV_MAGIC);
    let decoded = ink_viewport::overlay::decode_overlay(&body).unwrap();
    assert_eq!(decoded, ov);

    let focus_res = crate::http::handle_focus_witness(State(engine.clone()), Path(("verify:clashes".into(), "clash-0".into()))).await;
    assert_eq!(focus_res.status(), axum::http::StatusCode::OK);
    let mut saw_cam = false;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::CameraCommand { pose: Some(p), .. } = ev {
            assert_eq!(p.target, [1.5, 2.0, 3.0]);
            saw_cam = true;
        }
    }
    assert!(saw_cam, "focusing a witness must broadcast a CameraCommand");

    let del_res = crate::http::handle_delete_overlay(State(engine.clone()), Path("verify:clashes".into())).await;
    assert_eq!(del_res.status(), axum::http::StatusCode::OK);
    assert!(engine.inner.lock().unwrap().snapshot_dto().overlays.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn invalid_solve_targets_are_rejected_before_starting_work() {
    let (engine, dir, _) = moving_slider();
    for body in [json!({"study":"press","flow":"feed"}), json!({"study":""}), json!({"flow":"  "})] {
        let response = crate::http::handle_solve_overlay(State(engine.clone()), body.to_string().into()).await;
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST, "{body}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn solve_overlay_validates_flow_field_and_colormap_options() {
    let dir = std::env::temp_dir().join(format!("ink-engine-solve-opts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));

    let bad_field = crate::http::handle_solve_overlay(State(engine.clone()), axum::body::Bytes::from_static(br#"{"field":"vorticity"}"#)).await;
    assert_eq!(bad_field.status(), axum::http::StatusCode::BAD_REQUEST);

    let bad_cmap = crate::http::handle_solve_overlay(State(engine.clone()), axum::body::Bytes::from_static(br#"{"field":"velocity","colormap":"rainbow"}"#)).await;
    assert_eq!(bad_cmap.status(), axum::http::StatusCode::BAD_REQUEST);

    let no_file = crate::http::handle_solve_overlay(State(engine.clone()), axum::body::Bytes::from_static(br#"{"field":"pressure","colormap":"coolwarm"}"#)).await;
    assert_eq!(no_file.status(), axum::http::StatusCode::NOT_FOUND);

    let file = dir.join("empty.ink");
    std::fs::write(&file, "(import \"std\")\n(body b (shape (box 10 10 10)))\n").unwrap();
    engine.open_sync(file, None);
    let mut rx = engine.events.subscribe();
    let accepted = crate::http::handle_solve_overlay(State(engine.clone()), axum::body::Bytes::from_static(br#"{"field":"velocity"}"#)).await;
    assert_eq!(accepted.status(), axum::http::StatusCode::ACCEPTED);
    let body = axum::body::to_bytes(accepted.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let job_id = json["jobId"].as_str().expect("jobId in 202 response").to_string();
    assert_eq!(json["status"], "accepted");

    let mut saw_progress = false;
    let mut saw_failed = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !saw_failed {
            match rx.recv().await.unwrap() {
                EngineEvent::OverlayProgress { job_id: ref id, stage, .. } if id == &job_id => {
                    assert_eq!(stage, "solving");
                    saw_progress = true;
                }
                EngineEvent::OverlayFailed { job_id: ref id, cancelled, error } if id == &job_id => {
                    assert!(!cancelled);
                    assert!(!error.is_empty());
                    saw_failed = true;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("expected overlay_progress and overlay_failed SSE events");
    assert!(saw_progress, "expected overlay_progress event before failure");

    // Cancelling a job that is registered emits overlay_failed with cancelled=true; cancelling an unknown job returns 404.
    let fake_id = "cancel-test-job".to_string();
    let flag = Arc::new(AtomicBool::new(false));
    engine.inner.lock().unwrap().solve_jobs.insert(fake_id.clone(), flag.clone());
    let cancel_ok = crate::http::handle_cancel_solve(State(engine.clone()), Path(fake_id.clone())).await;
    assert_eq!(cancel_ok.status(), axum::http::StatusCode::OK);
    assert!(flag.load(Ordering::Relaxed), "cancel must set the job's AtomicBool flag");
    let cancel_ev = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let EngineEvent::OverlayFailed { job_id, cancelled, .. } = rx.recv().await.unwrap()
                && job_id == fake_id
            {
                break cancelled;
            }
        }
    })
    .await
    .expect("expected overlay_failed cancel event");
    assert!(cancel_ev, "cancel event must set cancelled=true");
    let cancel_missing = crate::http::handle_cancel_solve(State(engine.clone()), Path("no-such-job".into())).await;
    assert_eq!(cancel_missing.status(), axum::http::StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn snapshot_fails_fast_with_zero_viewers_and_health_reports_unique_instance_id() {
    let dir = std::env::temp_dir().join(format!("ink-engine-zero-viewers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cube.ink");
    std::fs::write(&file, "(import \"std\")\n(body cube (shape (box 10 10 10)))\n(assembly root (instance cube cube))\n").unwrap();

    let engine_a = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let engine_b = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    assert_ne!(engine_a.inner.lock().unwrap().instance_id, engine_b.inner.lock().unwrap().instance_id, "every engine instance must have a unique instance_id");

    let health_res = crate::http::handle_health(State(engine_a.clone())).await;
    assert_eq!(health_res.status(), axum::http::StatusCode::OK);
    let health_body = axum::body::to_bytes(health_res.into_body(), usize::MAX).await.unwrap();
    let health_json: serde_json::Value = serde_json::from_slice(&health_body).unwrap();
    assert_eq!(health_json["ok"], true);
    assert_eq!(health_json["instanceId"], engine_a.inner.lock().unwrap().instance_id);

    engine_a.open_sync(file, None);
    // Verify /bundle exposes x-ink-bundle-revision for cross-origin readers.
    let bundle_res = crate::http::handle_bundle(State(engine_a.clone()), "/bundle".parse().unwrap()).await;
    assert_eq!(bundle_res.status(), axum::http::StatusCode::OK);
    assert_eq!(bundle_res.headers().get("access-control-expose-headers").and_then(|v| v.to_str().ok()), Some("x-ink-bundle-revision"));

    // With 0 SSE viewers attached, snapshot must fail immediately rather than waiting 30s.
    let started = Instant::now();
    let err = engine_a.snapshot(SnapshotRequest::default()).await.expect_err("snapshot with 0 viewers must fail");
    assert!(started.elapsed() < Duration::from_secs(2), "zero-viewer snapshot must fail fast, took {:?}", started.elapsed());
    assert!(err.to_string().contains("no browser viewer client"), "unexpected error: {err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn project_scan_reports_invalid_paths_without_switching_or_opening_a_fallback() {
    let root = std::env::temp_dir().join(format!("ink-engine-project-errors-{}", uuid::Uuid::new_v4()));
    let project = root.join("bot");
    std::fs::create_dir_all(&project).unwrap();
    let file = project.join("main.ink");
    std::fs::write(&file, "").unwrap();
    let engine = Engine::with_cache(root.clone(), None, Arc::new(BodyCache::new()));
    for (body, path, reason) in [(json!({"project": file}), "main.ink", "not a directory"), (json!({"project": project, "model": "absent.ink"}), "absent.ink", "not found")] {
        let response = crate::http::handle_project(State(engine.clone()), body.to_string().into()).await;
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let error = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
        assert!(error["error"].as_str().is_some_and(|e| e.contains(path) && e.contains(reason)), "{error}");
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.project, root);
        assert!(g.file.is_none());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
#[cfg(unix)]
async fn project_switch_rejects_an_explicit_model_link_outside_the_project() {
    let root = std::env::temp_dir().join(format!("ink-engine-project-links-{}", uuid::Uuid::new_v4()));
    let project = root.join("bot");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(root.join("other.ink"), "").unwrap();
    std::os::unix::fs::symlink("../other.ink", project.join("model.ink")).unwrap();
    let engine = Engine::with_cache(root.clone(), None, Arc::new(BodyCache::new()));
    let body = json!({"project": project, "model": "model.ink"});
    let response = crate::http::handle_project(State(engine.clone()), body.to_string().into()).await;
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let error = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
    assert!(error["error"].as_str().is_some_and(|e| e.contains("outside") && e.contains("model.ink")), "{error}");
    assert_eq!(engine.inner.lock().unwrap().project, root);

    let response = crate::http::handle_project(State(engine.clone()), json!({"project": project}).to_string().into()).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let state = engine.inner.lock().unwrap().snapshot_dto();
    assert!(state.catalog.is_empty() && state.file.is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn project_models_are_scoped_to_project_and_examples_stay_separate() {
    let root = std::env::temp_dir().join(format!("ink-engine-project-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let empty_dir = root.join("empty-project");
    let bot_dir = root.join("frc-robot");
    std::fs::create_dir_all(&empty_dir).unwrap();
    std::fs::create_dir_all(&bot_dir).unwrap();
    let robot_file = bot_dir.join("robot.ink");
    std::fs::write(&robot_file, "(import \"std\")\n(body chassis (shape (box 20 20 5)))\n(assembly root (instance chassis chassis))\n").unwrap();

    let engine = Engine::with_cache(empty_dir.clone(), None, Arc::new(BodyCache::new()));
    let empty_dto = engine.inner.lock().unwrap().snapshot_dto();
    assert!(empty_dto.catalog.is_empty(), "empty project must have an empty model catalog");

    let ex_res = crate::http::handle_examples(State(engine.clone())).await;
    assert_eq!(ex_res.status(), axum::http::StatusCode::OK);
    let ex_bytes = axum::body::to_bytes(ex_res.into_body(), usize::MAX).await.unwrap();
    let ex_json: serde_json::Value = serde_json::from_slice(&ex_bytes).unwrap();
    assert!(ex_json["examples"].is_array(), "GET /examples must return an examples array");
    assert!(engine.inner.lock().unwrap().snapshot_dto().catalog.is_empty(), "querying examples must never pollute project catalog");

    // Switch to a project with its own .ink file (autoOpen=false so test stays synchronous & deterministic).
    let body = serde_json::json!({ "project": bot_dir.to_string_lossy(), "autoOpen": false }).to_string();
    let switch_res = crate::http::handle_project(State(engine.clone()), axum::body::Bytes::from(body)).await;
    assert_eq!(switch_res.status(), axum::http::StatusCode::OK);
    let switched_dto = engine.inner.lock().unwrap().snapshot_dto();
    assert_eq!(switched_dto.catalog.len(), 1);
    assert_eq!(switched_dto.catalog[0].name, "robot");
    assert_eq!(PathBuf::from(&switched_dto.catalog[0].path), robot_file);

    // Open robot.ink, register a pending snapshot + solve job, then switch back to empty_dir ->
    // stale model, cache, pending snapshots, and solve jobs must all clear cleanly.
    engine.open_sync(robot_file.clone(), None);
    assert!(engine.inner.lock().unwrap().file.is_some());
    let (snap_tx, snap_rx) = tokio::sync::oneshot::channel();
    let solve_flag = Arc::new(AtomicBool::new(false));
    {
        let mut g = engine.inner.lock().unwrap();
        g.pending_snapshots.insert("pending-1".into(), snap_tx);
        g.solve_jobs.insert("solve-1".into(), solve_flag.clone());
        assert_eq!(g.recent.len(), 1);
    }

    let back_body = serde_json::json!({ "project": empty_dir.to_string_lossy() }).to_string();
    let back_res = crate::http::handle_project(State(engine.clone()), axum::body::Bytes::from(back_body)).await;
    assert_eq!(back_res.status(), axum::http::StatusCode::OK);
    assert!(snap_rx.await.is_err(), "switching project must cancel pending snapshots immediately");
    assert!(solve_flag.load(Ordering::Relaxed), "switching project must cancel active solve jobs");
    {
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.recent.len(), 0, "switching project must release cached recent scenes");
        assert!(g.shown.is_none());
    }
    let back_dto = engine.inner.lock().unwrap().snapshot_dto();
    assert!(back_dto.catalog.is_empty());
    assert!(back_dto.file.is_none(), "switching to an empty project must clear the previous project's open model");
    assert!(matches!(back_dto.build, BuildStatus::Empty));

    // Invalid JSON and missing project directory return specific diagnostic error messages.
    let bad_json = crate::http::handle_open(State(engine.clone()), axum::body::Bytes::from_static(b"{}")).await;
    assert_eq!(bad_json.status(), axum::http::StatusCode::BAD_REQUEST);
    let bad_json_body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(bad_json.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(bad_json_body["error"].as_str().is_some_and(|e| e.starts_with("invalid JSON:") && e.contains("file")), "{bad_json_body}");

    let missing_dir = root.join("does-not-exist");
    let bad_proj = crate::http::handle_project(State(engine.clone()), axum::body::Bytes::from(serde_json::json!({ "project": missing_dir.to_string_lossy() }).to_string())).await;
    assert_eq!(bad_proj.status(), axum::http::StatusCode::BAD_REQUEST);
    let bad_proj_body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(bad_proj.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(bad_proj_body["error"].as_str().is_some_and(|e| e.contains("does-not-exist")), "{bad_proj_body}");

    let _ = std::fs::remove_dir_all(&root);
}

pub(super) async fn state_json(engine: &Engine) -> serde_json::Value {
    let res = crate::http::handle_state(State(engine.clone())).await;
    serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}

#[tokio::test]
async fn a_picked_part_follows_live_edits_but_its_old_surface_hit_does_not() {
    let dir = std::env::temp_dir().join(format!("ink-engine-pick-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("slider.ink");
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let edit = |x: i32, material: &str, name: &str| {
        let model = format!(r#"(import "std") (body knob (shape (box 8 8 8)) (attr material "{material}")) (assembly slider (instance {name} knob (at (move {x} 0 0))))"#);
        std::fs::write(&file, model).unwrap();
        engine.open_sync(file.clone(), None);
    };
    edit(-32, "pla", "marker");
    let before = state_json(&engine).await;
    let pick = json!({"part":"slider/marker", "point":[-32, 0, 4], "normal":[0, 0, 1]});
    assert!(crate::http::handle_select(State(engine.clone()), pick.to_string().into()).await.status().is_success());
    engine.open_sync(file.clone(), None);
    let initial = engine.inner.lock().unwrap().viewer_state().selection.unwrap();
    assert_eq!(initial.point, Some([-32.0, 0.0, 4.0]));
    assert_eq!(initial.normal, Some([0.0, 0.0, 1.0]));
    assert_eq!(initial.material.as_deref(), Some("pla"));

    edit(32, "brass", "marker");
    // A delayed click is about the picture that was still on screen, even if
    // the engine has since published another one with the same part path.
    let select = async |body: serde_json::Value| crate::http::handle_select(State(engine.clone()), body.to_string().into()).await.status();
    let mut delayed = pick.clone();
    delayed["instanceId"] = before["instanceId"].clone();
    delayed["bundleRevision"] = before["bundleRevision"].clone();
    assert!(select(json!({"part":null})).await.is_success());
    assert!(select(delayed.clone()).await.is_success());
    let mut restarted = delayed.clone();
    restarted["instanceId"] = json!("previous-engine");
    restarted["bundleRevision"] = state_json(&engine).await["bundleRevision"].clone();
    assert_eq!(select(restarted).await, axum::http::StatusCode::CONFLICT);
    let selected = engine.inner.lock().unwrap().viewer_state().selection.unwrap();
    assert_eq!(selected.part, "slider/marker");
    assert_eq!((selected.point, selected.normal), (None, None));
    assert_eq!(selected.material.as_deref(), Some("brass"));
    assert_eq!(selected.density_kg_m3, Some(8530.0));
    assert_eq!(state_json(&engine).await["selection"], json!(selected));
    let mass = crate::model_mass::PartMass { mass_g: 4.4, center_mm: None, rough: false };
    engine.inner.lock().unwrap().part_masses.insert(selected.part, mass);
    assert_eq!(state_json(&engine).await["selection"]["mass_g"], 4.4);

    edit(32, "brass", "replacement");
    assert!(engine.inner.lock().unwrap().viewer_state().selection.is_none());
    assert!(state_json(&engine).await["selection"].is_null());
    assert!(select(delayed.clone()).await.is_success());
    assert!(state_json(&engine).await["selection"].is_null());

    // After a click on the new picture, neither an older pick nor an older clear wins.
    let revision = state_json(&engine).await["bundleRevision"].clone();
    let current = json!({"part":"slider/replacement", "point":[32,0,4], "bundleRevision":revision});
    assert!(select(current).await.is_success());
    let clear = json!({"part":null, "bundleRevision":before["bundleRevision"]});
    assert_eq!(select(clear).await, axum::http::StatusCode::CONFLICT);
    assert_eq!(select(delayed.clone()).await, axum::http::StatusCode::CONFLICT);
    assert_eq!(state_json(&engine).await["selection"]["point"], json!([32.0, 0.0, 4.0]));
    assert!(select(json!({"part":null,"bundleRevision":revision})).await.is_success());
    assert!(state_json(&engine).await["selection"].is_null());

    // A different file can reuse the same path. A late click cannot select it.
    let other = dir.join("other.ink");
    std::fs::write(&other, std::fs::read_to_string(&file).unwrap().replace("replacement", "marker")).unwrap();
    engine.open_sync(other, None);
    assert_eq!(select(delayed.clone()).await, axum::http::StatusCode::CONFLICT);
    delayed["bundleRevision"] = revision;
    assert_eq!(select(delayed).await, axum::http::StatusCode::CONFLICT);
    assert!(state_json(&engine).await["selection"].is_null());
    let _ = std::fs::remove_dir_all(dir);
}

fn moving_slider() -> (Engine, PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("ink-engine-scrub-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("slide.ink");
    let model = r#"(import "std") (t-span 0 1s)
        (body knob (shape (box 8 8 8)) (attr material "brass"))
        (assembly slider (instance carriage knob (at (move (- (* 64 (/ t 1s)) 32) 0 0))))"#;
    std::fs::write(&file, model).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    (engine, dir, file)
}

#[tokio::test]
async fn background_jobs_retire_on_a_failed_edit_even_when_the_picture_stays() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file.clone(), None);
    let revision = engine.inner.lock().unwrap().bundle_revision;
    let wait = || crate::http::handle_bundle_retired(State(engine.clone()), Path(revision));
    let waiting = wait();
    tokio::pin!(waiting);
    assert!(futures::poll!(&mut waiting).is_pending());
    engine.build_notify.notify_waiters();
    assert!(futures::poll!(&mut waiting).is_pending());
    assert_eq!(engine.events.receiver_count(), 0);
    std::fs::write(&file, "(broken").unwrap();
    engine.open_sync(file, None);
    assert_eq!(state_json(&engine).await["bundleRevision"], revision);
    let retired = std::task::Poll::Ready(axum::http::StatusCode::NO_CONTENT);
    assert_eq!(futures::poll!(&mut waiting), retired);
    assert_eq!(futures::poll!(std::pin::pin!(wait())), retired);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn playback_dispatches_only_to_a_connected_motion_view_and_preserves_the_last_reported_time() {
    use crate::viewer_mcp::PlaybackAction::{Pause, Play, Restart};
    let (engine, dir, file) = moving_slider();
    assert!(engine.playback(Play, None).await.unwrap_err().to_string().contains("no model"));
    engine.open_sync(file, None);
    engine.inspect(serde_json::from_value(json!({"t":0.25})).unwrap()).await.unwrap();
    let before = state_json(&engine).await;
    let pick = json!({"part":"slider/carriage", "point":[-32,0,4], "normal":[0,0,1], "instanceId":before["instanceId"], "bundleRevision":before["bundleRevision"]});
    assert!(crate::http::handle_select(State(engine.clone()), pick.to_string().into()).await.status().is_success());
    assert!(engine.playback(Play, None).await.unwrap_err().to_string().contains("connected"));
    let mut events = engine.events.subscribe();
    let state = engine.state().await.unwrap();
    assert_eq!(state.time_span, Some([0.0, 1.0]));
    assert!(state.selection.unwrap().point.is_some());
    for (action, verb) in [(Pause, "pause"), (Play, "play"), (Restart, "restart")] {
        let origin = (action == Play).then(|| "thread-b".to_string());
        let mut call = engine.playback(action, origin);
        assert!(futures::poll!(&mut call).is_pending());
        let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
        assert!(event["request_id"].is_string());
        let mut expected = json!({"type":"playback_command", "action":verb, "bundle_revision":before["bundleRevision"]});
        if action == Play {
            expected["origin"] = json!("thread-b");
        }
        expected["request_id"] = event["request_id"].clone();
        assert_eq!(event, expected);
        let reply = json!({"kind":"playback", "playing":action != Pause, "t":0.5});
        assert!(command_reply(&engine, &event, reply).await.is_success());
        assert_eq!(call.await.unwrap(), Some(0.5));
        let state = engine.state().await.unwrap();
        assert_eq!(state.t, 0.25);
        let selected = state.selection.unwrap();
        assert_eq!(selected.part, "slider/carriage");
        assert_eq!(selected.point.is_some(), action == Pause);
        assert_eq!(selected.normal.is_some(), action == Pause);
        if action == Play {
            assert!(matches!(events.try_recv(), Ok(EngineEvent::State { .. })));
        }
    }
    let still = dir.join("still.ink");
    std::fs::write(&still, r#"(import "std") (body knob (shape (box 8 8 8)))"#).unwrap();
    engine.open_sync(still, None);
    assert_eq!(engine.state().await.unwrap().time_span, None);
    assert!(engine.playback(Play, None).await.unwrap_err().to_string().contains("no motion"));
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, EngineEvent::PlaybackCommand { .. }));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn pending_playback_cannot_be_redirected_to_another_motion_study() {
    use crate::viewer_mcp::PlaybackAction;
    let (engine, dir, file) = moving_slider();
    let other = dir.join("other.ink");
    std::fs::copy(&file, &other).unwrap();
    let mut events = engine.events.subscribe();
    let (release, wait) = std::sync::mpsc::channel();
    let loader = engine.start_open_with_hook(
        file,
        None,
        Some(Box::new(move || {
            let _ = wait.recv();
        })),
    );
    let mut pending = engine.playback(PlaybackAction::Play, None);
    assert!(futures::poll!(&mut pending).is_pending());
    engine.open_sync(other, None);
    release.send(()).unwrap();
    loader.join().unwrap();
    assert!(pending.await.unwrap_err().to_string().contains("model changed"));
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, EngineEvent::PlaybackCommand { .. }));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn motion_keeps_the_part_but_only_the_same_time_keeps_its_surface_hit() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let before = state_json(&engine).await;
    assert_eq!(before["timeSpan"], json!([0.0, 1.0]));
    let pick = json!({"part":"slider/carriage", "point":[-32,0,4], "normal":[0,0,1], "instanceId":before["instanceId"], "bundleRevision":before["bundleRevision"]});
    assert!(crate::http::handle_select(State(engine.clone()), pick.to_string().into()).await.status().is_success());
    let inspect = |args| engine.inspect(serde_json::from_value(args).unwrap());
    let mut events = engine.events.subscribe();
    let mut seek = crate::viewer_mcp::InspectRequest { t: Some(0.0), ..Default::default() };
    seek.origin = Some("thread-b".into());
    let same = engine.inspect(seek).await.unwrap().selection.unwrap();
    let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert_eq!(event, json!({"type":"playback_command","action":"seek","t":0.0,"bundle_revision":before["bundleRevision"],"origin":"thread-b"}));
    assert!(matches!(events.try_recv(), Ok(EngineEvent::State { .. })));
    let report = json!({"t":0,"origin":"thread-b"});
    assert!(crate::http::handle_inspect(State(engine.clone()), report.to_string().into()).await.status().is_success());
    assert!(matches!(events.try_recv(), Ok(EngineEvent::State { .. })));
    assert!(events.try_recv().is_err());
    assert_eq!((same.point, same.normal), (Some([-32.0, 0.0, 4.0]), Some([0.0, 0.0, 1.0])));
    assert_eq!(inspect(json!({"ghost":true})).await.unwrap().selection.as_ref(), Some(&same));
    assert!(inspect(json!({"t":1,"part_colors":{"slider/carriage":[2,0,0]}})).await.is_err());
    assert_eq!(engine.state().await.unwrap().selection.as_ref(), Some(&same));

    assert!(matches!(events.try_recv(), Ok(EngineEvent::State { .. }))); // ghost
    assert!(events.try_recv().is_err(), "a rejected inspection must not seek");
    let moved = inspect(json!({"t":1})).await.unwrap();
    let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert_eq!(event, json!({"type":"playback_command","action":"seek","t":1.0,"bundle_revision":before["bundleRevision"]}));
    assert_eq!(moved.t, 1.0);
    let selected = moved.selection.unwrap();
    assert_eq!(selected.part, "slider/carriage");
    assert_eq!(selected.material.as_deref(), Some("brass"));
    assert_eq!((selected.point, selected.normal), (None, None));
    let EngineEvent::State { state } = events.try_recv().unwrap() else { panic!("missing state") };
    assert_eq!(state.t, 1.0);
    assert_eq!(state.selection.as_ref(), Some(&selected));
    assert_eq!(state_json(&engine).await["selection"], json!(selected));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn mixed_inspect_commits_only_after_the_overlay_and_colors_are_valid() {
    let dir = std::env::temp_dir().join(format!("ink-engine-inspect-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("part.ink");
    std::fs::write(&file, r#"(import "std") (body bar (shape (box 4 4 10))) (assembly root (instance bar bar))"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file, None);
    let inspect = |req: serde_json::Value| crate::http::handle_inspect(State(engine.clone()), req.to_string().into());
    let mut overlay = witness_overlay();
    std::fs::write(dir.join("good.inkv"), ink_viewport::overlay::encode_inkv(&overlay).unwrap()).unwrap();
    std::fs::write(dir.join("bad.inkv"), b"INKV").unwrap();
    let initial = json!({
        "overlay_path": "good.inkv", "focus_witness": "verify:clashes/clash-0", "part_colors": {"root/bar":[1,0,0]},
        "ghost": true, "keep": ["root/bar"], "slice": {"origin":[0,0,0], "normal":[0,0,1]}
    });
    assert!(inspect(initial).await.status().is_success());
    let before = state_json(&engine).await;
    let mut events = engine.events.subscribe();
    let mut mixed = json!({"t": 2.0, "clear_slice": true, "ghost": false, "keep": [], "clear_overlays": true});
    for (path, clear) in [("missing.inkv", true), ("bad.inkv", false)] {
        mixed["overlay_path"] = json!(path);
        mixed["clear_colors"] = json!(clear);
        mixed["part_colors"] = if clear { json!(null) } else { json!({"root/bar":[0,0,1]}) };
        assert!(!inspect(mixed.clone()).await.status().is_success());
        assert_eq!(state_json(&engine).await, before);
        assert!(engine.inner.lock().unwrap().focused_witness.is_some());
    }
    overlay.id = "new".into();
    std::fs::write(dir.join("good.inkv"), serde_json::to_vec(&overlay).unwrap()).unwrap();
    mixed["overlay_path"] = json!("good.inkv");
    mixed["part_colors"] = json!({"root/bar":[0,0,2]});
    assert!(!inspect(mixed.clone()).await.status().is_success());
    assert_eq!(state_json(&engine).await, before);
    assert!(events.try_recv().is_err());

    mixed["part_colors"] = json!({"root/bar":[0,0,1]});
    mixed["focus_witness"] = json!("new/clash-0");
    assert!(inspect(mixed).await.status().is_success());
    let after = state_json(&engine).await;
    assert_eq!(after["revision"], before["revision"].as_u64().unwrap() + 1);
    assert_eq!(after["partColors"], json!({"root/bar":[0.0,0.0,1.0]}));
    assert_eq!(after["keepParts"], json!([]));
    assert_eq!(after["ghosting"], false);
    assert_eq!(after["t"], 2.0);
    assert!(after["slice"].is_null());
    assert_eq!(after["overlays"].as_array().unwrap().len(), 1);
    assert_eq!(after["overlays"][0]["id"], "new");
    assert!(matches!(events.try_recv(), Ok(EngineEvent::CameraCommand { .. })));
    assert!(matches!(events.try_recv(), Ok(EngineEvent::State { .. })));
    assert!(events.try_recv().is_err());

    // Replace the model inside the read, reusing the same part paths.
    let other = dir.join("other.ink");
    std::fs::copy(dir.join("part.ink"), &other).unwrap();
    let snapshot = || serde_json::to_value(engine.inner.lock().unwrap().snapshot_dto()).unwrap();
    let mut switched = None;
    let stale = json!({"overlay_path":"good.inkv", "part_colors":{"root/bar":[0,1,0]}, "ghost":true, "keep":["root/bar"]});
    let result = engine.inspect_with_read(serde_json::from_value(stale).unwrap(), true, |path| {
        assert!(engine.inner.try_lock().is_ok(), "overlay I/O must not hold the state lock");
        engine.open_sync(other, None);
        switched = Some(snapshot());
        std::fs::read(path)
    });
    assert!(result.unwrap_err().to_string().contains("model changed"));
    assert_eq!(snapshot(), switched.unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn state_lists_own_and_imported_studies_and_flows_across_reopens() {
    let dir = std::env::temp_dir().join(format!("ink-engine-studies-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let top = dir.join("top.ink");
    let mid = dir.join("mid.ink");
    let lib = dir.join("lib.ink");
    let bar = r#"(import "std") (body bar (shape (box 10 2 2)))"#;
    let flow = "(flow feed (shape (shape-of bar)) (fluid oil) (inlet in (region (+ x 4.5)) (flow-rate 2000mm3/s)) (outlet out (region (- 4.5 x))) (res 0.25))";
    let stress = "(study bend (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0.3)) (fix wall (- x -4.5)) (load tip (force 0 0 -1N) (region (- 4.5 x))))";
    let heat = "(study warm (shape (shape-of bar)) (heat (k 1W/m/K)) (temperature cold (- x -4.5) 25degC) (source tip (power 2W) (region (- 4.5 x))))";
    let entry = r#"(import "mid.ink" as y) (body bar (shape (shape-of y.bar)))"#;
    let middle = r#"(import "lib.ink" as x) (body bar (shape (shape-of x.bar)))"#;
    std::fs::write(&top, entry).unwrap();
    std::fs::write(&mid, middle).unwrap();
    std::fs::write(&lib, bar).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(top.clone(), None);
    assert_eq!(state_json(&engine).await["studies"], json!([]));

    std::fs::write(&lib, format!("{bar} {flow}")).unwrap();
    engine.open_sync(top.clone(), None);
    let state = state_json(&engine).await;
    assert_eq!(state["engineProtocol"], 1);
    assert_eq!(state["studies"], json!([{"name": "y.x.feed", "kind": "flow"}]), "{state}");

    std::fs::write(&lib, format!("{bar} {stress} {flow}")).unwrap();
    std::fs::write(&mid, format!("{middle} {heat}")).unwrap();
    engine.open_sync(top.clone(), None);
    let imported = json!([
        {"name": "y.x.bend", "kind": "stress"},
        {"name": "y.x.feed", "kind": "flow"},
        {"name": "y.warm", "kind": "thermal"}
    ]);
    assert_eq!(state_json(&engine).await["studies"], imported);
    let kept = engine.inner.lock().unwrap().studies.clone();
    engine.open_sync(lib, None);
    engine.open_sync(top.clone(), None);
    assert_eq!(state_json(&engine).await["studies"], imported);
    {
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.reopened, 1);
        assert!(Arc::ptr_eq(&kept, &g.studies));
    }

    std::fs::write(&top, format!("{entry} {flow} {heat}")).unwrap();
    engine.open_sync(top.clone(), None);
    let state = state_json(&engine).await;
    let all = state["studies"].as_array().unwrap();
    assert_eq!(all[0], json!({"name": "feed", "kind": "flow"}));
    assert_eq!(all[1], json!({"name": "warm", "kind": "thermal"}));
    assert_eq!(&all[2..], imported.as_array().unwrap());

    let mut events = engine.events.subscribe();
    std::fs::write(&top, "(broken").unwrap();
    engine.open_sync(top, None);
    let EngineEvent::State { state } = events.try_recv().unwrap() else { panic!("expected loading state") };
    assert!(matches!(state.build, BuildStatus::Building) && state.studies.is_empty());
    assert_eq!(state_json(&engine).await["studies"], json!([]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn state_lists_imported_flows_from_non_ink_and_uppercase_extensions() {
    let dir = std::env::temp_dir().join(format!("ink-engine-flow-ext-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let top = dir.join("top.ink");
    let inc = dir.join("lib.inc");
    let upper = dir.join("LIB2.INK");
    let bar = r#"(import "std") (body bar (shape (box 10 2 2)))"#;
    let flow =
        |name: &str| format!("(flow {name} (shape (shape-of bar)) (fluid oil) (inlet in (region (+ x 4.5)) (flow-rate 2000mm3/s)) (outlet out (region (- 4.5 x))) (res 0.25))");
    std::fs::write(&inc, format!("{bar} {}", flow("feed"))).unwrap();
    std::fs::write(&upper, format!("{bar} {}", flow("return"))).unwrap();
    std::fs::write(&top, r#"(import "lib.inc" as x) (import "LIB2.INK" as z) (body bar (shape (shape-of x.bar)))"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(top, None);
    assert_eq!(
        state_json(&engine).await["studies"],
        json!([
            {"name": "x.feed", "kind": "flow"},
            {"name": "z.return", "kind": "flow"}
        ])
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn mock_analysis(engine: &Engine, fingerprint: Option<&str>) {
    mock_report(
        engine,
        json!({
            "ok": true, "warnings": [], "sources": fingerprint,
            "assemblies": [{"name": "frame", "mass": {"met": true}}]
        }),
    );
}

fn mock_report(engine: &Engine, mut report: serde_json::Value) {
    use crate::{model_checks::ModelChecks, model_mass::ModelMass};

    let mut g = engine.inner.lock().unwrap();
    report["targets"] = json!([{"target": g.assembly.parts[0].path, "mass": 42.0}]);
    let output = report.to_string();
    let checks = crate::checks::parse_ink_check_output(&output, "", true);
    let mass = crate::mass::parse_ink_mass_output(&output, "", true).unwrap();
    g.model_checks = ModelChecks::with_job("test-checks", Some(Arc::new(move |_| Box::pin(std::future::ready(Ok((checks.clone(), None)))))));
    g.model_mass = ModelMass::with_job("test-mass", Some(Arc::new(move |_| Box::pin(std::future::ready(Ok(mass.clone()))))));
}

fn settle_analysis(engine: &Engine, expected: EvidenceState) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        engine.poll_background();
        let g = engine.inner.lock().unwrap();
        let mass = EvidenceState::from(&g.mass_status);
        if g.checks_state != EvidenceState::Pending && mass != EvidenceState::Pending {
            assert_eq!((g.checks_state, mass), (expected, expected));
            return;
        }
        assert!(Instant::now() < deadline, "analysis never settled");
        drop(g);
        std::thread::yield_now();
    }
}

#[tokio::test]
async fn selecting_the_current_project_model_publishes_state_without_replacing_the_scene() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("model.ink");
    let size = dir.path().join("size.json");
    let record = dir.path().join("parts/stock.json");
    std::fs::create_dir(dir.path().join("parts")).unwrap();
    std::fs::write(&record, "{}").unwrap();
    let part = record.with_extension("ink");
    std::fs::write(&part, "(import \"std\")").unwrap();
    let cli = dir.path().join("ink");
    std::fs::write(&cli, "v1").unwrap();
    std::fs::write(&size, r#"{"height":10}"#).unwrap();
    std::fs::write(dir.path().join("peg.lib"), r#"(import "std") (body peg (shape (box 4 4 (get (read-json "size.json") "height"))))"#).unwrap();
    std::fs::write(&file, r#"(import "std") (import "peg.lib" as lib) (assembly frame (instance p lib.peg))"#).unwrap();
    let engine = Engine::with_cache(dir.path().into(), None, Arc::new(BodyCache::new()));
    engine.inner.lock().unwrap().ink_cli_path = Some(cli);
    let select = async || post(crate::http::handle_project, &engine, json!({"project":dir.path(), "model":file})).await.1;
    select().await;
    engine.wait_for_build().await.unwrap();
    let pick = json!({"part":"frame/p", "point":[0,0,5], "normal":[0,0,1]});
    assert!(post(crate::http::handle_select, &engine, pick).await.0.is_success());
    let before = state_json(&engine).await;
    let mut stream = tab(&engine).await;
    let after = select().await;
    assert_eq!(after["bundleRevision"], before["bundleRevision"]);
    assert_eq!(after["selection"]["part"], "frame/p");
    assert_eq!(after["selection"], before["selection"]);
    assert!(after["revision"].as_u64() > before["revision"].as_u64());
    assert_eq!(next_event(&mut stream).await["state"], after);

    // Even the same resolved assembly is a different choice from the file's default.
    engine.open_sync(file.clone(), Some("frame".into()));
    let targeted = state_json(&engine).await;
    let own = select().await;
    assert_ne!(targeted["bundleRevision"], own["bundleRevision"]);
    assert!(engine.inner.lock().unwrap().target.is_none());

    // Parts can read a stock record even when nothing in the geometry reads it.
    std::fs::write(record, r#"{"mpn":"peg"}"#).unwrap();
    let stock = select().await;
    assert_ne!(stock["bundleRevision"], own["bundleRevision"]);

    // Grading a SKU reads its own model. An in-place edit leaves the directory unchanged.
    std::fs::write(part, r#"(import "std") (body rod (shape (box 1 2 3)))"#).unwrap();
    let mut shown = select().await["bundleRevision"].clone();
    assert_ne!(shown, stock["bundleRevision"]);

    // Records can live beside any import. Board contracts can reach further still.
    for name in ["model.json", "peg.json", "model.circuit.json"] {
        std::fs::write(dir.path().join(name), "{}").unwrap();
        let next = select().await["bundleRevision"].clone();
        assert_ne!(next, shown, "{name}");
        shown = next;
    }

    let board = select().await;
    assert_ne!(board["bundleRevision"], shown);
    std::fs::remove_file(dir.path().join("model.circuit.json")).unwrap();
    let normal = select().await;
    assert_ne!(normal["bundleRevision"], board["bundleRevision"]);
    assert_eq!(select().await["bundleRevision"], normal["bundleRevision"]);

    // No watcher tick between the edit and the Home click.
    std::fs::write(size, r#"{"height":12}"#).unwrap();
    select().await;
    engine.wait_for_build().await.unwrap();
    let changed = state_json(&engine).await;
    assert_ne!(changed["bundleRevision"], normal["bundleRevision"]);
    assert_ne!(changed["sourceFingerprint"], own["sourceFingerprint"]);
    assert!(changed["selection"]["point"].is_null());
}

#[tokio::test]
async fn selecting_the_current_project_model_retries_answers_that_did_not_finish() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plate.ink");
    let cli = dir.path().join("ink");
    std::fs::write(&cli, "v1").unwrap();
    std::fs::write(&file, r#"(import "std") (body plate (shape (box 8 8 8))) (assembly root (instance p plate))"#).unwrap();
    let engine = Engine::with_cache(dir.path().into(), None, Arc::new(BodyCache::new()));
    engine.inner.lock().unwrap().ink_cli_path = Some(cli);
    let select = async || post(crate::http::handle_project, &engine, json!({"project":dir.path(), "model":file})).await.1;
    select().await;
    engine.wait_for_build().await.unwrap();
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    mock_analysis(&engine, Some(&fp));
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Ready);
    let shown = state_json(&engine).await["bundleRevision"].clone();
    // Finished answers stand.
    assert_eq!(select().await["checksState"], "ready");
    for case in ["failed", "stopped", "mass"] {
        {
            let mut g = engine.inner.lock().unwrap();
            match case {
                "failed" => g.checks_state = EvidenceState::Failed,
                "stopped" => g.checks_meta.as_mut().unwrap().stopped = true,
                _ => g.mass_status = crate::model_mass::MassStatus::Failed("killed".into()),
            }
            g.invalidate_state_cache();
        }
        let back = select().await;
        assert_eq!(back["bundleRevision"], shown, "{case}");
        settle_analysis(&engine, EvidenceState::Ready);
        let g = engine.inner.lock().unwrap();
        assert!(!g.checks_meta.as_ref().unwrap().stopped, "{case}");
    }
}

#[tokio::test]
async fn reopening_keeps_only_complete_answers_of_the_current_scene() {
    let parent = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir_in(parent.path()).unwrap();
    let file = dir.path().join("plate.ink");
    let cli = dir.path().join("ink");
    std::fs::write(&cli, "version one").unwrap();
    let source = r#"(import "std") (param width 8) (body plate (shape (box width 8 8))) (assembly root (instance p plate))"#;
    std::fs::write(&file, source).unwrap();
    let engine = Engine::with_cache(dir.path().into(), None, Arc::new(BodyCache::new()));
    let reopen = || engine.open_sync(file.clone(), None);
    reopen();
    let fingerprint = state_json(&engine).await["sourceFingerprint"].clone();
    engine.inner.lock().unwrap().ink_cli_path = Some(cli.clone());
    mock_report(&engine, json!({"ok":true, "sources":fingerprint, "warnings":["plate.ink:1:2: warning"]}));
    reopen();
    settle_analysis(&engine, EvidenceState::Ready);
    let before = state_json(&engine).await;
    // An installation beside the CLI cannot replace any automatic command.
    std::fs::create_dir(dir.path().join("plugins")).unwrap();
    let stale = json!({"values":{"width":10}, "expect":{"instanceId":"different-engine"}});
    let refusal = post(crate::http::handle_params, &engine, stale.clone()).await;
    assert_eq!(refusal.0, axum::http::StatusCode::CONFLICT);
    reopen();
    assert_eq!(post(crate::http::handle_params, &engine, stale).await, refusal);
    let after = state_json(&engine).await;
    for key in ["sourceFingerprint", "parts", "mass", "checks", "checksMeta", "checksState", "massState", "target", "caseRevision"] {
        assert_eq!(before[key], after[key], "{key}");
    }
    assert!(after["bundleRevision"].as_u64() > before["bundleRevision"].as_u64());
    let old = json!({"instanceId":before["instanceId"],"bundleRevision":before["bundleRevision"],"caseRevision":before["caseRevision"]});
    assert_eq!(post(crate::http::handle_require, &engine, old).await.0, axum::http::StatusCode::CONFLICT);
    let fresh = || {
        reopen();
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.checks_state, EvidenceState::Pending);
        assert!(g.checks.is_empty() && g.part_masses.is_empty());
    };
    engine.inner.lock().unwrap().part_masses.clear();
    reopen();
    {
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.checks_state, EvidenceState::Ready);
        assert_eq!(EvidenceState::from(&g.mass_status), EvidenceState::Pending);
    }
    settle_analysis(&engine, EvidenceState::Ready);
    engine.inner.lock().unwrap().checks_meta.as_mut().unwrap().stopped = true;
    fresh();
    // The first retry has not been polled. Superseding it must not restore the old answers.
    fresh();
    settle_analysis(&engine, EvidenceState::Ready);
    engine.inner.lock().unwrap().t = 0.5;
    fresh();
    settle_analysis(&engine, EvidenceState::Ready);
    engine.inner.lock().unwrap().checks_state = EvidenceState::Failed;
    fresh();
    settle_analysis(&engine, EvidenceState::Ready);
    let case = dir.path().join("case.txt");
    engine.inner.lock().unwrap().watch_cases(vec![ink_viewport::viewer::watch::as_read((case.clone(), None), false)]);
    std::fs::write(case, "changed").unwrap();
    fresh();
    settle_analysis(&engine, EvidenceState::Ready);
    std::fs::write(cli, "new executable").unwrap();
    fresh();
    settle_analysis(&engine, EvidenceState::Ready);
    // Both project roots contain the model, so switching leaves its geometry installed.
    for root in [parent.path(), dir.path()] {
        let body = json!({"project":root, "autoOpen":false});
        assert!(post(crate::http::handle_project, &engine, body).await.0.is_success());
    }
    fresh();
    settle_analysis(&engine, EvidenceState::Ready);
    engine.set_params([("width".into(), 9.)].into(), Default::default(), true, &Default::default()).unwrap();
    engine.wait_for_build().await.unwrap();
    assert_eq!(engine.inner.lock().unwrap().checks_state, EvidenceState::Unavailable);
    engine.set_params(Default::default(), Default::default(), true, &Default::default()).unwrap();
    assert_eq!(engine.inner.lock().unwrap().checks_state, EvidenceState::Pending);
    settle_analysis(&engine, EvidenceState::Ready);
    std::fs::write(&file, source.replace("width 8", "width 7")).unwrap();
    reopen();
    assert_ne!(state_json(&engine).await["sourceFingerprint"], fingerprint);
    std::fs::write(&file, source).unwrap();
    fresh();
}

#[tokio::test]
async fn reopening_keeps_a_finished_answer_that_found_faults_and_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.ink");
    let body = |name: &str| format!("(body {name} (shape (box 8 8 8)))");
    let source = format!(
        r#"(import "std") {} {} {} {} (assembly root (instance a a) (instance b b (at (move 20 0 0))) (instance c c (at (move 40 0 0))) (instance d d (at (move 60 0 0))))"#,
        body("a"),
        body("b"),
        body("c"),
        body("d")
    );
    std::fs::write(&file, source).unwrap();
    let engine = Engine::with_cache(dir.path().into(), None, Arc::new(BodyCache::new()));
    let reopen = || engine.open_sync(file.clone(), None);
    reopen();
    engine.inner.lock().unwrap().ink_cli_path = Some(file.clone());
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    let weighed = json!([
        {"target":"root/a", "mass":4.0, "center_of_mass":[0,0,0]},
        {"target":"root/b", "mass":4.0, "center_of_mass":[20,0,0], "unsettled":"it may be 3% from its estimate"},
        {"target":"root/c", "mass":null, "center_of_mass":null},
        {"target":"root/d", "volume":{"estimate":null}, "unbounded":true}
    ]);
    let weigh = |targets: &serde_json::Value| {
        let run = crate::mass::parse_ink_mass_output(&json!({"ok":true, "sources":fp, "targets":targets}).to_string(), "", true).unwrap();
        let job = move |_| -> crate::runs::Running<crate::mass::MassRun> { Box::pin(std::future::ready(Ok(run.clone()))) };
        engine.inner.lock().unwrap().model_mass = crate::model_mass::ModelMass::with_job("test-mass", Some(Arc::new(job)));
    };
    let runs = || {
        let g = engine.inner.lock().unwrap();
        (g.model_checks.finished(), g.model_mass.finished())
    };
    mock_report(
        &engine,
        json!({
            "ok":true, "sources":fp, "warnings":["body 'd' is not proven bounded."], "not_checked":["reach"],
            "assemblies":[{"name":"root", "mass":{"met":false}}]
        }),
    );
    weigh(&weighed);
    reopen();
    settle_analysis(&engine, EvidenceState::Ready);
    let before = state_json(&engine).await;
    assert_eq!(before["checks"].as_array().unwrap().len(), 3);
    assert_eq!(runs(), (1, 1));
    for _ in 0..2 {
        reopen();
        settle_analysis(&engine, EvidenceState::Ready);
        let after = state_json(&engine).await;
        for key in ["parts", "mass", "checks", "checksMeta"] {
            assert_eq!(before[key], after[key], "{key}");
        }
    }
    assert_eq!(runs(), (1, 1));

    // A requirement's counterexample is final. One left open may have run out of its share of the time.
    let row = |status| crate::model_checks::CheckRun { id: Some("require:gap".into()), status, ..Default::default() };
    for (status, expected) in [(crate::model_checks::CheckStatus::Fail, (1, 1)), (crate::model_checks::CheckStatus::Warn, (2, 2))] {
        engine.inner.lock().unwrap().checks.push(row(status));
        reopen();
        settle_analysis(&engine, EvidenceState::Ready);
        assert_eq!(runs(), expected);
    }

    // A part the weighing never spoke of is not one it found no mass for.
    weigh(&json!([weighed[0], weighed[1], weighed[3]]));
    engine.inner.lock().unwrap().start_mass();
    settle_analysis(&engine, EvidenceState::Ready);
    reopen();
    settle_analysis(&engine, EvidenceState::Ready);
    assert_eq!(runs(), (2, 2));
}

#[tokio::test]
async fn reopening_the_default_target_retires_the_old_checker_report() {
    let (engine, dir, file) = moving_slider();
    let cli = dir.join("ink");
    std::fs::write(&cli, "v1").unwrap();
    engine.inner.lock().unwrap().ink_cli_path = Some(cli.clone());
    engine.open_sync(file.clone(), None);
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    mock_analysis(&engine, Some(&fp));
    engine.open_sync(file.clone(), Some("slider".into()));
    settle_analysis(&engine, EvidenceState::Ready);
    let before = state_json(&engine).await;
    assert_eq!(before["build"]["checks_passed"], 1);
    assert_eq!(before["parts"][0]["massG"], 42.0);

    // The default target also resolves to slider. The second open can keep
    // the new jobs, but neither open can inherit answers from the old CLI.
    std::fs::write(cli, "replacement").unwrap();
    for _ in 0..2 {
        engine.open_sync(file.clone(), None);
        let state = state_json(&engine).await;
        assert_eq!(state["checksState"], "pending");
        assert_eq!(state["checks"], json!([]));
        assert!(state["checksMeta"].is_null() && state["parts"][0]["massG"].is_null());
        assert!(matches!(engine.inner.lock().unwrap().viewer_state().build, BuildStatus::Ok { checks_passed: 0, checks_failed: 0 }));
    }
    settle_analysis(&engine, EvidenceState::Ready);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn reopening_rechecks_an_import_changed_just_before_install() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("root.ink");
    let part = dir.path().join("part.ink");
    std::fs::write(&file, r#"(import "std") (import "part.ink" as p) (assembly root (instance p p.peg))"#).unwrap();
    std::fs::write(&part, r#"(import "std") (body peg (shape (box 4 4 4)))"#).unwrap();
    let engine = Engine::with_cache(dir.path().into(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);
    let fingerprint = state_json(&engine).await["sourceFingerprint"].clone();
    mock_analysis(&engine, fingerprint.as_str());
    engine.inner.lock().unwrap().ink_cli_path = Some(file.clone());
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Ready);
    engine.inner.lock().unwrap().before_reopen_install = Some(Arc::new(move || {
        std::fs::write(&part, r#"(import "std") (body peg (shape (box 4 4 14)))"#).unwrap();
    }));
    engine.open_sync(file, None);
    let after = state_json(&engine).await;
    assert_ne!(after["sourceFingerprint"], fingerprint);
    assert_eq!(after["checksState"], "pending");
    assert!(after["checks"].as_array().unwrap().is_empty());
}

fn moving_wire() -> (tempfile::TempDir, PathBuf, &'static str, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("moving.ink");
    let model = r#"(import "std") (t-span 0 1s)
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a socket (at (rot-y 90)))
          (instance b socket (at (rot-y -90) (move (+ 100 (* 10 (/ t 1s))) 0 0)))
          (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130))))"#;
    std::fs::write(&file, model).unwrap();
    let engine = Engine::with_cache(dir.path().into(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);
    (dir, file, model, engine)
}

/// Simulate just the process deadline. Mass still has to pass the normal source check.
fn wire_timeout(engine: &Engine, mass: &str, retry: impl Fn() -> crate::runs::Running<crate::checks::Checked> + Send + Sync + 'static) {
    mock_analysis(engine, Some(mass));
    let first = AtomicBool::new(true);
    let job = move |_| -> crate::runs::Running<crate::checks::Checked> {
        if first.swap(false, Ordering::SeqCst) { Box::pin(async { anyhow::bail!("ink check timed out") }) } else { retry() }
    };
    engine.inner.lock().unwrap().model_checks = crate::model_checks::ModelChecks::with_job("test-check", Some(Arc::new(job)));
}

fn wait_check(engine: &Engine) {
    assert!(engine.inner.lock().unwrap().model_checks.wait_sent(Duration::from_secs(5)));
    engine.poll_evidence();
}

#[tokio::test]
async fn a_timed_out_wire_check_can_use_the_matching_mass_solve_once() {
    let (_dir, file, _, engine) = moving_wire();
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    let report = json!({
        "ok": true, "warnings": [], "sources": fp,
        "assemblies": [{"name": "root", "mass": {"met": false}}],
        "requirements": [{"name":"gap","claim":"clearance","kind":"pair","own":true}]
    });
    let failed = crate::checks::parse_ink_check_output(&report.to_string(), "", true);
    wire_timeout(&engine, &fp, move || Box::pin(std::future::ready(Ok((failed.clone(), None)))));
    let release = Arc::new(tokio::sync::Notify::new());
    let latch = release.clone();
    let sources = engine.inner.lock().unwrap().assembly.sources;
    engine.inner.lock().unwrap().requirements = crate::model_checks::Requirements::with_job(
        "test-search",
        Some(Arc::new(move |_| {
            let latch = latch.clone();
            Box::pin(async move {
                latch.notified().await;
                Ok((crate::checks::CheckRun { sources, unfinished_requirements: Some(1), stopped: true, ..Default::default() }, vec![]))
            })
        })),
    );
    engine.open_sync(file.clone(), None);
    wait_check(&engine);
    let state = state_json(&engine).await;
    assert_eq!(state["checksState"], "pending");
    assert_eq!(state["checks"], json!([]));
    // Mass may have answered in the first poll already.
    if !matches!(engine.inner.lock().unwrap().mass_status, crate::model_mass::MassStatus::Done(_)) {
        assert!(engine.inner.lock().unwrap().model_mass.wait_sent(Duration::from_secs(5)));
        engine.poll_evidence();
    }
    wait_check(&engine);
    let state = state_json(&engine).await;
    assert_eq!(state["checksState"], "pending");
    assert_eq!(state["checks"][0]["status"], "fail");
    release.notify_one();
    settle_analysis(&engine, EvidenceState::Ready);
    let state = state_json(&engine).await;
    assert_eq!(state["checks"][0]["status"], "fail");
    assert_eq!(state["checksMeta"]["unfinishedRequirements"], 1);
    assert_eq!(engine.inner.lock().unwrap().model_checks.finished(), 2);

    wire_timeout(&engine, "bad", || panic!("stale mass released a retry"));
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Failed);
    assert_eq!(engine.inner.lock().unwrap().model_checks.finished(), 1);

    wire_timeout(&engine, &fp, || Box::pin(async { anyhow::bail!("ink check timed out") }));
    engine.open_sync(file, None);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        engine.poll_evidence();
        let g = engine.inner.lock().unwrap();
        if g.checks_state != EvidenceState::Pending {
            assert_eq!(g.checks_state, EvidenceState::Failed);
            assert_eq!(g.model_checks.finished(), 2);
            assert_eq!(g.checks[0].id.as_deref(), Some("check-timeout"));
            break;
        }
        assert!(Instant::now() < deadline);
    }
}

/// Hold each weight until the test has moved the playhead.
fn hold_mass(engine: &Engine) -> impl Fn(f64) -> tokio::sync::oneshot::Sender<anyhow::Result<crate::mass::MassRun>> {
    let (tx, rx) = std::sync::mpsc::channel();
    engine.inner.lock().unwrap().model_mass = crate::model_mass::ModelMass::with_job(
        "test-mass",
        Some(Arc::new(move |ask| {
            let (answer, result) = tokio::sync::oneshot::channel();
            tx.send((ask.time, answer)).unwrap();
            Box::pin(async move { result.await? })
        })),
    );
    move |pose| {
        let (t, answer) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(t, Some(pose));
        answer
    }
}

#[tokio::test]
async fn reopening_keeps_a_pending_wire_check_and_its_one_mass_retry() {
    use crate::inner::CheckRetry;
    use crate::mass::MassRun;

    let (_dir, file, _, engine) = moving_wire();
    let sources = engine.inner.lock().unwrap().assembly.sources;
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    engine.inner.lock().unwrap().ink_cli_path = Some(file.clone());
    wire_timeout(&engine, &fp, move || Box::pin(async move { Ok((crate::checks::CheckRun { sources, ..Default::default() }, None)) }));
    let weigh = hold_mass(&engine);
    let reopen = || engine.open_sync(file.clone(), None);
    reopen();
    assert!(engine.inner.lock().unwrap().model_checks.wait_sent(Duration::from_secs(5)));
    let revision = engine.inner.lock().unwrap().bundle_revision;
    reopen();
    wait_check(&engine);
    {
        let g = engine.inner.lock().unwrap();
        assert!(g.bundle_revision > revision);
        assert!(matches!(g.check_retry, CheckRetry::AfterMass(_)), "the original check should still own the timeout");
    }
    let first = weigh(0.0);
    engine.inspect(serde_json::from_value(json!({"t":0.6})).unwrap()).await.unwrap();
    reopen();
    first.send(Ok(MassRun { sources: None, targets: vec![] })).unwrap();
    assert!(engine.inner.lock().unwrap().model_mass.wait_sent(Duration::from_secs(5)));
    engine.poll_evidence();
    let last = weigh(0.6);
    reopen();
    last.send(Ok(MassRun { sources, targets: vec![] })).unwrap();
    settle_analysis(&engine, EvidenceState::Ready);
    let g = engine.inner.lock().unwrap();
    assert_eq!(g.model_checks.finished(), 2);
    assert_eq!(g.model_mass.finished(), 2);
    assert_eq!(g.mass_status, crate::model_mass::MassStatus::Done(Some(0.6)));
}

#[tokio::test]
async fn reopening_rechecks_a_stopped_report_without_interrupting_the_new_pose() {
    let (_dir, file, _, engine) = moving_wire();
    let sources = engine.inner.lock().unwrap().assembly.sources;
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    engine.inner.lock().unwrap().ink_cli_path = Some(file.clone());
    mock_report(&engine, json!({"ok":true, "sources":fp, "warnings":[], "stopped":true}));
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Ready);
    let weigh = hold_mass(&engine);
    engine.inspect(serde_json::from_value(json!({"t":0.6})).unwrap()).await.unwrap();
    let current = weigh(0.6);
    engine.open_sync(file, None);
    let state = state_json(&engine).await;
    assert_eq!((state["checksState"].as_str(), state["massState"].as_str()), (Some("pending"), Some("pending")));
    assert!(state["checksMeta"].is_null() && state["parts"][0]["massG"].is_null());
    wait_check(&engine);
    current.send(Ok(crate::mass::MassRun { sources, targets: vec![] })).unwrap();
    settle_analysis(&engine, EvidenceState::Ready);
    let g = engine.inner.lock().unwrap();
    assert_eq!(g.model_checks.finished(), 2);
    assert!(g.checks_meta.as_ref().unwrap().stopped);
    assert_eq!(g.mass_status, crate::model_mass::MassStatus::Done(Some(0.6)));
}

#[tokio::test]
async fn seeking_keeps_the_wire_solve_for_a_retry_but_weighs_only_the_latest_pose() {
    use crate::mass::{MassRun, TargetMass};

    let (_dir, file, _, engine) = moving_wire();
    let sources = engine.inner.lock().unwrap().assembly.sources;
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    wire_timeout(&engine, &fp, move || Box::pin(async move { Ok((crate::checks::CheckRun { sources, ..Default::default() }, None)) }));
    let weigh = hold_mass(&engine);
    engine.open_sync(file, None);
    wait_check(&engine);
    let first = weigh(0.0);
    for t in [0.2, 0.4, 0.6] {
        engine.inspect(serde_json::from_value(json!({"t":t})).unwrap()).await.unwrap();
    }
    let target = engine.inner.lock().unwrap().assembly.parts[0].path.clone();
    let mass = |grams| MassRun { sources, targets: vec![TargetMass { target: target.clone(), mass_g: Some(grams), center_mm: None, rough: false, unbounded: false }] };
    first.send(Ok(mass(10.0))).unwrap();
    assert!(engine.inner.lock().unwrap().model_mass.wait_sent(Duration::from_secs(5)));
    engine.poll_evidence();
    let last = weigh(0.6);
    wait_check(&engine);
    let state = engine.inner.lock().unwrap().snapshot_dto();
    assert_eq!((state.checks_state, state.mass_state), (EvidenceState::Ready, EvidenceState::Pending));
    assert!(engine.inner.lock().unwrap().part_masses.is_empty());
    last.send(Ok(mass(20.0))).unwrap();
    settle_analysis(&engine, EvidenceState::Ready);
    let g = engine.inner.lock().unwrap();
    assert_eq!(g.mass_status, crate::model_mass::MassStatus::Done(Some(0.6)));
    assert_eq!(g.part_masses.values().next().unwrap().mass_g, 20.0);
}

#[tokio::test]
async fn a_seek_does_not_give_a_failed_wire_solve_an_extra_retry() {
    for stale in [false, true] {
        let (_dir, file, _, engine) = moving_wire();
        let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
        wire_timeout(&engine, &fp, || panic!("unverified mass released a check retry"));
        let weigh = hold_mass(&engine);
        engine.open_sync(file, None);
        wait_check(&engine);
        let first = weigh(0.0);
        engine.inspect(serde_json::from_value(json!({"t":0.6})).unwrap()).await.unwrap();
        if stale {
            let old = crate::mass::MassRun { sources: Some(0), targets: vec![] };
            first.send(Ok(old.clone())).unwrap();
            assert!(engine.inner.lock().unwrap().model_mass.wait_sent(Duration::from_secs(5)));
            engine.poll_evidence();
            weigh(0.6).send(Ok(old)).unwrap();
        } else {
            first.send(Err(anyhow::anyhow!("ink mass timed out"))).unwrap();
        }
        settle_analysis(&engine, EvidenceState::Failed);
        assert_eq!(engine.inner.lock().unwrap().model_mass.finished(), if stale { 2 } else { 1 });
    }
}

#[tokio::test]
async fn an_edit_or_close_cancels_a_wire_check_waiting_for_mass_or_retrying() {
    use crate::model_mass::ModelMass;

    struct Live(std::sync::mpsc::Sender<()>);
    impl Drop for Live {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    fn stall<T: Send + 'static>(started: &std::sync::mpsc::Sender<()>, dropped: &std::sync::mpsc::Sender<()>) -> crate::runs::Running<T> {
        let job = Live(dropped.clone());
        started.send(()).unwrap();
        Box::pin(async move {
            let _job = job;
            std::future::pending().await
        })
    }

    for action in ["edit", "close", "withhold"] {
        for retrying in [false, true] {
            let (_dir, file, model, engine) = moving_wire();
            let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
            let (started, running) = std::sync::mpsc::channel();
            let (dropped, cancelled) = std::sync::mpsc::channel::<()>();
            if retrying {
                wire_timeout(&engine, &fp, move || stall(&started, &dropped));
            } else {
                wire_timeout(&engine, &fp, || Box::pin(std::future::pending()));
                engine.inner.lock().unwrap().model_mass = ModelMass::with_job("test-mass", Some(Arc::new(move |_| stall(&started, &dropped))));
            }
            engine.open_sync(file.clone(), None);
            wait_check(&engine);
            if retrying && !matches!(engine.inner.lock().unwrap().mass_status, crate::model_mass::MassStatus::Done(_)) {
                assert!(engine.inner.lock().unwrap().model_mass.wait_sent(Duration::from_secs(5)));
                engine.poll_evidence();
            }
            running.recv_timeout(Duration::from_secs(5)).unwrap();
            let state = state_json(&engine).await;
            assert_eq!(state["checksState"], "pending");
            assert_eq!(state["checks"], json!([]));
            match action {
                "edit" => {
                    std::fs::write(&file, model.replace("100", "101")).unwrap();
                    engine.open_sync(file, None);
                }
                "close" => {
                    engine.inner.lock().unwrap().clear_loaded_model(&engine.events);
                    engine.broadcast_state();
                }
                _ => {
                    // Other inputs requested, before the load starts.
                    engine.inner.lock().unwrap().request += 1;
                    engine.poll_evidence();
                    assert!(matches!(engine.inner.lock().unwrap().check_retry, crate::inner::CheckRetry::Available));
                }
            }
            let state = state_json(&engine).await;
            assert_eq!(state["checks"], json!([]));
            if action == "edit" {
                assert_ne!(state["sourceFingerprint"], fp);
            } else {
                assert_eq!(state["checksState"], "unavailable");
            }
            cancelled.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }
}

#[test]
fn a_recovered_timeout_still_starts_mass_alongside_the_next_edit() {
    let (dir, file, model, engine) = moving_wire();
    let reader = Engine::with_cache(dir.path().into(), None, Arc::new(BodyCache::new()));
    for (width, timeout, defer) in [("101", true, true), ("101", false, false), ("102", true, false), ("103", false, false), ("104", false, true)] {
        std::fs::write(&file, model.replace("100", width)).unwrap();
        reader.open_sync(file.clone(), None);
        let fp = reader.inner.lock().unwrap().source_fingerprint().unwrap();
        if timeout {
            let report = json!({"ok": true, "warnings": [], "sources": fp});
            let ok = crate::checks::parse_ink_check_output(&report.to_string(), "", true);
            wire_timeout(&engine, &fp, move || Box::pin(std::future::ready(Ok((ok.clone(), None)))));
        } else {
            mock_analysis(&engine, Some(&fp));
            // Force a real check even on a reopen with the previous solve on disk.
            engine.inner.lock().unwrap().withhold_evidence();
        }
        engine.open_sync(file.clone(), None);
        assert_eq!(engine.inner.lock().unwrap().mass_after_check, defer, "width {width}");
        settle_analysis(&engine, EvidenceState::Ready);
        assert_eq!(engine.inner.lock().unwrap().model_checks.finished(), if timeout { 2 } else { 1 });
    }
}

#[test]
fn a_stale_check_and_a_timeout_share_one_retry() {
    use crate::model_checks::ModelChecks;

    let (_dir, file, _, engine) = moving_wire();
    let fp = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    mock_analysis(&engine, Some(&fp));
    let first = AtomicBool::new(true);
    let job = move |_| -> crate::runs::Running<crate::checks::Checked> {
        if first.swap(false, Ordering::SeqCst) {
            let stale = crate::checks::CheckRun { sources: Some(0), ..Default::default() };
            Box::pin(std::future::ready(Ok((stale, None))))
        } else {
            Box::pin(async { anyhow::bail!("ink check timed out") })
        }
    };
    engine.inner.lock().unwrap().model_checks = ModelChecks::with_job("test-check", Some(Arc::new(job)));
    engine.open_sync(file, None);
    wait_check(&engine);
    wait_check(&engine);
    if !matches!(engine.inner.lock().unwrap().mass_status, crate::model_mass::MassStatus::Done(_)) {
        assert!(engine.inner.lock().unwrap().model_mass.wait_sent(Duration::from_secs(5)));
        engine.poll_evidence();
    }
    let g = engine.inner.lock().unwrap();
    assert_eq!(g.checks_state, EvidenceState::Failed);
    assert_eq!(g.checks[0].id.as_deref(), Some("check-timeout"));
    assert_eq!(g.model_checks.finished(), 2);
    assert_eq!(g.timed_out_sources, g.assembly.sources);
}

#[tokio::test]
async fn a_wire_reload_weighs_the_latest_pose_even_if_the_check_fails() {
    use crate::{model_checks::ModelChecks, model_mass::ModelMass};

    let (_dir, file, model, engine) = moving_wire();
    let original = engine.inner.lock().unwrap().source_fingerprint().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut g = engine.inner.lock().unwrap();
        g.model_checks = ModelChecks::with_job("test-check", Some(Arc::new(|_| Box::pin(async { anyhow::bail!("check timed out") }))));
        g.model_mass = ModelMass::with_job(
            "test-mass",
            Some(Arc::new(move |ask| {
                tx.send(ask.time).unwrap();
                Box::pin(async { anyhow::bail!("test mass") })
            })),
        );
    }
    std::fs::write(&file, model.replace("100", "101")).unwrap();
    engine.open_sync(file.clone(), None);
    engine.inspect(serde_json::from_value(json!({"t":0.25})).unwrap()).await.unwrap();
    assert!(engine.inner.lock().unwrap().model_checks.wait_sent(Duration::from_secs(5)));
    assert!(rx.try_recv().is_err(), "weighing must wait for the check result");
    let pending = engine.inner.lock().unwrap().snapshot_dto();
    assert_eq!((pending.checks_state, pending.mass_state), (EvidenceState::Pending, EvidenceState::Pending));
    let mass = pending.mass.unwrap();
    assert_eq!(mass.status, "weighing");
    assert!(mass.total_g.is_none());
    settle_analysis(&engine, EvidenceState::Failed);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Some(0.25)]);

    // Undo after the timeout. Both jobs must start before we consume either answer.
    mock_analysis(&engine, Some(&original));
    std::fs::write(&file, model).unwrap();
    engine.open_sync(file.clone(), None);
    assert!(engine.inner.lock().unwrap().model_mass.wait_sent(Duration::from_secs(5)));
    settle_analysis(&engine, EvidenceState::Ready);

    // With a completed check, the next edit waits again.
    std::fs::write(&file, model.replace("100", "102")).unwrap();
    engine.open_sync(file, None);
    assert!(engine.inner.lock().unwrap().mass_after_check);
}

#[tokio::test]
async fn a_process_timeout_does_not_start_a_second_full_deadline() {
    use crate::{model_checks::ModelChecks, model_mass::ModelMass};

    let (engine, dir, file) = moving_slider();
    {
        let mut g = engine.inner.lock().unwrap();
        g.model_checks = ModelChecks::with_job("test-check", Some(Arc::new(|_| Box::pin(async { anyhow::bail!("ink check timed out") }))));
        g.model_mass = ModelMass::with_job("test-mass", Some(Arc::new(|_| Box::pin(async { anyhow::bail!("ink mass timed out") }))));
    }
    engine.open_sync(file, None);
    settle_analysis(&engine, EvidenceState::Failed);
    let g = engine.inner.lock().unwrap();
    assert_eq!((g.model_checks.finished(), g.model_mass.finished()), (1, 1));
    assert!(g.checks[0].detail.contains("ran out of time"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_ink_error_shows_its_reason_instead_of_asking_for_an_update() {
    use crate::{model_checks::ModelChecks, model_mass::ModelMass};

    let (engine, dir, file) = moving_slider();
    let report = r#"{"ok": false, "error": {"message": "case 'heavy' sets an unknown parameter 'load'"}}"#;
    let rejected = crate::checks::parse_ink_check_output(report, "", false);
    {
        let mut g = engine.inner.lock().unwrap();
        g.model_checks = ModelChecks::with_job("test-check", Some(Arc::new(move |_| Box::pin(std::future::ready(Ok((rejected.clone(), None)))))));
        g.model_mass = ModelMass::with_job("test-mass", Some(Arc::new(|_| Box::pin(async { anyhow::bail!("ink mass failed") }))));
    }
    engine.open_sync(file, None);
    settle_analysis(&engine, EvidenceState::Failed);
    let state = state_json(&engine).await;
    assert_eq!(state["checks"].as_array().unwrap().len(), 1);
    assert_eq!((&state["checks"][0]["status"], &state["checks"][0]["detail"]), (&json!("fail"), &json!("case 'heavy' sets an unknown parameter 'load'")));
    assert!(state["checksMeta"].is_null(), "an error is not a report");
    assert_eq!(engine.inner.lock().unwrap().model_checks.finished(), 1, "an error has no fingerprint to retry for");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn rigid_seeks_keep_the_measurement_and_move_its_center() {
    let (engine, dir, file) = moving_slider();
    std::fs::write(
        &file,
        r#"(import "std") (t-span 0 1s)
        (body knob (shape (move (box 8 8 8) 6 0 0)) (attr material "brass") (attr color (vec (/ t 1s) 0 0)))
        (assembly slider (instance carriage knob (at (move (- (* 64 (/ t 1s)) 32) 0 0)) (turn z (* 180deg/s t))))"#,
    )
    .unwrap();
    engine.open_sync(file.clone(), None);
    let fingerprint = state_json(&engine).await["sourceFingerprint"].clone();
    engine.report_inspection(serde_json::from_value(json!({"t":0.123})).unwrap()).unwrap();
    mock_analysis(&engine, fingerprint.as_str());
    engine.open_sync(file, None);
    settle_analysis(&engine, EvidenceState::Ready);
    let measured = {
        let mut g = engine.inner.lock().unwrap();
        assert_eq!(g.mass_status, crate::model_mass::MassStatus::Done(Some(0.0)));
        g.part_masses.get_mut("slider/carriage").unwrap().center_mm = Some([-26.0, 0.0, 0.0]);
        g.part_masses.clone()
    };
    for (t, x, y) in [(1.0, 26.0, 0.0), (0.5, 0.0, 6.0), (2.0, 26.0, 0.0), (0.0, -26.0, 0.0)] {
        let state = engine.report_inspection(serde_json::from_value(json!({"t":t})).unwrap()).unwrap();
        let mass = state.mass.unwrap();
        assert_eq!((mass.status.as_str(), mass.total_g), ("done", Some(42.0)));
        let [cx, cy, cz] = mass.center_of_mass_mm.unwrap();
        assert!((cx - x).abs() < 1e-5 && (cy - y).abs() < 1e-5 && cz == 0.0, "{mass:?}");
        let dto = state_json(&engine).await;
        assert_eq!(dto["massState"], "ready");
        assert_eq!(dto["parts"][0]["massG"], 42.0);
        assert_eq!(dto["mass"]["total_g"], 42.0);
        assert_eq!(dto["mass"]["weighed_parts"], 1);
        assert_eq!(dto["mass"], serde_json::to_value(engine.state().await.unwrap().mass).unwrap());
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.part_masses, measured);
        assert_eq!(g.model_mass.finished(), 1);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn changing_shapes_refresh_the_display_without_giving_queries_stale_mass() {
    use crate::mass::{MassRun, TargetMass};
    use crate::model_mass::ModelMass;

    let (engine, dir, file) = moving_slider();
    std::fs::write(
        &file,
        r#"(import "std") (t-span 0 1s)
        (body knob (shape (box (+ 8 (/ t 1s)) 8 8)) (attr material "brass"))
        (assembly slider (instance carriage knob (at (move (- (* 64 (/ t 1s)) 32) 0 0))))"#,
    )
    .unwrap();
    engine.open_sync(file.clone(), None);
    let fingerprint = state_json(&engine).await["sourceFingerprint"].clone();
    mock_analysis(&engine, fingerprint.as_str());
    let sources = engine.inner.lock().unwrap().assembly.sources;
    let weigh = move |asked: crate::model_mass::MassAsk| -> crate::runs::Running<MassRun> {
        let center_mm = Some([64.0 * asked.time.unwrap() - 32.0, 0.0, 0.0]);
        let target = TargetMass { target: "slider/carriage".into(), mass_g: Some(4.36736 * (1.0 + asked.time.unwrap() / 8.0)), center_mm, rough: false, unbounded: false };
        Box::pin(std::future::ready(Ok(MassRun { targets: vec![target], sources })))
    };
    engine.inner.lock().unwrap().model_mass = ModelMass::with_job("test-mass", Some(Arc::new(weigh)));
    engine.open_sync(file, None);
    settle_analysis(&engine, EvidenceState::Ready);
    let inspect = |t| engine.inspect(crate::viewer_mcp::InspectRequest { t: Some(t), ..Default::default() });
    let loaded = inspect(0.0).await.unwrap().mass.unwrap();
    assert_eq!(loaded.status, "done");
    assert_eq!(loaded.center_of_mass_mm, Some([-32.0, 0.0, 0.0]));
    let changed = inspect(1.0).await.unwrap().mass.unwrap();
    assert_eq!((changed.status.as_str(), changed.center_of_mass_mm, changed.total_g), ("weighing", None, None));
    let pending = state_json(&engine).await;
    assert_eq!(pending["massState"], "ready");
    assert_eq!(pending["parts"][0]["massG"], 4.36736);
    assert_eq!(pending["mass"]["total_g"], 4.36736);
    assert!(pending["mass"]["center_of_mass_mm"].is_null());
    assert_eq!(pending["checksState"], "ready");
    inspect(0.5).await.unwrap();
    settle_analysis(&engine, EvidenceState::Ready);
    let latest = engine.state().await.unwrap().mass.unwrap();
    assert_eq!(latest.center_of_mass_mm, Some([0.0, 0.0, 0.0]));
    assert_eq!(latest.total_g, Some(loaded.total_g.unwrap() * 1.0625));
    assert_eq!(engine.inner.lock().unwrap().model_mass.finished(), 2);
    // Past the motion's end the parts are weighed at its end, and the note says that time.
    assert_eq!(inspect(2.0).await.unwrap().t, 2.0);
    settle_analysis(&engine, EvidenceState::Ready);
    let late = engine.state().await.unwrap();
    assert_eq!(late.mass.unwrap().center_of_mass_mm, Some([32.0, 0.0, 0.0]));
    assert!(late.notes.iter().any(|n| n.starts_with("Masses and centre of mass are in grams and mm at t = 1 s,")), "{:?}", late.notes);
    let _ = std::fs::remove_dir_all(dir);
}

/// A body weighed without a centre leaves the centre
/// of mass unknown, and a product with a body the view does not draw has no whole mass.
#[tokio::test]
async fn a_product_or_centre_of_mass_is_known_whole_or_not_at_all() {
    use crate::mass::{MassRun, TargetMass};
    use crate::model_mass::ModelMass;

    let dir = std::env::temp_dir().join(format!("ink-engine-weigh-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let motor = |spec: &str| {
        format!(
            "(import \"std\") (def spec (read-json \"{spec}.json\")) (body housing (shape (box 9 9 9)) (attr density 1g/cm3)) (body rotor (shape (box 5 5 5)) (attr density 1g/cm3))"
        )
    };
    for spec in ["motor", "hidden"] {
        std::fs::write(dir.join(format!("{spec}.json")), r#"{"mpn": "MOTOR"}"#).unwrap();
    }
    std::fs::write(dir.join("motor.ink"), format!("{} (assembly root (instance housing housing) (instance rotor rotor))", motor("motor"))).unwrap();
    std::fs::write(dir.join("centre.ink"), "(import \"std\") (import \"motor.ink\" as m) (body block (shape (box 5 5 5)) (attr density 1g/cm3))\n(assembly root (instance housing m.housing) (instance rotor m.rotor) (instance block block))").unwrap();
    std::fs::write(dir.join("hidden.ink"), format!("{} (body hidden (shape (max (box 4 4 4) (neg (box 20 20 20)))) (attr mass 7g))\n(assembly root (instance housing housing) (instance rotor rotor) (instance hidden hidden))", motor("hidden"))).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    // The rotor is weighed without a centre. In hidden.ink the motor has a body that is not drawn.
    let not_drawn = "1 of 3 parts in focus are not drawn by the view, so their masses are not counted and mass.total_g is null and mass.weighed_g is the other 2 alone.";
    let weighed = "Masses are in grams, integrated by ink mass from each body's density.";
    for (design, total_g, undrawn, motor_g, note) in [("centre.ink", Some(4.0), &[][..], Some(3.0), weighed), ("hidden.ink", None, &["root/hidden"][..], None, not_drawn)] {
        let file = dir.join(design);
        engine.open_sync(file.clone(), None);
        let fingerprint = state_json(&engine).await["sourceFingerprint"].clone();
        mock_analysis(&engine, fingerprint.as_str());
        let sources = engine.inner.lock().unwrap().assembly.sources;
        let weigh = move |_| -> crate::runs::Running<MassRun> {
            let t = |target: &str, mass_g, center_mm| TargetMass { target: target.into(), mass_g: Some(mass_g), center_mm, rough: false, unbounded: false };
            let targets = vec![t("root/housing", 2.0, Some([0.0; 3])), t("root/rotor", 1.0, None), t("root/block", 1.0, Some([100.0, 0.0, 0.0]))];
            Box::pin(std::future::ready(Ok(MassRun { targets, sources })))
        };
        engine.inner.lock().unwrap().model_mass = ModelMass::with_job("test-mass", Some(Arc::new(weigh)));
        engine.open_sync(file, None);
        settle_analysis(&engine, EvidenceState::Ready);
        let st = engine.state().await.unwrap();
        let mass = st.mass.clone().unwrap();
        assert_eq!((mass.parts, mass.weighed_parts, mass.total_g, mass.center_of_mass_mm), (3, 3 - undrawn.len(), total_g, None), "{design}");
        let products: Vec<_> = st.products.iter().map(|p| (p.parts.join(" "), p.undrawn.clone(), p.mass_g)).collect();
        assert_eq!(products, [("root/housing root/rotor".into(), undrawn.iter().map(|u| u.to_string()).collect(), motor_g)], "{design}");
        assert_eq!(st.notes.last().map(String::as_str), Some(note), "{design}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A focus weighs each product in it whole: BOX-1's cover sits outside
/// `internals` but is a body of the same product. The engine once counted 4 bodies and 10 g.
#[tokio::test]
async fn a_focus_weighs_each_product_in_it_whole() {
    use crate::mass::{MassRun, TargetMass};
    use crate::model_mass::ModelMass;

    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../viewport/tests/ink/products/BOX-1.ink");
    let engine = Engine::with_cache(file.parent().unwrap().to_path_buf(), None, Arc::new(BodyCache::new()));
    for (cover_g, weighed, total_g) in [(None, 4, None), (Some(2.5), 5, Some(12.5))] {
        engine.open_sync(file.clone(), None);
        let fingerprint = state_json(&engine).await["sourceFingerprint"].clone();
        mock_analysis(&engine, fingerprint.as_str());
        let (sources, paths) = {
            let g = engine.inner.lock().unwrap();
            (g.assembly.sources, g.assembly.parts.iter().map(|p| p.path.clone()).collect::<Vec<_>>())
        };
        let weigh = move |_| -> crate::runs::Running<MassRun> {
            let mass = |p: &String| if p == "root/cover" { cover_g } else { Some(2.5) };
            let targets = paths.iter().map(|p| TargetMass { target: p.clone(), mass_g: mass(p), center_mm: Some([0.0; 3]), rough: false, unbounded: false }).collect();
            Box::pin(std::future::ready(Ok(MassRun { targets, sources })))
        };
        engine.inner.lock().unwrap().model_mass = ModelMass::with_job("test-mass", Some(Arc::new(weigh)));
        engine.open_sync(file.clone(), None);
        settle_analysis(&engine, EvidenceState::Ready);
        engine.inner.lock().unwrap().focus = Some("internals".into());
        let st = engine.state().await.unwrap();
        let mass = st.mass.unwrap();
        assert_eq!((mass.parts, mass.weighed_parts, mass.total_g), (5, weighed, total_g));
        assert_eq!(st.products.iter().map(|p| (p.parts.len(), p.mass_g)).collect::<Vec<_>>(), [(5, total_g)]);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn full_check_distinguishes_a_broken_cli_report_from_a_stale_scene() {
    use axum::http::StatusCode;

    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let scene = state_json(&engine).await;
    let sources = &scene["sourceFingerprint"];
    let ink = dir.join("ink");
    let script = "#!/bin/sh\ncat \"$(dirname \"$0\")/report\"";
    assert!(std::process::Command::new("sh").args(["-c", r#"printf '%s' "$1" > "$0" && chmod 700 "$0""#]).arg(&ink).arg(script).status().unwrap().success());
    engine.inner.lock().unwrap().ink_cli_path = Some(ink);
    for (report, status) in [
        (json!({"ok":true,"sources":sources,"requirements":[]}).to_string(), StatusCode::OK),
        (json!({"ok":true,"sources":"00112233445566778899aabbccddeeff","requirements":[]}).to_string(), StatusCode::CONFLICT),
        (json!({"ok":true,"sources":sources}).to_string(), StatusCode::BAD_GATEWAY),
        ("{".to_owned(), StatusCode::BAD_GATEWAY),
        (String::new(), StatusCode::BAD_GATEWAY),
    ] {
        std::fs::write(dir.join("report"), &report).unwrap();
        let response = crate::http::handle_require(State(engine.clone()), scene.to_string().into()).await;
        assert_eq!(response.status(), status, "{report}");
        if status == StatusCode::BAD_GATEWAY {
            let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"].as_str().unwrap().contains("ink require"));
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_save_during_the_shared_search_cannot_publish_the_old_answer() {
    use crate::model_checks::{ModelChecks, Requirements};
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file.clone(), None);
    let sources = state_json(&engine).await["sourceFingerprint"].clone();
    let report = json!({"ok":true,"sources":sources,"warnings":["first"],"requirements":[{"name":"gap","kind":"value","claim":"(value 2 < 1)","own":true}]});
    let answer = json!({"ok":true,"sources":sources,"requirements":[{"name":"gap","verdict":"no"}]});
    let bin = crate::checks::fake_ink(
        &dir,
        &format!(
            r#"
echo '{report}' > "$INK_CHECK_SESSION/writing"
mv "$INK_CHECK_SESSION/writing" "$INK_CHECK_SESSION/checked"
while [ ! -f "$3.done" ]; do sleep .02; done
echo '{answer}'"#
        ),
    );
    {
        let mut g = engine.inner.lock().unwrap();
        g.model_checks = ModelChecks::new(Some(bin.clone()));
        g.requirements = Requirements::new(Some(bin));
        g.start_checks(file.clone());
        assert!(g.model_checks.wait_sent(Duration::from_secs(5)));
    }
    engine.poll_evidence();
    {
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.checks_state, EvidenceState::Pending);
        assert_eq!(g.checks[0].detail, "first");
    }
    std::fs::write(&file, "(body changed (shape (sphere 3)))").unwrap();
    std::fs::write(file.with_extension("ink.done"), "").unwrap();
    assert!(engine.inner.lock().unwrap().requirements.wait_sent(Duration::from_secs(5)));
    // Poll evidence first, before the file watcher can cancel the old job.
    engine.poll_evidence();
    let g = engine.inner.lock().unwrap();
    assert_eq!(g.checks_state, EvidenceState::Failed);
    assert!(g.checks.iter().all(|c| c.id.as_deref() != Some("require:gap")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn checks_publish_the_kernel_failure_between_poses_and_discard_a_late_revision() {
    use crate::model_checks::Requirements;

    let (engine, dir, file) = moving_slider();
    let model = r#"(import "std") (t-span 0 1s)
        (body bead (shape (sphere 1)))
        (def lift (max 0 (- 2 (* 10000 (abs (- (/ t 1s) 0.453125))))))
        (assembly root (instance post bead) (instance tip bead (at (move (- 4 lift) 0 0))))
        (require gap (clearance (shape-of root/post) (shape-of root/tip) 0.25) (accuracy 0.05))"#;
    std::fs::write(&file, model).unwrap();
    engine.open_sync(file.clone(), None);
    let sources = state_json(&engine).await["sourceFingerprint"].clone();
    let mut report = json!({"ok":true,"sources":sources,"warnings":["example warning"],"t_span":[0,1],"requirements":[
        {"name":"gap","claim":"(clearance (shape-of root/post) (shape-of root/tip) 0.25)","kind":"pair","own":true},
        {"name":"imported","claim":"(value y <= 4)","kind":"value","own":false},
        {"name":"load","claim":"(within-ratings root)","own":true}
    ]});
    report["coverage_line"] = json!("not run: sourcing");
    report["has_cases"] = json!(true);
    mock_report(&engine, report.clone());
    let detail = "root/post and root/tip at 0.453125 s, separation at most 0.198845 mm, accuracy 0.05 mm";
    let claim = &report["requirements"][0]["claim"];
    let alternative = dir.join("alternative.ink");
    let answer = json!({"ok":true,"sources":sources,"case_sources":{(alternative.to_str().unwrap()):null},"requirements":[{"name":"gap","verdict":"no","detail":detail,"claim":claim,
        "t":0.453125,"witness_on_inputs":true,"at_witness":[["root/post"],["root/tip"]]}]});
    let ink = dir.join("ink");
    let script = format!("#!/bin/sh\n[ \"$*\" = \"require --timeout=10 --name=gap -- {}\" ] || exit 1\necho '{answer}'\nexit 3\n", file.display());
    assert!(std::process::Command::new("sh").args(["-c", r#"printf '%s' "$1" > "$0" && chmod 700 "$0""#]).arg(&ink).arg(script).status().unwrap().success());
    engine.inner.lock().unwrap().requirements = Requirements::new(Some(ink));
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Ready);
    let state = state_json(&engine).await;
    assert_eq!(state["checks"][0]["detail"], "example warning");
    assert_eq!(state["checksMeta"]["coverageLine"], report["coverage_line"]);
    assert_eq!(state["checksMeta"]["hasCases"], true);
    let failed = &state["checks"][1];
    assert_eq!(failed["id"], "require:gap");
    assert_eq!(failed["status"], "fail");
    assert_eq!(failed["detail"], format!("{detail}\n{}", claim.as_str().unwrap()));
    assert_eq!(failed["witnessPair"], json!(["root/post", "root/tip"]));
    assert_eq!(failed["witnessT"], 0.453125);
    assert_eq!(state["t"], 0.0, "a finding must not move the viewer or colour the current frame");
    assert!(state["partColors"].as_object().unwrap().is_empty());
    assert_eq!(state["checks"].as_array().unwrap().len(), 2);
    let mut events = engine.events.subscribe();
    engine.inspect(serde_json::from_value(json!({"t":failed["witnessT"]})).unwrap()).await.unwrap();
    let seek = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert_eq!(seek["action"], "seek");
    assert_eq!(seek["t"], 0.453125);
    assert_eq!(seek["bundle_revision"], state["bundleRevision"]);

    // An unavailable second process leaves load diagnostics intact.
    std::fs::rename(dir.join("ink"), dir.join("offline")).unwrap();
    // An import candidate appeared in another case. Retire both answers,
    // without rebuilding the open scene or waiting for its inputs to change.
    std::fs::write(&alternative, "").unwrap();
    engine.poll_background();
    let edited = state_json(&engine).await;
    assert_ne!(edited["caseRevision"], state["caseRevision"]);
    assert_eq!(edited["bundleRevision"], state["bundleRevision"]);
    assert!(edited["checks"].as_array().unwrap().iter().all(|row| row["witnessT"].is_null()));
    settle_analysis(&engine, EvidenceState::Ready);
    let incomplete = state_json(&engine).await;
    assert_eq!(incomplete["checks"][0]["detail"], "example warning");
    assert_eq!(incomplete["checks"].as_array().unwrap().len(), 1);
    assert_eq!(incomplete["checksMeta"]["unfinishedRequirements"], 1);
    assert_eq!(incomplete["checksMeta"]["stopped"], false);
    std::fs::rename(dir.join("offline"), dir.join("ink")).unwrap();
    std::fs::remove_file(&alternative).unwrap();

    std::fs::write(&file, model.replace("(- 4 lift)", "(- 5 lift)")).unwrap();
    engine.open_sync(file.clone(), None);
    report["sources"] = state_json(&engine).await["sourceFingerprint"].clone();
    assert_ne!(report["sources"], sources);
    mock_report(&engine, report);
    engine.open_sync(file, None);
    let end = Instant::now() + Duration::from_secs(5);
    while engine.inner.lock().unwrap().checks_state == EvidenceState::Pending {
        engine.poll_background();
        assert!(Instant::now() < end);
    }
    let edited = state_json(&engine).await;
    assert_eq!(edited["checksState"], "failed");
    assert!(edited["checks"].as_array().unwrap().iter().all(|c| c.get("witnessT").is_none() && c["status"] != "fail"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn state_keeps_declarations_separate_from_results_and_retires_check_scope() {
    let dir = std::env::temp_dir().join(format!("ink-engine-requirements-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("build-order.ink");
    std::fs::write(&file, r#"(import "std") (body block (shape (box 10 4 4)))"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);
    let sources = state_json(&engine).await["sourceFingerprint"].clone();
    let requirements = json!([
        {"name":"block", "claim":"(disjoint path-1 (shape-of built (except (for q (build-left-out order 1) built/$q))))", "source":"build-order.ink:38", "own":true},
        {"name":"short-screw", "claim":"(disjoint path-2 (shape-of built (except (for q (build-left-out order 2) built/$q))))", "source":"build-order.ink:38", "own":true},
        {"name":"short-screw-into-block", "claim":"(disjoint path-2 (max (shape-of built/block) (neg (place (apply thread-band (attr-of built/short-screw thread)) (frame-of built/short-screw drive)))))", "source":"build-order.ink:40", "own":true},
        {"name":"long-screw", "claim":"(disjoint path-3 (shape-of built (except (for q (build-left-out order 3) built/$q))))", "source":"build-order.ink:38", "own":true},
        {"name":"long-screw-into-block", "claim":"(disjoint path-3 (max (shape-of built/block) (neg (place (apply thread-band (attr-of built/long-screw thread)) (frame-of built/long-screw drive)))))", "source":"build-order.ink:40", "own":true}
    ]);
    let mut report = json!({"ok":true, "warnings":[], "sources":sources, "requirements":requirements, "t_span":null});
    mock_report(&engine, report.clone());
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Ready);
    let clean = state_json(&engine).await;
    assert_eq!(clean["declaredRequirements"], requirements);
    assert_eq!(clean["checks"], json!([]));
    assert_eq!(clean["checksMeta"], json!({"stopped":false, "notChecked":[]}));

    // An unverified repeat of the same check must retire previously verified metadata.
    mock_analysis(&engine, None);
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Failed);
    let failed = state_json(&engine).await;
    assert_eq!(failed["declaredRequirements"], json!([]));
    assert!(failed["checksMeta"].is_null());

    report["requirements"][0] = json!({"name":"part.block", "claim":"(empty bead)", "own":false});
    let partial_requirements = report["requirements"].clone();
    report["stopped"] = json!(true);
    report["not_checked"] = json!(["long-screw", "long-screw-into-block"]);
    report["not_checked_note"] = json!("out of scope");
    report["t_span"] = json!([0.0, 2.5]);
    mock_report(&engine, report);
    engine.open_sync(file.clone(), None);
    settle_analysis(&engine, EvidenceState::Ready);
    let partial = state_json(&engine).await;
    assert_eq!(partial["declaredRequirements"], partial_requirements);
    assert_eq!(partial["checks"].as_array().unwrap().len(), 2);
    assert_eq!(
        partial["checksMeta"],
        json!({
            "stopped":true, "notChecked":["long-screw", "long-screw-into-block"], "notCheckedNote":"out of scope", "tSpan":[0.0, 2.5]
        })
    );

    let mut events = engine.events.subscribe();
    std::fs::write(&file, r#"(import "std") (body block (shape (box 11 4 4)))"#).unwrap();
    engine.open_sync(file, None);
    let EngineEvent::State { state } = events.try_recv().unwrap() else { panic!("expected loading state") };
    assert!(matches!(state.build, BuildStatus::Building));
    assert!(state.declared_requirements.is_empty() && state.checks_meta.is_none());
    let edited = state_json(&engine).await;
    assert_ne!(edited["sourceFingerprint"], sources);
    assert_eq!(edited["checksState"], "pending");
    assert_eq!(edited["declaredRequirements"], json!([]));
    assert!(edited["checksMeta"].is_null());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn edits_to_model_import_and_record_retire_evidence_and_cancel_delayed_solves() {
    let dir = std::env::temp_dir().join(format!("ink-engine-edit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    let part = dir.join("peg.ink");
    let record = dir.join("size.json");
    let model = |x| format!(r#"(import "std") (import "peg.ink" as p) (assembly frame (instance peg p.peg (at (move {x} 0 0))))"#);
    let peg = |w| format!(r#"(import "std") (def spec (read-json "size.json")) (body peg (shape (box {w} 4 (get spec "height"))))"#);
    std::fs::write(&file, model(0)).unwrap();
    std::fs::write(&part, peg(4)).unwrap();
    std::fs::write(&record, r#"{"height":10}"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);
    for (path, edit) in [(&file, model(7)), (&part, peg(8)), (&record, r#"{"height":14}"#.into())] {
        let before = state_json(&engine).await;
        assert_eq!(before["target"], "frame", "{before}");
        let sources = before["sourceFingerprint"].as_str().unwrap();
        assert_eq!(sources.len(), 32);
        mock_analysis(&engine, Some(sources));
        engine.open_sync(file.clone(), None);
        settle_analysis(&engine, EvidenceState::Ready);
        let (_, current) = crate::http::start_solve(engine.clone(), "current", |_| Ok(vec![witness_overlay()])).unwrap();
        current.await.unwrap();
        assert!(engine.focus_witness("verify:clashes", "clash-0").is_some());
        let ready = state_json(&engine).await;
        assert_eq!(ready["checks"][0]["status"], "pass");
        assert_eq!(ready["parts"][0]["massG"], 42.0);
        assert_eq!(ready["checksState"], "ready");
        assert_eq!(ready["massState"], "ready");

        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let mut events = engine.events.subscribe();
        let (id, task) = crate::http::start_solve(engine.clone(), "delayed", move |_| {
            entered.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(vec![witness_overlay()])
        })
        .unwrap();
        started.await.unwrap();
        let flag = engine.inner.lock().unwrap().solve_jobs[&id].clone();
        std::fs::write(path, edit).unwrap();
        engine.open_sync(file.clone(), None);
        let after = state_json(&engine).await;
        assert_ne!(after["sourceFingerprint"], sources);
        assert_eq!(after["checksState"], "pending");
        assert_eq!(after["massState"], "pending");
        assert_eq!(after["checks"], serde_json::json!([]));
        assert_eq!(after["overlays"], serde_json::json!([]));
        assert!(after["parts"][0]["massG"].is_null());
        {
            let g = engine.inner.lock().unwrap();
            assert!(matches!(g.viewer_state().build, BuildStatus::Ok { checks_passed: 0, checks_failed: 0 }));
            assert_eq!(g.viewer_state().mass.unwrap().weighed_parts, 0);
            assert!(g.focused_witness.is_none() && g.solve_jobs.is_empty());
            assert!(flag.load(Ordering::Relaxed));
        }
        release.send(()).unwrap();
        task.await.unwrap();
        let mut cancelled = 0;
        while let Ok(event) = events.try_recv() {
            match event {
                EngineEvent::State { state } => {
                    assert!(state.checks.is_empty() && state.overlays.is_empty());
                    assert!(state.parts.iter().all(|part| part.mass_g.is_none()));
                    if matches!(state.build, BuildStatus::Building) {
                        assert!(state.source_fingerprint.is_none());
                    }
                }
                EngineEvent::OverlayReady { .. } => panic!("stale solve was published"),
                EngineEvent::OverlayFailed { job_id, cancelled: true, .. } if job_id == id => cancelled += 1,
                _ => {}
            }
        }
        assert_eq!(cancelled, 1);
        assert!(engine.inner.lock().unwrap().overlays.is_empty());
        settle_analysis(&engine, EvidenceState::Failed);
    }
    // A CLI that never returns a fingerprint gets one retry, never an unverified pass.
    mock_analysis(&engine, None);
    engine.open_sync(file, None);
    settle_analysis(&engine, EvidenceState::Failed);
    {
        let g = engine.inner.lock().unwrap();
        assert_eq!((g.model_checks.finished(), g.model_mass.finished()), (2, 2));
        assert!(g.part_masses.is_empty());
        assert!(g.checks.iter().all(|c| c.status == crate::model_checks::CheckStatus::Warn));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn solve_rejects_disk_edits_even_before_the_watcher_reloads() {
    let dir = std::env::temp_dir().join(format!("ink-engine-dirty-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    std::fs::write(&file, r#"(import "std") (body peg (shape (box 4 4 10)))"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);
    let mut events = engine.events.subscribe();
    let (_, task) = crate::http::start_solve(engine.clone(), "racing", |file| {
        std::fs::write(file, r#"(import "std") (body peg (shape (box 4 4 100)))"#).unwrap();
        Ok(vec![witness_overlay()])
    })
    .unwrap();
    task.await.unwrap();
    let (_, task) = crate::http::start_solve(engine.clone(), "already dirty", |_| panic!("must not solve the changed file")).unwrap();
    task.await.unwrap();
    let errors: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            EngineEvent::OverlayFailed { error, .. } => Some(error),
            _ => None,
        })
        .collect();
    assert_eq!(errors, ["model changed during solve", "model changed before solve"]);
    assert!(engine.inner.lock().unwrap().overlays.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn posted_reports_are_guarded_across_projects_restarts_and_target_changes() {
    let root = std::env::temp_dir().join(format!("ink-engine-reports-{}", uuid::Uuid::new_v4()));
    let a = root.join("a");
    let b = root.join("b");
    for (dir, width) in [(&a, 10), (&b, 20)] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("part.ink"), format!(r#"(import "std") (body bar (shape (box {width} 4 5))) (assembly root (instance bar bar))"#)).unwrap();
    }
    let engine = Engine::with_cache(a.clone(), None, Arc::new(BodyCache::new()));
    let restarted = Engine::with_cache(a.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(a.join("part.ink"), None);
    restarted.open_sync(a.join("part.ink"), None);
    let first = state_json(&engine).await;
    let other = state_json(&restarted).await;
    assert_ne!(first["instanceId"], other["instanceId"]);
    assert_eq!(first["sourceFingerprint"], other["sourceFingerprint"]);
    assert_eq!(first["bundleRevision"], other["bundleRevision"]);
    let switch = serde_json::json!({"project": b, "autoOpen": false});
    let res = crate::http::handle_project(State(engine.clone()), switch.to_string().into()).await;
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    assert!(state_json(&engine).await["sourceFingerprint"].is_null());
    engine.open_sync(b.join("part.ink"), None);
    let second = state_json(&engine).await;
    for (dir, state) in [(&a, &first), (&b, &second)] {
        assert_eq!(state["file"], "part.ink");
        assert_eq!(state["project"], dir.to_string_lossy().as_ref());
        assert_eq!(state["fileAbs"], dir.join("part.ink").to_string_lossy().as_ref());
        assert_eq!(state["target"], "root");
        assert!(state["sourceFingerprint"].is_string());
    }
    assert_ne!(first["sourceFingerprint"], second["sourceFingerprint"]);
    assert_ne!(first["bundleRevision"], second["bundleRevision"]);
    let mut report = serde_json::to_value(witness_overlay()).unwrap();
    for key in ["instanceId", "sourceFingerprint", "bundleRevision"] {
        report[key] = second[key].clone();
    }
    for (key, stale) in
        [("instanceId", other["instanceId"].clone()), ("sourceFingerprint", first["sourceFingerprint"].clone()), ("bundleRevision", first["bundleRevision"].clone())]
    {
        let mut bad = report.clone();
        bad[key] = stale;
        let res = super::post_overlay(&engine, bad.to_string().into()).await;
        assert_eq!(res.status(), axum::http::StatusCode::CONFLICT, "{key}");
        assert!(engine.inner.lock().unwrap().overlays.is_empty());
    }
    let res = super::post_overlay(&engine, report.to_string().into()).await;
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    assert_eq!(engine.inner.lock().unwrap().overlays.len(), 1);
    engine.open_sync(b.join("part.ink"), Some("bar".into()));
    let changed = state_json(&engine).await;
    assert_eq!(changed["target"], "bar");
    assert_eq!(changed["sourceFingerprint"], second["sourceFingerprint"]);
    assert_eq!(changed["overlays"], serde_json::json!([]));
    let res = super::post_overlay(&engine, report.to_string().into()).await;
    assert_eq!(res.status(), axum::http::StatusCode::CONFLICT);
    // A report guarded only by `sourceFingerprint` (no `target` or `bundleRevision`) is also
    // rejected after the target switch, as is a report naming the previous `root` target.
    let mut fp_only = serde_json::to_value(witness_overlay()).unwrap();
    fp_only["sourceFingerprint"] = second["sourceFingerprint"].clone();
    let res = super::post_overlay(&engine, fp_only.to_string().into()).await;
    assert_eq!(res.status(), axum::http::StatusCode::CONFLICT);
    let mut stale_target = fp_only.clone();
    stale_target["target"] = second["target"].clone();
    let res = super::post_overlay(&engine, stale_target.to_string().into()).await;
    assert_eq!(res.status(), axum::http::StatusCode::CONFLICT);
    assert!(engine.inner.lock().unwrap().overlays.is_empty());
    let mut current_target = fp_only;
    current_target["target"] = changed["target"].clone();
    let res = super::post_overlay(&engine, current_target.to_string().into()).await;
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    assert_eq!(engine.inner.lock().unwrap().overlays.len(), 1);
    // An on-disk edit before the watcher reloads must reject a fingerprint-guarded report with 409.
    std::fs::write(b.join("part.ink"), r#"(import "std") (body bar (shape (box 25 4 5))) (assembly root (instance bar bar))"#).unwrap();
    let res = super::post_overlay(&engine, current_target.to_string().into()).await;
    assert_eq!(res.status(), axum::http::StatusCode::CONFLICT);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn snapshot_waits_for_in_flight_build_and_returns_building_status_on_budget_expiry() {
    let dir = std::env::temp_dir().join(format!("ink-engine-snap-wait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("wait.ink");
    std::fs::write(&file, "(import \"std\")\n(body a (shape (box 20 20 10)))\n(body b (shape (sphere 8)))\n(assembly root (instance a a) (instance b b (at (move 30 0 0))))\n")
        .unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();

    // Hold the cold open in flight (Building broadcast, model not yet read) so snapshot arrives mid-build.
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let (b_enter, b_release) = (entered.clone(), release.clone());
    let h = engine.start_open_with_hook(
        file.clone(),
        None,
        Some(Box::new(move || {
            b_enter.wait();
            b_release.wait();
        })),
    );

    tokio::task::spawn_blocking(move || entered.wait()).await.unwrap();
    {
        let g = engine.inner.lock().unwrap();
        assert!(g.loading && matches!(g.build, BuildStatus::Building), "build must be in flight");
        assert_eq!(g.bundle_revision, 0, "nothing is shown while building");
    }

    // 1) With a tiny build_wait_budget, snapshot returns structured ViewerBuildingError instead of a generic timeout.
    {
        let mut g = engine.inner.lock().unwrap();
        g.build_wait_budget = Duration::from_millis(60);
    }
    let err = engine.snapshot(SnapshotRequest::default()).await.expect_err("should report still building");
    let building = err.downcast_ref::<ViewerBuildingError>().expect("must return ViewerBuildingError");
    assert_eq!(building.status, "building");
    assert!(!building.refining);
    assert!(building.elapsed_s >= 1);
    assert!(building.hint.contains("building"), "unexpected hint: {}", building.hint);

    // 2) With normal build_wait_budget, snapshot waits cleanly for the build to finish, then dispatches and completes.
    {
        let mut g = engine.inner.lock().unwrap();
        g.build_wait_budget = Duration::from_secs(30);
    }
    let snap_engine = engine.clone();
    let snap_task = tokio::spawn(async move { snap_engine.snapshot(SnapshotRequest { view: Some(crate::viewer_mcp::ViewPreset::Iso), ..Default::default() }).await });

    // Drain any state events and confirm SnapshotRequest has NOT fired yet while building.
    tokio::time::sleep(Duration::from_millis(40)).await;
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, EngineEvent::SnapshotRequest { .. }), "must not fire SnapshotRequest while the build is in flight");
    }

    // Release the build and join the loader thread.
    release.wait();
    tokio::task::spawn_blocking(move || h.join().unwrap()).await.unwrap();
    let settled_rev = engine.inner.lock().unwrap().bundle_revision;

    // Now receive SnapshotRequest on the viewport event stream and reply with a valid PNG.
    let req_id = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match rx.recv().await.unwrap() {
                EngineEvent::SnapshotRequest { request_id, min_bundle_revision, bundle_url, .. } => {
                    assert_eq!(min_bundle_revision, Some(settled_rev));
                    assert!(bundle_url.is_none());
                    break request_id;
                }
                _ => continue,
            }
        }
    })
    .await
    .expect("expected SnapshotRequest once build settled");

    // A native-size PNG can exceed Axum's default 2 MiB once encoded.
    // Exercise the same method route and body extractor as the live viewport.
    let mut png_bytes = b"\x89PNG\r\n\x1a\nFAKEPNG".to_vec();
    png_bytes.resize(2 * 1024 * 1024, 0);
    let reply = serde_json::json!({
        "requestId": req_id,
        "pngBase64": base64::engine::general_purpose::STANDARD.encode(&png_bytes),
        "width": 640,
        "height": 480,
    });
    let request = axum::http::Request::post("/snapshot-reply").body(axum::body::Body::from(reply.to_string())).unwrap();
    let resp = axum::handler::Handler::call(crate::snapshot_reply(), request, engine.clone()).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);

    let snap = snap_task.await.unwrap().expect("snapshot should succeed once build finishes");
    assert_eq!(snap.png, png_bytes);
    assert_eq!((snap.width, snap.height), (640, 480));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn snapshot_target_and_isolation_serve_target_bundle_without_disturbing_main_scene() {
    let dir = std::env::temp_dir().join(format!("ink-engine-snap-target-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("multi.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n\
         (body base (shape (box 40 40 10)))\n\
         (body carriage (shape (box 20 20 10)))\n\
         (body bracket (shape (box 12 8 6)))\n\
         (assembly root (instance base base) (instance carriage carriage (at (move 0 0 20))))\n\
         (assembly stowed (instance base base) (instance carriage carriage (at (move 0 0 11))) (instance bracket bracket (at (move 15 0 11))))\n",
    )
    .unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();
    engine.open_sync(file.clone(), None);
    let main_rev = engine.inner.lock().unwrap().bundle_revision;
    assert_eq!(engine.inner.lock().unwrap().assembly.parts.len(), 2, "root has 2 parts");

    // Request snapshot of `stowed` with `only` and `hide` while main scene stays on `root`.
    let snap_engine = engine.clone();
    let snap_task = tokio::spawn(async move {
        snap_engine
            .snapshot(SnapshotRequest {
                target: Some("stowed".into()),
                only: Some(vec!["carriage".into(), "bracket".into()]),
                hide: Some(vec!["base".into()]),
                view: Some(crate::viewer_mcp::ViewPreset::Front),
                ..Default::default()
            })
            .await
    });

    let (req_id, bundle_url) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match rx.recv().await.unwrap() {
                EngineEvent::SnapshotRequest { request_id, target, only, hide, bundle_url, min_bundle_revision, .. } => {
                    assert_eq!(target.as_deref(), Some("stowed"));
                    assert_eq!(only, Some(vec!["carriage".into(), "bracket".into()]));
                    assert_eq!(hide, Some(vec!["base".into()]));
                    assert!(min_bundle_revision.is_none());
                    break (request_id, bundle_url.expect("alternate target must supply bundle_url"));
                }
                _ => continue,
            }
        }
    })
    .await
    .expect("expected SnapshotRequest for alternate target");

    assert_eq!(bundle_url, format!("/snapshot-bundle/{req_id}"));
    let bundle_resp = crate::http::handle_snapshot_bundle(State(engine.clone()), Path(req_id.clone())).await;
    assert_eq!(bundle_resp.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(bundle_resp.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..4], b"INKB");
    let (_, _, manifest, _) = ink_viewport::bundle::decode(&bytes).unwrap();
    let insts = manifest["instances"].as_array().unwrap();
    assert_eq!(insts.len(), 3, "stowed target bundle must have 3 instances, got {insts:?}");

    // Main scene must be completely undisturbed.
    {
        let g = engine.inner.lock().unwrap();
        assert_eq!(g.bundle_revision, main_rev);
        assert_eq!(g.assembly.what, "root");
        assert_eq!(g.assembly.parts.len(), 2);
    }

    // Complete the snapshot reply and verify temporary bundle cleanup.
    let reply = serde_json::json!({
        "requestId": req_id,
        "pngBase64": base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nTARGET"),
        "width": 320,
        "height": 240,
    });
    assert_eq!(crate::http::handle_snapshot_reply(State(engine.clone()), axum::body::Bytes::from(reply.to_string())).await.status(), axum::http::StatusCode::OK);
    let snap = snap_task.await.unwrap().expect("target snapshot should succeed");
    assert_eq!((snap.width, snap.height), (320, 240));
    assert_eq!(
        crate::http::handle_snapshot_bundle(State(engine.clone()), Path(req_id)).await.status(),
        axum::http::StatusCode::NOT_FOUND,
        "temporary snapshot bundle must be cleaned up after completion"
    );

    // Opening a specific target (`bracket`) directly via start_open must also load just that body.
    engine.open_sync(file.clone(), Some("bracket".into()));
    let g = engine.inner.lock().unwrap();
    assert_eq!(g.assembly.parts.len(), 1);
    assert_eq!(g.assembly.what, "body bracket");
    drop(g);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn health_and_diagnostics_report_version_paths_catalog_and_build_error() {
    let dir = std::env::temp_dir().join(format!("ink-engine-diag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("catalog/parts")).unwrap();
    std::fs::write(dir.join("catalog/parts/spacer.ink"), "(body spacer (shape (box 5 5 5)))\n").unwrap();
    let bad_file = dir.join("broken.ink");
    std::fs::write(&bad_file, "(body broken (shape (unclosed").unwrap();

    let engine = Engine::with_cache(dir.clone(), Some(dir.join("ink")), Arc::new(BodyCache::new()));
    engine.set_mcp_url("http://127.0.0.1:41234/mcp".into());

    // Trigger a build error so diagnostics captures lastBuildError.
    let e_clone = engine.clone();
    let f_clone = bad_file.clone();
    tokio::task::spawn_blocking(move || e_clone.open_sync(f_clone, None)).await.unwrap();

    let health_res = crate::http::handle_health(State(engine.clone())).await;
    assert_eq!(health_res.status(), axum::http::StatusCode::OK);
    let health: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(health_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(health["engineProtocol"], 1);
    assert_eq!(health["ok"], serde_json::json!(true));
    assert_eq!(health["version"], serde_json::json!(env!("CARGO_PKG_VERSION")));
    assert_eq!(health["buildState"], serde_json::json!("failed"));
    assert!(health["lastBuildError"].as_str().is_some_and(|s| !s.is_empty()), "{health}");

    let diag_res = crate::http::handle_diagnostics(State(engine.clone())).await;
    assert_eq!(diag_res.status(), axum::http::StatusCode::OK);
    let diag: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(diag_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(diag["engineProtocol"], 1);
    assert_eq!(diag["ok"], serde_json::json!(true));
    assert_eq!(diag["version"], serde_json::json!(env!("CARGO_PKG_VERSION")));
    assert!(diag["binaryPath"].is_string(), "{diag}");
    assert_eq!(diag["projectExists"], serde_json::json!(true));
    assert_eq!(diag["build"]["state"], serde_json::json!("failed"));
    assert!(diag["build"]["lastBuildError"].as_str().is_some_and(|s| !s.is_empty()), "{diag}");
    assert_eq!(diag["build"]["bundleRevision"], serde_json::json!(0));
    assert_eq!(diag["build"]["recentCachedModels"], serde_json::json!(0));
    assert_eq!(diag["build"]["reopenedCount"], serde_json::json!(0));
    assert!(diag["catalog"]["catalogPartCount"].as_u64().unwrap_or(0) >= 1, "{diag}");
    assert!(diag["plugins"]["manifests"].is_array(), "{diag}");
    // Must never leak bearer tokens.
    let serialized = diag.to_string();
    assert!(!serialized.contains("apiToken") && !serialized.contains("mcpToken"), "{serialized}");

    // Clean Windows verbatim path helper check.
    assert_eq!(ink_viewport::ink_open::clean_path(std::path::Path::new(r"\\?\C:\Users\Will Smith\proj")), PathBuf::from(r"C:\Users\Will Smith\proj"));
    assert_eq!(ink_viewport::ink_open::clean_path(std::path::Path::new(r"\\?\UNC\srv\share\proj")), PathBuf::from(r"\\srv\share\proj"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_mass_starts_at_the_latest_playhead() {
    use crate::model_mass::ModelMass;

    let (engine, dir, file) = moving_slider();
    let src = std::fs::read_to_string(&file).unwrap().replace("(box 8 8 8)", "(box (+ 8 (/ t 1s)) 8 8)");
    std::fs::write(&file, src).unwrap();
    let _viewer = engine.events.subscribe();
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut g = engine.inner.lock().unwrap();
        g.evidence_defer = Duration::from_secs(60);
        g.model_mass = ModelMass::with_job(
            "test-mass",
            Some(Arc::new(move |ask| {
                tx.send(ask.time).unwrap();
                Box::pin(std::future::pending())
            })),
        );
    }
    engine.open_sync(file, None);
    for t in [0.25, 0.75] {
        engine.report_inspection(crate::viewer_mcp::InspectRequest { t: Some(t), ..Default::default() }).unwrap();
    }
    engine.inner.lock().unwrap().deferred_evidence.as_mut().unwrap().1 = Instant::now();
    engine.poll_background();
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Some(0.75));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A client reads a state's revision from its first bytes, to skip states a slow viewer missed.
#[test]
fn a_state_event_gives_its_revision_before_any_nested_value() {
    let engine = Engine::with_cache(std::env::temp_dir(), None, Arc::new(BodyCache::new()));
    let g = engine.inner.lock().unwrap();
    let event = g.snapshot_dto().sse_event_json();
    let state = event.strip_prefix(r#"{"type":"state","state":{"#).unwrap();
    let before = state.split_once(&format!(r#""revision":{},"#, g.revision)).unwrap().0;
    assert!(!before.contains(['{', '[']), "revision comes too late: {before}");
}

#[tokio::test]
async fn sse_lag_resyncs_to_latest_state_and_midstream_disconnect_is_harmless() {
    let dir = std::env::temp_dir().join(format!("ink-engine-sse-lag-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("box.ink");
    std::fs::write(&file, r#"(import "std") (body b (shape (box 10 10 10))) (assembly root (instance b b))"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file, None);

    let mut slow = tab(&engine).await;
    let transient = tab(&engine).await;
    // Drop one SSE client mid-stream without reading further events.
    drop(transient);

    // Overflow the 64-entry broadcast ring buffer while `slow` is not reading.
    for i in 0..80 {
        let mut g = engine.inner.lock().unwrap();
        g.t = i as f64;
        engine.broadcast_locked(&mut g);
    }
    let expected_rev = engine.inner.lock().unwrap().revision;
    let resynced = next_event(&mut slow).await;
    assert_eq!(resynced["type"], "state");
    assert_eq!(resynced["state"]["revision"], expected_rev, "lagged SSE tab must immediately resync to latest state");
    assert_eq!(resynced["state"]["t"], 79.0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn malformed_http_requests_return_400_without_panicking_or_corrupting_state() {
    let dir = std::env::temp_dir().join(format!("ink-engine-malformed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cube.ink");
    std::fs::write(&file, r#"(import "std") (body c (shape (box 8 8 8))) (assembly root (instance c c))"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file, None);
    let before = state_json(&engine).await;

    let garbage = axum::body::Bytes::from_static(b"\xff\xfe{not json");
    assert_eq!(crate::http::handle_open(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_open(State(engine.clone()), br#"{"file":"   "}"#[..].into()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_project(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_camera(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_camera(State(engine.clone()), br#"{"camera":{"eye":[1,2,3],"target":[1,2,3]}}"#[..].into()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        crate::http::handle_camera(State(engine.clone()), br#"{"camera":{"eye":[10,0,0],"target":[0,0,0],"fov_deg":0}}"#[..].into()).await.status(),
        axum::http::StatusCode::BAD_REQUEST
    );
    assert_eq!(
        crate::http::handle_camera(State(engine.clone()), br#"{"camera":{"eye":[10,0,0],"target":[0,0,0],"fov_deg":180}}"#[..].into()).await.status(),
        axum::http::StatusCode::BAD_REQUEST
    );
    assert_eq!(crate::http::handle_select(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_inspect(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        crate::http::handle_inspect(State(engine.clone()), br#"{"slice":{"origin":[0,0,0],"normal":[0,0,0]}}"#[..].into()).await.status(),
        axum::http::StatusCode::BAD_REQUEST
    );
    assert_eq!(
        crate::http::handle_inspect(State(engine.clone()), br#"{"slice":{"origin":[0,0,0],"normal":[0,0,1]},"clear_slice":true}"#[..].into()).await.status(),
        axum::http::StatusCode::BAD_REQUEST
    );
    assert_eq!(
        crate::http::handle_inspect(State(engine.clone()), br#"{"slice":{"origin":[1e25,0,0],"normal":[0,0,1]}}"#[..].into()).await.status(),
        axum::http::StatusCode::BAD_REQUEST
    );
    assert_eq!(super::post_overlay(&engine, garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(super::post_overlay(&engine, b"INKV\x00\x01corrupt"[..].into()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_command_reply(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_snapshot_reply(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_require(State(engine.clone()), garbage.clone()).await.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(crate::http::handle_solve_overlay(State(engine.clone()), garbage).await.status(), axum::http::StatusCode::BAD_REQUEST);

    assert_eq!(state_json(&engine).await, before, "rejected requests must leave engine state untouched");

    // Valid camera update invalidates cached /state JSON immediately.
    let cam = json!({"camera":{"eye":[0,-60,20],"target":[0,0,0],"fov_deg":35.0}});
    assert_eq!(crate::http::handle_camera(State(engine.clone()), cam.to_string().into()).await.status(), axum::http::StatusCode::OK);
    let after = state_json(&engine).await;
    assert_eq!(after["camera"]["eye"], json!([0.0, -60.0, 20.0]));

    // Cancelled live_state cleans up playhead_reads immediately on drop.
    let (_eng_m, dir_m, file_m) = moving_slider();
    _eng_m.open_sync(file_m, None);
    let _sub = tab(&_eng_m).await;
    {
        let mut fut = _eng_m.live_state(None);
        assert!(futures::poll!(&mut fut).is_pending());
        assert_eq!(_eng_m.inner.lock().unwrap().playhead_reads.len(), 1);
    }
    assert_eq!(_eng_m.inner.lock().unwrap().playhead_reads.len(), 0, "dropping live_state must clean up playhead_reads");

    std::fs::remove_dir_all(dir_m).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn etag_304_and_shared_sse_serialization_work_across_state_bundle_and_overlay() {
    use axum::http::header::{ACCEPT, ETAG, IF_NONE_MATCH};
    use axum::http::{HeaderMap, HeaderValue, StatusCode};

    let dir = std::env::temp_dir().join(format!("ink-engine-etag-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cube.ink");
    std::fs::write(&file, "(import \"std\")\n(body cube (shape (box 10 10 10)))\n(assembly root (instance c cube))\n").unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);

    // 1. GET /state ETag -> 304 on exact & weak match -> 200 with new ETag after camera update.
    let r1 = crate::http::handle_state_with_headers(State(engine.clone()), HeaderMap::new()).await;
    assert_eq!(r1.status(), StatusCode::OK);
    let etag1 = r1.headers().get(ETAG).expect("state ETag").to_str().unwrap().to_string();

    let mut req_headers = HeaderMap::new();
    req_headers.insert(IF_NONE_MATCH, HeaderValue::from_str(&etag1).unwrap());
    let r304 = crate::http::handle_state_with_headers(State(engine.clone()), req_headers).await;
    assert_eq!(r304.status(), StatusCode::NOT_MODIFIED);
    assert!(axum::body::to_bytes(r304.into_body(), usize::MAX).await.unwrap().is_empty());

    let mut weak_headers = HeaderMap::new();
    weak_headers.insert(IF_NONE_MATCH, HeaderValue::from_str(&format!("W/{etag1}")).unwrap());
    assert_eq!(crate::http::handle_state_with_headers(State(engine.clone()), weak_headers).await.status(), StatusCode::NOT_MODIFIED);

    let cam = json!({"camera":{"eye":[0,-50,20],"target":[0,0,0],"fov_deg":35.0}});
    assert_eq!(crate::http::handle_camera(State(engine.clone()), cam.to_string().into()).await.status(), StatusCode::OK);
    let mut stale_headers = HeaderMap::new();
    stale_headers.insert(IF_NONE_MATCH, HeaderValue::from_str(&etag1).unwrap());
    let r2 = crate::http::handle_state_with_headers(State(engine.clone()), stale_headers).await;
    assert_eq!(r2.status(), StatusCode::OK);
    let etag2 = r2.headers().get(ETAG).expect("updated state ETag").to_str().unwrap().to_string();
    assert_ne!(etag1, etag2, "camera update must advance state ETag");

    // 2. GET /bundle ETag -> 304 on match -> 200 after model edit.
    let b1 = crate::http::handle_bundle_with_headers(State(engine.clone()), "/bundle?plain=1".parse().unwrap(), HeaderMap::new()).await;
    assert_eq!(b1.status(), StatusCode::OK);
    assert_eq!(b1.headers().get("access-control-expose-headers").and_then(|v| v.to_str().ok()), Some("x-ink-bundle-revision"));
    let b_etag = b1.headers().get(ETAG).expect("bundle ETag").to_str().unwrap().to_string();

    let mut bh = HeaderMap::new();
    bh.insert(IF_NONE_MATCH, HeaderValue::from_str(&b_etag).unwrap());
    let b304 = crate::http::handle_bundle_with_headers(State(engine.clone()), "/bundle?plain=1".parse().unwrap(), bh.clone()).await;
    assert_eq!(b304.status(), StatusCode::NOT_MODIFIED);
    assert!(axum::body::to_bytes(b304.into_body(), usize::MAX).await.unwrap().is_empty());

    std::fs::write(&file, "(import \"std\")\n(body cube (shape (box 10 10 16)))\n(assembly root (instance c cube))\n").unwrap();
    engine.open_sync(file, None);
    let b2 = crate::http::handle_bundle_with_headers(State(engine.clone()), "/bundle?plain=1".parse().unwrap(), bh).await;
    assert_eq!(b2.status(), StatusCode::OK);
    assert_ne!(b2.headers().get(ETAG).unwrap().to_str().unwrap(), b_etag);

    // 3. GET /overlay/{id} ETag -> 304 on match for both .inkv and JSON -> 200 after upsert.
    let ov = witness_overlay();
    let ov_bytes = ink_viewport::overlay::encode_inkv(&ov).unwrap();
    assert_eq!(super::post_overlay(&engine, ov_bytes.into()).await.status(), StatusCode::OK);
    let o1 = crate::http::handle_get_overlay(State(engine.clone()), Path("verify:clashes".into()), HeaderMap::new()).await;
    assert_eq!(o1.status(), StatusCode::OK);
    let o_etag = o1.headers().get(ETAG).expect("overlay ETag").to_str().unwrap().to_string();
    let mut oh = HeaderMap::new();
    oh.insert(IF_NONE_MATCH, HeaderValue::from_str(&o_etag).unwrap());
    assert_eq!(crate::http::handle_get_overlay(State(engine.clone()), Path("verify:clashes".into()), oh.clone()).await.status(), StatusCode::NOT_MODIFIED);
    // Asking for JSON with the .inkv ETag must return 200 (distinct format tag).
    oh.insert(ACCEPT, HeaderValue::from_static("application/json"));
    let o_json = crate::http::handle_get_overlay(State(engine.clone()), Path("verify:clashes".into()), oh).await;
    assert_eq!(o_json.status(), StatusCode::OK);

    // 4. Shared SSE payload matches serde_json::to_string(&EngineEvent::State) byte-for-byte and
    //    reuses the exact same Arc<String> across subscribers.
    let dto = Arc::new(engine.inner.lock().unwrap().snapshot_dto());
    let expected = serde_json::to_string(&EngineEvent::State { state: dto.clone() }).unwrap();
    let first = dto.sse_event_json();
    let second = dto.sse_event_json();
    assert_eq!(first.as_str(), expected);
    assert!(Arc::ptr_eq(&first, &second), "multiple SSE subscribers must share one serialized payload");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn overlay_upload_cannot_follow_a_model_switch() {
    use axum::body::{Body, Bytes};
    use axum::handler::Handler;
    use axum::http::{Request, StatusCode};

    let (engine, dir, file) = moving_slider();
    engine.open_sync(file.clone(), None);
    let (tx, rx) = tokio::sync::oneshot::channel::<Bytes>();
    let body = Body::from_stream(futures::stream::once(rx));
    let request = Request::post("/overlay").body(body).unwrap();
    let upload = crate::http::handle_post_overlay.call(request, engine.clone());
    tokio::pin!(upload);
    assert!(futures::poll!(&mut upload).is_pending());
    engine.open_sync(file, Some("knob".into()));
    assert_eq!(engine.inner.lock().unwrap().assembly.what, "body knob");
    tx.send(ink_viewport::overlay::encode_inkv(&witness_overlay()).unwrap().into()).unwrap();
    assert_eq!(upload.await.status(), StatusCode::CONFLICT);
    assert!(engine.inner.lock().unwrap().overlays.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn snapshot_reply_expires_when_the_viewer_switches_model() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file.clone(), None);
    let mut events = engine.events.subscribe();
    let mut capture = engine.snapshot(SnapshotRequest::default());
    assert!(futures::poll!(&mut capture).is_pending());
    let EngineEvent::SnapshotRequest { request_id, .. } = events.try_recv().unwrap() else { panic!("expected snapshot") };
    engine.open_sync(file, Some("knob".into()));
    let reply = json!({"requestId":request_id,"pngBase64":"YWJj"});
    let response = crate::http::handle_snapshot_reply(State(engine.clone()), reply.to_string().into()).await;
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
    assert!(capture.await.is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn invalid_camera_reply_does_not_consume_the_pending_command() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let mut events = engine.events.subscribe();
    let mut call = engine.camera(CameraRequest { focus: Some("carriage".into()), ..Default::default() });
    assert!(futures::poll!(&mut call).is_pending());
    let event = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    let mut reply = json!({"kind":"camera","camera":{"eye":[1,1,1],"target":[1,1,1],"fov_deg":35}});
    assert_eq!(command_reply(&engine, &event, reply.clone()).await, axum::http::StatusCode::BAD_REQUEST);
    reply["camera"]["eye"] = json!([10, 10, 10]);
    reply["camera"]["fov_deg"] = json!(180);
    assert_eq!(command_reply(&engine, &event, reply.clone()).await, axum::http::StatusCode::BAD_REQUEST);
    assert!(engine.state().await.unwrap().camera.is_none());
    reply["camera"]["fov_deg"] = json!(35);
    assert!(command_reply(&engine, &event, reply).await.is_success());
    assert_eq!(call.await.unwrap().unwrap().eye, [10.; 3]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn polling_promotes_no_op_saves_without_reloading() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file.clone(), None);
    let original = std::fs::read(&file).unwrap();
    let old = ink_viewport::viewer::watch::stamp(&file);
    let tmp = dir.join("copy.ink");
    std::fs::write(&tmp, &original).unwrap();
    std::fs::File::options().write(true).open(&tmp).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
    std::fs::rename(tmp, &file).unwrap();
    let new = ink_viewport::viewer::watch::stamp(&file);
    assert_ne!(new, old);
    assert!(engine.dirty_stamps().is_empty());
    let g = engine.inner.lock().unwrap();
    let entry = g.watched.iter().find(|(path, ..)| path == &file).unwrap();
    assert_eq!(entry.1, ink_viewport::viewer::watch::Loaded::Verified(new));
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn inspection_reads_overlays_only_from_the_project() {
    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let project = dir.join("project");
    std::fs::create_dir(&project).unwrap();
    engine.inner.lock().unwrap().project = project.clone();
    let outside = dir.join("outside.inkv");
    std::fs::write(&outside, ink_viewport::overlay::encode_inkv(&witness_overlay()).unwrap()).unwrap();
    let inspect = |path: &str| crate::http::handle_inspect(State(engine.clone()), json!({"overlay_path":path}).to_string().into());
    assert_eq!(inspect("../outside.inkv").await.status(), axum::http::StatusCode::BAD_REQUEST);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, project.join("alias.inkv")).unwrap();
        assert_eq!(inspect("alias.inkv").await.status(), axum::http::StatusCode::BAD_REQUEST);
    }
    assert!(engine.inner.lock().unwrap().overlays.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn body_limits_and_invalid_delta_queries_preserve_the_scene() {
    use axum::body::Body;
    use axum::handler::Handler;
    use axum::http::{Request, StatusCode};

    let (engine, dir, file) = moving_slider();
    engine.open_sync(file, None);
    let before = state_json(&engine).await;
    let too_large = |path: &str, mib: usize| Request::post(path).body(Body::from(vec![0u8; mib * 1024 * 1024 + 1])).unwrap();
    let upload = crate::http::handle_post_overlay.call(too_large("/overlay", 2), engine.clone()).await;
    assert_eq!(upload.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let reply = crate::snapshot_reply().call(too_large("/snapshot-reply", 24), engine.clone()).await;
    assert_eq!(reply.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let bundle = crate::http::handle_bundle(State(engine.clone()), "/bundle?base=NaN&plain=NaN".parse().unwrap()).await;
    assert_eq!(bundle.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(bundle.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..4], b"INKB");
    assert_eq!(state_json(&engine).await, before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn unicode_verbatim_paths_are_handled_without_splitting_characters() {
    let (engine, dir, _) = moving_slider();
    let file = "//?/C:/模型.ink";
    assert_eq!(engine.resolve_path(file), PathBuf::from("C:/模型.ink"));
    let project = json!({"project":"//?/C:/模型-missing-ink-project"});
    let response = crate::http::handle_project(State(engine), project.to_string().into()).await;
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    std::fs::remove_dir_all(dir).unwrap();
}

pub(super) fn sliders() -> (Engine, PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("ink-engine-params-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("plate.ink");
    std::fs::write(&file, sliders_model("lift", 2)).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    (engine, dir, file)
}

pub(super) fn sliders_model(lift: &str, peg: u32) -> String {
    format!(
        "(import \"std\")\n(param wall 4 (limits 2 8))\n(param {lift} 0 (limits 0 20))\n(param n 2)\n\
         (body plate (shape (box 20 20 wall)))\n(body peg (shape (box {peg} {peg} {peg})))\n\
         (assembly root (instance p plate) (instance q peg (at (move 0 0 (+ 12 {lift}))))\n  (for i (range n) (instance r-$i peg (at (move (* 5 i) 30 0)))))\n"
    )
}

pub(super) async fn post(
    handler: impl AsyncFnOnce(State<Engine>, axum::body::Bytes) -> axum::response::Response,
    engine: &Engine,
    body: serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    let res = handler(State(engine.clone()), body.to_string().into()).await;
    let status = res.status();
    (status, serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap())
}

#[tokio::test]
async fn params_open_the_file_at_the_values_given_and_back_at_once() {
    let (engine, dir, file) = sliders();
    let params = async |body: serde_json::Value| post(crate::http::handle_params, &engine, body).await;
    let (status, refused) = params(json!({"values": {"wall": 6}})).await;
    assert_eq!((status, &refused["error"]), (axum::http::StatusCode::CONFLICT, &json!("no model is open: open one first")));
    engine.open_sync(file.clone(), None);
    let own = state_json(&engine).await;
    assert!(own.get("params").is_none() && own.get("sweep").is_none() && own.get("droppedParams").is_none(), "{own}");
    let own_bundle = engine.inner.lock().unwrap().shown.clone().unwrap().whole().unwrap();
    let depth = |s: &serde_json::Value| s["bounds"]["lo"][2].as_f64().unwrap();

    let (status, answer) = params(json!({"values": {"wall": 6}, "settle": true})).await;
    assert_eq!((status, &answer["params"]), (axum::http::StatusCode::OK, &json!({"wall": 6.0})));
    engine.wait_for_build().await.unwrap();
    let thick = state_json(&engine).await;
    assert_eq!(thick["params"], json!({"wall": 6.0}));
    assert!(thick["bundleRevision"].as_u64() > own["bundleRevision"].as_u64());
    assert!(depth(&thick) < depth(&own), "the plate deeper: {} {}", depth(&own), depth(&thick));
    assert!(engine.inner.lock().unwrap().viewer_state().notes.iter().any(|n| n.contains("previews values the file does not say: wall = 6")));

    // A value read at load (a count) is read as given; the last one asked wins.
    assert_eq!(params(json!({"values": {"wall": 3}})).await.0, axum::http::StatusCode::OK);
    assert_eq!(params(json!({"values": {"wall": 7, "n": 3}})).await.0, axum::http::StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    let three = state_json(&engine).await;
    assert_eq!(three["params"], json!({"n": 3.0, "wall": 7.0}));
    assert_eq!(three["parts"].as_array().unwrap().len(), own["parts"].as_array().unwrap().len() + 1);
    let given = |params: &[(&str, f64)]| crate::load::OpenInputs { params: params.iter().map(|(k, v)| (k.to_string(), *v)).collect(), ..Default::default() }.key();
    let shown = engine.inner.lock().unwrap().shown.clone().unwrap().whole().unwrap();
    let kept = |params: &[(&str, f64)]| engine.inner.lock().unwrap().recent.get(&file, None, &given(params)).map(|l| l.shown.whole().unwrap());
    assert!(kept(&[("wall", 7.0), ("n", 3.0)]).is_some_and(|b| b == shown), "the open shown is the last one asked");
    assert!(kept(&[("wall", 6.0)]).is_some_and(|b| b != shown) && shown != own_bundle);

    // Back to the file's values: shown again from Recent, not loaded.
    let reopened = engine.inner.lock().unwrap().reopened;
    let (status, back) = params(json!({"values": {}})).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(back.get("params").is_none(), "{back}");
    {
        let g = engine.inner.lock().unwrap();
        assert_eq!((g.reopened, g.loading), (reopened + 1, false), "a Recent hit, at once");
        assert!(g.shown.clone().unwrap().whole().unwrap() == own_bundle, "the file's own picture again");
    }

    for (body, want) in [
        (json!({"values": {"wall": 5}, "units": {"wall": "in"}}), "param wall: 'in' is not the canonical unit of a length, mm: a value is given in it"),
        (json!({"values": {}, "units": {"wall": "mm"}}), "units names wall, which values gives no value"),
        (json!({"values": {"wall": "5"}}), "invalid JSON"),
    ] {
        let (status, e) = params(body.clone()).await;
        assert!(status == axum::http::StatusCode::BAD_REQUEST && e["error"].as_str().is_some_and(|e| e.contains(want)), "{body}: {status} {e}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn reset_after_more_previews_than_recent_holds_is_still_a_recent_hit() {
    let (engine, dir, file) = sliders();
    engine.open_sync(file.clone(), None);
    let own_bundle = engine.inner.lock().unwrap().shown.clone().unwrap().whole().unwrap();
    let params = async |body: serde_json::Value| post(crate::http::handle_params, &engine, body).await;
    // A long session across two sliders and a sweep: far more distinct opens than Recent keeps.
    for values in [json!({"wall": 3}), json!({"wall": 5}), json!({"wall": 6, "lift": 4}), json!({"lift": 9}), json!({"wall": 7}), json!({"wall": 7, "lift": 2})] {
        assert_eq!(params(json!({"values": values, "settle": true})).await.0, axum::http::StatusCode::OK);
        engine.wait_for_build().await.unwrap();
    }
    assert_eq!(post(crate::http::handle_arm_sweep, &engine, json!({"name": "lift", "lo": 0, "hi": 20})).await.0, axum::http::StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    assert_eq!(engine.inner.lock().unwrap().recent.len(), 4, "Recent stays bounded");

    let reopened = engine.inner.lock().unwrap().reopened;
    let (status, back) = params(json!({"values": {}, "settle": true})).await;
    assert!(status == axum::http::StatusCode::OK && back.get("params").is_none() && back.get("sweep").is_none(), "{back}");
    let g = engine.inner.lock().unwrap();
    assert_eq!((g.reopened, g.loading), (reopened + 1, false), "Reset is a Recent hit, at once");
    assert!(g.shown.clone().unwrap().whole().unwrap() == own_bundle, "the file's own picture again");
    drop(g);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_param_swept_is_the_timeline_until_disarmed_or_edited() {
    let (engine, dir, file) = sliders();
    engine.open_sync(file.clone(), None);
    let params = async |body: serde_json::Value| post(crate::http::handle_params, &engine, body).await;
    let arm = async |body: serde_json::Value| post(crate::http::handle_arm_sweep, &engine, body).await;
    assert_eq!(params(json!({"values": {"wall": 6}})).await.0, axum::http::StatusCode::OK);
    engine.wait_for_build().await.unwrap();

    // A count read at load is no timeline: the engine says so, and draws the file as it was.
    let (status, refused) = arm(json!({"name": "n", "lo": 1, "hi": 5})).await;
    assert_eq!((status, &refused["fallback"]), (axum::http::StatusCode::CONFLICT, &json!("rebuild")), "{refused}");
    assert!(refused["why"].as_str().is_some_and(|w| w.starts_with("sweep: 'n' is read at load (") && w.contains("plate.ink:7")), "{refused}");
    engine.wait_for_build().await.unwrap();
    let after = state_json(&engine).await;
    assert!(after.get("sweep").is_none() && after["build"]["state"] == "ok", "{after}");
    assert_eq!(after["params"], json!({"wall": 6.0}));

    // The wall is: a shape alone changes over the timeline.
    assert_eq!(arm(json!({"name": "wall", "lo": 2, "hi": 8})).await.0, axum::http::StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    let walled = state_json(&engine).await;
    assert_eq!((&walled["sweep"]["name"], &walled["timeSpan"], &walled["t"]), (&json!("wall"), &json!([0.0, 1.0]), &json!(4.0 / 6.0)), "{walled}");
    assert!(engine.inner.lock().unwrap().shown.clone().unwrap().shape_reads_time());

    // The lift is: the timeline runs over it, the peg rising with the playhead.
    let (status, armed) = arm(json!({"name": "lift", "lo": 0, "hi": 20, "value": 5})).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{armed}");
    engine.wait_for_build().await.unwrap();
    let swept = state_json(&engine).await;
    assert_eq!(swept["sweep"], json!({"name": "lift", "lo": 0.0, "hi": 20.0, "t": 0.0}));
    assert_eq!((&swept["timeSpan"], &swept["t"], &swept["params"]), (&json!([0.0, 1.0]), &json!(0.25), &json!({"wall": 6.0})));
    let table = engine.inner.lock().unwrap().shown.clone().unwrap().motion().cloned().expect("the peg moves over the sweep");
    let rise = |u: f64| table.at(u).1[1][11];
    assert!((rise(0.0) - 12.0).abs() < 0.01 && (rise(1.0) - 32.0).abs() < 0.01 && (rise(0.25) - 17.0).abs() < 0.01, "{} {} {}", rise(0.0), rise(0.25), rise(1.0));

    // Arming it again is a Recent hit; disarming draws the file's own timeline again.
    let disarm = async || {
        let res = crate::http::handle_disarm_sweep(State(engine.clone()), axum::body::Bytes::new()).await;
        assert_eq!(res.status(), axum::http::StatusCode::OK);
    };
    disarm().await;
    engine.wait_for_build().await.unwrap();
    let plain = state_json(&engine).await;
    assert!(plain.get("sweep").is_none() && plain["timeSpan"] == json!([0.0, 0.0]) && plain["t"] == json!(0.0), "{plain}");
    let reopened = engine.inner.lock().unwrap().reopened;
    assert_eq!(arm(json!({"name": "lift", "lo": 0, "hi": 20})).await.0, axum::http::StatusCode::OK);
    assert_eq!(engine.inner.lock().unwrap().reopened, reopened + 1, "the armed open kept");

    // An edit drops the sweep and keeps the values; one that renames a param drops its value.
    std::fs::write(&file, sliders_model("lift", 3)).unwrap();
    let load_gen = engine.inner.lock().unwrap().load_gen;
    engine.start_reload(file.clone(), None, load_gen);
    engine.wait_for_build().await.unwrap();
    let edited = state_json(&engine).await;
    assert!(edited.get("sweep").is_none() && edited["params"] == json!({"wall": 6.0}), "{edited}");
    assert_eq!(params(json!({"values": {"wall": 6, "lift": 4}})).await.0, axum::http::StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    std::fs::write(&file, sliders_model("raise", 3)).unwrap();
    let load_gen = engine.inner.lock().unwrap().load_gen;
    engine.start_reload(file.clone(), None, load_gen);
    engine.wait_for_build().await.unwrap();
    let renamed = state_json(&engine).await;
    assert_eq!((&renamed["build"]["state"], &renamed["params"]), (&json!("ok"), &json!({"wall": 6.0})), "{renamed}");
    let dropped = renamed["droppedParams"].as_array().unwrap();
    assert!(dropped.len() == 1 && dropped[0]["name"] == "lift" && dropped[0]["reason"].as_str().unwrap().contains("unknown param 'lift'"), "{dropped:?}");
    // A value beyond its limits is dropped as well, and said why.
    assert_eq!(params(json!({"values": {"wall": 9}})).await.0, axum::http::StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    let beyond = state_json(&engine).await;
    assert!(beyond.get("params").is_none() && beyond["droppedParams"][0]["reason"].as_str().unwrap().contains("'wall' is (limits 2 8)"), "{beyond}");
    let _ = std::fs::remove_dir_all(dir);
}
