use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use agent_client_protocol::v1::schema::{EnvVariable, HttpHeader, McpServer, McpServerHttp, McpServerStdio};
use async_trait::async_trait;
use axum::extract::Request;
use axum::http::{StatusCode, header::AUTHORIZATION};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::serve::Listener;
use base64::Engine;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager};
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

pub const VIEWER_SERVER_NAME: &str = "ink-viewer";
pub const INK_SERVER_NAME: &str = "ink";
/// The header a host sets on its viewer MCP connection to name the bot thread behind each call.
pub const ORIGIN_HEADER: &str = "x-ink-thread";

/// The calling client's `X-Ink-Thread`, if it sent a plausible one. It is a label for display,
/// not a credential: any holder of the viewer token can claim any thread.
fn request_origin(extensions: &rmcp::model::Extensions) -> Option<String> {
    let parts = extensions.get::<axum::http::request::Parts>()?;
    let value = parts.headers.get(ORIGIN_HEADER)?.to_str().ok()?.trim();
    (!value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic())).then(|| value.to_string())
}

pub type Vec3 = [f64; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    #[default]
    Perspective,
    Orthographic,
}

/// Where the camera is, in the model's coordinates and units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CameraPose {
    pub eye: Vec3,
    pub target: Vec3,
    #[serde(default = "z_up")]
    pub up: Vec3,
    #[serde(default)]
    pub projection: Projection,
    /// Vertical field of view in degrees (perspective only).
    #[serde(default)]
    pub fov_deg: Option<f64>,
}

fn z_up() -> Vec3 {
    [0.0, 0.0, 1.0]
}

/// A standard view direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewPreset {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
    Iso,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BuildStatus {
    /// Nothing loaded.
    Empty,
    Building,
    Ok {
        #[serde(default)]
        checks_passed: u32,
        #[serde(default)]
        checks_failed: u32,
    },
    Failed {
        message: String,
    },
}

/// What the user picked in 3D: a part, and the point on it they clicked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Selection {
    pub part: String,
    #[serde(default)]
    pub subsystem: Option<String>,
    #[serde(default)]
    pub point: Option<Vec3>,
    #[serde(default)]
    pub normal: Option<Vec3>,
    /// The selected body's declared material name (e.g. `"aluminum-6061"`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The selected body's static density in kg/m³, if constant and declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_kg_m3: Option<f64>,
    /// The selected body's mass in grams, integrated by `ink mass`, once weighed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_g: Option<f64>,
    /// The catalog part the selected body is, from the record its definition
    /// reads: the manufacturer's part number (`mpn`), its manufacturer, what
    /// the catalog calls it, and where it has no mpn its supplier's number
    /// (`McMaster-Carr 2415T21`). Absent for a body of the design's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplier_part: Option<String>,
    /// The selected body's declared frames (`mount`, `shaft`, `tap-0`): where
    /// other parts are placed on it (`frame-of PART NAME`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<String>,
    /// The instance paths the selected part is placed on (its placement
    /// reads their frames): what it is mounted on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed_on: Vec<String>,
    /// The catalog product the selected body is one body of (a stepper's
    /// housing, of the motor placed with its rotor), where it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<Product>,
}

/// A catalog product placed: one bought part, whatever number of bodies
/// it is drawn as (a stepper: a housing and a rotor), counted once.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Product {
    /// Which placement: the instance path of the catalog assembly that
    /// places it (`root/xy/motorA`), or, for bodies of one catalog file
    /// placed one by one, `product:`, their parent's path and names in
    /// parentheses (`product:root/front-wheel/(hex pin)`). Never a part's
    /// id nor any body's path (a `#2` after it where it would be).
    /// `viewer_inspect`'s `part_colors` takes it.
    pub id: String,
    /// Its bodies: their part ids (instance paths).
    pub parts: Vec<String>,
    /// Its bodies the view could not draw (nothing of them in the kernel's
    /// window), by instance path: no part is one, and its mass is unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undrawn: Vec<String>,
    /// What its catalog record says it is (as `Selection`'s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplier_part: Option<String>,
    /// Grams: its bodies' together, where every one is weighed; else
    /// absent (never the sum of some).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_g: Option<f64>,
}

/// The mass of the parts in focus (the whole model unless a subsystem is),
/// each integrated by `ink mass` from its density. A total is given only
/// when every part has one: a sum of some would read as the whole's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MassSummary {
    /// `weighing` (under way), `moving` (paused during playback), `done`, or `failed` (the notes say why).
    pub status: String,
    /// Parts in focus, and of them those with a mass.
    pub parts: usize,
    pub weighed_parts: usize,
    /// Grams: every part's, where each has one; else null.
    #[serde(default)]
    pub total_g: Option<f64>,
    /// Grams: the weighed parts' alone, where some are not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weighed_g: Option<f64>,
    /// The centre of mass of the parts in focus, mm, where the total is known
    /// (for a moving model, at the current paused time).
    #[serde(default)]
    pub center_of_mass_mm: Option<Vec3>,
}

/// A cut through the model: everything on the `normal` side of the plane
/// through `origin` (`dot(p - origin, normal) >= 0`) is kept, and the other
/// half is cut away showing solid cross-section caps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SlicePlane {
    pub origin: Vec3,
    pub normal: Vec3,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Where the force arrows are: worked out by `ink solve` off the view,
/// drawn once its answer is of the files shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ForceStatus {
    /// Asked for, and `ink solve` is working out the study.
    Computing,
    /// Drawn over the 3D view (and on snapshots): the loads and the support
    /// reactions.
    Shown,
    /// The applied loads are drawn (`ink solve --setup`, in about a second);
    /// the support reactions are still being solved: none drawn yet, and
    /// not yet known (never read as zero). Ask `viewer_state` again for them.
    LoadsOnly,
    /// The applied loads are drawn; the support reactions could not be
    /// solved, or their answer could not be drawn (`notes` say why): none
    /// drawn, unknown, never read as zero.
    ReactionsFailed,
    /// `ink solve` gave no arrows: `notes` say why.
    Failed,
    /// Solved, but nothing in the study is a force to draw (only torques, a
    /// heat study's powers, supports holding about 0 N): `notes` say why.
    NothingToDraw,
    /// The motion is playing: the arrows are of one moment, so none are
    /// drawn until it stops, when the moment shown is solved.
    Moving,
    /// Solved, but at another moment than the one shown (a load that reads
    /// the model's motion is solved where it is largest): not drawn over the
    /// model where it is now; `notes` name both moments.
    WrongMoment,
    /// The open file has no `(study ...)` to take forces from.
    NoStudies,
    /// No `ink` CLI was found to solve with.
    NoInk,
}

/// Whether a force pushes on the part (a `(load ...)`, gravity) or holds it
/// (a `(fix ...)`'s reaction).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ForceKind {
    Applied,
    Reaction,
}

/// One force arrow: its tip is where the force acts, it points along it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ForceArrowInfo {
    /// The load's or the fix's name in the study.
    pub name: String,
    pub kind: ForceKind,
    /// Where it acts (mm), as `ink solve` reports it: a load's material
    /// centroid (a pressure's centre of force), a fix's held surface's
    /// centroid. The arrow's tip is drawn exactly here, inside the part for
    /// a load spread through its material (faint through it).
    pub at_mm: Vec3,
    /// Its total, N.
    pub force_n: Vec3,
    pub magnitude_n: f64,
    /// The box of what it landed on (`[lo, hi]`, mm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landed_box_mm: Option<[Vec3; 2]>,
}

/// The force overlay, while it is asked for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ForceOverlay {
    pub status: ForceStatus,
    /// The study drawn (`force_study` in viewer_inspect picks another).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study: Option<String>,
    /// The open file's studies, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub studies: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrows: Vec<ForceArrowInfo>,
    /// Why there are none, or what is not drawn (a torque, a symmetry plane).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerState {
    /// The open `.ink` file, relative to the project.
    pub file: Option<String>,
    /// The design or assembly in it that is shown.
    pub target: Option<String>,
    /// The subsystem the user is focused on (the rest is ghosted).
    pub focus: Option<String>,
    /// The subsystems of the loaded design.
    #[serde(default)]
    pub subsystems: Vec<String>,
    /// Where the camera is; None where the viewer does not say.
    #[serde(default)]
    pub camera: Option<CameraPose>,
    /// Live playback sampled from this thread. Absent when only the committed time is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playing: Option<bool>,
    /// Motion time in seconds. Live when playing is present, otherwise last committed.
    pub t: f64,
    /// Playable start and end in seconds, absent until a motion study is ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_span: Option<[f64; 2]>,
    pub slice: Option<SlicePlane>,
    pub forces_shown: bool,
    /// The force arrows, while asked for (`viewer_inspect { forces: true }`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forces: Option<ForceOverlay>,
    pub ghosting: bool,
    /// Number of placed parts currently drawn with per-part colour overrides.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub colored_parts: usize,
    pub build: BuildStatus,
    /// What the user has clicked in 3D, if anything.
    pub selection: Option<Selection>,
    /// The catalog products placed in focus, each counted once whatever
    /// number of bodies it is drawn as (`Product`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub products: Vec<Product>,
    /// The mass of the parts in focus; None where nothing is weighed (no
    /// model, or no `ink` CLI: the notes say).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass: Option<MassSummary>,
    /// Active simulation / verification overlay summaries (`SimOverlay` metadata without raw grids).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlays: Vec<serde_json::Value>,
    /// What this viewer cannot do or show yet, said plainly (an overlay
    /// asked for that is not drawn, a camera it does not report).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotRequest {
    /// A standard view. Ignored when `camera` is given.
    #[serde(default)]
    pub view: Option<ViewPreset>,
    /// An exact camera.
    #[serde(default)]
    pub camera: Option<CameraPose>,
    /// Frame this part or subsystem.
    #[serde(default)]
    pub focus: Option<String>,
    #[serde(default)]
    pub slice: Option<SlicePlane>,
    /// Time in the motion study, seconds.
    #[serde(default)]
    pub t: Option<f64>,
    /// Named assembly, scene, or body in the open `.ink` file (e.g. `"stowed"`,
    /// `"scale-pose"`, or an individual printed body) to capture without changing
    /// the user's currently open scene.
    #[serde(default)]
    pub target: Option<String>,
    /// Isolate only these part paths or subsystems (hiding all other parts during
    /// capture). Automatically frames the isolated parts unless `camera` or `focus` is given.
    #[serde(default)]
    pub only: Option<Vec<String>>,
    /// Hide these part paths or subsystems during capture.
    #[serde(default)]
    pub hide: Option<Vec<String>>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// Only the standalone desktop viewer can fetch a frozen annotated snapshot
    /// by `markup_id` from the turn's context line. Omit this in the browser viewer.
    #[serde(default)]
    pub markup_id: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CameraRequest {
    /// Frame a part by its instance path, optionally from a standard view.
    #[serde(default)]
    pub focus: Option<String>,
    /// Frame the model from this direction, or use it with focus.
    #[serde(default)]
    pub view: Option<ViewPreset>,
    /// Set the eye and target directly instead of focus or view.
    #[serde(default)]
    pub pose: Option<CameraPose>,
    /// The bot thread that asked, from the connection's `X-Ink-Thread` header; never a tool argument.
    #[serde(skip)]
    #[schemars(skip)]
    pub origin: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackAction {
    Play,
    Pause,
    Restart,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PlaybackRequest {
    action: PlaybackAction,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InspectRequest {
    /// The calling bot thread, from the connection only.
    #[serde(skip)]
    #[schemars(skip)]
    pub origin: Option<String>,
    /// Pause and move the motion study to this time, seconds.
    #[serde(default)]
    pub t: Option<f64>,
    /// Cut the model with this plane (keeps `dot(p - origin, normal) >= 0`).
    #[serde(default)]
    pub slice: Option<SlicePlane>,
    /// Remove the cut.
    #[serde(default)]
    pub clear_slice: Option<bool>,
    /// Only the standalone desktop viewer can show or hide 3D force arrows.
    /// `ink solve` reports the study's loads first, then support reactions.
    /// Check `viewer_state.forces` to see which are drawn. Omit this in the browser viewer.
    #[serde(default)]
    pub forces: Option<bool>,
    /// In the standalone desktop viewer, select the study to draw (default is the first).
    /// Omit this in the browser viewer.
    #[serde(default)]
    pub force_study: Option<String>,
    /// Ghost (draw faint) everything except `keep`.
    #[serde(default)]
    pub ghost: Option<bool>,
    /// Parts or subsystems kept solid while ghosting; default the focus.
    #[serde(default)]
    pub keep: Option<Vec<String>>,
    /// Colour specific parts or assemblies in 3D (e.g. stress/load heatmap or
    /// subsystem breakdown): map from instance path, prefix, or part name to
    /// sRGB `[r, g, b]` in `0.0..=1.0`. Omitted parts keep their real material.
    #[serde(default)]
    pub part_colors: Option<BTreeMap<String, [f64; 3]>>,
    /// Clear all per-part colour overrides and restore original materials.
    #[serde(default)]
    pub clear_colors: Option<bool>,
    /// Load a portable simulation / verification overlay (`.inkv` or JSON file relative to project).
    #[serde(default)]
    pub overlay_path: Option<String>,
    /// Remove all active simulation / verification overlays.
    #[serde(default)]
    pub clear_overlays: Option<bool>,
    /// Focus a witness by `"overlay_id/witness_id"` or `"witness_id"`, highlighting it and flying the camera there.
    #[serde(default)]
    pub focus_witness: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OpenRequest {
    /// The `.ink` file, relative to the project.
    #[serde(alias = "path")]
    pub file: String,
    /// The design or assembly in it to show; default its main one.
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Returned by `ViewerController::snapshot` when an in-flight model build or refinement is still
/// running past the build-wait budget. `viewer_snapshot` surfaces this as a structured JSON status
/// (`{"status": "building", ...}`) instead of a generic timeout error so agents retry rather than
/// abandoning the GPU viewer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerBuildingError {
    pub status: String,
    pub elapsed_s: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default)]
    pub refining: bool,
    pub hint: String,
}

impl ViewerBuildingError {
    pub fn new(elapsed_s: u64, file: Option<String>, target: Option<String>, refining: bool) -> Self {
        let phase = if refining { "refining exact geometry" } else { "building" };
        let hint = format!("Model is still {phase} in ink-engine ({elapsed_s}s elapsed). Retry viewer_snapshot in a few seconds instead of falling back to slow CPU ink render.");
        Self { status: "building".into(), elapsed_s, file, target, refining, hint }
    }
}

impl std::fmt::Display for ViewerBuildingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "model is still building ({}s elapsed): {}", self.elapsed_s, self.hint)
    }
}

impl std::error::Error for ViewerBuildingError {}

#[async_trait]
pub trait ViewerController: Send + Sync + 'static {
    async fn state(&self) -> anyhow::Result<ViewerState>;
    async fn live_state(&self, _origin: Option<String>) -> anyhow::Result<ViewerState> {
        self.state().await
    }
    async fn snapshot(&self, req: SnapshotRequest) -> anyhow::Result<Snapshot>;
    /// The browser viewer reports its settled pose. The standalone window can only echo a requested pose.
    async fn camera(&self, req: CameraRequest) -> anyhow::Result<Option<CameraPose>>;
    /// A sample of the live playhead after applying the command, if the viewer can confirm it.
    async fn playback(&self, action: PlaybackAction, origin: Option<String>) -> anyhow::Result<Option<f64>>;
    async fn inspect(&self, req: InspectRequest) -> anyhow::Result<ViewerState>;
    async fn open(&self, req: OpenRequest) -> anyhow::Result<ViewerState>;
}

#[derive(Clone)]
struct ViewerTools {
    viewer: Arc<dyn ViewerController>,
    cancel: CancellationToken,
    tool_router: ToolRouter<Self>,
}

const VIEWER_CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Playback and snapshots can wait for a cold build (up to 90s). GPU capture can take another 30s.
const VIEWER_BUILD_TIMEOUT: Duration = Duration::from_secs(130);

async fn viewer_call<T>(cancel: &CancellationToken, timeout: Duration, call: impl Future<Output = anyhow::Result<T>>) -> anyhow::Result<T> {
    match cancel.run_until_cancelled(tokio::time::timeout(timeout, call)).await {
        Some(Ok(result)) => result,
        Some(Err(_)) => anyhow::bail!("the Ink viewer did not answer within {timeout:?}"),
        None => anyhow::bail!("the Ink viewer is shutting down"),
    }
}

fn json_answer<T: Serialize>(v: anyhow::Result<T>) -> Result<CallToolResult, ErrorData> {
    Ok(match v.and_then(|v| Ok(serde_json::to_string_pretty(&v)?)) {
        Ok(json) => CallToolResult::success(vec![ContentBlock::text(json)]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))]),
    })
}

#[tool_router]
impl ViewerTools {
    fn new(viewer: Arc<dyn ViewerController>, cancel: CancellationToken) -> Self {
        Self { viewer, cancel, tool_router: Self::tool_router() }
    }

    #[tool(
        description = "What the user is looking at right now in the Ink 3D viewer: the open .ink file and design, the focused subsystem, the last known camera (which can lag a move), playable time_span, live playing and time t in seconds (without playing, t is only the last committed pose), slice and overlays, build/check status, and the part (and point) the user clicked in 3D. Call this first when the user says 'this', 'here' or 'that part'."
    )]
    async fn viewer_state(&self, extensions: rmcp::model::Extensions) -> Result<CallToolResult, ErrorData> {
        json_answer(viewer_call(&self.cancel, VIEWER_CALL_TIMEOUT, self.viewer.live_state(request_origin(&extensions))).await)
    }

    #[tool(
        description = "Inspect a single pose as a GPU PNG. Show motion with viewer_playback. Do not build animations from snapshots. Automatically waits if a build/reload is currently in progress (or returns structured {\"status\": \"building\", ...} if still building). With no arguments: exactly what the user sees (including any active red visual markup). Only the standalone desktop viewer accepts markup_id to fetch a turn's frozen annotated view. Supports target (named assembly/scene or single body in the open file, e.g. \"stowed\", \"scale-pose\", or a printed part), only (isolate part paths/subsystems), hide (hide part paths/subsystems), view (front/back/left/right/top/bottom/iso), camera, focus, slice, t, width, and height — all without disturbing the user's view."
    )]
    async fn viewer_snapshot(&self, Parameters(req): Parameters<SnapshotRequest>) -> Result<CallToolResult, ErrorData> {
        match viewer_call(&self.cancel, VIEWER_BUILD_TIMEOUT, self.viewer.snapshot(req)).await {
            Ok(s) => Ok(CallToolResult::success(vec![
                ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(&s.png), "image/png"),
                ContentBlock::text(format!("{}x{} PNG", s.width, s.height)),
            ])),
            // Still building: a status to retry on, not an error.
            Err(e) => match e.downcast::<ViewerBuildingError>() {
                Ok(building) => json_answer(Ok(building)),
                Err(e) => json_answer::<()>(Err(e)),
            },
        }
    }

    #[tool(
        description = "Smoothly frame the model with view (e.g. iso or top), a part with focus (instance path, optionally with view), or a pose (eye and target). The browser viewer waits for the move to settle and returns the observed eye and target. The standalone desktop viewer only echoes a requested pose or returns null."
    )]
    async fn viewer_camera(&self, Parameters(mut req): Parameters<CameraRequest>, extensions: rmcp::model::Extensions) -> Result<CallToolResult, ErrorData> {
        req.origin = request_origin(&extensions);
        json_answer(viewer_call(&self.cancel, VIEWER_BUILD_TIMEOUT, self.viewer.camera(req)).await)
    }

    #[tool(
        description = "Show the open motion study in the live Ink 3D viewer. play resumes (or replays at the end), pause holds the current pose, restart plays from the beginning. The browser viewer returns playing and the observed time t in seconds after the viewport draws an advancing pose or pauses. A dispatch alone is unconfirmed. Use viewer_inspect with t to stop at a specific time."
    )]
    async fn viewer_playback(&self, Parameters(req): Parameters<PlaybackRequest>, extensions: rmcp::model::Extensions) -> Result<CallToolResult, ErrorData> {
        let sent = viewer_call(&self.cancel, VIEWER_BUILD_TIMEOUT, self.viewer.playback(req.action, request_origin(&extensions))).await;
        json_answer(sent.map(|time| match time {
            Some(t) => serde_json::json!({ "dispatched": req.action, "playing": req.action != PlaybackAction::Pause, "t": t }),
            None => serde_json::json!({ "dispatched": req.action }),
        }))
    }

    #[tool(
        description = "Change what the user's view shows: pause and seek the motion study to time t, cut with a slice plane (or clear it), colour specific parts/assemblies with part_colors (e.g. a load, stress, or clearance heatmap) or restore materials with clear_colors, or ghost everything except some parts. Only the standalone desktop viewer supports forces and force_study to show loads and support reactions. Returns the new viewer state."
    )]
    async fn viewer_inspect(&self, Parameters(mut req): Parameters<InspectRequest>, extensions: rmcp::model::Extensions) -> Result<CallToolResult, ErrorData> {
        req.origin = request_origin(&extensions);
        json_answer(viewer_call(&self.cancel, VIEWER_CALL_TIMEOUT, self.viewer.inspect(req)).await)
    }

    #[tool(
        description = "Open a different .ink file (path relative to the project) or switch which design/assembly in it is shown. Returns the new viewer state once loading has started."
    )]
    async fn viewer_open(&self, Parameters(req): Parameters<OpenRequest>) -> Result<CallToolResult, ErrorData> {
        json_answer(viewer_call(&self.cancel, VIEWER_CALL_TIMEOUT, self.viewer.open(req)).await)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for ViewerTools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "The live Ink 3D viewer the user is looking at. Use it to see what they see \
             (viewer_state, viewer_snapshot) and to show them things (viewer_camera, \
             viewer_playback, viewer_inspect, viewer_open).",
        )
    }
}

pub struct ViewerMcpServer {
    url: String,
    token: String,
    cancel: tokio_util::sync::DropGuard,
}

impl ViewerMcpServer {
    pub async fn start(viewer: Arc<dyn ViewerController>) -> anyhow::Result<Self> {
        let cancel = CancellationToken::new();
        let tool_cancel = cancel.clone();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let service: StreamableHttpService<ViewerTools, LocalSessionManager> = StreamableHttpService::new(
            move || Ok(ViewerTools::new(viewer.clone(), tool_cancel.child_token())),
            Default::default(),
            // The controller owns the project. Every call already carries its credentials
            // and thread, so a long modeling pass must not expire a transport session.
            StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_cancellation_token(cancel.child_token()),
        );
        let expected = format!("Bearer {token}");
        let router = axum::Router::new().nest_service("/mcp", service).layer(axum::middleware::from_fn(move |req: Request, next: Next| {
            let ok = req.headers().get(AUTHORIZATION).is_some_and(|v| v == expected.as_str());
            async move { if ok { next.run(req).await } else { unauthorized() } }
        }));
        let listener = ViewerListener { tcp: TcpListener::bind("127.0.0.1:0").await?, cancel: cancel.clone() };
        let url = format!("http://{}/mcp", listener.local_addr()?);
        let stop = cancel.clone();
        tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, router).with_graceful_shutdown(stop.cancelled_owned()).await {
                eprintln!("ink viewer MCP server stopped: {error}");
            }
        });
        Ok(Self { url, token, cancel: cancel.drop_guard() })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn acp_server(&self) -> McpServer {
        McpServer::Http(McpServerHttp::new(VIEWER_SERVER_NAME, &self.url).headers(vec![HttpHeader::new("Authorization", format!("Bearer {}", self.token))]))
    }

    pub fn stop(&self) {
        self.cancel.token().cancel();
    }
}

// Axum drains active HTTP connections on shutdown; abort sockets so stalled clients cannot block exit.
struct ViewerListener {
    tcp: TcpListener,
    cancel: CancellationToken,
}

impl Listener for ViewerListener {
    type Io = ViewerSocket;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (tcp, addr) = Listener::accept(&mut self.tcp).await;
        (ViewerSocket { tcp, cancelled: Box::pin(self.cancel.clone().cancelled_owned()) }, addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

struct ViewerSocket {
    tcp: TcpStream,
    cancelled: Pin<Box<WaitForCancellationFutureOwned>>,
}

impl ViewerSocket {
    fn check_open(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if self.cancelled.as_mut().poll(cx).is_ready() { Err(io::ErrorKind::ConnectionAborted.into()) } else { Ok(()) }
    }
}

impl AsyncRead for ViewerSocket {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.check_open(cx)?;
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for ViewerSocket {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.check_open(cx)?;
        Pin::new(&mut self.tcp).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check_open(cx)?;
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response()
}

const INK_BIN_NAME: &str = if cfg!(windows) { "ink.exe" } else { "ink" };

fn resolve_override_bin(raw: std::ffi::OsString, is_windows: bool) -> PathBuf {
    let p = PathBuf::from(&raw);
    if !is_windows || p.is_file() {
        return p;
    }
    if p.extension().is_none() {
        let mut with_exe = raw;
        with_exe.push(".exe");
        let cand = PathBuf::from(with_exe);
        if cand.is_file() {
            return cand;
        }
    }
    p
}

fn find_ink_cli_in(env_override: Option<std::ffi::OsString>, path: Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(p) = env_override.filter(|p| !p.is_empty()) {
        return Some(resolve_override_bin(p, cfg!(windows)));
    }
    std::env::split_paths(&path?).map(|dir| dir.join(INK_BIN_NAME)).find(|p| p.is_file())
}

pub fn find_ink_cli() -> Option<PathBuf> {
    find_ink_cli_in(std::env::var_os("INK_BIN"), std::env::var_os("PATH"))
}

pub fn ink_cli_server(ink: &Path, project: Option<&Path>, plugins: &[PathBuf]) -> McpServer {
    let mut env = Vec::new();
    if !plugins.is_empty() {
        match std::env::join_paths(plugins).ok().and_then(|paths| paths.into_string().ok()) {
            Some(paths) => env.push(EnvVariable::new("INK_PLUGINS", paths)),
            None => eprintln!("ink-app: could not encode plugin manifest paths in INK_PLUGINS"),
        }
    }
    if let Some(root) = project {
        env.push(EnvVariable::new("INK_PLUGIN_ROOT", root.to_string_lossy().into_owned()));
    }
    McpServer::Stdio(McpServerStdio::new(INK_SERVER_NAME, ink).args(vec!["mcp".into()]).env(env))
}

pub fn session_mcp_servers(viewer: &ViewerMcpServer, project: &Path, ink: Option<&Path>, plugins: &[PathBuf]) -> Vec<McpServer> {
    let mut servers = vec![viewer.acp_server()];
    servers.extend(ink.map(|bin| ink_cli_server(bin, Some(project), plugins)));
    servers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stalled_viewer_returns_a_tool_error_at_the_deadline() {
        let cancel = CancellationToken::new();
        let timeout = Duration::from_millis(10);
        let answer = viewer_call::<ViewerState>(&cancel, timeout, std::future::pending()).await;
        let result = json_answer(answer).unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.content[0].as_text().unwrap().text, "the Ink viewer did not answer within 10ms");
    }

    #[test]
    fn find_ink_cli_prefers_env_override_then_path() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join(INK_BIN_NAME)).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let on_path = second.join(INK_BIN_NAME);
        std::fs::write(&on_path, "").unwrap();
        let path_env = std::env::join_paths([&first, &second]).unwrap();

        let override_bin = PathBuf::from("/custom/ink");
        assert_eq!(find_ink_cli_in(Some(override_bin.clone().into_os_string()), Some(path_env.clone())), Some(override_bin));
        assert_eq!(find_ink_cli_in(Some(std::ffi::OsString::new()), Some(path_env.clone())), Some(on_path.clone()));
        assert_eq!(find_ink_cli_in(None, Some(path_env)), Some(on_path));

        let empty_dir = tempfile::tempdir().unwrap();
        let empty_path = std::env::join_paths([empty_dir.path()]).unwrap();
        assert_eq!(find_ink_cli_in(None, Some(empty_path)), None);
        assert_eq!(find_ink_cli_in(None, None), None);

        let win_dir = tempfile::tempdir().unwrap();
        let exe_bin = win_dir.path().join("ink.exe");
        std::fs::write(&exe_bin, "").unwrap();
        let bare = win_dir.path().join("ink");
        assert_eq!(resolve_override_bin(bare.clone().into_os_string(), true), exe_bin);
        assert_eq!(resolve_override_bin(bare.clone().into_os_string(), false), bare);
    }
}
