//! Offline H3C Palette configuration. A nozzle group is a requirement on the
//! printer. Only a direct rack snapshot ties it to a physical hotend address.

pub(crate) mod cycle;
pub(super) mod finish;
use super::x2d_gcode::{raw_first_f64, raw_first_str};
use crate::multimaterial::{MultiMaterialConfig, SlotMaterialConfig};
use crate::orca_profile::ResolvedOrcaBundle;
use crate::{Result, SlicerError};
use serde_json::{Value, json};

pub const MACHINE: &str = "Bambu Lab H3C 0.4 nozzle";
pub const FILAMENT: &str = "Bambu PLA Palette @BBL H3C";
pub const PROFILE: &str = "GFA20";
/// Bambu Studio v02.09.02.65 standard_color_recipes.json, PLA Palette CMYKW.
pub const COLORS: [&str; 5] = ["#0090DA", "#E24585", "#FCE300", "#000000", "#FFFFFF"];

// Stock N10 rack, as reported by the printer and the H3C machine preset.
// Slot 7 is a TPU hotend even when only the first five PLA tools are used.
const VOLUMES: [&str; 9] = [
    "Standard", "Standard", "Standard", "Standard", "Standard", "Standard", "Standard", "TPU285",
    "Standard",
];

pub(super) fn rack_fields() -> [(&'static str, String); 6] {
    [
        ("extruder_max_nozzle_count", VOLUMES.len().to_string()),
        ("extruder_nozzle_count", VOLUMES.len().to_string()),
        ("extruder_nozzle_diameter", ["0.4"; VOLUMES.len()].join(",")),
        ("extruder_nozzle_volume_type", VOLUMES.join(",")),
        ("extruder_nozzle_stats", "Standard#8|TPU285#1".into()),
        ("nozzle_volume_type", "Standard".into()),
    ]
}

pub(super) fn has_stock_rack(bundle: &ResolvedOrcaBundle) -> bool {
    let m = bundle.raw_machine();
    let volumes = m
        .get("default_nozzle_volume_type")
        .and_then(|v| v.as_array());
    bundle.machine_profile == MACHINE
        && bundle.machine.nozzle_diameter_mm == 0.4
        && raw_first_f64(m, "extruder_max_nozzle_count", 0.) == VOLUMES.len() as f64
        && volumes.is_some_and(|vs| vs.iter().map(Value::as_str).eq(VOLUMES.map(Some)))
}

/// Only the offline, dedicated Palette workflow has a matching reference
/// for the H3C-specific machine controls.
pub(crate) fn palette_cycle(bundle: &ResolvedOrcaBundle, changes: usize) -> bool {
    changes != 0
        && has_stock_rack(bundle)
        && bundle.filament_profile == FILAMENT
        && bundle.printer_model_id.as_deref() == Some("N10")
        && bundle.extruder_idx == 0
}

fn validate_trays(trays: &[usize]) -> Result<()> {
    if trays.is_empty()
        || trays
            .iter()
            .enumerate()
            .any(|(i, &t)| t >= COLORS.len() || trays[..i].contains(&t))
    {
        return Err(SlicerError::InvalidConfig(
            "expected distinct CMYKW trays in 0..=4, ordered by logical tool".into(),
        ));
    }
    Ok(())
}

/// Bind each dense job tool to a separate Standard nozzle group on one carriage.
/// `trays[tool]` is the original CMYKW address, e.g. `[2,4]` for yellow and white.
pub fn palette_config(bundle: &ResolvedOrcaBundle, trays: &[usize]) -> Result<MultiMaterialConfig> {
    validate_trays(trays)?;
    let m = bundle.raw_machine();
    let f = bundle.raw_filament();
    if bundle.machine_profile != MACHINE
        || bundle.printer_model_id.as_deref() != Some("N10")
        || bundle.filament_profile != FILAMENT
        || raw_first_str(f, "filament_id") != PROFILE
        || bundle.material.name != "PLA"
        || bundle.machine.nozzle_diameter_mm != 0.4
        || bundle.extruder_idx != 0
        || bundle.bed_type != "Textured PEI Plate"
        || bundle.process.layer_height_mm != 0.2
        || bundle.process.initial_layer_height_mm != 0.2
        || !has_stock_rack(bundle)
    {
        return Err(SlicerError::InvalidConfig("expected H3C N10, Standard 0.4 mm nozzles, GFA20 PLA Palette, textured PEI and 0.20 mm layers".into()));
    }
    let mut cfg = MultiMaterialConfig {
        slice: bundle.to_slice_config()?,
        quality: bundle.to_motion_quality()?,
        independent_extruders: true,
        ..Default::default()
    };
    cfg.tower.purge_volume_mm3 = raw_first_f64(f, "filament_prime_volume_nc", 0.);
    for (slot, &tray) in trays.iter().enumerate() {
        cfg.slot_materials.insert(
            slot,
            SlotMaterialConfig {
                material: bundle.material.clone(),
                max_volumetric_flow_mm3_s: Some(bundle.machine.max_volumetric_flow_mm3_s),
                retraction_mm: Some(bundle.machine.retraction_mm),
                park_retraction_mm: Some(raw_first_f64(m, "retract_length_toolchange", 0.)),
                standby_temp_c: None,
                tray_info_idx: Some(PROFILE.into()),
                filament_settings_id: Some(bundle.filament_profile.clone()),
                color_hex: Some(COLORS[tray].into()),
                ..SlotMaterialConfig::pla().on_h3c_hotend(slot)
            },
        );
    }
    Ok(cfg)
}

/// Studio treats dedicated Palette hotends as separate extrusion paths.
/// Use its normal prime volume for Full Spectrum and retain the original
/// conservative nozzle-change settings for the identity calibration plate.
pub fn spectrum_config(
    bundle: &ResolvedOrcaBundle,
    trays: &[usize],
) -> Result<MultiMaterialConfig> {
    let mut cfg = palette_config(bundle, trays)?;
    cfg.tower.purge_volume_mm3 = raw_first_f64(bundle.raw_filament(), "filament_prime_volume", 0.);
    let width = raw_first_f64(&bundle.raw_process, "prime_tower_line_width", 0.);
    if width != 0.8 || cfg.tower.purge_volume_mm3 != 30. {
        return Err(SlicerError::InvalidConfig(
            "expected H3C Palette 0.8 mm tower lines and 30 mm³ prime".into(),
        ));
    }
    cfg.tower.line_width_factor = width / bundle.machine.nozzle_diameter_mm;
    cfg.tower.sparse_ribs = true;
    // The five-color Studio control assigns logical groups in reverse order.
    // This is independent of the CMYKW AMS addresses and M104 I indices.
    if trays == [0, 1, 2, 3, 4] {
        for (&slot, material) in &mut cfg.slot_materials {
            material.nozzle_id = Some(trays.len() - 1 - slot);
        }
    }
    Ok(cfg)
}

// Bambu Studio v02.09.02.65 DevFilaSystem, DevNozzleRack and DevNozzleSystem.
// A mounted hotend moves to id 0. addr_id remains the stable AMS slot address.
fn hotend(status: &Value, slot: usize) -> Result<Value> {
    if ["ams", "holder", "nozzle"]
        .iter()
        .all(|k| status.get(*k).is_none())
    {
        return Ok(Value::Null);
    }
    let invalid = || {
        SlicerError::InvalidConfig(format!(
            "incompatible or incomplete direct AMS-3H rack / hotend at address {slot}"
        ))
    };
    let mut ams = status["ams"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .filter(|u| u["id"] == "32");
    let info = ams
        .next()
        .and_then(|u| u["info"].as_str())
        .and_then(|s| u64::from_str_radix(s, 16).ok())
        .ok_or_else(invalid)?;
    let holder = &status["holder"];
    let rack = holder["info2"].as_u64().ok_or_else(invalid)?;
    if ams.next().is_some()
        || info & 15 != 6
        || holder["stat"] != 0
        || rack & 1 == 0 // rack calibrated
        || (rack >> 1) & 15 != 1 // AMS-3H direct rack
        || rack & (1 << (5 + slot)) == 0
    {
        return Err(invalid());
    }
    let nozzle = &status["nozzle"];
    let all = nozzle["info"].as_array().ok_or_else(invalid)?;
    let n = all
        .iter()
        .find(|n| n["addr_id"] == slot)
        .ok_or_else(invalid)?;
    let id = n["id"].as_u64().ok_or_else(invalid)?;
    let stat = n["stat"].as_u64().ok_or_else(invalid)?;
    if (id != 0 && id != 16 + slot as u64)
        || all
            .iter()
            .filter(|row| row["id"] == id || row["addr_id"] == slot)
            .count()
            != 1
        || nozzle["exist"].as_u64().ok_or_else(invalid)? & (1 << id) == 0
        || stat & 6 != 0 // normal operation, independent of bit 0 (identification reliability)
        || n["diameter"] != 0.4
        || n["type"] != if VOLUMES[slot] == "TPU285" { "HT01" } else { "HS01" }
    {
        return Err(invalid());
    }
    Ok(
        json!({"address":slot,"dock":slot+16,"id":id,"type":n["type"],"diameter_mm":n["diameter"],"info_reliable":stat & 1 == 0}),
    )
}

/// Validate a read-only ink-printers status snapshot and return job tool order.
/// When rack telemetry is absent, physical_hotend remains null. A status
/// snapshot never constitutes authorization to submit a plate.
pub fn palette_mapping(status: &Value, trays: &[usize]) -> Result<Vec<Value>> {
    validate_trays(trays)?;
    // The H3C can remain at FINISH until the next print. Never mistake a
    // stopped or cancelled job with residual heater targets for completion.
    let finished = status["gcode_state"] == "FINISH"
        && status["mc_percent"] == 100
        && status["layer_num"].as_u64().is_some_and(|n| n > 0)
        && status["layer_num"] == status["total_layer_num"]
        && status["mc_remaining_time"] == 0
        && status["queue_number"] == 0
        && status["hms"].as_array().is_some_and(Vec::is_empty)
        && status["bed_target_temper"].as_f64() == Some(0.)
        && status["nozzle_target_temper"].as_f64() == Some(0.)
        && status["nozzle"]["info"].as_array().is_some_and(|all| {
            all.len() == VOLUMES.len()
                && all
                    .iter()
                    .all(|n| n["temp"].as_u64().is_some_and(|t| t >> 16 == 0))
        });
    if (status["gcode_state"] != "IDLE" && !finished)
        || status["print_error"] != 0
        || status["nozzle_diameter"] != "0.4"
    {
        return Err(SlicerError::InvalidConfig(
            "expected idle, error-free H3C with a 0.4 mm nozzle".into(),
        ));
    }
    let loaded = status["loaded"]
        .as_array()
        .ok_or_else(|| SlicerError::InvalidConfig("missing loaded trays".into()))?;
    // Do not advertise a stock rack if the snapshot contradicts it.
    let rack = (0..VOLUMES.len())
        .map(|slot| hotend(status, slot))
        .collect::<Result<Vec<_>>>()?;
    let mut mapping = Vec::new();
    for (tool, &slot) in trays.iter().enumerate() {
        let color = COLORS[slot];
        let slot_id = slot.to_string();
        let mut found = loaded
            .iter()
            .filter(|t| t["unit"] == "32" && t["slot"].as_str() == Some(slot_id.as_str()));
        let tray = found.next();
        if found.next().is_some()
            || !tray.is_some_and(|t| {
                t["profile"] == PROFILE
                    && t["material"] == "PLA"
                    && t["rgba"] == format!("{}FF", &color[1..])
            })
        {
            return Err(SlicerError::InvalidConfig(format!(
                "expected exactly one {PROFILE} PLA {color} in AMS 32 slot {slot}"
            )));
        }
        mapping.push(json!({
            "tool": tool, "ams_id": 32, "slot_id": slot,
            "profile": PROFILE, "color": color,
            "nozzle_group": tool, "extruder_id": 1,
            "physical_hotend": rack[slot],
        }));
    }
    Ok(mapping)
}
