//! Scanning an Orca / Bambu Studio profile tree, and resolving `inherits` / `include`.

use super::ProfileKind;
use crate::error::{Result, SlicerError};
use rayon::prelude::*;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The vendor Orca falls back to when a profile inherits a name its own vendor lacks (the
/// system filament library that vendor filaments and default filaments point into).
pub const SYSTEM_LIBRARY_VENDOR: &str = "OrcaFilamentLibrary";

/// Keys Orca ignores when a profile gives them as a percentage (`PrintConfigDef::handle_legacy`).
const LEGACY_PERCENT_DROPPED: &[&str] = &[
    "initial_layer_print_height",
    "initial_layer_speed",
    "internal_solid_infill_speed",
    "top_surface_speed",
    "support_interface_speed",
    "outer_wall_speed",
    "support_object_xy_distance",
];

/// One profile file: its identity and inheritance edges (values are read on resolution).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProfileEntry {
    pub vendor: String,
    pub kind: ProfileKind,
    pub name: String,
    pub path: PathBuf,
    pub inherits: Option<String>,
    pub includes: Vec<String>,
    /// Whether the profile is user-selectable (`"instantiation": "true"`), not a base/template.
    pub instantiable: bool,
    /// Machine profiles this one declares itself for (empty = no restriction stated here).
    pub compatible_printers: Vec<String>,
}

pub(super) struct Scan {
    pub entries: Vec<ProfileEntry>,
    /// `printer_model` name -> its machine model's `(default_bed_type, model_id)`.
    pub models: HashMap<String, (String, String)>,
    pub warnings: Vec<String>,
    /// The directory holding the vendor folders (`resources/profiles`).
    pub profiles_root: PathBuf,
}

const KIND_DIRS: [(&str, ProfileKind); 3] = [
    ("machine", ProfileKind::Machine),
    ("filament", ProfileKind::Filament),
    ("process", ProfileKind::Process),
];

fn is_vendor_dir(dir: &Path) -> bool {
    KIND_DIRS.iter().any(|(d, _)| dir.join(d).is_dir())
}

fn subdirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| SlicerError::Io(format!("reading {}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    Ok(out)
}

fn json_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for p in rd.filter_map(|e| e.ok().map(|e| e.path())) {
        if p.is_dir() {
            json_files(&p, out);
        } else if p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            out.push(p);
        }
    }
}

/// Read a profile file as a JSON object (UTF-8 BOM tolerated, as several vendors ship one).
pub(super) fn read_object(path: &Path) -> Result<Map<String, Value>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| SlicerError::Io(format!("reading {}: {e}", path.display())))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(SlicerError::InvalidConfig(format!(
            "{} is not a JSON object",
            path.display()
        ))),
        Err(e) => Err(SlicerError::InvalidConfig(format!(
            "{} is not valid JSON: {e}",
            path.display()
        ))),
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

enum Parsed {
    Entry(ProfileEntry),
    Model(String, (String, String)),
    Skip,
}

fn parse_file(vendor: &str, kind: ProfileKind, path: PathBuf) -> Result<Parsed> {
    let m = read_object(&path)?;
    let ty = m.get("type").and_then(Value::as_str).unwrap_or("");
    let name = m.get("name").and_then(Value::as_str).map(str::to_string);
    if ty == "machine_model" {
        let text = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        return Ok(match name {
            Some(n) => Parsed::Model(n, (text("default_bed_type"), text("model_id"))),
            None => Parsed::Skip,
        });
    }
    let Some(name) = name else {
        return Ok(Parsed::Skip);
    };
    let flag = |k: &str| match m.get(k) {
        Some(Value::String(s)) => s.trim() == "true" || s.trim() == "1",
        Some(Value::Bool(b)) => *b,
        _ => false,
    };
    Ok(Parsed::Entry(ProfileEntry {
        vendor: vendor.to_string(),
        kind,
        name,
        inherits: strings(m.get("inherits")).into_iter().next(),
        includes: strings(m.get("include")),
        instantiable: flag("instantiation"),
        compatible_printers: strings(m.get("compatible_printers")),
        path,
    }))
}

/// Find the vendor folders under `root`: a full `profiles/` tree (or a directory holding one),
/// or a single vendor folder (plus its sibling system filament library when present).
pub(super) fn scan(root: &Path) -> Result<Scan> {
    if !root.is_dir() {
        return Err(SlicerError::Io(format!(
            "profile directory {} does not exist",
            root.display()
        )));
    }
    let root = if root.join("profiles").is_dir() && !is_vendor_dir(root) {
        root.join("profiles")
    } else {
        root.to_path_buf()
    };
    let (profiles_root, vendor_dirs) = if is_vendor_dir(&root) {
        let parent = root.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut dirs = vec![root.clone()];
        let lib = parent.join(SYSTEM_LIBRARY_VENDOR);
        if lib != root && is_vendor_dir(&lib) {
            dirs.push(lib);
        }
        (parent, dirs)
    } else {
        let dirs: Vec<PathBuf> = subdirs(&root)?
            .into_iter()
            .filter(|d| is_vendor_dir(d))
            .collect();
        (root.clone(), dirs)
    };
    if vendor_dirs.is_empty() {
        return Err(SlicerError::InvalidConfig(format!(
            "{} holds no Orca/Bambu profiles (expected vendor folders with machine/, filament/ or process/)",
            root.display()
        )));
    }

    let mut jobs = Vec::new();
    for dir in &vendor_dirs {
        let vendor = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for (sub, kind) in KIND_DIRS {
            let mut files = Vec::new();
            json_files(&dir.join(sub), &mut files);
            files.sort();
            jobs.extend(files.into_iter().map(|f| (vendor.clone(), kind, f)));
        }
    }
    let parsed: Vec<(PathBuf, Result<Parsed>)> = jobs
        .into_par_iter()
        .map(|(v, k, f)| (f.clone(), parse_file(&v, k, f)))
        .collect();

    let mut entries = Vec::new();
    let mut models = HashMap::new();
    let mut warnings = Vec::new();
    for (path, p) in parsed {
        match p {
            Ok(Parsed::Entry(e)) => entries.push(e),
            Ok(Parsed::Model(n, b)) => {
                models.insert(n, b);
            }
            Ok(Parsed::Skip) => {}
            Err(e) => warnings.push(format!("skipped {}: {e}", path.display())),
        }
    }
    Ok(Scan {
        entries,
        models,
        warnings,
        profiles_root,
    })
}

/// Entry lookup by `(vendor, kind, name)`, falling back to the system filament library.
pub(super) struct Index {
    map: HashMap<(String, ProfileKind, String), usize>,
}

impl Index {
    pub fn new(entries: &[ProfileEntry], warnings: &mut Vec<String>) -> Self {
        let mut map = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            let key = (e.vendor.clone(), e.kind, e.name.clone());
            if let Some(&first) = map.get(&key) {
                let first: &ProfileEntry = &entries[first];
                warnings.push(format!(
                    "duplicate {} profile '{}' in {}: kept {}, ignored {}",
                    e.kind.as_str(),
                    e.name,
                    e.vendor,
                    first.path.display(),
                    e.path.display()
                ));
                continue;
            }
            map.insert(key, i);
        }
        Self { map }
    }

    pub fn get(&self, vendor: &str, kind: ProfileKind, name: &str) -> Option<usize> {
        self.map
            .get(&(vendor.to_string(), kind, name.to_string()))
            .or_else(|| {
                self.map
                    .get(&(SYSTEM_LIBRARY_VENDOR.to_string(), kind, name.to_string()))
            })
            .copied()
    }
}

/// Resolve entry `idx` the way Orca installs a vendor preset: the parent's resolved values,
/// then each `include` template in order, then the profile's own keys.
pub(super) fn flatten(
    entries: &[ProfileEntry],
    index: &Index,
    idx: usize,
    stack: &mut Vec<usize>,
) -> Result<Map<String, Value>> {
    let e = &entries[idx];
    if stack.contains(&idx) {
        let chain: Vec<&str> = stack
            .iter()
            .chain([&idx])
            .map(|&i| entries[i].name.as_str())
            .collect();
        return Err(SlicerError::InvalidConfig(format!(
            "{} profile inheritance cycle: {}",
            e.kind.as_str(),
            chain.join(" -> ")
        )));
    }
    if stack.len() >= 64 {
        return Err(SlicerError::InvalidConfig(format!(
            "{} profile '{}': inheritance deeper than 64 levels",
            e.kind.as_str(),
            e.name
        )));
    }
    stack.push(idx);
    let find = |name: &str, how: &str| {
        index.get(&e.vendor, e.kind, name).ok_or_else(|| {
            SlicerError::InvalidConfig(format!(
                "{} profile '{}' ({}) {how} '{name}', which is not in vendor '{}' or {SYSTEM_LIBRARY_VENDOR}",
                e.kind.as_str(),
                e.name,
                e.path.display(),
                e.vendor
            ))
        })
    };
    let mut out = match &e.inherits {
        Some(parent) => flatten(entries, index, find(parent, "inherits")?, stack)?,
        None => Map::new(),
    };
    for inc in &e.includes {
        let m = flatten(entries, index, find(inc, "includes")?, stack)?;
        out.extend(m);
    }
    let own = read_object(&e.path)?;
    // Orca's `handle_legacy` drops these keys when a file gives them as a percentage, so the
    // inherited value stands. In multi-variant arrays, drop only the columns that carry `%`
    // instead of discarding unrelated columns in the same array.
    for (k, v) in own {
        if !LEGACY_PERCENT_DROPPED.contains(&k.as_str()) {
            out.insert(k, v);
            continue;
        }
        match v {
            Value::String(ref s) if s.contains('%') => {
                if s.contains(',') {
                    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
                    if parts.iter().all(|p| p.contains('%')) {
                        continue;
                    }
                    let merged: Vec<Value> = parts
                        .into_iter()
                        .enumerate()
                        .map(|(col, p)| {
                            if p.contains('%') {
                                inherited_slot(out.get(&k), col)
                            } else {
                                Value::String(p.to_string())
                            }
                        })
                        .collect();
                    out.insert(k, Value::Array(merged));
                }
            }
            Value::Array(arr)
                if arr
                    .iter()
                    .any(|item| item.as_str().is_some_and(|s| s.contains('%'))) =>
            {
                if arr
                    .iter()
                    .all(|item| item.as_str().is_some_and(|s| s.contains('%')))
                {
                    continue;
                }
                let merged: Vec<Value> = arr
                    .into_iter()
                    .enumerate()
                    .map(|(col, item)| {
                        if item.as_str().is_some_and(|s| s.contains('%')) {
                            inherited_slot(out.get(&k), col)
                        } else {
                            item
                        }
                    })
                    .collect();
                out.insert(k, Value::Array(merged));
            }
            other => {
                out.insert(k, other);
            }
        }
    }
    stack.pop();
    Ok(out)
}

/// Extract column `col` from an inherited value (falling back to element 0 or scalar), or
/// `Value::Null` when no inherited value exists.
fn inherited_slot(parent: Option<&Value>, col: usize) -> Value {
    match parent {
        Some(Value::Array(a)) => a
            .get(col)
            .or_else(|| a.first())
            .cloned()
            .unwrap_or(Value::Null),
        Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => v.clone(),
        _ => Value::Null,
    }
}
