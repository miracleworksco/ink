use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use ink_viewport::{CameraPose, ViewPreset};

use crate::backend::ViewportBackend;
use crate::catalog::CatalogModel;
use crate::forces::Forces;
use crate::live_agent::{AppViewer, MarkupSnapshotStore, ViewerCall};
use crate::markup::Markup;
use crate::model_checks::{ModelChecks, Requirements};
use crate::model_mass::ModelMass;
use crate::snapshots::Capture;
use crate::state::{AgentBridge, AppState};

mod interaction;
mod overlays;
mod project;
mod tick;

pub use overlays::{SliceAxis, normalized_slice_t, slice_offset_from_t};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LoadStatus {
    #[default]
    Empty,
    Opening,
    Shown,
    Failed(String),
}

pub(crate) const MAX_MARKUP_SNAPSHOT_SIDE: u32 = 1600;

pub const CLICK_SLOP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    pub start: (f32, f32),
    pub at: (f32, f32),
    pub moved: bool,
    pub clicks: bool,
}

pub struct AppCore {
    pub state: AppState,
    pub backend: Box<dyn ViewportBackend>,
    pub agent: Box<dyn AgentBridge>,
    make_agent: Box<MakeAgent>,
    pub viewer: Arc<AppViewer>,
    viewer_calls: mpsc::Receiver<ViewerCall>,
    pub(crate) viewer_queue: VecDeque<(ViewerCall, bool)>,
    pub(crate) capture: Option<Capture>,
    pub project: PathBuf,
    pub catalog: Vec<CatalogModel>,
    pub solo: Option<Vec<String>>,
    part_colors: Vec<(String, [f32; 3])>,
    part_colors_from_checks: bool,
    pub view: Option<ViewPreset>,
    pub drag: Option<Drag>,
    pub markup: Markup,
    pub(crate) markup_camera: Option<CameraPose>,
    pub markup_store: Arc<MarkupSnapshotStore>,
    tracks_presentation: bool,
    pub(crate) scene_gen: u64,
    presented_gen: u64,
    stroke_frame: Option<(u64, (u32, u32))>,
    pub dirty: bool,
    pub served: BTreeMap<&'static str, usize>,
    pub abandoned: usize,
    pub loads: usize,
    pub reloads: usize,
    pub failed_loads: usize,
    pub load: LoadStatus,
    pub model_checks: ModelChecks,
    pub(crate) requirements: Requirements,
    case_watch: Option<(std::time::Instant, ink_viewport::viewer::watch::Watch)>,
    pub forces: Forces,
    arrows_drawn: Vec<ink_viewport::Arrow>,
    pub(crate) forces_drawn: Vec<ink_agent::viewer_mcp::ForceArrowInfo>,
    pub(crate) arrows_gen: u64,
    forces_secs: Option<u64>,
    check_sources: Option<u128>,
    pub model_mass: ModelMass,
    save_failed: bool,
    catalog_index: Option<usize>,
    title: String,
    paste_dir: PathBuf,
    paste_dir_owned: bool,
    cancelling: bool,
    pub window_active: bool,
}

type MakeAgent = dyn FnMut(Arc<AppViewer>, &Path) -> Box<dyn AgentBridge>;

impl AppCore {
    pub fn has_model(&self) -> bool {
        !self.state.assembly.file.as_os_str().is_empty()
    }

    pub fn model_shown(&self) -> bool {
        self.load == LoadStatus::Shown
    }

    pub fn enable_presentation_tracking(&mut self) {
        self.tracks_presentation = true;
    }

    pub fn mark_presented(&mut self) {
        self.tracks_presentation = true;
        self.presented_gen = self.scene_gen;
    }

    pub fn view_in_sync(&self) -> bool {
        self.model_shown() && (!self.tracks_presentation || self.presented_gen == self.scene_gen)
    }

    pub(crate) fn bump_scene(&mut self) {
        self.scene_gen = self.scene_gen.wrapping_add(1);
        self.dirty = true;
    }
}
