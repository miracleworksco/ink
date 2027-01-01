//! The engine's locked state and its projections to viewer state and the wire DTO.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use ink_viewport::SimOverlay;
use ink_viewport::viewer::watch;
use tokio::sync::{broadcast, oneshot};

use crate::answers;
use crate::assembly::Assembly;
use crate::catalog::{self, CatalogModel};
use crate::checks::CheckTarget;
use crate::clean_path;
use crate::dto::{
    BoundsDto, BuildProgressDto, CatalogEntryDto, CheckDto, CheckStatusDto, ChecksMetaDto, DeclaredRequirementDto, DroppedParamDto, ENGINE_PROTOCOL_VERSION, EngineEvent,
    EngineStateDto, EvidenceState, PartDto, StudyDto, SubsystemDto, SweepDto,
};
use crate::load::{LoadedGeometry, OpenInputs, PartBounds, Reads, Recent, Shown};
use crate::model_checks::{CheckRun, CheckStatus, ModelChecks, Requirements};
use crate::model_mass::{MassStatus, ModelMass, PartMass, mass_summary};
use crate::viewer_mcp::{BuildStatus, CameraPose, MassSummary, Selection, SlicePlane, Snapshot, Vec3, ViewPreset, ViewerState};

/// A stale answer and a missed wire solve share one retry per revision.
#[derive(Default)]
pub(crate) enum CheckRetry {
    #[default]
    Available,
    AfterMass(String),
    Spent,
}

fn transform_point(m: &[f64; 12], [x, y, z]: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| {
        let j = 4 * i;
        m[j] * x + m[j + 1] * y + m[j + 2] * z + m[j + 3]
    })
}

/// Only the hit belongs to the click. The part's properties belong to the current build.
pub(crate) struct Pick {
    pub(crate) part: String,
    pub(crate) point: Option<Vec3>,
    pub(crate) normal: Option<Vec3>,
}

/// Only the latest camera move and transport command can still be confirmed.
/// Replacing a sender wakes the superseded caller. A dropped receiver rejects late replies.
pub(crate) struct PendingCommand<T> {
    pub(crate) id: String,
    pub(crate) reply: oneshot::Sender<anyhow::Result<T>>,
    // Count the recipients of this broadcast, never the connections at reply time.
    remaining: usize,
    issued: HashSet<String>,
}

pub(crate) const NO_VIEWER: &str = "No open browser viewer tab is displaying this thread. Open the 3D view in a connected tab and try again.";

impl<T> PendingCommand<T> {
    pub(crate) fn send(events: &broadcast::Sender<EngineEvent>, event: impl FnOnce(String) -> EngineEvent) -> anyhow::Result<(Self, oneshot::Receiver<anyhow::Result<T>>)> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let remaining = events.send(event(id.clone())).map_err(|_| anyhow::anyhow!(NO_VIEWER))?;
        let (reply, receiver) = oneshot::channel();
        Ok((Self { id, reply, remaining, issued: HashSet::new() }, receiver))
    }

    // Each SSE receiver gets its own opaque request_id. A retry can therefore
    // never decline on behalf of a second tab that may still be rendering.
    pub(crate) fn issue(&mut self, id: &mut String) -> bool {
        if self.id != *id || self.reply.is_closed() {
            return false;
        }
        *id = uuid::Uuid::new_v4().simple().to_string();
        self.issued.insert(id.clone());
        true
    }

    pub(crate) fn accepts(&self, id: &str) -> bool {
        self.id == id || self.issued.contains(id)
    }

    pub(crate) fn decline(&mut self, id: &str) -> bool {
        if !self.issued.remove(id) || self.reply.is_closed() {
            return false;
        }
        self.remaining -= 1;
        true
    }

    pub(crate) fn all_declined(&self) -> bool {
        self.remaining == 0
    }
}

/// An overlay paired with its lazily-encoded `.inkv` binary payload so repeated
/// `GET /overlay/{id}` fetches never re-compress the scalar/vector volume.
pub(crate) struct StoredOverlay {
    pub(crate) version: u64,
    pub(crate) overlay: SimOverlay,
    pub(crate) inkv: Arc<OnceLock<Result<Bytes, String>>>,
}

impl StoredOverlay {
    pub(crate) fn new(version: u64, overlay: SimOverlay, pre_encoded: Option<Bytes>) -> Self {
        let inkv = Arc::new(OnceLock::new());
        if let Some(bytes) = pre_encoded {
            let _ = inkv.set(Ok(bytes));
        }
        Self { version, overlay, inkv }
    }
}

pub(crate) struct EngineInner {
    pub(crate) pending_camera: Option<PendingCommand<CameraPose>>,
    pub(crate) pending_playback: Option<PendingCommand<(bool, f64)>>,
    // Concurrent reads must never replace a play command or another thread's probe.
    pub(crate) playhead_reads: Vec<PendingCommand<(bool, f64)>>,
    pub(crate) instance_id: String,
    pub(crate) revision: u64,
    pub(crate) bundle_revision: u64,
    /// A click cannot precede the current model or a selection already made on a newer picture.
    pub(crate) selection_floor: u64,
    pub(crate) shown: Option<Arc<Shown>>,
    /// How the last client to ask for `/bundle` reads it: what a build warms (`Shown::warm`).
    pub(crate) reads: Reads,
    /// Models opened lately, to show again unloaded while what they read is unchanged.
    pub(crate) recent: Recent,
    /// Opens served from `recent`.
    pub(crate) reopened: u64,
    pub(crate) project: PathBuf,
    pub(crate) project_parts_stamp: Option<u64>,
    /// Records beside the sources at the time the current scene was installed.
    pub(crate) record_stamp: Option<u64>,
    pub(crate) file: Option<PathBuf>,
    pub(crate) target: Option<String>,
    pub(crate) assembly: Arc<Assembly>,
    pub(crate) studies: Arc<Vec<StudyDto>>,
    pub(crate) part_bounds: Arc<PartBounds>,
    pub(crate) watched: Arc<Vec<watch::Entry>>,
    /// Disk stamps observed when the currently running reload launched so a newer save arriving
    /// while `loading == true` can immediately supersede the obsolete in-flight build.
    pub(crate) in_flight_stamps: Option<Vec<(PathBuf, watch::Stamp)>>,
    pub(crate) case_files: Arc<Vec<watch::Entry>>,
    pub(crate) case_revision: u64,
    pub(crate) build: BuildStatus,
    pub(crate) t: f64,
    pub(crate) focus: Option<String>,
    pub(crate) camera: Option<CameraPose>,
    pub(crate) view: Option<ViewPreset>,
    pub(crate) slice: Option<SlicePlane>,
    pub(crate) ghosting: bool,
    pub(crate) keep_parts: Vec<String>,
    pub(crate) part_colors: BTreeMap<String, [f64; 3]>,
    pub(crate) overlays: Vec<StoredOverlay>,
    pub(crate) overlay_version: u64,
    pub(crate) focused_witness: Option<(String, String)>,
    pub(crate) selection: Option<Pick>,
    pub(crate) checks: Vec<CheckRun>,
    pub(crate) declared_requirements: Vec<DeclaredRequirementDto>,
    pub(crate) checks_meta: Option<ChecksMetaDto>,
    pub(crate) part_masses: HashMap<String, PartMass>,
    pub(crate) unbounded_parts: HashSet<String>,
    /// How many parts the weighing that is `Done` found no mass for.
    pub(crate) parts_without_mass: usize,
    pub(crate) checks_state: EvidenceState,
    pub(crate) mass_status: MassStatus,
    pub(crate) catalog: Vec<CatalogModel>,
    pub(crate) examples: Vec<CatalogModel>,
    pub(crate) parts_base_dto: Arc<Vec<PartDto>>,
    pub(crate) parts_weighed_dto: Option<(usize, Arc<Vec<PartDto>>)>,
    pub(crate) subsystems_dto: Arc<Vec<SubsystemDto>>,
    pub(crate) catalog_dto: Arc<Vec<CatalogEntryDto>>,
    pub(crate) examples_dto: Arc<Vec<CatalogEntryDto>>,
    pub(crate) state_etag_gen: u64,
    pub(crate) cached_state_json: Option<(u64, usize, Option<String>, Bytes)>,
    #[cfg(test)]
    pub(crate) catalog_poll_tick: u8,
    pub(crate) load_ms: Option<u64>,
    pub(crate) boxes: usize,
    pub(crate) load_gen: u64,
    pub(crate) loading: bool,
    pub(crate) refining: bool,
    /// What is shown is as another build of Ink left it (`LoadedGeometry::older`).
    pub(crate) older: bool,
    /// What the last finished drawing read, kept when a failed load replaces `watched`.
    pub(crate) shown_watched: Arc<Vec<watch::Entry>>,
    pub(crate) build_progress: Option<BuildProgressDto>,
    pub(crate) build_started: Option<Instant>,
    pub(crate) build_wait_budget: Duration,
    pub(crate) snapshot_capture_timeout: Duration,
    pub(crate) cancel_load: Option<Arc<AtomicBool>>,
    pub(crate) mcp_url: String,
    pub(crate) model_checks: ModelChecks,
    pub(crate) requirements: Requirements,
    pub(crate) model_mass: ModelMass,
    /// When non-zero and an SSE viewer tab is connected, defer launching background `ink check`
    /// and `ink mass` subprocesses until after `/bundle` is delivered (or this fallback elapses),
    /// keeping CPU cores free for bundle encoding and browser WebGPU shader compilation.
    pub(crate) evidence_defer: Duration,
    /// First fetch of the shown revision. A preview confirmed unchanged won't be fetched again.
    pub(crate) bundle_fetched: Option<Instant>,
    /// The model to check, when to start without a bundle fetch, and how long to wait once the
    /// viewer has fetched the bundle (`EVIDENCE_AFTER_*_BUNDLE`).
    pub(crate) deferred_evidence: Option<(PathBuf, Instant, Duration)>,
    /// Leave the playhead free to move while the check settles the wires for both jobs.
    pub(crate) mass_after_check: bool,
    /// Rechecking these same sources can be fast just because mass finished the solve.
    pub(crate) timed_out_sources: Option<u128>,
    /// The current target has already shown an exact scene, so the viewer is warm and a reload
    /// only uploads a delta: its evidence need not wait out a cold first frame.
    pub(crate) warm_target: bool,
    /// While a model is refined: the last whole picture with its own inputs and target.
    pub(crate) before: Option<(LoadedGeometry, OpenInputs, Option<String>)>,
    /// CLI identity and playhead at the start of this scene's automatic checks and mass.
    pub(crate) evidence_origin: Option<crate::engine::loader::EvidenceOrigin>,
    pub(crate) check_retry: CheckRetry,
    pub(crate) mass_retried: bool,
    pub(crate) pending_snapshots: HashMap<String, oneshot::Sender<anyhow::Result<Snapshot>>>,
    pub(crate) snapshot_bundles: HashMap<String, Bytes>,
    pub(crate) solve_jobs: HashMap<String, Arc<AtomicBool>>,
    pub(crate) started_at: Instant,
    pub(crate) binary_path: Option<PathBuf>,
    pub(crate) ink_cli_path: Option<PathBuf>,
    pub(crate) last_build_error: Option<String>,
    /// What the viewer gives the open file beyond its own values (`POST /params`, `/params/sweep`):
    /// kept across its reloads (an edit drops the sweep), cleared with another file.
    pub(crate) inputs: OpenInputs,
    /// Values given that a load refused (the param renamed by an edit, a value beyond its limits), dropped from `inputs`.
    pub(crate) dropped_params: Vec<DroppedParamDto>,
    /// The sweep an arming open refused (`sweep: ...`), by the request that asked it: `POST /params/sweep` answers with it.
    pub(crate) sweep_refused: Option<(u64, String)>,
    /// Bumps with every open asked (another file or target, other inputs, a reload, a retry without
    /// a refused value). Each open carries its own, fixed when asked with its file, target and
    /// inputs: only the latest request's open may install a scene, retry, or start evidence.
    pub(crate) request: u64,
    /// The request the current load, or the scene shown, serves.
    pub(crate) load_request: u64,
    /// The document the latest request opens; `file` and `target` follow once its open begins.
    pub(crate) asked: Option<(PathBuf, Option<String>)>,
    /// The inputs the scene shown was opened with. Checks and mass are of the file's own values,
    /// so they describe a scene only when both these and `inputs` are the file's.
    pub(crate) shown_inputs: OpenInputs,
    /// The request that produced the scene may differ from the one that just failed.
    pub(crate) shown_target: Option<String>,
    /// The viewer tab that armed `inputs.sweep`: only it may disarm the sweep.
    pub(crate) sweep_owner: Option<String>,
    /// Each viewer tab's last write (`Writer::seq`), oldest first: a write older than its tab's last
    /// is refused, so a late key step never ends a newer sweep and a late cancel never orphans one.
    pub(crate) writers: VecDeque<(String, u64)>,
    /// Pauses a warm reopen after its unchanged-file check, before it may install.
    #[cfg(test)]
    pub(crate) before_reopen_install: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Runs after a refusal retry was asked, before its open starts.
    #[cfg(test)]
    pub(crate) before_retry: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Runs in each loader thread before it reads the model (while it is still parsing).
    #[cfg(test)]
    pub(crate) before_load: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Who writes the viewer's inputs: a tab's own id and its write's place in that tab's order.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Writer {
    pub(crate) tab: String,
    pub(crate) seq: u64,
}

/// The engine, document and target a write was made against: once another is open, it is late.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Expect {
    #[serde(default)]
    pub(crate) instance_id: Option<String>,
    /// The open file's absolute path, as `/state`'s `fileAbs` says it.
    #[serde(default)]
    pub(crate) file: Option<String>,
    /// The target as `/state` says it: absent, not checked; `null`, the file's default.
    #[serde(default, deserialize_with = "present")]
    pub(crate) target: Option<Option<String>>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    <Option<String> as serde::Deserialize>::deserialize(d).map(Some)
}

/// A write's writer and what it was made against, both optional (an agent, a script).
#[derive(Clone, Debug, Default)]
pub(crate) struct Write {
    pub(crate) writer: Option<Writer>,
    pub(crate) expect: Option<Expect>,
}

/// Writer tabs remembered; a tab silent past this many others starts afresh.
const WRITERS_KEPT: usize = 64;

impl EngineInner {
    pub(crate) fn new(project: PathBuf, ink_cli: Option<PathBuf>) -> Self {
        let project = clean_path(&project);
        let ink_cli = ink_cli.map(|p| clean_path(&p));
        let binary_path = std::env::current_exe().ok().map(|p| clean_path(&p));
        let catalog = catalog::list_project_models(&project);
        let examples = catalog::list_examples(&[project.as_path()]);
        let catalog_dto = Arc::new(Self::build_catalog_dto(&catalog));
        let examples_dto = Arc::new(Self::build_catalog_dto(&examples));
        Self {
            instance_id: uuid::Uuid::new_v4().simple().to_string(),
            revision: 1,
            bundle_revision: 0,
            selection_floor: 0,
            shown: None,
            reads: Reads::default(),
            recent: Recent::default(),
            reopened: 0,
            project,
            project_parts_stamp: None,
            record_stamp: None,
            file: None,
            target: None,
            assembly: Arc::new(Assembly::empty()),
            studies: Arc::default(),
            part_bounds: Arc::new(HashMap::new()),
            watched: Arc::new(Vec::new()),
            in_flight_stamps: None,
            case_files: Arc::default(),
            case_revision: 0,
            build: BuildStatus::Empty,
            t: 0.0,
            focus: None,
            camera: None,
            view: Some(ViewPreset::Iso),
            slice: None,
            ghosting: false,
            keep_parts: Vec::new(),
            part_colors: BTreeMap::new(),
            overlays: Vec::new(),
            overlay_version: 0,
            focused_witness: None,
            selection: None,
            checks: Vec::new(),
            declared_requirements: Vec::new(),
            checks_meta: None,
            part_masses: HashMap::new(),
            unbounded_parts: HashSet::new(),
            parts_without_mass: 0,
            checks_state: EvidenceState::Unavailable,
            mass_status: MassStatus::Nothing,
            catalog,
            examples,
            parts_base_dto: Arc::default(),
            parts_weighed_dto: None,
            subsystems_dto: Arc::default(),
            catalog_dto,
            examples_dto,
            state_etag_gen: 1,
            cached_state_json: None,
            #[cfg(test)]
            catalog_poll_tick: 0,
            load_ms: None,
            boxes: 0,
            load_gen: 0,
            loading: false,
            refining: false,
            older: false,
            shown_watched: Arc::default(),
            build_progress: None,
            build_started: None,
            build_wait_budget: Duration::from_secs(90),
            snapshot_capture_timeout: Duration::from_secs(30),
            cancel_load: None,
            mcp_url: String::new(),
            model_checks: ModelChecks::new(ink_cli.clone()),
            requirements: Requirements::new(ink_cli.clone()),
            model_mass: ModelMass::new(ink_cli.clone()),
            evidence_defer: Duration::ZERO,
            bundle_fetched: None,
            deferred_evidence: None,
            mass_after_check: false,
            timed_out_sources: None,
            warm_target: false,
            before: None,
            evidence_origin: None,
            check_retry: CheckRetry::Available,
            mass_retried: false,
            pending_camera: None,
            pending_playback: None,
            playhead_reads: Vec::new(),
            pending_snapshots: HashMap::new(),
            snapshot_bundles: HashMap::new(),
            solve_jobs: HashMap::new(),
            started_at: Instant::now(),
            binary_path,
            ink_cli_path: ink_cli,
            last_build_error: None,
            inputs: OpenInputs::default(),
            dropped_params: Vec::new(),
            sweep_refused: None,
            request: 0,
            load_request: 0,
            asked: None,
            shown_inputs: OpenInputs::default(),
            shown_target: None,
            sweep_owner: None,
            writers: VecDeque::new(),
            #[cfg(test)]
            before_reopen_install: None,
            #[cfg(test)]
            before_retry: None,
            #[cfg(test)]
            before_load: None,
        }
    }

    /// Asks for `path`'s `target` at `inputs` as they are now: the next request, which supersedes
    /// every earlier one. Its open is `Engine::run`'s.
    pub(crate) fn ask(&mut self, path: PathBuf, target: Option<String>) -> crate::engine::OpenRequest {
        self.request = self.request.wrapping_add(1);
        self.asked = Some((path.clone(), target.clone()));
        crate::engine::OpenRequest { seq: self.request, path, target, inputs: self.inputs.clone() }
    }

    /// Admits a write to the viewer's inputs, or says why it is late: another engine, document or
    /// target is open now, or its tab has written since.
    pub(crate) fn admit(&mut self, write: &Write) -> Result<(), String> {
        if let Some(expect) = &write.expect {
            if expect.instance_id.as_ref().is_some_and(|id| *id != self.instance_id) {
                return Err("stale: the engine restarted since this was asked".into());
            }
            let asked = self.asked.as_ref();
            if let Some(file) = &expect.file
                && asked.is_none_or(|(path, _)| path.to_string_lossy() != file.as_str())
            {
                return Err("stale: another model is open now".into());
            }
            if let Some(target) = &expect.target {
                // A slider release can still name the assembly on screen while the previous move
                // rebuilds the default target. Only that same file and target can use its name.
                let matches = asked.is_some_and(|(path, requested)| {
                    let shown = self.shows_scene_for(path, requested.as_deref());
                    requested == target || (shown && self.assembly_target() == target.as_deref())
                });
                if !matches {
                    return Err("stale: another target is open now".into());
                }
            }
        }
        if let Some(Writer { tab, seq }) = &write.writer {
            if let Some(i) = self.writers.iter().position(|(t, _)| t == tab) {
                if self.writers[i].1 >= *seq {
                    return Err("stale: superseded by a later change from this tab".into());
                }
                self.writers.remove(i);
            } else if self.writers.len() >= WRITERS_KEPT {
                self.writers.pop_front();
            }
            self.writers.push_back((tab.clone(), *seq));
        }
        Ok(())
    }

    /// Whether checks and mass may describe the scene: the file's own values asked and shown, by
    /// the latest request's open. Every evidence job starts, and every answer lands, only then.
    pub(crate) fn evidence_eligible(&self) -> bool {
        self.inputs.is_file() && self.shown_inputs.is_file() && self.load_request == self.request
    }

    /// Retire automatic jobs and their answers without discarding the scene's overlays.
    pub(crate) fn withhold_evidence(&mut self) {
        self.evidence_origin = None;
        self.deferred_evidence = None;
        self.mass_after_check = false;
        self.check_retry = CheckRetry::Available;
        self.model_checks.stop();
        self.requirements.stop();
        self.model_mass.stop();
        self.checks.clear();
        self.set_check_metadata(None);
        self.part_masses.clear();
        self.parts_weighed_dto = None;
        self.unbounded_parts.clear();
        self.checks_state = EvidenceState::Unavailable;
        self.mass_status = MassStatus::Nothing;
        self.invalidate_state_cache();
    }

    /// Starts `ink check` on `path` when evidence may describe the scene.
    pub(crate) fn start_checks(&mut self, path: PathBuf) {
        self.checks_state = if self.evidence_eligible() && self.model_checks.start(path) { EvidenceState::Pending } else { EvidenceState::Unavailable };
    }

    /// Retire the report while the measurement of the same model continues.
    pub(crate) fn restart_checks(&mut self) {
        self.requirements.stop();
        self.checks.clear();
        self.set_check_metadata(None);
        self.check_retry = CheckRetry::Available;
        self.start_checks(self.assembly.file.clone());
    }

    pub(crate) fn relative_file(&self) -> Option<String> {
        let f = clean_path(self.file.as_ref()?);
        let proj = clean_path(&self.project);
        let rel = f.strip_prefix(&proj).unwrap_or(&f);
        Some(rel.to_string_lossy().into_owned())
    }

    pub(crate) fn current_sources(&self) -> Option<u128> {
        self.assembly.sources.filter(|_| matches!(self.build, BuildStatus::Ok { .. }))
    }

    pub(crate) fn source_fingerprint(&self) -> Option<String> {
        self.current_sources().map(|s| format!("{s:032x}"))
    }

    pub(crate) fn resolved_target(&self) -> Option<String> {
        // (Known from its first picture on: what is shown while refining is this open's.)
        if !self.refining && !matches!(self.build, BuildStatus::Ok { .. }) {
            return self.target.clone();
        }
        self.assembly_target().map(str::to_owned)
    }

    fn shows_scene_for(&self, file: &Path, target: Option<&str>) -> bool {
        self.shown.is_some() && self.assembly.file == file && self.shown_target.as_deref() == target
    }

    fn assembly_target(&self) -> Option<&str> {
        match self.assembly.what.as_str() {
            "" | "every body" => None,
            what => Some(what.strip_prefix("assembly ").or_else(|| what.strip_prefix("body ")).or_else(|| what.strip_prefix("definition ")).unwrap_or(what)),
        }
    }

    pub(crate) fn visible_overlays(&self) -> &[StoredOverlay] {
        if self.loading { &[] } else { &self.overlays }
    }

    /// Follow the same occurrence whether the click arrives before or after the edit.
    pub(crate) fn follow_selection(&mut self, edited: bool) {
        if let Some(pick) = &mut self.selection {
            if !self.part_bounds.contains_key(&pick.part) {
                self.selection = None;
            } else if edited {
                pick.point = None;
                pick.normal = None;
            }
        }
    }

    /// A model being loaded shows no masses, not the last model's.
    fn masses(&self) -> &HashMap<String, PartMass> {
        static NONE: LazyLock<HashMap<String, PartMass>> = LazyLock::new(HashMap::new);
        if self.loading || matches!(self.mass_status, MassStatus::Weighing) { &NONE } else { &self.part_masses }
    }

    fn build_status(&self) -> BuildStatus {
        if let BuildStatus::Ok { .. } = self.build { answers::built(&self.checks) } else { self.build.clone() }
    }

    fn mass(&self, display: bool) -> (Option<MassSummary>, Option<String>) {
        if self.loading {
            return (None, None);
        }
        // Only the display can reuse the last reading during a refresh. Queries
        // must never report a previous shape's grams or centre as current.
        let mut masses = Cow::Borrowed(if display { &self.part_masses } else { self.masses() });
        let mut status = self.mass_status.clone();
        if let MassStatus::Done(Some(from)) = status
            && let Some(shown) = &self.shown
            && !shown.shape_reads_time()
            && let Some(table) = shown.motion()
        {
            let t = self.t.clamp(self.assembly.time_span.0, self.assembly.time_span.1);
            if from != t {
                // CLI centres are in world space. Carry each through its local
                // frame from the original measurement, never from the last seek.
                let (_, new) = table.at(t);
                for ((part, a), b) in self.assembly.parts.iter().zip(&table.base).zip(new) {
                    if *a != b
                        && let Some(m) = masses.to_mut().get_mut(&part.id)
                    {
                        m.center_mm = m.center_mm.and_then(|c| {
                            let inv = ink_viewport::motion::inv34_f64(a)?;
                            Some(transform_point(&b.map(f64::from), transform_point(&inv, c)))
                        });
                    }
                }
                status = MassStatus::Done(Some(t));
            }
        }
        let mut sum = mass_summary(&self.assembly, self.focus.as_deref(), &masses, &self.unbounded_parts);
        if matches!(status, MassStatus::Weighing) {
            sum.center_mm = None;
        }
        let (mass, mut note) = answers::mass_answer(&status, sum, &self.assembly);
        if status != self.mass_status && sum.center_mm.is_some() {
            note.get_or_insert_default().push_str(" The centre follows the interpolated viewport pose.");
        }
        (mass, note)
    }

    fn selected(&self) -> Option<Selection> {
        self.selection.as_ref().map(|pick| match self.older {
            true => answers::selected(&Assembly::empty(), &HashMap::new(), &pick.part),
            false => Selection { point: pick.point, normal: pick.normal, ..answers::selected(&self.assembly, self.masses(), &pick.part) },
        })
    }

    pub(crate) fn viewer_state(&self) -> ViewerState {
        let build = self.build_status();
        let (mass, mass_note) = self.mass(false);
        let mut notes = if self.older { vec![Self::OLDER.to_string()] } else { answers::model_notes(&self.assembly, self.part_colors.len()) };
        notes.extend(mass_note);
        notes.extend(self.previewing());
        ViewerState {
            file: self.relative_file(),
            target: self.resolved_target(),
            focus: self.focus.clone(),
            subsystems: self.assembly.subsystems.iter().map(|s| s.id.clone()).collect(),
            camera: self.camera.clone(),
            playing: None,
            t: self.t,
            time_span: matches!(build, BuildStatus::Ok { .. }).then(|| self.assembly.playback_span()).flatten(),
            slice: self.slice.clone(),
            forces_shown: false,
            ghosting: self.ghosting,
            colored_parts: self.part_colors.len(),
            build,
            selection: self.selected(),
            products: if self.older { Vec::new() } else { answers::products(&self.assembly, self.focus.as_deref(), self.masses()) },
            mass,
            overlays: self.visible_overlays().iter().filter_map(|o| serde_json::to_value(o.overlay.summary()).ok()).collect(),
            notes,
        }
    }

    /// What is said of a picture another build of Ink left, in place of what it would answer.
    const OLDER: &str = "This is the model as it was last drawn. Until the current build succeeds, sizes, points, materials, products and masses are unavailable.";

    /// What the view shows that the file does not say: the values the viewer gives its params.
    fn previewing(&self) -> Option<String> {
        let i = &self.inputs;
        if self.older || self.shows_file() {
            return None;
        }
        let values: Vec<String> = i.params.iter().map(|(k, v)| format!("{k} = {v}{}", i.units.get(k).map_or("", String::as_str))).collect();
        let mut note = String::from("The view previews values the file does not say");
        if !values.is_empty() {
            note += &format!(": {}", values.join(", "));
        }
        if let Some(s) = &i.sweep {
            note += &format!("; the timeline sweeps {} from {} to {} (t is the sweep, the file's own t held at {})", s.name, s.lo, s.hi, s.t);
        }
        note += ". Checks and mass are of the file's values, so they wait until the preview is reset or applied.";
        Some(note)
    }

    /// Whether the view shows the file's own values, asked and drawn: checks and mass are of those alone.
    pub(crate) fn shows_file(&self) -> bool {
        self.inputs.is_file() && self.shown_inputs.is_file()
    }

    pub(crate) fn build_catalog_dto(models: &[CatalogModel]) -> Vec<CatalogEntryDto> {
        models.iter().map(|c| CatalogEntryDto { name: c.name.clone(), path: c.path.to_string_lossy().into_owned() }).collect()
    }

    pub(crate) fn invalidate_state_cache(&mut self) {
        self.state_etag_gen = self.state_etag_gen.wrapping_add(1);
        self.cached_state_json = None;
    }

    /// Strong HTTP ETag for the current settled `/state` payload (`None` while `build_progress`
    /// is streaming live elapsed times).
    pub(crate) fn state_etag(&self) -> Option<String> {
        use std::hash::{Hash, Hasher};
        if self.build_progress.is_some() {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.focus.hash(&mut h);
        Some(format!("\"{}-s{}-m{}-{:x}\"", self.instance_id, self.state_etag_gen, self.part_masses.len(), h.finish()))
    }

    pub(crate) fn sync_catalog_dto(&mut self) {
        self.catalog_dto = Arc::new(Self::build_catalog_dto(&self.catalog));
        self.invalidate_state_cache();
    }

    pub(crate) fn sync_examples_dto(&mut self) {
        self.examples_dto = Arc::new(Self::build_catalog_dto(&self.examples));
        self.invalidate_state_cache();
    }

    pub(crate) fn sync_assembly_dtos(&mut self) {
        let parts: Vec<PartDto> = self
            .assembly
            .parts
            .iter()
            .map(|p| {
                let (lo, hi) = self.part_bounds.get(&p.id).copied().unwrap_or(([0.0; 3], [0.0; 3]));
                let catalog = p.catalog.as_ref().filter(|_| !self.older);
                PartDto {
                    id: p.id.clone(),
                    path: p.path.clone(),
                    name: p.name.clone(),
                    subsystem: p.subsystem.clone(),
                    group: p.group.clone(),
                    sku: p.sku.clone(),
                    material: p.material.clone().filter(|_| !self.older),
                    density_kg_m3: p.density_kg_m3.filter(|_| !self.older),
                    mass_g: None,
                    color: p.color,
                    lo,
                    hi,
                    size_mm: p.size_mm.filter(|_| !self.older),
                    frames: p.frames.clone(),
                    placed_on: p.placed_on.clone(),
                    guess: p.guess.clone(),
                    mpn: catalog.and_then(|c| c.mpn.clone()),
                    manufacturer: catalog.and_then(|c| c.manufacturer.clone()),
                    catalog_name: catalog.and_then(|c| c.name.clone()),
                    supplier_part: catalog.and_then(|c| c.supplier.clone()),
                }
            })
            .collect();
        self.parts_base_dto = Arc::new(parts);
        self.parts_weighed_dto = None;
        self.subsystems_dto = Arc::new(self.assembly.subsystems.iter().map(|s| SubsystemDto { id: s.id.clone(), name: s.name.clone() }).collect());
        self.invalidate_state_cache();
    }

    fn weighed_parts(&self) -> Arc<Vec<PartDto>> {
        let mut weighed = (*self.parts_base_dto).clone();
        for part in &mut weighed {
            part.mass_g = self.part_masses.get(&part.id).map(|m| m.mass_g);
        }
        Arc::new(weighed)
    }

    pub(crate) fn sync_part_masses_dto(&mut self) {
        self.parts_weighed_dto = (!self.part_masses.is_empty()).then(|| (self.part_masses.len(), self.weighed_parts()));
        self.invalidate_state_cache();
    }

    fn parts_dto(&self) -> Arc<Vec<PartDto>> {
        if self.loading || self.part_masses.is_empty() {
            return self.parts_base_dto.clone();
        }
        if let Some((len, ref weighed)) = self.parts_weighed_dto
            && len == self.part_masses.len()
        {
            return weighed.clone();
        }
        // Fallback when `part_masses` was mutated directly outside `sync_part_masses_dto`.
        self.weighed_parts()
    }

    /// The cached `GET /state` JSON while `build_progress` is absent and state generation, focus,
    /// and weighed part count are unchanged.
    pub(crate) fn cached_state(&self) -> Option<&Bytes> {
        let (etag_gen, masses_len, focus, bytes) = self.cached_state_json.as_ref()?;
        (self.build_progress.is_none() && *etag_gen == self.state_etag_gen && *masses_len == self.part_masses.len() && *focus == self.focus).then_some(bytes)
    }

    /// Serialized `GET /state` JSON, cached (`cached_state`).
    pub(crate) fn state_json_bytes(&mut self) -> Result<Bytes, serde_json::Error> {
        if let Some(bytes) = self.cached_state() {
            return Ok(bytes.clone());
        }
        let bytes = Bytes::from(serde_json::to_vec(&self.snapshot_dto())?);
        if self.build_progress.is_none() {
            self.cached_state_json = Some((self.state_etag_gen, self.part_masses.len(), self.focus.clone(), bytes.clone()));
        }
        Ok(bytes)
    }

    /// The viewport's state. It sends no products or notes, so they are not built.
    pub(crate) fn snapshot_dto(&self) -> EngineStateDto {
        let parts = self.parts_dto();
        let checks: &[CheckRun] = if self.loading { &[] } else { &self.checks };
        let checks = checks
            .iter()
            .map(|c| CheckDto {
                id: c.id.clone(),
                name: c.name.clone(),
                status: match c.status {
                    CheckStatus::Pass => CheckStatusDto::Pass,
                    CheckStatus::Warn => CheckStatusDto::Warn,
                    CheckStatus::Fail => CheckStatusDto::Fail,
                    CheckStatus::Running => CheckStatusDto::Running,
                },
                detail: c.detail.clone(),
                subsystem: c.subsystem.clone(),
                part: c.part.clone(),
                witness_t: match &c.target {
                    CheckTarget::Witness { t, .. } => *t,
                    _ => None,
                },
                witness_pair: match &c.target {
                    CheckTarget::Witness { pair, .. } => pair.clone(),
                    _ => None,
                },
            })
            .collect();
        let build_progress = self.build_progress.clone().map(|mut p| {
            if let Some(started) = self.build_started {
                p.elapsed_ms = started.elapsed().as_millis() as u64;
            }
            p
        });
        EngineStateDto {
            engine_protocol: ENGINE_PROTOCOL_VERSION,
            instance_id: self.instance_id.clone(),
            revision: self.revision,
            project: self.project.to_string_lossy().into_owned(),
            file: self.relative_file(),
            file_abs: self.file.as_ref().map(|p| p.to_string_lossy().into_owned()),
            source_fingerprint: self.source_fingerprint(),
            case_revision: self.case_revision,
            target: self.resolved_target(),
            model_name: self.assembly.name.clone(),
            build: self.build_status(),
            bounds: self.assembly.bounds.map(|(lo, hi)| BoundsDto { lo, hi }),
            time_span: [self.assembly.time_span.0, self.assembly.time_span.1],
            t: self.t,
            focus: self.focus.clone(),
            subsystems: self.subsystems_dto.clone(),
            parts,
            studies: if self.loading { Vec::new() } else { self.studies.as_ref().clone() },
            declared_requirements: if self.loading { Vec::new() } else { self.declared_requirements.clone() },
            checks_meta: if self.loading { None } else { self.checks_meta.clone() },
            checks_state: if self.loading { EvidenceState::Unavailable } else { self.checks_state },
            checks,
            mass_state: match self.mass_status {
                _ if self.loading => EvidenceState::Unavailable,
                MassStatus::Weighing if !self.part_masses.is_empty() => EvidenceState::Ready,
                _ => EvidenceState::from(&self.mass_status),
            },
            mass: self.mass(true).0,
            camera: self.camera.clone(),
            view: self.view,
            slice: self.slice.clone(),
            ghosting: self.ghosting,
            keep_parts: self.keep_parts.clone(),
            part_colors: self.part_colors.clone(),
            overlays: self.visible_overlays().iter().map(|o| o.overlay.summary()).collect(),
            selection: self.selected(),
            catalog: self.catalog_dto.clone(),
            examples: self.examples_dto.clone(),
            load_ms: self.load_ms,
            boxes: self.boxes,
            bundle_revision: self.shown.as_ref().map_or(0, |shown| shown.revision),
            scene_for_file: self.file.as_ref().is_some_and(|file| self.shows_scene_for(file, self.target.as_deref())),
            refining: self.refining,
            older: self.older,
            build_progress,
            mcp_url: self.mcp_url.clone(),
            params: self.inputs.params.clone(),
            sweep: self.inputs.sweep.as_ref().map(|s| SweepDto { name: s.name.clone(), lo: s.lo, hi: s.hi, t: s.t, owner: self.sweep_owner.clone() }),
            shown_sweep: self.shown.as_ref().and(self.shown_inputs.sweep.as_ref()).map(|s| SweepDto { name: s.name.clone(), lo: s.lo, hi: s.hi, t: s.t, owner: None }),
            shows_file: self.shows_file(),
            dropped_params: self.dropped_params.clone(),
            picture_notes: self.assembly.picture_notes.clone(),
            live_params: self.assembly.live_params.clone(),
            sse_json: OnceLock::new(),
        }
    }

    /// What is shown, which is `path`, to show again, and its inputs and target.
    pub(crate) fn as_shown(&self, path: &Path) -> Option<(LoadedGeometry, OpenInputs, Option<String>)> {
        let shown = self.shown.as_ref()?.again();
        let (assembly, studies, part_bounds, watched) = (self.assembly.clone(), self.studies.clone(), self.part_bounds.clone(), self.shown_watched.clone());
        Some((
            LoadedGeometry {
                path: path.to_path_buf(),
                assembly,
                studies,
                part_bounds,
                watched,
                reads: Arc::default(),
                boxes: self.boxes,
                pending_bodies: 0,
                older: self.older,
                kept: false,
                load_ms: 0,
                placed: None,
                shown,
            },
            self.shown_inputs.clone(),
            self.shown_target.clone(),
        ))
    }

    /// Shows the model as it was before what is shown now, where it still can be.
    pub(crate) fn show_before(&mut self) {
        self.warm_target &= !self.refining;
        let Some((was, inputs, target)) = self.before.take().filter(|(was, ..)| was.shown.drawable()) else { return };
        self.show_previous(was, inputs);
        // A different target may have been requested while the preview was on screen.
        self.shown_target = target;
    }

    /// Restore only the picture. The latest attempt still owns the error and watches.
    pub(crate) fn show_previous(&mut self, was: LoadedGeometry, inputs: OpenInputs) {
        let same = self.assembly.file == was.assembly.file && self.assembly.what == was.assembly.what;
        self.warm_target = !was.older;
        self.shown_watched = was.watched;
        if was.older {
            self.load_ms = Some(was.load_ms);
        }
        (self.assembly, self.part_bounds, self.boxes, self.older, self.shown_inputs) = (was.assembly, was.part_bounds, was.boxes, was.older, inputs);
        self.sync_assembly_dtos();
        self.show(was.shown);
        if same {
            self.follow_selection(true);
        } else {
            self.reset_model_view();
        }
    }

    pub(crate) fn reset_model_view(&mut self) {
        self.timed_out_sources = None;
        self.selection_floor = self.bundle_revision;
        self.t = self.assembly.time_span.0;
        self.focus = None;
        self.selection = None;
        self.part_colors.clear();
        self.ghosting = false;
        self.keep_parts.clear();
    }

    /// A revision belongs to one bundle for this engine instance, even across project switches: what is up already keeps its own.
    pub(crate) fn show(&mut self, mut shown: Shown) {
        self.shown_target.clone_from(&self.target);
        if shown.revision != 0 && shown.revision == self.bundle_revision && self.shown.is_some() {
            return;
        }
        self.bundle_revision = self.bundle_revision.wrapping_add(1);
        self.bundle_fetched = None;
        shown.revision = self.bundle_revision;
        self.shown = Some(Arc::new(shown));
    }

    pub(crate) fn upsert_overlay(&mut self, overlay: SimOverlay, pre_encoded: Option<Bytes>) {
        self.overlay_version = self.overlay_version.wrapping_add(1);
        let entry = StoredOverlay::new(self.overlay_version, overlay, pre_encoded);
        if let Some(slot) = self.overlays.iter_mut().find(|o| o.overlay.id == entry.overlay.id) {
            *slot = entry;
        } else {
            self.overlays.push(entry);
        }
    }

    pub(crate) fn set_check_metadata(&mut self, run: Option<crate::checks::CheckRun>) {
        let Some(run) = run else {
            self.declared_requirements.clear();
            self.checks_meta = None;
            return;
        };
        self.declared_requirements = run.declared_requirements.into_iter().map(|r| DeclaredRequirementDto { name: r.name, claim: r.claim, source: r.source, own: r.own }).collect();
        self.checks_meta = Some(ChecksMetaDto {
            unfinished_requirements: None,
            coverage_line: run.coverage_line,
            has_cases: run.has_cases,
            stopped: run.stopped,
            not_checked: run.not_checked,
            not_checked_note: run.not_checked_note,
            t_span: run.t_span,
        });
    }

    pub(crate) fn clear_evidence(&mut self, events: &broadcast::Sender<EngineEvent>) {
        self.withhold_evidence();
        self.overlays.clear();
        self.focused_witness = None;
        for (job_id, cancel) in self.solve_jobs.drain() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = events.send(EngineEvent::OverlayFailed { job_id, error: "model changed".into(), cancelled: true });
        }
    }

    /// A short automatic run can finish after a full run. Keep the inputs of
    /// both until their answers are retired together.
    pub(crate) fn watch_cases(&mut self, mut files: Vec<watch::Entry>) {
        if !files.is_empty() {
            let current = Arc::make_mut(&mut self.case_files);
            files.append(current);
            files.sort_by(|a, b| a.0.cmp(&b.0));
            files.dedup_by(|old, new| old.0 == new.0 && (old.1 == new.1 || old.2 == new.2));
            *current = files;
        }
    }

    pub(crate) fn begin_load(&mut self) {
        self.refining = false;
        self.in_flight_stamps = None;
        self.deferred_evidence = None;
        self.mass_after_check = false;
        self.check_retry = CheckRetry::Available;
        self.model_checks.stop();
        self.model_mass.stop();
        self.requirements.stop();
        if !self.case_files.is_empty() {
            self.case_files = Arc::default();
            self.checks.clear();
            self.set_check_metadata(None);
        }
        self.retire_view_commands();
    }

    pub(crate) fn retire_view_commands(&mut self) {
        self.load_gen = self.load_gen.wrapping_add(1);
        self.pending_camera = None;
        self.pending_playback = None;
        self.playhead_reads.clear();
        self.pending_snapshots.clear();
        self.snapshot_bundles.clear();
    }

    /// Forget a picture without retiring the active request, error or watches.
    pub(crate) fn clear_picture(&mut self) {
        self.shown = None;
        self.shown_target = None;
        self.shown_inputs = OpenInputs::default();
        self.before = None;
        self.bundle_fetched = None;
        self.assembly = Arc::new(Assembly::empty());
        self.studies = Arc::default();
        self.part_bounds = Arc::new(HashMap::new());
        self.sync_assembly_dtos();
        self.reset_model_view();
        self.load_ms = None;
        self.boxes = 0;
        self.warm_target = false;
        self.older = false;
        self.shown_watched = Arc::default();
    }

    /// Clears the loaded model and scene state (e.g. when switching to a project that does not own
    /// the previously opened file), stopping background jobs and releasing allocated buffers.
    pub(crate) fn clear_loaded_model(&mut self, events: &broadcast::Sender<EngineEvent>) {
        if let Some(prev) = self.cancel_load.take() {
            prev.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.begin_load();
        self.loading = false;
        self.build_progress = None;
        self.build_started = None;
        self.clear_picture();
        self.recent.clear();
        self.file = None;
        self.target = None;
        self.watched = Arc::new(Vec::new());
        self.build = BuildStatus::Empty;
        self.last_build_error = None;
        self.clear_evidence(events);
        self.inputs = OpenInputs::default();
        self.dropped_params.clear();
        self.sweep_refused = None;
        self.sweep_owner = None;
        self.asked = None;
        // Any open still running or asked was of the model now closed.
        self.request = self.request.wrapping_add(1);
        self.load_request = self.request;
    }
}
