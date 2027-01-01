//! Official Bambu Lab X2D 0.4 mm start, layer-change, and end G-code wrapper around
//! `ink-slicer`'s independently verified print toolpaths.

pub(super) mod body;
mod config_block;
pub(super) use config_block::write_est_time_line;
mod macros;
mod render;

pub(crate) use render::{
    render_bambu_profile_plate_gcode, render_multimaterial_bambu_plate_gcode,
    render_multimaterial_x2d_plate_gcode, render_x2d_plate_gcode,
};

use crate::orca_profile::ResolvedOrcaBundle;
use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use serde_json::{Map, Value as JsonValue};

/// Build plate surface type on the Bambu Lab X2D (controls `G29.1` Z-trim offset).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BuildPlateType {
    #[default]
    TexturedPei,
    SmoothPei,
}

impl BuildPlateType {
    pub fn gcode_name(self) -> &'static str {
        match self {
            BuildPlateType::TexturedPei => "Textured PEI Plate",
            BuildPlateType::SmoothPei => "High Temp Plate",
        }
    }

    pub fn plate_json_name(self) -> &'static str {
        match self {
            BuildPlateType::TexturedPei => "textured_plate",
            BuildPlateType::SmoothPei => "hot_plate",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "textured" | "textured-pei" | "textured_pei" | "pei" => Some(Self::TexturedPei),
            "smooth" | "smooth-pei" | "smooth_pei" | "high-temp" => Some(Self::SmoothPei),
            _ => None,
        }
    }
}

/// Which physical nozzle slot on the Bambu Lab X2D to print on (1-based `filament_map`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum X2dNozzleSlot {
    /// Main direct-drive left extruder (`filament_map = 1`, full 256 x 256 x 261 mm bed).
    #[default]
    Left,
    /// Auxiliary Bowden right extruder (`filament_map = 2`, X in [20.5, 256] x [0, 256] x [0, 256]).
    Right,
}

impl X2dNozzleSlot {
    /// 1-based Bambu `filament_maps` value (`1` = left/main, `2` = right/aux).
    pub fn filament_map_id(self) -> u32 {
        match self {
            X2dNozzleSlot::Left => 1,
            X2dNozzleSlot::Right => 2,
        }
    }

    /// 0-based nozzle group index for `slice_info.config`.
    pub fn nozzle_group_id(self) -> u32 {
        self.filament_map_id() - 1
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "left" | "main" | "0" | "l" => Some(Self::Left),
            "right" | "aux" | "1" | "r" => Some(Self::Right),
            _ => None,
        }
    }
}

/// Marker comments delimiting the verified print body inside `Metadata/plate_1.gcode`.
pub const PRINT_BODY_START: &str = crate::orca_profile::CORE_BODY_START;
pub const PRINT_BODY_END: &str = crate::orca_profile::CORE_BODY_END;

/// Profile-driven Bambu Lab metadata shared between `plate_1.gcode` (`HEADER_BLOCK`/`CONFIG_BLOCK`),
/// `slice_info.config`, `model_settings.config`, `project_settings.config`, and `plate_1.json`.
#[derive(Clone, Debug)]
pub(crate) struct BambuProfileMeta {
    pub printer_model: String,
    pub printer_model_id: String,
    pub printer_settings_id: String,
    pub print_settings_id: String,
    pub filament_settings_id: String,
    pub filament_type: String,
    pub tray_info_idx: String,
    pub filament_vendor: String,
    pub filament_color_hex: String,
    pub bed_type_gcode: String,
    pub bed_type_plate_json: String,
    pub nozzle_diameters: Vec<f64>,
    pub nozzle_types: Vec<String>,
    pub nozzle_volume_types: Vec<String>,
    pub extruder_types: Vec<String>,
    pub filament_map_id: u32,
    pub nozzle_group_id: u32,
    pub clearance_radius: f64,
    pub clearance_height_to_rod: f64,
    pub clearance_height_to_lid: f64,
    pub nozzle_temp_range_low: i32,
    pub nozzle_temp_range_high: i32,
    pub machine_max_accel_extruding: f64,
    pub machine_max_accel_retracting: f64,
    pub machine_max_accel_travel: f64,
    pub chamber_temp_c: i32,
}

impl BambuProfileMeta {
    pub(crate) fn is_h3c_palette(&self) -> bool {
        self.printer_model_id == "N10" && self.filament_settings_id == super::h3c::FILAMENT
    }

    /// Metadata for the built-in Bambu Lab X2D 0.4 mm packager (no `--profile-dir`).
    pub(crate) fn x2d_builtin(
        plan: &PrintPlan,
        plate: BuildPlateType,
        nozzle_slot: X2dNozzleSlot,
        filament_color_hex: &str,
    ) -> Result<Self> {
        let m = &plan.machine;
        let mat = &plan.material;
        let fil = bambu_filament(&mat.name)?;
        let fil_type = fil.fil_type;
        let chamber_temp_c = match mat.chamber_temp_c {
            Some(c) => c.round() as i32,
            None if matches!(fil_type, "ABS" | "ASA" | "PC" | "PA") => 45,
            None => 0,
        };
        let d = m.nozzle_diameter_mm;
        Ok(Self {
            printer_model: "Bambu Lab X2D".into(),
            printer_model_id: "N6".into(),
            printer_settings_id: "Bambu Lab X2D 0.4 nozzle".into(),
            print_settings_id: "0.20mm Standard @BBL X2D".into(),
            filament_settings_id: fil.x2d_preset.into(),
            filament_type: fil_type.into(),
            tray_info_idx: fil.tray_info_idx.into(),
            filament_vendor: "Bambu".into(),
            filament_color_hex: filament_color_hex.into(),
            bed_type_gcode: plate.gcode_name().into(),
            bed_type_plate_json: plate.plate_json_name().into(),
            nozzle_diameters: vec![d, d],
            nozzle_types: vec!["hardened_steel".into(), "hardened_steel".into()],
            nozzle_volume_types: vec!["Standard".into(), "Standard".into()],
            extruder_types: vec!["Direct Drive".into(), "Bowden".into()],
            filament_map_id: nozzle_slot.filament_map_id(),
            nozzle_group_id: nozzle_slot.nozzle_group_id(),
            clearance_radius: 60.0,
            clearance_height_to_rod: 32.8,
            clearance_height_to_lid: 133.0,
            nozzle_temp_range_low: 190,
            nozzle_temp_range_high: 240,
            machine_max_accel_extruding: 10000.0,
            machine_max_accel_retracting: 5000.0,
            machine_max_accel_travel: 10000.0,
            chamber_temp_c,
        })
    }

    /// Metadata extracted directly from any resolved official Bambu Lab profile bundle
    /// (A1 mini, A1, P1P, P1S, P2S, P3C, X1, X1C, X1E, X2D, H2S, H2D, H2C, H3C, ...).
    pub(crate) fn from_bundle(
        bundle: &ResolvedOrcaBundle,
        plan: &PrintPlan,
        filament_color_hex: &str,
    ) -> Result<Self> {
        let m = &plan.machine;
        let mat = &plan.material;
        let raw_m = bundle.raw_machine();
        let raw_f = bundle.raw_filament();

        let printer_model = bundle
            .printer_model
            .clone()
            .unwrap_or_else(|| m.name.clone());
        let printer_model_id = bundle.printer_model_id.clone().unwrap_or_default();
        // The bundle's own filament names its type and tray; only a bundle silent on them falls
        // back to the plan's material, which must then be a supported profile.
        let raw_type = raw_first_str(raw_f, "filament_type");
        let raw_id = raw_first_str(raw_f, "filament_id");
        let own = if raw_type.trim().is_empty() || raw_id.trim().is_empty() {
            Some(bambu_filament(&mat.name)?)
        } else {
            None
        };
        let fil_type = non_empty_or(raw_type, || own.map_or_else(String::new, |f| f.fil_type.to_string()));
        let tray_info_idx = non_empty_or(raw_id, || own.map_or_else(String::new, |f| f.tray_info_idx.to_string()));
        let filament_vendor =
            non_empty_or(raw_first_str(raw_f, "filament_vendor"), || "Bambu".into());

        let nozzle_diameters = {
            let v = raw_f64_list(raw_m, "nozzle_diameter");
            if v.is_empty() {
                vec![m.nozzle_diameter_mm]
            } else {
                v
            }
        };
        let n_ext = nozzle_diameters.len().max(1);
        let default_nozzle_type = if m.nozzle_diameter_mm <= 0.25 {
            "stainless_steel"
        } else {
            "hardened_steel"
        };
        let mut nozzle_types = raw_str_list(raw_m, "nozzle_type");
        nozzle_types.resize(n_ext, default_nozzle_type.into());

        let mut nozzle_volume_types = raw_str_list(raw_m, "nozzle_volume_type");
        if nozzle_volume_types.is_empty() {
            nozzle_volume_types = raw_str_list(raw_m, "default_nozzle_volume_type");
        }
        nozzle_volume_types.truncate(n_ext);
        nozzle_volume_types.resize(n_ext, "Standard".into());

        let mut extruder_types = raw_str_list(raw_m, "extruder_type");
        if extruder_types.is_empty() {
            let variants = raw_str_list(raw_m, "extruder_variant_list");
            extruder_types = (0..n_ext)
                .map(|i| {
                    let s = variants.get(i).or_else(|| variants.first());
                    if s.is_some_and(|x| x.to_ascii_lowercase().contains("bowden")) {
                        "Bowden".into()
                    } else {
                        "Direct Drive".into()
                    }
                })
                .collect();
        }
        extruder_types.resize(n_ext, "Direct Drive".into());

        let bed_type_gcode = bundle.bed_type.clone();
        let bed_type_plate_json = bed_type_to_plate_json(&bed_type_gcode).to_string();

        Ok(Self {
            printer_model,
            printer_model_id,
            printer_settings_id: bundle.machine_profile.clone(),
            print_settings_id: bundle.process_profile.clone(),
            filament_settings_id: bundle.filament_profile.clone(),
            filament_type: fil_type,
            tray_info_idx,
            filament_vendor,
            filament_color_hex: filament_color_hex.into(),
            bed_type_gcode,
            bed_type_plate_json,
            nozzle_diameters,
            nozzle_types,
            nozzle_volume_types,
            extruder_types,
            filament_map_id: (bundle.extruder_idx as u32) + 1,
            nozzle_group_id: bundle.extruder_idx as u32,
            clearance_radius: raw_first_f64(raw_m, "extruder_clearance_radius", 60.0),
            clearance_height_to_rod: raw_first_f64(raw_m, "extruder_clearance_height_to_rod", 30.0),
            clearance_height_to_lid: raw_first_f64(
                raw_m,
                "extruder_clearance_height_to_lid",
                130.0,
            ),
            nozzle_temp_range_low: raw_first_f64(raw_f, "nozzle_temperature_range_low", 190.0)
                .round() as i32,
            nozzle_temp_range_high: raw_first_f64(raw_f, "nozzle_temperature_range_high", 240.0)
                .round() as i32,
            machine_max_accel_extruding: raw_first_f64(
                raw_m,
                "machine_max_acceleration_extruding",
                m.max_accel_mm_s2,
            ),
            machine_max_accel_retracting: raw_first_f64(
                raw_m,
                "machine_max_acceleration_retracting",
                5000.0,
            ),
            machine_max_accel_travel: raw_first_f64(
                raw_m,
                "machine_max_acceleration_travel",
                m.max_accel_mm_s2,
            ),
            chamber_temp_c: mat.chamber_temp_c.unwrap_or(0.0).round() as i32,
        })
    }

    pub(crate) fn slice_info_extruder_type_codes(&self) -> String {
        self.extruder_types
            .iter()
            .map(|t| {
                if t.to_ascii_lowercase().contains("bowden") {
                    "1"
                } else {
                    "0"
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(crate) fn slice_info_volume_type_codes(&self) -> String {
        self.nozzle_volume_types
            .iter()
            .map(|t| {
                let l = t.to_ascii_lowercase();
                if l.contains("high") {
                    "1"
                } else if l.contains("tpu") {
                    "2"
                } else {
                    "0"
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(crate) fn nozzle_diameters_csv(&self) -> String {
        self.nozzle_diameters
            .iter()
            .map(|d| format!("{d:.1}"))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Per-filament / per-extruder metadata for multi-material Bambu `.gcode.3mf` packaging.
#[derive(Clone, Debug)]
pub(crate) struct BambuFilamentEntry {
    pub slot: usize,
    pub nozzle_id: usize,
    pub filament_map_id: u32,
    pub filament_type: String,
    pub tray_info_idx: String,
    pub filament_settings_id: String,
    pub color_hex: String,
    pub nozzle_temp_c: i32,
    pub init_nozzle_temp_c: i32,
    pub bed_temp_c: i32,
    pub init_bed_temp_c: i32,
    pub density_g_cm3: f64,
    pub filament_diameter_mm: f64,
    pub max_volumetric_flow_mm3_s: f64,
    pub flow_ratio: f64,
    pub chamber_temp_c: i32,
    pub used_mm: f64,
    pub used_volume_mm3: f64,
    pub used_g: f64,
}

fn non_empty_or(s: String, fallback: impl FnOnce() -> String) -> String {
    if s.is_empty() { fallback() } else { s }
}

fn bed_type_to_plate_json(bed_type: &str) -> &'static str {
    let l = bed_type.to_ascii_lowercase();
    if l.contains("textured") && l.contains("cool") {
        "textured_cool_plate"
    } else if l.contains("textured") {
        "textured_plate"
    } else if l.contains("supertack") {
        "supertack_plate"
    } else if l.contains("cool") {
        "cool_plate"
    } else if l.contains("eng") {
        "eng_plate"
    } else {
        "hot_plate"
    }
}

pub(super) fn raw_first_str(map: &Map<String, JsonValue>, key: &str) -> String {
    match map.get(key) {
        Some(JsonValue::String(s)) => s.trim().to_string(),
        Some(JsonValue::Array(a)) => a
            .first()
            .and_then(|v| match v {
                JsonValue::String(s) => Some(s.trim().to_string()),
                JsonValue::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .unwrap_or_default(),
        Some(JsonValue::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn raw_str_list(map: &Map<String, JsonValue>, key: &str) -> Vec<String> {
    match map.get(key) {
        Some(JsonValue::Array(a)) => a
            .iter()
            .filter_map(|v| match v {
                JsonValue::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                JsonValue::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Some(JsonValue::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

fn raw_f64_list(map: &Map<String, JsonValue>, key: &str) -> Vec<f64> {
    raw_str_list(map, key)
        .into_iter()
        .filter_map(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect()
}

pub(crate) fn raw_first_f64(map: &Map<String, JsonValue>, key: &str, default: f64) -> f64 {
    raw_first_str(map, key)
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

/// A filament the Bambu packager has a real X2D 0.4 mm preset for: its `filament_type`, its
/// Bambu tray id (`tray_info_idx` / `filament_id`), and the preset's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BambuFilament {
    pub fil_type: &'static str,
    pub tray_info_idx: &'static str,
    pub x2d_preset: &'static str,
}

const fn fil(fil_type: &'static str, tray_info_idx: &'static str, x2d_preset: &'static str) -> BambuFilament {
    BambuFilament { fil_type, tray_info_idx, x2d_preset }
}

/// The supported material profiles, each with the exact identifiers (case-insensitive) that name
/// it: its profile id, Bambu's filament name, and its X2D preset's full name. Anything else is
/// refused, never guessed: no PLA for an unknown material, no PA-CF for generic nylon.
const BAMBU_FILAMENTS: &[(&[&str], BambuFilament)] = &[
    (&["PLA", "Bambu PLA Basic", "Bambu PLA Basic @BBL X2D 0.4 nozzle"], fil("PLA", "GFA00", "Bambu PLA Basic @BBL X2D 0.4 nozzle")),
    (&["PETG", "PETG HF", "Bambu PETG HF", "Bambu PETG HF @BBL X2D 0.4 nozzle"], fil("PETG", "GFA01", "Bambu PETG HF @BBL X2D 0.4 nozzle")),
    (&["ABS", "Bambu ABS", "Bambu ABS @BBL X2D 0.4 nozzle"], fil("ABS", "GFB00", "Bambu ABS @BBL X2D 0.4 nozzle")),
    (&["ASA", "Bambu ASA", "Bambu ASA @BBL X2D 0.4 nozzle"], fil("ASA", "GFB01", "Bambu ASA @BBL X2D 0.4 nozzle")),
    (&["PC", "Bambu PC", "Bambu PC @BBL X2D 0.4 nozzle"], fil("PC", "GFC00", "Bambu PC @BBL X2D 0.4 nozzle")),
    (&["PA-CF", "Bambu PA-CF", "Bambu PA-CF @BBL X2D 0.4 nozzle"], fil("PA", "GFN03", "Bambu PA-CF @BBL X2D 0.4 nozzle")),
    (&["TPU", "TPU 95A HF", "Bambu TPU 95A HF", "Bambu TPU 95A HF @BBL X2D 0.4 nozzle"], fil("TPU", "GFU01", "Bambu TPU 95A HF @BBL X2D 0.4 nozzle")),
];

/// The supported material profile ids, for errors: `PLA, PETG, ABS, ASA, PC, PA-CF, TPU`.
pub(crate) fn supported_bambu_filaments() -> String {
    BAMBU_FILAMENTS.iter().map(|(ids, _)| ids[0]).collect::<Vec<_>>().join(", ")
}

/// The Bambu filament `material_name` names exactly (case-insensitive), or an error naming the
/// supported profiles. Generic nylon (`nylon`, `PA`, `PA6`, `PA12`, ...) is refused outright:
/// the only nylon preset is carbon-fiber PA-CF, a different material.
pub(crate) fn bambu_filament(material_name: &str) -> Result<BambuFilament> {
    let name = material_name.trim();
    if let Some((_, f)) = BAMBU_FILAMENTS.iter().find(|(ids, _)| ids.iter().any(|id| id.eq_ignore_ascii_case(name))) {
        return Ok(*f);
    }
    let u = name.to_ascii_uppercase();
    let nylon = u.contains("NYLON") || u == "PA" || u.starts_with("PA6") || u.starts_with("PA1") || u.starts_with("PA-") || u.starts_with("PA ");
    Err(SlicerError::InvalidConfig(if nylon {
        format!(
            "material '{name}' is generic nylon, which has no Bambu X2D preset; the only nylon preset is carbon-fiber PA-CF, a different material, so it is not substituted. Name a supported material profile: {}",
            supported_bambu_filaments()
        )
    } else {
        format!(
            "unknown material '{name}' for Bambu packaging (no preset is guessed for it). Name a supported material profile: {}",
            supported_bambu_filaments()
        )
    }))
}

#[cfg(test)]
mod filament_tests {
    use super::bambu_filament;

    #[test]
    fn supported_profiles_resolve_exactly() {
        for (name, fil_type, preset) in [
            ("PLA", "PLA", "Bambu PLA Basic @BBL X2D 0.4 nozzle"),
            ("pla", "PLA", "Bambu PLA Basic @BBL X2D 0.4 nozzle"),
            ("Bambu PETG HF", "PETG", "Bambu PETG HF @BBL X2D 0.4 nozzle"),
            ("PA-CF", "PA", "Bambu PA-CF @BBL X2D 0.4 nozzle"),
            ("Bambu ASA @BBL X2D 0.4 nozzle", "ASA", "Bambu ASA @BBL X2D 0.4 nozzle"),
            ("TPU", "TPU", "Bambu TPU 95A HF @BBL X2D 0.4 nozzle"),
        ] {
            let f = bambu_filament(name).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((f.fil_type, f.x2d_preset), (fil_type, preset), "{name}");
        }
    }

    #[test]
    fn generic_nylon_is_never_carbon_fiber_and_unknown_is_never_pla() {
        for nylon in ["nylon", "PA", "PA6", "PA12", "nylon-pa66", "PA-6"] {
            let e = bambu_filament(nylon).unwrap_err().to_string();
            assert!(e.contains("generic nylon") && e.contains("PA-CF") && e.contains("PLA, PETG"), "{nylon}: {e}");
        }
        for unknown in ["", "PLA-CF", "PLA Matte", "polycarbonate", "steel", "PETG-ish"] {
            let e = bambu_filament(unknown).unwrap_err().to_string();
            assert!(e.contains("unknown material") && e.contains("PLA, PETG, ABS, ASA, PC, PA-CF, TPU"), "{unknown:?}: {e}");
        }
    }
}
