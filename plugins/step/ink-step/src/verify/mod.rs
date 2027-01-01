//! Step 1A: Independent 5-gate STEP <-> Ink geometric equivalence verifier in pure Rust.
//!
//! Never trusts "valid STEP" or a single metric. Independently checks:
//! 1. Structural B-rep integrity (SolidCore validity, closed solids, untessellated fail-closed,
//!    buried interior solid detection, and classification of analytic and faceted surfaces)
//! 2. Two-way surface distance in fixed frame (alignment: none):
//!    - STEP -> Ink: per-face + area-weighted samples evaluated against Ink field + sign probes
//!    - Ink -> STEP: zero-projected Ink mesh samples measured to exact SolidCore boundary faces
//! 3. Volume balance (SolidCore volume vs Ink certified mass/volume)
//! 4. Bounding box agreement (SolidCore bounds vs Ink bounds)
//! 5. Critical interface accuracy (bore/boss radial ray probes, planar faces, mounting frames)

mod pipeline;
mod prepare;
mod refine;
mod sampling;
mod verdict;
mod volume;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::frames::extract_mounting_frames;
use crate::ink_cli::InkCtx;
use crate::math::{round3, round4};
use crate::step_io::{LoadedStep, StepReadError, read_step};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(prefix: &str) -> Result<Self, String> {
        Self::new_in(&std::env::temp_dir(), prefix)
    }

    pub(crate) fn new_in(parent: &Path, prefix: &str) -> Result<Self, String> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let pid = std::process::id();
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("{prefix}{pid}-{nanos}-{seq}"));
        fs::create_dir(&dir).map_err(|e| format!("create temp dir: {e}"))?;
        Ok(Self { path: dir })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone, Debug)]
pub struct VerifyOptions {
    pub solid: Option<usize>,
    pub target: Option<String>,
    pub params: Vec<String>,
    pub tol_mm: f64,
    pub vol_tol_pct: f64,
    pub samples: usize,
    pub per_face_min: usize,
    pub mesh_res_mm: Option<f64>,
    pub mass_res_mm: Option<f64>,
    pub require_analytic: bool,
    pub allow_untessellated: bool,
    pub seed: u64,
    /// Fitted (`--freeform`) evidence: every STEP sample must sit between Ink field values of
    /// opposite sign within the tolerance along its face normal, a root bracketed in space
    /// rather than a small field value (which is no distance for a non-distance field).
    pub freeform: bool,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            solid: None,
            target: None,
            params: vec![],
            tol_mm: 0.05,
            vol_tol_pct: 0.5,
            samples: 4000,
            per_face_min: 12,
            mesh_res_mm: None,
            mass_res_mm: None,
            require_analytic: false,
            allow_untessellated: false,
            seed: 1,
            freeform: false,
        }
    }
}

/// The deviation a fitted (`--freeform`) part is certified within (mm), however loose `--tol`.
pub const FREEFORM_TOL_MM: f64 = 0.01;

/// Fitted-evidence spatial brackets: a STEP sample is offset this fraction of the tolerance to
/// either side along its normal, smallest first; the first pair of opposite sign bounds its
/// distance to Ink's boundary.
pub(crate) const FREEFORM_BRACKETS: [f64; 6] = [0.001, 0.01, 0.125, 0.25, 0.5, 1.0];

pub fn inspect_loaded_step_json(step: &LoadedStep, elapsed_secs: f64) -> Value {
    let frames = extract_mounting_frames(step);
    let mut out = json!({
        "ok": true,
        "passed": true,
        "backend": "solidcore",
        "step": step.path,
        "step_sha256": step.sha256,
        "structural": {
            "valid": step.valid,
            "n_solids": step.solid_summaries.len(),
            "all_closed": step.all_closed,
            "orphan_shells": step.orphan_shells,
            "orphan_faces": 0,
            "max_brep_tol_mm": step.max_brep_tol_mm,
            "declared_unit": step.declared_unit,
            "face_types": step.face_types,
            "face_type_areas_mm2": step.face_type_areas_mm2,
            "analytic_area_fraction": step.analytic_area_fraction,
            "untessellated_faces": step.untessellated_faces,
            "faceted_warning": step.faceted_warning,
        },
        "volume_mm3": round4(step.volume_mm3),
        "area_mm2": step.area_mm2,
        "bounds": {
            "min_mm": step.bounds_min_mm,
            "max_mm": step.bounds_max_mm,
            "size_mm": [
                round4(step.bounds_max_mm[0] - step.bounds_min_mm[0]),
                round4(step.bounds_max_mm[1] - step.bounds_min_mm[1]),
                round4(step.bounds_max_mm[2] - step.bounds_min_mm[2]),
            ],
        },
        "solids": step.solid_summaries,
        "features": step.features,
        "mounting_frames": frames,
        "seconds": round3(elapsed_secs),
    });
    if !step.read_failures.is_empty() {
        out["unread_solids"] = json!(step.read_failures);
        out["warning"] = json!(unread(step));
    }
    if !step.assembly_tree.is_empty() {
        out["assembly_tree"] = serde_json::to_value(&step.assembly_tree).unwrap_or(json!([]));
    }
    if !step.pmi.is_empty() {
        out["pmi"] = serde_json::to_value(&step.pmi).unwrap_or(json!({}));
    }
    out
}

/// Which solids of a file could not be read, and why.
pub(crate) fn unread(step: &LoadedStep) -> String {
    let (bad, good) = (step.read_failures.len(), step.solid_summaries.len());
    format!("{bad} solid(s) of {} could not be read, and only the other {good} are here ({})", step.path, step.read_failures.join("; "))
}

pub fn inspect_step_json(step_path: &Path, deflection_mm: f64) -> Result<Value, StepReadError> {
    let t0 = Instant::now();
    let step = read_step(step_path, None, deflection_mm)?;
    Ok(inspect_loaded_step_json(&step, t0.elapsed().as_secs_f64()))
}

pub(crate) fn readback_chord(tol_mm: f64) -> f64 {
    (tol_mm * 0.1).clamp(0.002, 0.01)
}

pub fn verify_step_ink(ctx: &InkCtx, ink_path: &Path, step_path: &Path, opts: &VerifyOptions) -> Result<Value, StepReadError> {
    let t0 = Instant::now();
    let chord = readback_chord(opts.tol_mm);
    let step = read_step(step_path, opts.solid, chord)?;
    verify_loaded_step_ink_timed(ctx, ink_path, &step, opts, t0)
}

pub fn verify_loaded_step_ink(ctx: &InkCtx, ink_path: &Path, step: &LoadedStep, opts: &VerifyOptions) -> Result<Value, StepReadError> {
    verify_loaded_step_ink_timed(ctx, ink_path, step, opts, Instant::now())
}

fn verify_loaded_step_ink_timed(ctx: &InkCtx, ink_path: &Path, step: &LoadedStep, opts: &VerifyOptions, t0: Instant) -> Result<Value, StepReadError> {
    let mut results = verify_many_loaded_step_ink_timed(ctx, ink_path, &[(step, opts.clone())], t0, None);
    results.pop().unwrap_or_else(|| Err(StepReadError::Failed("verification returned no result".into())))
}

pub use self::pipeline::PrefetchedInk;

/// Verify multiple already-loaded STEP slices against one Ink file (e.g. every instance of an
/// assembly) using batched `ink` subprocesses, each item's steps run as soon as their inputs
/// are ready (`pipeline`).
pub fn verify_many_loaded_step_ink(ctx: &InkCtx, ink_path: &Path, items: &[(&LoadedStep, VerifyOptions)]) -> Vec<Result<Value, StepReadError>> {
    verify_many_loaded_step_ink_timed(ctx, ink_path, items, Instant::now(), None)
}

/// Same as [`verify_many_loaded_step_ink`], accepting pre-fetched `BoundsAll`/`MassAll` results
/// computed in parallel with STEP readback.
pub fn verify_many_loaded_step_ink_with_prefetch(
    ctx: &InkCtx,
    ink_path: &Path,
    items: &[(&LoadedStep, VerifyOptions)],
    prefetched: Option<PrefetchedInk>,
) -> Vec<Result<Value, StepReadError>> {
    verify_many_loaded_step_ink_timed(ctx, ink_path, items, Instant::now(), prefetched)
}

fn verify_many_loaded_step_ink_timed(
    ctx: &InkCtx,
    ink_path: &Path,
    items: &[(&LoadedStep, VerifyOptions)],
    t0: Instant,
    prefetched: Option<PrefetchedInk>,
) -> Vec<Result<Value, StepReadError>> {
    let n_items = items.len();
    if n_items == 0 {
        return Vec::new();
    }
    // What was read is not the file: comparing with it would answer about some other part.
    if let Some((step, _)) = items.iter().find(|(s, _)| !s.read_failures.is_empty()) {
        return (0..n_items).map(|_| Err(StepReadError::Failed(format!("no verdict: {}", unread(step))))).collect();
    }
    let tmp = match TempDir::new("ink-step-verify-") {
        Ok(t) => t,
        Err(e) => {
            return (0..n_items).map(|_| Err(StepReadError::Failed(e.clone()))).collect();
        }
    };

    let warm_ctx = ctx.with_warm_workers();
    pipeline::verify_items(&warm_ctx, ink_path, items, &tmp.path, t0, prefetched)
}
