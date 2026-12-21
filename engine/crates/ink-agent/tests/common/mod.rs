#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ink_agent::acp::{AgentEvent, AgentProvider};
use ink_agent::viewer_mcp::*;
use tokio::sync::mpsc::UnboundedReceiver;

pub const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
    0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D,
    0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[derive(Default)]
pub struct FakeViewer {
    pub state: Mutex<Option<ViewerState>>,
    pub calls: Mutex<Vec<String>>,
    pub camera_origins: Mutex<Vec<(Option<String>, Option<String>)>>,
    stalled_state: Option<Arc<tokio::sync::Notify>>,
    building_snapshot: Mutex<Option<ViewerBuildingError>>,
}

pub fn initial_state() -> ViewerState {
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
        forces: None,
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
    pub fn new() -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(Some(initial_state())), ..Self::default() })
    }
    pub fn stalling_on_state(started: Arc<tokio::sync::Notify>) -> Arc<Self> {
        Arc::new(Self { stalled_state: Some(started), ..Self::default() })
    }
    pub fn set_building_snapshot(&self, err: Option<ViewerBuildingError>) {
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

pub fn mock_agent() -> AgentProvider {
    AgentProvider::new("mock", "Mock", env!("CARGO_BIN_EXE_ink-agent-mock-acp"), &[])
}

pub async fn until_turn_end(rx: &mut UnboundedReceiver<AgentEvent>) -> Vec<AgentEvent> {
    let mut out = Vec::new();
    loop {
        let e = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("no event within 20 s").expect("event stream ended");
        let end = matches!(e, AgentEvent::TurnComplete { .. } | AgentEvent::Error { .. });
        out.push(e);
        if end {
            return out;
        }
    }
}

pub fn text_of(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}
