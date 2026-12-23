use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::common::client_side_sse::NeverRetry;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};

use super::*;

const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
    0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D,
    0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[derive(Default)]
struct FakeViewer {
    state: Mutex<Option<ViewerState>>,
    calls: Mutex<Vec<String>>,
    camera_origins: Mutex<Vec<(Option<String>, Option<String>)>>,
    stalled_state: Option<Arc<tokio::sync::Notify>>,
    building_snapshot: Mutex<Option<ViewerBuildingError>>,
}

fn initial_state() -> ViewerState {
    ViewerState {
        file: Some("robot.ink".into()),
        target: Some("Arm".into()),
        focus: None,
        subsystems: vec!["drivetrain".into(), "gripper".into()],
        camera: Some(CameraPose { eye: [100.0, 100.0, 100.0], target: [0.0; 3], up: [0.0, 0.0, 1.0], projection: Projection::Perspective, fov_deg: Some(45.0) }),
        playing: None,
        t: 0.0,
        time_span: Some([0.0, 3.0]),
        slice: None,
        forces_shown: false,
        ghosting: false,
        colored_parts: 0,
        build: BuildStatus::Ok { checks_passed: 12, checks_failed: 1 },
        selection: Some(Selection {
            part: "bracket_l".into(),
            subsystem: Some("gripper".into()),
            point: Some([12.5, 0.0, 40.0]),
            normal: Some([0.0, 0.0, 1.0]),
            ..Default::default()
        }),
        products: Vec::new(),
        mass: None,
        overlays: Vec::new(),
        notes: Vec::new(),
    }
}

impl FakeViewer {
    fn new() -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(Some(initial_state())), ..Self::default() })
    }
    fn stalling_on_state(started: Arc<tokio::sync::Notify>) -> Arc<Self> {
        Arc::new(Self { stalled_state: Some(started), ..Self::default() })
    }
    fn set_building_snapshot(&self, err: Option<ViewerBuildingError>) {
        *self.building_snapshot.lock().unwrap() = err;
    }
    fn log(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
    fn get(&self) -> ViewerState {
        self.state.lock().unwrap().clone().unwrap()
    }
}

#[async_trait]
impl ViewerController for FakeViewer {
    async fn state(&self) -> anyhow::Result<ViewerState> {
        if let Some(started) = &self.stalled_state {
            started.notify_one();
            std::future::pending::<()>().await;
        }
        self.log("state".into());
        Ok(self.get())
    }
    async fn snapshot(&self, req: SnapshotRequest) -> anyhow::Result<Snapshot> {
        self.log(format!("snapshot {}", serde_json::to_string(&req)?));
        if let Some(err) = self.building_snapshot.lock().unwrap().clone() {
            return Err(err.into());
        }
        Ok(Snapshot { png: PNG_1X1.to_vec(), width: 1, height: 1 })
    }
    async fn camera(&self, req: CameraRequest) -> anyhow::Result<Option<CameraPose>> {
        self.log(format!("camera {}", serde_json::to_string(&req)?));
        self.camera_origins.lock().unwrap().push((req.focus.clone(), req.origin.clone()));
        let mut s = self.get();
        if let Some(f) = &req.focus {
            anyhow::ensure!(s.subsystems.contains(f), "no part or subsystem named {f}");
            s.focus = Some(f.clone());
            s.camera.as_mut().unwrap().target = [1.0, 2.0, 3.0];
        }
        if req.pose.is_some() {
            s.camera = req.pose.clone();
        }
        *self.state.lock().unwrap() = Some(s);
        Ok(req.pose)
    }
    async fn playback(&self, action: PlaybackAction, origin: Option<String>) -> anyhow::Result<Option<f64>> {
        self.log(format!("playback {action:?} {origin:?}"));
        Ok(None)
    }
    async fn inspect(&self, req: InspectRequest) -> anyhow::Result<ViewerState> {
        self.log(format!("inspect {} {:?}", serde_json::to_string(&req)?, req.origin));
        let mut s = self.get();
        if let Some(t) = req.t {
            s.t = t;
        }
        if req.slice.is_some() {
            s.slice = req.slice;
        }
        if req.clear_slice == Some(true) {
            s.slice = None;
        }
        if let Some(f) = req.forces {
            s.forces_shown = f;
        }
        if let Some(g) = req.ghost {
            s.ghosting = g;
        }
        *self.state.lock().unwrap() = Some(s.clone());
        Ok(s)
    }
    async fn open(&self, req: OpenRequest) -> anyhow::Result<ViewerState> {
        self.log(format!("open {}", serde_json::to_string(&req)?));
        anyhow::ensure!(req.file.ends_with(".ink"), "not an .ink file: {}", req.file);
        let mut s = self.get();
        s.file = Some(req.file);
        s.target = req.target;
        s.build = BuildStatus::Building;
        *self.state.lock().unwrap() = Some(s.clone());
        Ok(s)
    }
}

async fn connect_as(url: &str, token: Option<&str>, thread: Option<&str>) -> anyhow::Result<RunningService<RoleClient, ()>> {
    let mut config = StreamableHttpClientTransportConfig::with_uri(url.to_string());
    config.retry_config = Arc::new(NeverRetry::default());
    if let Some(t) = token {
        config = config.auth_header(t.to_string());
    }
    if let Some(thread) = thread {
        config.custom_headers.insert(ORIGIN_HEADER.parse().unwrap(), thread.parse().unwrap());
    }
    Ok(().serve(StreamableHttpClientTransport::from_config(config)).await?)
}

async fn connect(url: &str, token: Option<&str>) -> anyhow::Result<RunningService<RoleClient, ()>> {
    connect_as(url, token, None).await
}

async fn call(client: &RunningService<RoleClient, ()>, tool: &'static str, args: Value) -> CallToolResult {
    let params = CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone());
    client.call_tool(params).await.expect(tool)
}

fn json_of(r: &CallToolResult) -> Value {
    assert_ne!(r.is_error, Some(true), "{r:?}");
    serde_json::from_str(&r.content[0].as_text().unwrap().text).unwrap()
}

#[tokio::test]
async fn all_viewer_tools_round_trip() {
    let viewer = FakeViewer::new();
    let server = ViewerMcpServer::start(viewer.clone()).await.unwrap();
    let client = connect(server.url(), Some(server.token())).await.unwrap();

    let mut tools: Vec<String> = client.list_all_tools().await.unwrap().into_iter().map(|t| t.name.to_string()).collect();
    tools.sort();
    assert_eq!(tools, ["viewer_camera", "viewer_inspect", "viewer_open", "viewer_playback", "viewer_snapshot", "viewer_state"]);

    let state = json_of(&call(&client, "viewer_state", json!({})).await);
    assert_eq!(state, serde_json::to_value(initial_state()).unwrap());
    assert_eq!(state["selection"]["part"], "bracket_l");
    assert_eq!(state["build"]["state"], "ok");

    assert_eq!(state["time_span"], json!([0.0, 3.0]));
    for (action, expected) in [("play", "Play"), ("pause", "Pause"), ("restart", "Restart")] {
        let reply = json_of(&call(&client, "viewer_playback", json!({"action":action})).await);
        assert_eq!(reply, json!({"dispatched":action}));
        assert_eq!(viewer.calls.lock().unwrap().last().unwrap(), &format!("playback {expected} None"));
    }
    let before = viewer.calls.lock().unwrap().len();
    for args in [json!({"action":"toggle"}), json!({"action":"play","origin":"other-thread"})] {
        let bad = CallToolRequestParams::new("viewer_playback").with_arguments(args.as_object().unwrap().clone());
        assert!(client.call_tool(bad).await.map_or(true, |reply| reply.is_error == Some(true)));
    }
    assert_eq!(viewer.calls.lock().unwrap().len(), before);

    let snap = call(&client, "viewer_snapshot", json!({"view": "top", "t": 2.5, "width": 640, "target": "stowed", "only": ["robot/carriage"], "hide": ["robot/bumpers"]})).await;
    assert_ne!(snap.is_error, Some(true));
    let image = snap.content[0].as_image().expect("an image block");
    assert_eq!(image.mime_type, "image/png");
    let png = base64::engine::general_purpose::STANDARD.decode(&image.data).unwrap();
    assert_eq!(png, PNG_1X1);
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let logged = viewer.calls.lock().unwrap().last().cloned().unwrap();
    let req: SnapshotRequest = serde_json::from_str(logged.strip_prefix("snapshot ").unwrap()).unwrap();
    assert_eq!(req.view, Some(ViewPreset::Top));
    assert_eq!(req.t, Some(2.5));
    assert_eq!(req.width, Some(640));
    assert_eq!(req.target.as_deref(), Some("stowed"));
    assert_eq!(req.only, Some(vec!["robot/carriage".into()]));
    assert_eq!(req.hide, Some(vec!["robot/bumpers".into()]));

    viewer.set_building_snapshot(Some(ViewerBuildingError::new(42, Some("elevator.ink".into()), Some("root".into()), false)));
    let building_res = call(&client, "viewer_snapshot", json!({})).await;
    assert_ne!(building_res.is_error, Some(true), "building status must not be surfaced as an opaque tool error");
    let building_json = json_of(&building_res);
    assert_eq!(building_json["status"], "building");
    assert_eq!(building_json["elapsed_s"], 42);
    assert_eq!(building_json["file"], "elevator.ink");
    assert!(building_json["hint"].as_str().unwrap().contains("Retry viewer_snapshot"));
    viewer.set_building_snapshot(None);

    let cam = json_of(&call(&client, "viewer_camera", json!({"focus": "drivetrain"})).await);
    assert_eq!(cam, Value::Null);
    let after_focus = json_of(&call(&client, "viewer_state", json!({})).await);
    assert_eq!(after_focus["camera"]["target"], json!([1.0, 2.0, 3.0]));
    assert_eq!(json_of(&call(&client, "viewer_camera", json!({"view": "top"})).await), Value::Null);
    let cam = json_of(&call(&client, "viewer_camera", json!({"pose": {"eye": [0, -50, 0], "target": [0, 0, 0]}})).await);
    assert_eq!(cam["up"], json!([0.0, 0.0, 1.0]));
    assert_eq!(cam["projection"], "perspective");
    let bad = call(&client, "viewer_camera", json!({"focus": "wings"})).await;
    assert_eq!(bad.is_error, Some(true));
    assert!(bad.content[0].as_text().unwrap().text.contains("no part or subsystem named wings"));

    let s = json_of(
        &call(&client, "viewer_inspect", json!({"t": 1.5, "slice": {"origin": [0, 0, 10], "normal": [0, 0, 1]}, "forces": true, "ghost": true, "keep": ["gripper"]})).await,
    );
    assert_eq!(s["t"], 1.5);
    assert_eq!(s["slice"]["normal"], json!([0.0, 0.0, 1.0]));
    assert_eq!(s["forces_shown"], true);
    assert_eq!(s["ghosting"], true);
    assert_eq!(s["focus"], "drivetrain");
    let s = json_of(&call(&client, "viewer_inspect", json!({"clear_slice": true})).await);
    assert_eq!(s["slice"], Value::Null);
    assert_eq!(s["t"], 1.5);

    let s = json_of(&call(&client, "viewer_open", json!({"file": "gearbox.ink", "target": "Stage2"})).await);
    assert_eq!(s["file"], "gearbox.ink");
    assert_eq!(s["target"], "Stage2");
    assert_eq!(s["build"]["state"], "building");
    let alias = json_of(&call(&client, "viewer_open", json!({"path": "gearbox.ink"})).await);
    assert_eq!(alias["file"], "gearbox.ink");
    let bad = call(&client, "viewer_open", json!({"file": "notes.txt"})).await;
    assert_eq!(bad.is_error, Some(true));

    let calls_before = viewer.calls.lock().unwrap().len();
    let params = CallToolRequestParams::new("viewer_open").with_arguments(Default::default());
    let r = client.call_tool(params).await;
    assert!(r.as_ref().map_or(true, |r| r.is_error == Some(true)), "{r:?}");
    assert_eq!(viewer.calls.lock().unwrap().len(), calls_before);

    client.cancel().await.unwrap();
}

#[tokio::test]
async fn older_clients_do_not_get_an_expiring_session() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let server = ViewerMcpServer::start(FakeViewer::new()).await.unwrap();
    let address = server.url().strip_prefix("http://").unwrap().strip_suffix("/mcp").unwrap();
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}
    }})
    .to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{init}",
        server.token(),
        init.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200") && response.contains("serverInfo"), "{response}");
    assert!(!response.to_ascii_lowercase().contains("mcp-session-id:"));
}

#[tokio::test]
async fn the_token_is_required() {
    let server = ViewerMcpServer::start(FakeViewer::new()).await.unwrap();
    assert!(server.url().starts_with("http://127.0.0.1:"));
    assert!(connect(server.url(), None).await.is_err());
    assert!(connect(server.url(), Some("wrong")).await.is_err());
    assert!(connect(server.url(), Some(server.token())).await.is_ok());
}

#[tokio::test]
async fn dropping_the_server_closes_the_listener_and_cancels_in_flight_tools() {
    let started = Arc::new(tokio::sync::Notify::new());
    let viewer = FakeViewer::stalling_on_state(started.clone());
    let viewer_lifetime = Arc::downgrade(&viewer);
    let server = ViewerMcpServer::start(viewer).await.unwrap();
    let address = server.url().strip_prefix("http://").unwrap().strip_suffix("/mcp").unwrap().to_owned();
    let client = connect(server.url(), Some(server.token())).await.unwrap();
    let call = tokio::spawn(async move { client.call_tool(CallToolRequestParams::new("viewer_state")).await });
    let deadline = Duration::from_secs(3);
    tokio::time::timeout(deadline, started.notified()).await.unwrap();

    drop(server);
    let result = tokio::time::timeout(deadline, call).await.unwrap().unwrap();
    assert!(result.is_err() || result.unwrap().is_error == Some(true));
    tokio::time::timeout(deadline, async {
        while viewer_lifetime.upgrade().is_some() || tokio::net::TcpStream::connect(&address).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("viewer sessions and listener should be released on drop");
}

/// Two bot threads and an outside app share one viewer server and token. Camera and playback calls must
/// carry the thread its own connection named, even when the calls overlap, and a tool argument
/// cannot forge it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn camera_calls_carry_the_calling_threads_origin() {
    let viewer = FakeViewer::new();
    let server = ViewerMcpServer::start(viewer.clone()).await.unwrap();
    let token = server.token().to_string();
    let a = Arc::new(connect_as(server.url(), Some(&token), Some("thread-a")).await.unwrap());
    let b = Arc::new(connect_as(server.url(), Some(&token), Some("thread-b")).await.unwrap());
    let outside = connect_as(server.url(), Some(&token), None).await.unwrap();
    let delegated = format!("thread:delegated-task:command%3Amcp%3A{}%3Adelegate-task%3A{}", uuid::Uuid::nil(), uuid::Uuid::nil());
    let child = connect_as(server.url(), Some(&token), Some(&delegated)).await.unwrap();
    json_of(&call(&child, "viewer_playback", json!({"action":"pause"})).await);
    assert_eq!(viewer.calls.lock().unwrap().last().unwrap(), &format!("playback Pause Some({delegated:?})"));

    let tools = a.list_all_tools().await.unwrap();
    for name in ["viewer_camera", "viewer_playback", "viewer_inspect"] {
        let schema = tools.iter().find(|t| t.name == name).unwrap();
        // A slice plane has a geometric origin. The caller identity must never be a top-level argument.
        let fields = schema.input_schema.get("properties").unwrap().as_object().unwrap();
        assert!(!fields.contains_key("origin"), "{name} must take its caller only from the connection");
    }
    json_of(&call(&a, "viewer_inspect", json!({"t":0,"origin":"other-thread"})).await);
    assert!(viewer.calls.lock().unwrap().last().unwrap().ends_with(r#"Some("thread-a")"#));
    json_of(&call(&b, "viewer_playback", json!({"action":"pause"})).await);
    assert_eq!(viewer.calls.lock().unwrap().last().unwrap(), r#"playback Pause Some("thread-b")"#);

    json_of(&call(&a, "viewer_camera", json!({"focus": "gripper"})).await);
    json_of(&call(&b, "viewer_camera", json!({"focus": "drivetrain", "origin": "thread-a"})).await);
    json_of(&call(&outside, "viewer_camera", json!({"focus": "gripper", "origin": "thread-a"})).await);
    let seen = std::mem::take(&mut *viewer.camera_origins.lock().unwrap());
    let some = |f: &str, o: Option<&str>| (Some(f.to_string()), o.map(str::to_string));
    assert_eq!(seen, [some("gripper", Some("thread-a")), some("drivetrain", Some("thread-b")), some("gripper", None)]);

    // Overlapping calls from both threads never trade labels.
    let mut set = tokio::task::JoinSet::new();
    for i in 0..40 {
        let (client, focus) = if i % 2 == 0 { (a.clone(), "gripper") } else { (b.clone(), "drivetrain") };
        set.spawn(async move { json_of(&call(&client, "viewer_camera", json!({"focus": focus})).await) });
    }
    while let Some(done) = set.join_next().await {
        done.unwrap();
    }
    let seen = viewer.camera_origins.lock().unwrap().clone();
    assert_eq!(seen.len(), 40);
    for (focus, origin) in seen {
        let want = if focus.as_deref() == Some("gripper") { "thread-a" } else { "thread-b" };
        assert_eq!(origin.as_deref(), Some(want));
    }
}

#[tokio::test]
async fn a_stalled_viewer_returns_a_tool_error_at_the_deadline() {
    let cancel = CancellationToken::new();
    let timeout = Duration::from_millis(10);
    let answer = viewer_call::<ViewerState>(&cancel, timeout, std::future::pending()).await;
    let result = json_answer(answer).unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.content[0].as_text().unwrap().text, "the Ink viewer did not answer within 10ms");
}
