//! Typed reads of one flattened Orca / Bambu Studio profile.
//!
//! Orca stores almost every value as a string, and any option may be a scalar or an array.
//! Arrays are indexed the way Orca's `update_values_to_printer_extruders` indexes them:
//!
//! - **per extruder** (`nozzle_diameter`, `extruder_printable_area`, ...): by extruder index;
//! - **per extruder variant** (retraction, speeds, temperatures, ...): by the index of the
//!   selected extruder's variant (`"Direct Drive Standard"`, `"Bowden High Flow"`, ...) in the
//!   profile's `*_extruder_variant` list, so the X2D's six-entry arrays pick its left nozzle's
//!   direct-drive column or its right nozzle's Bowden column;
//! - **machine limits** (`machine_max_*`): `[normal, silent]` pairs per variant, normal taken;
//! - everything else: the first element.
//!
//! An index past the end falls back to the first element (Orca's `get_at`), and `"nil"` means
//! "not set here" (a filament leaving a machine value in force).

use super::ProfileKind;
use crate::error::{Result, SlicerError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A number Orca stores either absolutely or as a percentage of some base (`"105%"`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FloatOrPercent {
    Abs(f64),
    Percent(f64),
}

impl FloatOrPercent {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let v = match s.strip_suffix('%') {
            Some(p) => Self::Percent(p.trim().parse().ok()?),
            None => Self::Abs(s.parse().ok()?),
        };
        let (Self::Abs(x) | Self::Percent(x)) = v;
        x.is_finite().then_some(v)
    }

    /// The absolute value, a percentage taken of `base`.
    pub fn resolve(self, base: f64) -> f64 {
        match self {
            Self::Abs(v) => v,
            Self::Percent(p) => base * p / 100.0,
        }
    }
}

/// Orca booleans: `"1"` / `"0"` / `"true"` / `"false"` or JSON booleans.
pub fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

/// A printable-area polygon (`"0x0,256x0,256x256,0x256"`, or one `"AxB"` point per array
/// element) with its bounding box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintableArea {
    pub polygon_mm: Vec<[f64; 2]>,
    pub min_mm: [f64; 2],
    pub max_mm: [f64; 2],
}

impl PrintableArea {
    pub fn parse(points: &[String]) -> Option<Self> {
        let mut polygon_mm = Vec::new();
        for p in points.iter().flat_map(|s| s.split(',')) {
            let p = p.trim();
            if p.is_empty() {
                continue;
            }
            let (x, y) = p.split_once(['x', 'X'])?;
            let (x, y) = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            polygon_mm.push([x, y]);
        }
        if polygon_mm.len() < 3 {
            return None;
        }
        let mut min_mm = [f64::INFINITY; 2];
        let mut max_mm = [f64::NEG_INFINITY; 2];
        for p in &polygon_mm {
            for a in 0..2 {
                min_mm[a] = min_mm[a].min(p[a]);
                max_mm[a] = max_mm[a].max(p[a]);
            }
        }
        (max_mm[0] > min_mm[0] && max_mm[1] > min_mm[1]).then_some(Self {
            polygon_mm,
            min_mm,
            max_mm,
        })
    }

    pub fn size_mm(&self) -> [f64; 2] {
        [
            self.max_mm[0] - self.min_mm[0],
            self.max_mm[1] - self.min_mm[1],
        ]
    }
}

/// Machine keys stored once per physical extruder (Orca's `printer_extruder_options`).
const MACHINE_PER_EXTRUDER: &[&str] = &[
    "extruder_type",
    "nozzle_diameter",
    "default_nozzle_volume_type",
    "nozzle_volume_type",
    "extruder_printable_area",
    "extruder_printable_height",
];

/// Machine keys stored per extruder variant (subset of Orca's `printer_options_with_variant_1`
/// that the loader reads).
const MACHINE_PER_VARIANT: &[&str] = &[
    "retraction_length",
    "retraction_speed",
    "deretraction_speed",
    "z_hop",
    "wipe",
    "wipe_distance",
];

/// Process keys stored per extruder variant (subset of Orca's `print_options_with_variant`).
const PROCESS_PER_VARIANT: &[&str] = &[
    "initial_layer_speed",
    "initial_layer_infill_speed",
    "outer_wall_speed",
    "inner_wall_speed",
    "sparse_infill_speed",
    "internal_solid_infill_speed",
    "top_surface_speed",
    "enable_overhang_speed",
    "overhang_1_4_speed",
    "overhang_2_4_speed",
    "overhang_3_4_speed",
    "overhang_4_4_speed",
    "bridge_speed",
    "gap_infill_speed",
    "travel_speed",
    "default_acceleration",
    "travel_acceleration",
    "initial_layer_acceleration",
    "outer_wall_acceleration",
    "inner_wall_acceleration",
    "top_surface_acceleration",
    "bridge_acceleration",
];

/// Filament keys stored per extruder variant (subset of Orca's `filament_options_with_variant`).
const FILAMENT_PER_VARIANT: &[&str] = &[
    "filament_flow_ratio",
    "filament_max_volumetric_speed",
    "filament_retraction_length",
    "filament_retraction_speed",
    "filament_deretraction_speed",
    "filament_z_hop",
    "filament_wipe",
    "filament_wipe_distance",
    "nozzle_temperature",
    "nozzle_temperature_initial_layer",
    "fan_min_speed",
    "fan_max_speed",
    "additional_cooling_fan_speed",
];

/// One fully resolved (inherits + includes) profile, bound to an extruder and variant column.
pub(crate) struct Profile {
    pub name: String,
    pub kind: ProfileKind,
    pub map: Map<String, Value>,
    pub extruder: usize,
    /// Index of the selected extruder's variant column, when the profile has variant columns.
    pub variant: Option<usize>,
}

impl Profile {
    fn index(&self, key: &str) -> usize {
        let per_variant = match self.kind {
            ProfileKind::Machine => {
                if key.starts_with("machine_max_") {
                    return 2 * self.variant.unwrap_or(0);
                }
                if MACHINE_PER_EXTRUDER.contains(&key) {
                    return self.extruder;
                }
                MACHINE_PER_VARIANT.contains(&key)
            }
            ProfileKind::Process => PROCESS_PER_VARIANT.contains(&key),
            ProfileKind::Filament => FILAMENT_PER_VARIANT.contains(&key),
        };
        match (per_variant, self.variant) {
            (true, Some(v)) => v,
            // Older single-variant machines keep these per extruder.
            (true, None) if self.kind == ProfileKind::Machine => self.extruder,
            _ => 0,
        }
    }

    /// The raw string for `key` in this profile's column; `None` when absent, empty or `nil`.
    pub fn raw(&self, key: &str) -> Option<String> {
        let v = self.map.get(key)?;
        let v = match v {
            Value::Array(a) => a.get(self.index(key)).or_else(|| a.first())?,
            v => v,
        };
        let s = match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => (if *b { "1" } else { "0" }).to_string(),
            _ => return None,
        };
        (!s.is_empty() && s != "nil").then_some(s)
    }

    /// Every element of `key` as strings (scalars as one element), `nil` / empty dropped.
    pub fn list(&self, key: &str) -> Vec<String> {
        let items = match self.map.get(key) {
            Some(Value::Array(a)) => a.iter().collect(),
            Some(v) => vec![v],
            None => Vec::new(),
        };
        items
            .into_iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty() && s != "nil")
            .collect()
    }

    fn bad<T>(&self, key: &str, value: &str, want: &str) -> Result<T> {
        Err(SlicerError::InvalidConfig(format!(
            "{} profile '{}': {key} = '{value}' is not {want}",
            self.kind.as_str(),
            self.name
        )))
    }

    /// The raw string of a numeric option. Orca joins a JSON array with commas and splits the
    /// result on commas, so `"500,500"` (as a string or inside an array element) is two values.
    /// Non-scalar elements (such as JSON `null`) stay `None` in their own slot without dropping
    /// the rest of the array.
    fn raw_number(&self, key: &str) -> Option<String> {
        let mut slots: Vec<Option<String>> = Vec::new();
        let push_text = |s: &str, out: &mut Vec<Option<String>>| {
            for part in s.split(',') {
                let p = part.trim();
                out.push((!p.is_empty() && p != "nil").then(|| p.to_string()));
            }
        };
        match self.map.get(key)? {
            Value::Array(a) => {
                for elem in a {
                    match scalar_text(elem) {
                        Some(s) => push_text(&s, &mut slots),
                        None => slots.push(None),
                    }
                }
            }
            v => push_text(&scalar_text(v)?, &mut slots),
        }
        match slots.get(self.index(key)) {
            Some(slot) => slot.clone(),
            None => slots.first().cloned().flatten(),
        }
    }

    pub fn fop(&self, key: &str) -> Result<Option<FloatOrPercent>> {
        match self.raw_number(key) {
            None => Ok(None),
            Some(s) => match FloatOrPercent::parse(&s) {
                Some(v) => Ok(Some(v)),
                None => self.bad(key, &s, "a number or percentage"),
            },
        }
    }

    /// A plain number. Orca's float parser reads the leading number and ignores the rest, so
    /// a stray `"50%"` on a plain option (`bridge_speed` in some vendor trees) is 50.
    pub fn num(&self, key: &str) -> Result<Option<f64>> {
        Ok(self
            .fop(key)?
            .map(|(FloatOrPercent::Abs(v) | FloatOrPercent::Percent(v))| v))
    }

    pub fn num_or(&self, key: &str, orca_default: f64) -> Result<f64> {
        Ok(self.num(key)?.unwrap_or(orca_default))
    }

    pub fn count_or(&self, key: &str, orca_default: usize) -> Result<usize> {
        match self.num(key)? {
            None => Ok(orca_default),
            Some(v) if v >= 0.0 && v.fract() == 0.0 && v <= 1e6 => Ok(v as usize),
            Some(v) => self.bad(key, &v.to_string(), "a non-negative integer"),
        }
    }

    pub fn flag(&self, key: &str) -> Result<Option<bool>> {
        match self.raw_number(key) {
            None => Ok(None),
            Some(s) => match parse_bool(&s) {
                Some(b) => Ok(Some(b)),
                None => self.bad(key, &s, "a boolean"),
            },
        }
    }

    pub fn text(&self, key: &str) -> Option<String> {
        self.raw(key)
    }
}

fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some((if *b { "1" } else { "0" }).to_string()),
        _ => None,
    }
}

/// Orca's extruder-variant string for an extruder type and nozzle volume type
/// (`get_extruder_variant_string`); a hybrid nozzle reads its standard column.
pub(crate) fn variant_string(extruder_type: &str, nozzle_volume_type: &str) -> String {
    let nvt = if nozzle_volume_type.eq_ignore_ascii_case("Hybrid") {
        "Standard"
    } else {
        nozzle_volume_type
    };
    format!("{extruder_type} {nvt}")
}

/// Orca's `get_index_for_extruder`: the column whose variant is `want` and whose extruder id
/// (from `id_key`, or generated from the machine's `extruder_variant_list` when that list is
/// incomplete) is `extruder + 1`. Without an id list the first matching variant wins.
pub(crate) fn variant_index(
    map: &Map<String, Value>,
    variant_key: &str,
    id_key: Option<&str>,
    machine_variant_list: &[String],
    want: &str,
    extruder: usize,
) -> Option<usize> {
    let strings = |key: &str| -> Vec<String> {
        match map.get(key) {
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.trim().to_string(),
                    v => v.to_string(),
                })
                .collect(),
            Some(Value::String(s)) => vec![s.trim().to_string()],
            _ => Vec::new(),
        }
    };
    let variants = strings(variant_key);
    if variants.is_empty() {
        return None;
    }
    let ids = id_key.map(strings).unwrap_or_default();
    // Variant index -> 1-based extruder id, from the comma-separated per-extruder variant list.
    let generated = |target: usize| -> usize {
        machine_variant_list
            .iter()
            .enumerate()
            .flat_map(|(e, list)| {
                list.split(',')
                    .filter(|v| !v.trim().is_empty())
                    .map(move |_| e + 1)
            })
            .nth(target)
            .unwrap_or(0)
    };
    (0..variants.len()).find(|&i| {
        variants[i] == want
            && (id_key.is_none()
                || if ids.len() >= variants.len() {
                    ids[i].parse::<usize>().ok() == Some(extruder + 1)
                } else {
                    generated(i) == extruder + 1
                })
    })
}
