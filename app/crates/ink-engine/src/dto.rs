//! Wire types the engine serves over HTTP and streams as server-sent events.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use ink_viewport::OverlaySummary;
use serde::Serialize;

use crate::model_mass::MassStatus;
use crate::viewer_mcp::{BuildStatus, CameraPose, MassSummary, PlaybackAction, Selection, SlicePlane, ViewPreset};

pub(crate) const ENGINE_PROTOCOL_VERSION: u32 = 1;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StudyDto {
    pub(crate) name: String,
    pub(crate) kind: &'static str,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeclaredRequirementDto {
    pub(crate) name: String,
    pub(crate) claim: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
    pub(crate) own: bool,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChecksMetaDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) unfinished_requirements: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) coverage_line: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) has_cases: bool,
    pub(crate) stopped: bool,
    pub(crate) not_checked: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) not_checked_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) t_span: Option<[f64; 2]>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PartDto {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) subsystem: String,
    pub(crate) group: String,
    pub(crate) sku: String,
    pub(crate) material: Option<String>,
    pub(crate) density_kg_m3: Option<f64>,
    pub(crate) mass_g: Option<f64>,
    pub(crate) color: [f32; 3],
    pub(crate) lo: [f32; 3],
    pub(crate) hi: [f32; 3],
    pub(crate) size_mm: Option<[f32; 3]>,
    pub(crate) frames: Vec<String>,
    pub(crate) placed_on: Vec<String>,
    /// Why it is only a guess at where a wire would lie: what the wire was refused for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) guess: Option<String>,
    pub(crate) mpn: Option<String>,
    pub(crate) manufacturer: Option<String>,
    pub(crate) catalog_name: Option<String>,
    pub(crate) supplier_part: Option<String>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SubsystemDto {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CheckStatusDto {
    Pass,
    Warn,
    Fail,
    Running,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<String>,
    pub(crate) name: String,
    pub(crate) status: CheckStatusDto,
    pub(crate) detail: String,
    pub(crate) subsystem: Option<String>,
    pub(crate) part: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) witness_t: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) witness_pair: Option<[String; 2]>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogEntryDto {
    pub(crate) name: String,
    pub(crate) path: String,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BuildProgressDto {
    pub(crate) phase: &'static str,
    pub(crate) done: usize,
    pub(crate) total: usize,
    pub(crate) elapsed_ms: u64,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BoundsDto {
    pub(crate) lo: [f32; 3],
    pub(crate) hi: [f32; 3],
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EvidenceState {
    Unavailable,
    Pending,
    Ready,
    Failed,
}

impl From<&MassStatus> for EvidenceState {
    fn from(status: &MassStatus) -> Self {
        match status {
            MassStatus::Nothing | MassStatus::NoCli => Self::Unavailable,
            MassStatus::Weighing => Self::Pending,
            MassStatus::Done(_) => Self::Ready,
            MassStatus::Failed(_) => Self::Failed,
        }
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EngineStateDto {
    pub(crate) engine_protocol: u32,
    pub(crate) instance_id: String,
    pub(crate) revision: u64,
    pub(crate) project: String,
    pub(crate) file: Option<String>,
    pub(crate) file_abs: Option<String>,
    // The supervisor reads this prefix without decoding the large parts and checks arrays.
    pub(crate) refining: bool,
    pub(crate) build: BuildStatus,
    pub(crate) source_fingerprint: Option<String>,
    /// Changes when an input used only in an alternate case changes.
    pub(crate) case_revision: u64,
    pub(crate) target: Option<String>,
    pub(crate) model_name: String,
    pub(crate) bounds: Option<BoundsDto>,
    pub(crate) time_span: [f64; 2],
    pub(crate) t: f64,
    pub(crate) focus: Option<String>,
    pub(crate) subsystems: Arc<Vec<SubsystemDto>>,
    pub(crate) parts: Arc<Vec<PartDto>>,
    pub(crate) studies: Vec<StudyDto>,
    pub(crate) declared_requirements: Vec<DeclaredRequirementDto>,
    pub(crate) checks_meta: Option<ChecksMetaDto>,
    pub(crate) checks_state: EvidenceState,
    pub(crate) checks: Vec<CheckDto>,
    pub(crate) mass_state: EvidenceState,
    pub(crate) mass: Option<MassSummary>,
    pub(crate) camera: Option<CameraPose>,
    pub(crate) view: Option<ViewPreset>,
    pub(crate) slice: Option<SlicePlane>,
    pub(crate) ghosting: bool,
    pub(crate) keep_parts: Vec<String>,
    pub(crate) part_colors: BTreeMap<String, [f64; 3]>,
    pub(crate) overlays: Vec<OverlaySummary>,
    pub(crate) selection: Option<Selection>,
    pub(crate) catalog: Arc<Vec<CatalogEntryDto>>,
    pub(crate) examples: Arc<Vec<CatalogEntryDto>>,
    pub(crate) load_ms: Option<u64>,
    pub(crate) boxes: usize,
    pub(crate) bundle_revision: u64,
    /// True when the scene belongs to the requested file, even if its latest build failed.
    pub(crate) scene_for_file: bool,
    /// What is shown is as another version of Ink left it, until this one has built the model.
    pub(crate) older: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) build_progress: Option<BuildProgressDto>,
    pub(crate) mcp_url: String,
    /// Values the viewer gives the file's params (`POST /params`), canonical: the view is not the
    /// file's own. Absent: the file's values.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) params: BTreeMap<String, f64>,
    /// A param swept as the timeline (`POST /params/sweep`): `t` and `timeSpan` are the sweep's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sweep: Option<SweepDto>,
    /// The sweep the scene at `bundleRevision` was drawn with, preview or exact: its timeline is
    /// that sweep's, even while another open builds. Absent: the scene's timeline is the file's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) shown_sweep: Option<SweepDto>,
    /// The scene shows the file's own values, asked and drawn: checks and mass describe only such
    /// a scene, so they wait (unavailable) while it previews others.
    pub(crate) shows_file: bool,
    /// Values given that the last load refused, dropped from `params`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) dropped_params: Vec<DroppedParamDto>,
    /// What of the picture is not as the model has it, for the viewer to say.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) picture_notes: Vec<String>,
    /// Params the engine draws moved as they are dragged (`POST /params/sweep`), though `ink check` may say `rebuild`: it reads
    /// the wires between moving parts as they were laid, and here they follow.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) live_params: Vec<String>,
    #[serde(skip)]
    #[cfg_attr(test, schemars(skip))]
    pub(crate) sse_json: OnceLock<Arc<String>>,
}

/// A param swept as the timeline: at playhead `u` of `[0, 1]` it is `lo * (1 - u) + hi * u`, every
/// other param as `params` gives it, and the file's own time held at `t`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SweepDto {
    pub(crate) name: String,
    pub(crate) lo: f64,
    pub(crate) hi: f64,
    pub(crate) t: f64,
    /// The viewer tab that armed it (`POST /params/sweep`'s `writer.tab`): only it may disarm it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) owner: Option<String>,
}

/// A value given a param that a load refused, and why.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DroppedParamDto {
    pub(crate) name: String,
    pub(crate) reason: String,
}

impl EngineStateDto {
    /// Serializes `{"type":"state","state":<self>}` once and caches it on this DTO so every
    /// connected SSE subscriber shares the same buffer without re-running serde.
    pub(crate) fn sse_event_json(&self) -> Arc<String> {
        self.sse_json.get_or_init(|| state_event(&serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string()))).clone()
    }

    /// Pre-populates the cached SSE event payload from an already-serialized state JSON slice.
    pub(crate) fn seed_sse_json(&self, state_json: &str) {
        let _ = self.sse_json.get_or_init(|| state_event(state_json));
    }
}

fn state_event(state_json: &str) -> Arc<String> {
    Arc::new(format!(r#"{{"type":"state","state":{state_json}}}"#))
}

/// Seeking is the time argument of viewer_inspect, never a fourth viewer_playback action.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum PlaybackIntent {
    Seek {
        t: f64,
    },
    #[serde(untagged)]
    Control {
        action: PlaybackAction,
    },
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum EngineEvent {
    State {
        state: Arc<EngineStateDto>,
    },
    CameraCommand {
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        bundle_revision: Option<u64>,
        focus: Option<String>,
        view: Option<ViewPreset>,
        pose: Option<CameraPose>,
        /// The bot thread whose `viewer_camera` call this is, when its client named one.
        #[serde(skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
    },
    /// Transient intent for this exact model. Never replay on reconnect or after a reload.
    PlaybackCommand {
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(flatten)]
        intent: PlaybackIntent,
        bundle_revision: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
    },
    PlayheadRequest {
        request_id: String,
        bundle_revision: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
    },
    SnapshotRequest {
        request_id: String,
        view: Option<ViewPreset>,
        camera: Option<CameraPose>,
        focus: Option<String>,
        slice: Option<SlicePlane>,
        t: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        only: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        hide: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        bundle_url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        min_bundle_revision: Option<u64>,
        width: Option<u32>,
        height: Option<u32>,
    },
    #[serde(rename_all = "camelCase")]
    OverlayProgress {
        job_id: String,
        stage: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fraction: Option<f32>,
    },
    #[serde(rename_all = "camelCase")]
    OverlayReady {
        job_id: String,
        overlay: OverlaySummary,
    },
    #[serde(rename_all = "camelCase")]
    OverlayFailed {
        job_id: String,
        error: String,
        cancelled: bool,
    },
}

#[cfg(test)]
mod schema {
    use super::*;
    use schemars::{JsonSchema, generate::SchemaSettings};

    /// An HTTP /state response or an /events message.
    #[derive(JsonSchema)]
    #[schemars(untagged)]
    #[allow(dead_code)]
    enum EngineDto {
        State(Box<EngineStateDto>),
        Event(Box<EngineEvent>),
    }

    #[test]
    fn engine_dto_schema() {
        // The serialize contract distinguishes required nullable values from omitted fields.
        let generator = SchemaSettings::draft2020_12().for_serialize().into_generator();
        let mut schema = serde_json::to_value(generator.into_root_schema_for::<EngineDto>()).unwrap();
        schema.sort_all_objects();
        let defs = &schema["$defs"];
        let mass = &defs["MassSummary"]["required"];
        for field in ["total_g", "weighed_parts", "center_of_mass_mm"] {
            assert!(mass.as_array().unwrap().iter().any(|key| key == field), "missing mass.{field}");
        }
        let generated = format!("{}\n", serde_json::to_string_pretty(&schema).unwrap());
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schema/engine-dto.schema.json");
        if std::env::var("UPDATE_SCHEMA").as_deref() == Ok("1") {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &generated).unwrap();
        }
        assert!(
            std::fs::read(&path).is_ok_and(|bytes| bytes == generated.as_bytes()),
            "Engine DTO schema drifted. From the workspace run UPDATE_SCHEMA=1 cargo test --locked -p ink-engine engine_dto_schema"
        );
    }
}
