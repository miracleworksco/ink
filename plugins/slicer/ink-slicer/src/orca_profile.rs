//! OrcaSlicer / Bambu Studio JSON profile libraries.
//!
//! [`OrcaProfileLibrary::from_dir`] indexes a profile tree as Orca ships it (`profiles/` with one
//! folder per vendor, each holding `machine/`, `filament/` and `process/`), a single vendor
//! folder, or a directory holding `profiles/`. [`OrcaProfileLibrary::resolve`] picks a machine,
//! filament and process by name (exact, or an unambiguous substring), resolves each one's
//! `inherits` chain and `include` templates the way Orca installs vendor presets, reads every
//! value from the selected extruder's column, and returns a [`ResolvedOrcaBundle`]: typed
//! [`MachineSpec`](crate::MachineSpec), [`MaterialSpec`](crate::MaterialSpec) and
//! [`ProcessSpec`], plus the machine's PancakeSlicer toolhead envelope when its
//! `nonplanar_head` file sits in `<profiles>/../nonplanar/heads/`.
//!
//! Faithful to Orca's own loader (`PresetBundle::load_vendor_configs_from_json`,
//! `DynamicPrintConfig::update_values_to_printer_extruders`): a missing parent is looked up in
//! the `OrcaFilamentLibrary` system vendor; a profile's values override its includes, which
//! override its parent; keys a profile never sets take Orca's built-in defaults.

mod bundle;
mod library;
pub mod template;
mod values;

pub use bundle::{
    Accuracy, Cooling, LineWidths, OverhangSlowdown, ProcessSpec, ResolvedOrcaBundle, Retraction,
    RoleAccelerations, RoleJerks, RoleSpeeds, ScarfSeam, Seam,
};
pub use library::{ProfileEntry, SYSTEM_LIBRARY_VENDOR};
pub use template::{
    CORE_BODY_END, CORE_BODY_START, LayerContext, MultiExtruderContext, SlotTemplateSpec,
    ToolchangeContext, expand_change_filament_template, expand_template,
    verify_no_unexpanded_placeholders,
};
pub use values::{FloatOrPercent, PrintableArea, parse_bool};

use crate::error::{Result, SlicerError};
use crate::toolhead::{GantryBeam, ToolheadEnvelope};
use library::Index;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use values::{Profile, variant_index, variant_string};

/// The three Orca profile categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileKind {
    Machine,
    Filament,
    Process,
}

impl ProfileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Machine => "machine",
            Self::Filament => "filament",
            Self::Process => "process",
        }
    }
}

/// What to resolve: a machine by name, and optionally the filament, process, extruder and bed.
/// A filament or process left out is the machine's `default_filament_profile` /
/// `default_print_profile`; the bed type defaults to the printer model's `default_bed_type`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileSelection {
    pub machine: String,
    pub filament: Option<String>,
    pub process: Option<String>,
    pub extruder_idx: usize,
    pub bed_type: Option<String>,
}

impl ProfileSelection {
    pub fn machine(name: impl Into<String>) -> Self {
        Self {
            machine: name.into(),
            ..Self::default()
        }
    }
}

/// An indexed Orca / Bambu Studio profile tree.
pub struct OrcaProfileLibrary {
    profiles_root: PathBuf,
    entries: Vec<ProfileEntry>,
    index: Index,
    models: HashMap<String, (String, String)>,
    /// Files skipped while indexing (unreadable or invalid JSON) and duplicate names.
    pub warnings: Vec<String>,
}

impl OrcaProfileLibrary {
    /// Index every profile under `root` (see the module docs for accepted layouts). Files that
    /// are not valid JSON are skipped with a warning; they only fail a resolution that needs
    /// them.
    pub fn from_dir(root: &Path) -> Result<Self> {
        let mut scan = library::scan(root)?;
        scan.entries.sort_by(|a, b| {
            (&a.vendor, a.kind, &a.name, &a.path).cmp(&(&b.vendor, b.kind, &b.name, &b.path))
        });
        let index = Index::new(&scan.entries, &mut scan.warnings);
        Ok(Self {
            profiles_root: scan.profiles_root,
            entries: scan.entries,
            index,
            models: scan.models,
            warnings: scan.warnings,
        })
    }

    /// Selectable (`instantiation: true`) profiles of `kind`, sorted by vendor and name.
    pub fn list(&self, kind: ProfileKind) -> Vec<&ProfileEntry> {
        self.entries
            .iter()
            .filter(|e| e.kind == kind && e.instantiable)
            .collect()
    }

    pub fn list_machines(&self) -> Vec<&ProfileEntry> {
        self.list(ProfileKind::Machine)
    }

    pub fn list_filaments(&self) -> Vec<&ProfileEntry> {
        self.list(ProfileKind::Filament)
    }

    pub fn list_processes(&self) -> Vec<&ProfileEntry> {
        self.list(ProfileKind::Process)
    }

    /// Where PancakeSlicer keeps toolhead envelopes for this tree, if it has them.
    pub fn nonplanar_heads_dir(&self) -> Option<PathBuf> {
        let dir = self.profiles_root.parent()?.join("nonplanar").join("heads");
        dir.is_dir().then_some(dir)
    }

    /// The profiles `entry` declares itself compatible with, from the nearest ancestor that
    /// states any.
    fn compatible_printers<'a>(&'a self, entry: &'a ProfileEntry) -> &'a [String] {
        let mut e = entry;
        for _ in 0..64 {
            if !e.compatible_printers.is_empty() {
                return &e.compatible_printers;
            }
            match e
                .inherits
                .as_deref()
                .and_then(|p| self.index.get(&e.vendor, e.kind, p))
            {
                Some(i) => e = &self.entries[i],
                None => break,
            }
        }
        &[]
    }

    /// Whether `entry` (a filament or process) may be used with `machine`: it names the machine
    /// in `compatible_printers`, or states no list and comes from the machine's vendor or the
    /// system library.
    pub fn is_compatible(&self, entry: &ProfileEntry, machine: &ProfileEntry) -> bool {
        let list = self.compatible_printers(entry);
        if list.is_empty() {
            entry.vendor == machine.vendor || entry.vendor == SYSTEM_LIBRARY_VENDOR
        } else {
            list.contains(&machine.name)
        }
    }

    /// Find a profile of `kind`: an exact name first (base profiles included), then a
    /// case-insensitive name, a case-insensitive substring, and finally every whitespace token of
    /// `query` among selectable profiles. When several match, those compatible with `machine`
    /// and then those of its vendor are preferred; anything still ambiguous is an error listing
    /// the candidates.
    pub fn find(
        &self,
        kind: ProfileKind,
        query: &str,
        machine: Option<&ProfileEntry>,
    ) -> Result<&ProfileEntry> {
        let q = query.trim();
        let ql = q.to_lowercase();
        let tokens: Vec<&str> = ql.split_whitespace().collect();
        let of_kind = || self.entries.iter().filter(move |e| e.kind == kind);
        let selectable = || of_kind().filter(|e| e.instantiable);
        let stages: [Vec<&ProfileEntry>; 4] = [
            of_kind().filter(|e| e.name == q).collect(),
            selectable()
                .filter(|e| e.name.to_lowercase() == ql)
                .collect(),
            selectable()
                .filter(|e| e.name.to_lowercase().contains(&ql))
                .collect(),
            selectable()
                .filter(|e| {
                    let n = e.name.to_lowercase();
                    !tokens.is_empty() && tokens.iter().all(|t| n.contains(t))
                })
                .collect(),
        ];
        let Some(mut found) = stages.into_iter().find(|s| !s.is_empty()) else {
            return Err(SlicerError::InvalidConfig(format!(
                "no {} profile matches '{q}' (list them with --list-profiles)",
                kind.as_str()
            )));
        };
        if found.len() > 1
            && let Some(m) = machine
        {
            let compatible: Vec<_> = found
                .iter()
                .copied()
                .filter(|e| self.compatible_printers(e).contains(&m.name))
                .collect();
            if !compatible.is_empty() {
                found = compatible;
            }
            let same_vendor: Vec<_> = found
                .iter()
                .copied()
                .filter(|e| e.vendor == m.vendor)
                .collect();
            if !same_vendor.is_empty() {
                found = same_vendor;
            }
        }
        if found.len() == 1 {
            return Ok(found[0]);
        }
        let shown: Vec<String> = found
            .iter()
            .take(12)
            .map(|e| format!("'{}' ({})", e.name, e.vendor))
            .collect();
        Err(SlicerError::InvalidConfig(format!(
            "{} profile '{q}' is ambiguous: {} matches, e.g. {}",
            kind.as_str(),
            found.len(),
            shown.join(", ")
        )))
    }

    /// The fully resolved key/value map of `entry` (inherits and includes applied).
    pub fn flatten(&self, entry: &ProfileEntry) -> Result<Map<String, Value>> {
        let idx = self
            .index
            .get(&entry.vendor, entry.kind, &entry.name)
            .ok_or_else(|| {
                SlicerError::InvalidConfig(format!("profile '{}' is not indexed", entry.name))
            })?;
        library::flatten(&self.entries, &self.index, idx, &mut Vec::new())
    }

    /// The machine's own default for a filament or process (`default_filament_profile` /
    /// `default_print_profile`), looked up in its vendor and then the system library. When the
    /// named default does not exist (real vendor trees have such stale names), Orca falls back
    /// to a compatible profile: here the compatible one sharing the most name tokens with the
    /// stated default, with a warning.
    fn machine_default(
        &self,
        machine: &ProfileEntry,
        map: &Map<String, Value>,
        key: &str,
        kind: ProfileKind,
        warnings: &mut Vec<String>,
    ) -> Result<&ProfileEntry> {
        let name = match map.get(key) {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Array(a)) => a
                .iter()
                .find_map(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string(),
            _ => String::new(),
        };
        if let Some(i) = self.index.get(&machine.vendor, kind, &name) {
            return Ok(&self.entries[i]);
        }
        let tokens = |s: &str| -> Vec<String> {
            s.to_lowercase()
                .split(|c: char| !c.is_alphanumeric() && c != '.')
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect()
        };
        let want = tokens(&name);
        let best = self
            .list(kind)
            .into_iter()
            .filter(|e| self.compatible_printers(e).contains(&machine.name))
            .max_by_key(|e| {
                let have = tokens(&e.name);
                let shared = want.iter().filter(|t| have.contains(t)).count();
                (shared, std::cmp::Reverse(have.len()))
            });
        match best {
            Some(e) => {
                warnings.push(format!(
                    "machine profile '{}' {key} '{name}' does not exist; using compatible {} '{}'",
                    machine.name,
                    kind.as_str(),
                    e.name
                ));
                Ok(e)
            }
            None => Err(SlicerError::InvalidConfig(format!(
                "machine profile '{}' {key} '{name}' is not in vendor '{}' or {SYSTEM_LIBRARY_VENDOR}, and no {} profile lists it as compatible; choose one explicitly",
                machine.name,
                machine.vendor,
                kind.as_str()
            ))),
        }
    }

    /// Load the machine's PancakeSlicer toolhead envelope `<heads>/<id>.json`, its gantry
    /// trimmed to the bed. A head id with no file is a warning (no envelope); a file that does
    /// not parse is an error, never a silent fallback.
    fn load_head(
        &self,
        id: &str,
        bed_x: [f64; 2],
        warnings: &mut Vec<String>,
    ) -> Result<Option<ToolheadEnvelope>> {
        if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
            return Err(SlicerError::InvalidConfig(format!(
                "nonplanar_head '{id}' is not a plain head id"
            )));
        }
        let Some(dir) = self.nonplanar_heads_dir() else {
            warnings.push(format!(
                "machine names nonplanar_head '{id}' but no nonplanar/heads directory sits beside the profiles"
            ));
            return Ok(None);
        };
        let path = dir.join(format!("{id}.json"));
        if !path.is_file() {
            warnings.push(format!(
                "nonplanar_head '{id}' has no envelope file {}",
                path.display()
            ));
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| SlicerError::Io(format!("reading {}: {e}", path.display())))?;
        let mut th = ToolheadEnvelope::from_nonplanar_head_json(&text)
            .map_err(|e| SlicerError::InvalidConfig(format!("toolhead {}: {e}", path.display())))?;
        if let Some(g) = &mut th.gantry {
            *g = GantryBeam {
                x_span_mm: [bed_x[0] - 30.0, bed_x[1] + 30.0],
                ..g.clone()
            };
        }
        th.validate()?;
        Ok(Some(th))
    }

    /// Resolve a machine + filament + process triple for one extruder (see
    /// [`ProfileSelection`]).
    pub fn resolve(&self, sel: &ProfileSelection) -> Result<ResolvedOrcaBundle> {
        let machine_e = self.find(ProfileKind::Machine, &sel.machine, None)?;
        let m_map = self.flatten(machine_e)?;
        let mut warnings = Vec::new();
        let filament_e = match &sel.filament {
            Some(q) => self.find(ProfileKind::Filament, q, Some(machine_e))?,
            None => self.machine_default(
                machine_e,
                &m_map,
                "default_filament_profile",
                ProfileKind::Filament,
                &mut warnings,
            )?,
        };
        let process_e = match &sel.process {
            Some(q) => self.find(ProfileKind::Process, q, Some(machine_e))?,
            None => self.machine_default(
                machine_e,
                &m_map,
                "default_print_profile",
                ProfileKind::Process,
                &mut warnings,
            )?,
        };
        let f_map = self.flatten(filament_e)?;
        let p_map = self.flatten(process_e)?;
        for e in [filament_e, process_e] {
            let compat = self.compatible_printers(e);
            if !compat.is_empty() && !compat.contains(&machine_e.name) {
                warnings.push(format!(
                    "{} profile '{}' does not list '{}' in compatible_printers",
                    e.kind.as_str(),
                    e.name,
                    machine_e.name
                ));
            }
        }

        // The selected extruder and the variant column it reads.
        let machine_view = |variant| Profile {
            name: machine_e.name.clone(),
            kind: ProfileKind::Machine,
            map: m_map.clone(),
            extruder: sel.extruder_idx,
            variant,
        };
        let probe = machine_view(None);
        let extruders = probe.list("nozzle_diameter").len().max(1);
        if sel.extruder_idx >= extruders {
            return Err(SlicerError::InvalidConfig(format!(
                "machine profile '{}' has {extruders} extruder(s); extruder index {} is out of range",
                machine_e.name, sel.extruder_idx
            )));
        }
        let ext_type = probe
            .raw("extruder_type")
            .unwrap_or_else(|| "Direct Drive".into());
        let nvt = probe
            .raw("nozzle_volume_type")
            .or_else(|| probe.raw("default_nozzle_volume_type"))
            .unwrap_or_else(|| "Standard".into());
        let want = variant_string(&ext_type, &nvt);
        let variant_list = probe.list("extruder_variant_list");
        let column = |map: &Map<String, Value>,
                      vkey: &str,
                      id: Option<&str>,
                      warnings: &mut Vec<String>,
                      name: &str| {
            let has_list = map.get(vkey).is_some();
            match variant_index(map, vkey, id, &variant_list, &want, sel.extruder_idx) {
                Some(i) => Some(i),
                None if has_list => {
                    // Orca falls back to the first column when the variant is missing.
                    warnings.push(format!(
                        "'{name}' has no '{want}' column for extruder {}; reading its first column",
                        sel.extruder_idx
                    ));
                    Some(0)
                }
                None => None,
            }
        };
        let m_var = column(
            &m_map,
            "printer_extruder_variant",
            Some("printer_extruder_id"),
            &mut warnings,
            &machine_e.name,
        );
        let p_var = column(
            &p_map,
            "print_extruder_variant",
            Some("print_extruder_id"),
            &mut warnings,
            &process_e.name,
        );
        let f_var = column(
            &f_map,
            "filament_extruder_variant",
            None,
            &mut warnings,
            &filament_e.name,
        );
        let machine = machine_view(m_var);
        let filament = Profile {
            name: filament_e.name.clone(),
            kind: ProfileKind::Filament,
            map: f_map,
            extruder: sel.extruder_idx,
            variant: f_var,
        };
        let process = Profile {
            name: process_e.name.clone(),
            kind: ProfileKind::Process,
            map: p_map,
            extruder: sel.extruder_idx,
            variant: p_var,
        };

        let model = machine.text("printer_model");
        let (model_bed, model_id) = model
            .as_ref()
            .and_then(|m| self.models.get(m).cloned())
            .unwrap_or_default();
        let printer_model_id = (!model_id.trim().is_empty()).then(|| model_id.clone());
        let bed_type = match &sel.bed_type {
            Some(b) => b.clone(),
            None => {
                let raw = machine.text("default_bed_type").unwrap_or(model_bed);
                bundle::default_bed_type(&raw, &model_id).to_string()
            }
        };
        let toolhead = match machine.text("nonplanar_head") {
            Some(id) => {
                let area = machine.list("printable_area");
                let bed_x = PrintableArea::parse(&area)
                    .map_or([0.0, 200.0], |a| [a.min_mm[0], a.max_mm[0]]);
                self.load_head(&id, bed_x, &mut warnings)?
            }
            None => None,
        };
        bundle::build(
            &machine,
            &filament,
            &process,
            bundle::Context {
                vendor: machine_e.vendor.clone(),
                extruder_variant: want,
                printer_model_id,
                bed_type,
                toolhead,
                warnings,
            },
        )
    }
}
