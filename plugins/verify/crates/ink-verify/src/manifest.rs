//! Declarative multi-gate verification manifest schema & runner (`verify` command).
//!
//! A manifest names one `.ink` assembly and any of three gates:
//!
//! ```json
//! {
//!   "assembly": "gearbox.ink",
//!   "precision": "fine",
//!   "interfere": { "min-clearance": 0.05, "t-span": "0:2" },
//!   "sequence": { "steps": [{ "parts": ["cover"], "path": { "kind": "linear", "direction": [0,0,1], "travel_mm": 40 } }] },
//!   "wall":     [{ "part": "housing", "min_wall_mm": 1.2 }]
//! }
//! ```
//!
//! `interfere` holds options of `ink interfere` by their own names (`{}` for none), and the gate passes where that
//! command does. `sequence` and `wall` are partial: any omitted option takes its library default, and a wall gate that
//! does not set `precision` inherits the manifest's. Relative `assembly` paths resolve against the manifest's own directory.

use crate::interfere;
use crate::scene::AssemblyScene;
use crate::sequence::{SequenceOptions, check_sequence};
use crate::types::{CheckVerdict, PrecisionPreset, SequenceResult, SequenceStepSpec, SweptPath, WallOptions, WallOutcome, WallThicknessResult};
use crate::wall;
use ink_core::V3;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::Path;
use std::time::Instant;

/// Declarative multi-gate verification manifest (`interfere`, `sequence`, `wall`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyManifest {
    /// Path to the `.ink` assembly (relative paths resolve against the manifest directory).
    pub assembly: String,
    #[serde(default)]
    pub target: Option<String>,
    /// Evaluation time (s) the scene is loaded at (defaults to the start of its t-span, or 0).
    #[serde(default)]
    pub at_time_s: Option<f64>,
    #[serde(default)]
    pub precision: PrecisionPreset,
    /// Options of `ink interfere`, each a value, `true`, or a list of values.
    #[serde(default)]
    pub interfere: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub sequence: Option<SequenceGateSpec>,
    #[serde(default)]
    pub wall: Vec<WallGateSpec>,
}

impl VerifyManifest {
    pub fn has_gates(&self) -> bool {
        self.interfere.is_some() || self.sequence.is_some() || !self.wall.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceGateSpec {
    pub steps: Vec<SequenceStepSpec>,
    #[serde(default)]
    pub welds: Vec<(String, String)>,
    #[serde(default)]
    pub min_clearance_mm: f64,
}

#[derive(Clone, Debug)]
pub struct WallGateSpec {
    pub part: String,
    pub options: WallOptions,
    pub at_time_explicit: bool,
}

impl Serialize for WallGateSpec {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = match serde_json::to_value(&self.options).map_err(serde::ser::Error::custom)? {
            serde_json::Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        if !self.at_time_explicit {
            map.remove("at_time_s");
        }
        map.insert("part".into(), serde_json::Value::String(self.part.clone()));
        map.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for WallGateSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut obj = match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Object(m) => m,
            _ => return Err(serde::de::Error::custom("wall gate entry must be a JSON object")),
        };
        let part = match obj.remove("part") {
            Some(serde_json::Value::String(s)) => s,
            Some(_) => return Err(serde::de::Error::custom("wall gate 'part' must be a string")),
            None => return Err(serde::de::Error::missing_field("part")),
        };
        let at_time_explicit = obj.contains_key("at_time_s");
        let options: WallOptions = merge_onto_default(serde_json::Value::Object(obj)).map_err(serde::de::Error::custom)?;
        Ok(Self { part, options, at_time_explicit })
    }
}

/// Combined multi-gate verification report.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerifyReport {
    pub passed: bool,
    /// `incomplete` where nothing failed and `ink interfere` could not settle all it was asked, or a wire is not laid.
    pub verdict: CheckVerdict,
    pub assembly: String,
    /// What `ink interfere` answered, as it gave it.
    pub interfere: Option<serde_json::Value>,
    pub sequence_result: Option<SequenceResult>,
    pub wall_results: Vec<WallThicknessResult>,
    pub problems: Vec<String>,
    pub total_wall_ms: f64,
}

impl VerifyReport {
    /// A wall gate needs a valid measurement and a minimum on every requested part.
    pub fn wall_gate_counts(&self) -> (usize, usize) {
        let mut thin = 0;
        let mut unjudged = 0;
        for w in &self.wall_results {
            match w.outcome() {
                WallOutcome::Passed => {}
                WallOutcome::Failed => thin += 1,
                WallOutcome::MeasuredOnly | WallOutcome::Incomplete => unjudged += 1,
            }
        }
        (thin, unjudged)
    }
}

fn merge_onto_default<T: Default + Serialize + DeserializeOwned>(given: serde_json::Value) -> Result<T, String> {
    let serde_json::Value::Object(given) = given else {
        return Err("gate options must be a JSON object".into());
    };
    let mut base = serde_json::to_value(T::default()).map_err(|e| e.to_string())?;
    let serde_json::Value::Object(fields) = &mut base else {
        return Err("gate defaults are not an object".into());
    };
    for (k, v) in given {
        if !fields.contains_key(&k) {
            let known: Vec<&str> = fields.keys().map(String::as_str).collect();
            return Err(format!("unknown option '{k}' (expected one of: {})", known.join(", ")));
        }
        fields.insert(k, v);
    }
    serde_json::from_value(base).map_err(|e| e.to_string())
}

/// Parse a manifest from JSON text. Gates that omit `precision` inherit the top-level preset.
pub fn parse_manifest(text: &str) -> Result<VerifyManifest, String> {
    let mut value: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("invalid manifest JSON: {e}"))?;
    let obj = value.as_object_mut().ok_or("manifest must be a JSON object")?;
    if let Some(gone) = ["static", "poses"].into_iter().find(|k| obj.contains_key(*k)) {
        return Err(format!(
            "\"{gone}\" is no longer a gate: write \"interfere\": {{}}, which asks `ink interfere` over the whole motion, with any of its options by name ({{\"min-clearance\": 0.1, \"t\": 0}})"
        ));
    }
    if let Some(precision) = obj.get("precision").cloned() {
        let inherit = |gate: &mut serde_json::Value| {
            if let Some(g) = gate.as_object_mut() {
                g.entry("precision").or_insert_with(|| precision.clone());
            }
        };
        if let Some(serde_json::Value::Array(walls)) = obj.get_mut("wall") {
            walls.iter_mut().for_each(inherit);
        }
    }
    serde_json::from_value(value).map_err(|e| format!("invalid manifest: {e}"))
}

/// Read and parse a manifest file.
pub fn load_manifest(path: &Path) -> Result<VerifyManifest, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read manifest {}: {e}", path.display()))?;
    parse_manifest(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Load the manifest's assembly (relative to `base_dir`).
pub fn load_manifest_scene(manifest: &VerifyManifest, base_dir: &Path) -> Result<AssemblyScene, String> {
    let path = base_dir.join(&manifest.assembly);
    if !path.is_file() {
        return Err(format!("assembly not found: {}", path.display()));
    }
    AssemblyScene::load_file(&path, manifest.target.as_deref(), manifest.at_time_s)
}

/// Run every gate against an already-loaded scene (so callers can reuse it, e.g. for reports).
///
/// `Err` means the manifest could not be evaluated (unknown part, no time span, ...);
/// geometric failures are reported through `passed = false` and `problems`.
pub fn run_manifest_on_scene(manifest: &VerifyManifest, scene: &AssemblyScene) -> Result<VerifyReport, String> {
    let t0 = Instant::now();
    let at_time = manifest.at_time_s.unwrap_or(scene.ctx.t);
    let mut problems = Vec::new();
    let mut gate_failed = |gate: &str, passed: bool, gate_problems: &[String], fallback: String| {
        problems.extend(gate_problems.iter().map(|p| format!("[{gate}] {p}")));
        if !passed && gate_problems.is_empty() {
            problems.push(format!("[{gate}] {fallback}"));
        }
    };

    let resolve_part = |name: &str, ctx_label: &str| -> Result<String, String> {
        let idx = scene.find_part(name).map_err(|e| format!("{ctx_label}: {e}"))?;
        Ok(scene.parts[idx].name.clone())
    };
    let resolve_pair_list = |pairs: &[(String, String)], ctx_label: &str| -> Result<Vec<(String, String)>, String> {
        pairs.iter().map(|(a, b)| Ok((resolve_part(a, ctx_label)?, resolve_part(b, ctx_label)?))).collect()
    };

    let sequence_result = match &manifest.sequence {
        Some(spec) => {
            if spec.steps.is_empty() {
                return Err("sequence gate: specify at least one installation step".into());
            }
            let mut steps = Vec::with_capacity(spec.steps.len());
            for s in &spec.steps {
                let mut sc = s.clone();
                sc.parts = s.parts.iter().map(|p| resolve_part(p, "sequence gate step")).collect::<Result<_, _>>()?;
                sc.sliding = s.sliding.iter().map(|p| resolve_part(p, "sequence gate sliding")).collect::<Result<_, _>>()?;
                steps.push(sc);
            }
            let opts = SequenceOptions {
                default_min_clearance_mm: spec.min_clearance_mm,
                precision: manifest.precision,
                welds: resolve_pair_list(&spec.welds, "sequence gate welds")?,
                stop_on_first_failure: true,
                at_time_s: at_time,
            };
            let r = check_sequence(scene, &steps, &opts).map_err(|e| format!("sequence gate: {e}"))?;
            gate_failed("sequence", r.passed, &r.problems, format!("status {}", r.status));
            Some(r)
        }
        None => None,
    };

    let mut wall_results = Vec::with_capacity(manifest.wall.len());
    for spec in &manifest.wall {
        let idx = scene.find_part(&spec.part).map_err(|e| format!("wall gate: {e}"))?;
        let mut opts = spec.options.clone();
        if !spec.at_time_explicit {
            opts.at_time_s = at_time;
        }
        let r = wall::check_wall_thickness(scene, idx, &opts).map_err(|e| format!("wall gate '{}': {e}", spec.part))?;
        // A gate passes only on a judged measurement: a minimum asked for and met.
        let failure = match r.outcome() {
            WallOutcome::Passed => None,
            WallOutcome::Failed => {
                Some(format!("{}: thinnest wall {:.4} mm < {:.4} mm ({} violating rays)", r.part, r.thinnest_measured_mm, r.min_wall_mm.unwrap_or(0.0), r.n_violations))
            }
            WallOutcome::MeasuredOnly => Some(format!("{}: no min_wall_mm, so the wall gate measured but judged nothing", r.part)),
            WallOutcome::Incomplete => Some(format!("{}: no valid wall measurement ({} rays, all rejected)", r.part, r.n_rays)),
        };
        if let Some(why) = failure {
            gate_failed("wall", false, &[], why);
        }
        wall_results.push(r);
    }

    let mut verdict = CheckVerdict::from(problems.is_empty() && manifest.has_gates());
    if !manifest.has_gates() {
        problems.push("no verification gates configured — nothing was checked".into());
    }

    problems.extend(scene.not_laid.iter().map(ToString::to_string));
    if verdict == CheckVerdict::Passed && !scene.not_laid.is_empty() {
        verdict = CheckVerdict::Incomplete;
    }

    // Last: its time limit, if it is given one, ends every search after it.
    let clashes = match &manifest.interfere {
        Some(options) => {
            let mut options = options.clone();
            if let Some(target) = &manifest.target {
                options.entry("target").or_insert(target.clone().into());
            }
            if let Some(t) = manifest.at_time_s.filter(|_| !options.contains_key("t-span")) {
                options.entry("t").or_insert(t.into());
            }
            let answer = interfere::interfere(Path::new(&scene.source), &options).map_err(|e| format!("interfere gate: {e}"))?;
            if !interfere::passed(&answer) {
                problems.extend(interfere::problems(&answer).iter().map(|p| format!("[interfere] {p}")));
                if verdict == CheckVerdict::Passed {
                    verdict = if answer["verdict"] == "failed" { CheckVerdict::Failed } else { CheckVerdict::Incomplete };
                }
            }
            Some(answer)
        }
        None => None,
    };

    Ok(VerifyReport {
        passed: verdict == CheckVerdict::Passed,
        verdict,
        assembly: scene.source.clone(),
        interfere: clashes,
        sequence_result,
        wall_results,
        problems,
        total_wall_ms: t0.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Scaffold an editable build-order sequence from every part in `scene`.
///
/// Parts are ordered by where their bounding-box centre sits along `default_dir` (the
/// withdrawal direction). The lowest part is the stationary base (left out of the steps);
/// every other part becomes one step, inserted bottom-up and proven removable along
/// `default_dir` for `default_travel_mm`. This mirrors Runout's `--init-manifest`.
pub fn init_sequence_manifest(scene: &AssemblyScene, default_dir: V3, default_travel_mm: f64) -> SequenceGateSpec {
    let norm = (default_dir[0] * default_dir[0] + default_dir[1] * default_dir[1] + default_dir[2] * default_dir[2]).sqrt();
    let dir = if norm > 0.0 && norm.is_finite() { [default_dir[0] / norm, default_dir[1] / norm, default_dir[2] / norm] } else { [0.0, 0.0, 1.0] };
    let mut ordered: Vec<(f64, &str)> = scene
        .parts
        .iter()
        .map(|p| {
            let c = p.world_aabb.center();
            (c[0] * dir[0] + c[1] * dir[1] + c[2] * dir[2], p.name.as_str())
        })
        .collect();
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    let skip = usize::from(ordered.len() >= 2);
    let steps = ordered
        .into_iter()
        .skip(skip)
        .enumerate()
        .map(|(i, (_, name))| SequenceStepSpec {
            step_id: Some(format!("{:03}", i + 1)),
            parts: vec![name.to_string()],
            path: SweptPath::Linear { direction: dir, travel_mm: default_travel_mm },
            sliding: Vec::new(),
            tool_checks: Vec::new(),
            min_clearance_mm: None,
        })
        .collect();
    SequenceGateSpec { steps, welds: Vec::new(), min_clearance_mm: 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rigid::RigidTransform;
    use crate::scene::SceneBuilder;

    #[test]
    fn partial_gates_fill_defaults_and_inherit_precision() {
        let m = parse_manifest(
            r#"{"assembly": "a.ink", "precision": "fine",
                "interfere": {"min-clearance": 0.2},
                "wall": [{"part": "p", "min_wall_mm": 1.5}, {"part": "q", "precision": "draft"}]}"#,
        )
        .unwrap();
        assert_eq!(m.interfere.unwrap()["min-clearance"], 0.2);
        assert_eq!(m.wall[0].options.min_wall_mm, Some(1.5));
        assert_eq!(m.wall[0].options.precision, PrecisionPreset::Fine);
        assert_eq!(m.wall[0].options.n_samples, WallOptions::default().n_samples);
        assert_eq!(m.wall[1].options.precision, PrecisionPreset::Draft);
    }

    #[test]
    fn unknown_gate_option_is_an_error() {
        let err = parse_manifest(r#"{"assembly": "a.ink", "wall": [{"part": "p", "min_wal_mm": 0.2}]}"#).unwrap_err();
        assert!(err.contains("min_wal_mm"), "{err}");
    }

    #[test]
    fn a_gate_that_is_gone_says_what_to_write() {
        for gone in ["static", "poses"] {
            let err = parse_manifest(&format!(r#"{{"assembly": "a.ink", "{gone}": {{}}}}"#)).unwrap_err();
            assert!(err.contains(gone) && err.contains(r#"write "interfere": {}"#), "{err}");
        }
    }

    #[test]
    fn init_sequence_orders_parts_along_direction() {
        let mut b = SceneBuilder::new("stack");
        let (n, aabb) = b.box_centered([5.0, 5.0, 5.0]);
        let sid = b.add_shape("cube", n, aabb);
        b.add_part("top", sid, RigidTransform::from_translation([0.0, 0.0, 20.0]));
        b.add_part("base", sid, RigidTransform::from_translation([0.0, 0.0, 0.0]));
        b.add_part("mid", sid, RigidTransform::from_translation([0.0, 0.0, 10.0]));
        let scene = b.build();
        let spec = init_sequence_manifest(&scene, [0.0, 0.0, 2.0], 30.0);
        let names: Vec<&str> = spec.steps.iter().map(|s| s.parts[0].as_str()).collect();
        assert_eq!(names, ["mid", "top"]);
        assert_eq!(spec.steps[0].path, SweptPath::Linear { direction: [0.0, 0.0, 1.0], travel_mm: 30.0 });
        // Round-trips through the manifest schema.
        let json = serde_json::to_string(&spec).unwrap();
        let back: SequenceGateSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(back.steps.len(), 2);
    }
}
