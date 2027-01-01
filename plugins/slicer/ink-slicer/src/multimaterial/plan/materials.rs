//! Slot material presets and the effective profile used to slice each zone.

use super::{MultiMaterialConfig, SlotMaterialConfig, intersect_xy, machine_nozzle_reach};
use crate::error::{Result, SlicerError};
use crate::profile::{MaterialSpec, SliceConfig};

impl SlotMaterialConfig {
    fn preset(material: MaterialSpec, standby: f64, tray: &str) -> Self {
        Self {
            max_volumetric_flow_mm3_s: Some(material.melt_limit_mm3_s()),
            material,
            flow_ratio: None,
            standby_temp_c: Some(standby),
            retraction_mm: None,
            park_retraction_mm: None,
            nozzle_id: None,
            hotend_id: -1,
            reachable_xy_mm: None,
            max_z_mm: None,
            tray_info_idx: Some(tray.into()),
            filament_settings_id: None,
            color_hex: None,
        }
    }

    pub fn pla() -> Self {
        Self::preset(MaterialSpec::pla(), 160.0, "GFA00")
    }

    pub fn tpu() -> Self {
        Self {
            max_volumetric_flow_mm3_s: Some(3.5),
            retraction_mm: Some(0.6),
            ..Self::preset(
                MaterialSpec {
                    name: "TPU".into(),
                    nozzle_temp_c: 230.0,
                    bed_temp_c: 45.0,
                    min_layer_time_s: 8.0,
                    fan_min_percent: 40.0,
                    fan_max_percent: 80.0,
                    filament_diameter_mm: 1.75,
                    density_g_cm3: 1.21,
                    hole_xy_compensation_mm: 0.05,
                    initial_layer_nozzle_temp_c: Some(230.0),
                    initial_layer_bed_temp_c: Some(45.0),
                    fan_cooling_layer_time_s: None,
                    chamber_temp_c: None,
                    pressure_advance: None,
                },
                170.0,
                "GFU01",
            )
        }
    }

    pub fn petg() -> Self {
        Self::preset(MaterialSpec::petg(), 175.0, "GFA01")
    }

    pub fn abs() -> Self {
        Self::preset(MaterialSpec::abs(), 180.0, "GFB00")
    }

    /// The slot profiles an `.ink` `(attr material "...")` may name, exactly (case-insensitive).
    pub const MATERIAL_NAMES: [&'static str; 5] = ["pla", "petg", "abs", "asa", "tpu"];

    /// Resolve a standard polymer profile from an `.ink` `(attr material "...")` name, exactly:
    /// an unknown material (nylon, polycarbonate, an alloy) is an error, never PLA.
    pub fn for_material_name(name: &str) -> Result<Self> {
        Ok(match name.trim().to_ascii_lowercase().as_str() {
            "pla" => Self::pla(),
            "petg" => Self::petg(),
            "abs" => Self::abs(),
            "asa" => {
                let mut s = Self::abs();
                s.material.name = "ASA".into();
                s.tray_info_idx = Some("GFB01".into());
                s
            }
            "tpu" => Self::tpu(),
            _ => {
                return Err(SlicerError::InvalidConfig(format!(
                    "material '{}' has no slot profile (none is guessed for it); name one of: {}, or give the slot an explicit material",
                    name.trim(),
                    Self::MATERIAL_NAMES.join(", ")
                )));
            }
        })
    }

    /// Configure this slot for the Bambu Lab X2D right (auxiliary Bowden) nozzle reach & retraction.
    pub fn on_x2d_right_nozzle(mut self) -> Self {
        self.nozzle_id = Some(1);
        self.reachable_xy_mm = Some(([20.5, 0.0], [256.0, 256.0]));
        self.max_z_mm = Some(256.0);
        if self.retraction_mm.is_none() {
            self.retraction_mm = Some(2.0);
        }
        self
    }

    /// Configure this slot for the Bambu Lab X2D left (main Direct Drive) nozzle.
    pub fn on_x2d_left_nozzle(mut self) -> Self {
        self.nozzle_id = Some(0);
        self.reachable_xy_mm = Some(([0.0, 0.0], [256.0, 256.0]));
        self.max_z_mm = Some(261.0);
        if self.retraction_mm.is_none() {
            self.retraction_mm = Some(0.8);
        }
        self
    }

    /// Configure this slot for a Bambu Lab H3C Vortek hotend index (`0..=8`).
    pub fn on_h3c_hotend(mut self, hotend_idx: usize) -> Self {
        self.nozzle_id = Some(hotend_idx);
        self.reachable_xy_mm = Some(([0.0, 0.0], [330.0, 320.0]));
        self.max_z_mm = Some(325.0);
        self
    }

    pub fn validate(&self) -> Result<()> {
        self.material.validate()?;
        if let Some(q) = self.max_volumetric_flow_mm3_s
            && (!q.is_finite() || !(0.5..=100.0).contains(&q))
        {
            return Err(SlicerError::InvalidConfig(format!(
                "slot max_volumetric_flow_mm3_s must be in [0.5, 100], got {q}"
            )));
        }
        if let Some(fr) = self.flow_ratio
            && (!fr.is_finite() || !(0.5..=1.5).contains(&fr))
        {
            return Err(SlicerError::InvalidConfig(format!(
                "slot flow_ratio must be in [0.5, 1.5], got {fr}"
            )));
        }
        if let Some(st) = self.standby_temp_c
            && (!st.is_finite() || !(100.0..=300.0).contains(&st))
        {
            return Err(SlicerError::InvalidConfig(format!(
                "slot standby_temp_c must be in [100, 300] C, got {st}"
            )));
        }
        if let Some(r) = self.park_retraction_mm
            && !(self.retraction_mm.unwrap_or(0.)..=15.).contains(&r)
        {
            return Err(SlicerError::InvalidConfig(format!(
                "invalid parked retraction {r}"
            )));
        }
        if let Some(r) = self.retraction_mm
            && (!r.is_finite() || !(0.0..=15.0).contains(&r))
        {
            return Err(SlicerError::InvalidConfig(format!(
                "slot retraction_mm must be in [0, 15], got {r}"
            )));
        }
        Ok(())
    }
}

pub(super) fn resolve_slot_profile(
    slot: usize,
    material_attr: Option<&str>,
    cfg: &MultiMaterialConfig,
) -> Result<SlotMaterialConfig> {
    let mut sp = if let Some(explicit) = cfg.slot_materials.get(&slot) {
        explicit.clone()
    } else if cfg.auto_material_profiles
        && let Some(mat_name) = material_attr
    {
        SlotMaterialConfig::for_material_name(mat_name)?
    } else {
        SlotMaterialConfig {
            material: cfg.slice.material.clone(),
            max_volumetric_flow_mm3_s: Some(cfg.slice.machine.max_volumetric_flow_mm3_s),
            flow_ratio: None,
            standby_temp_c: None,
            retraction_mm: Some(cfg.slice.machine.retraction_mm),
            park_retraction_mm: None,
            nozzle_id: Some(if cfg.independent_extruders { slot } else { 0 }),
            hotend_id: -1,
            reachable_xy_mm: None,
            max_z_mm: None,
            tray_info_idx: None,
            filament_settings_id: None,
            color_hex: None,
        }
    };
    let nid = sp
        .nozzle_id
        .unwrap_or(if cfg.independent_extruders { slot } else { 0 });
    sp.nozzle_id = Some(nid);
    // Always enforce machine physical nozzle reach (e.g. X2D right nozzle X >= 20.5, Z <= 256).
    if let Some((bounds, mz)) = machine_nozzle_reach(&cfg.slice.machine, nid) {
        sp.reachable_xy_mm = Some(
            sp.reachable_xy_mm
                .map_or(bounds, |xy| intersect_xy(xy, bounds)),
        );
        sp.max_z_mm = Some(match sp.max_z_mm {
            Some(sz) => sz.min(mz),
            None => mz,
        });
    }
    Ok(sp)
}

pub(super) fn zone_slice_config(
    base: &SliceConfig,
    slot_profile: &SlotMaterialConfig,
) -> SliceConfig {
    let mut cfg = base.clone();
    cfg.material = slot_profile.material.clone();
    if let Some(q) = slot_profile.max_volumetric_flow_mm3_s {
        cfg.machine.max_volumetric_flow_mm3_s = q;
    }
    if let Some(r) = slot_profile.retraction_mm {
        cfg.machine.retraction_mm = r;
    }
    cfg
}

pub(super) fn polymer_family(name: &str) -> &'static str {
    let u = name.trim().to_ascii_uppercase();
    if u.contains("TPU") || u.contains("TPE") || u.contains("FLEX") {
        "TPU"
    } else if u.contains("PETG") || u.contains("PET") {
        "PETG"
    } else if u.contains("ABS") || u.contains("ASA") {
        "ABS"
    } else if u.contains("PC") {
        "PC"
    } else if u.contains("PA") || u.contains("NYLON") {
        "PA"
    } else if u.contains("PVA") {
        "PVA"
    } else if u.contains("HIPS") {
        "HIPS"
    } else {
        "PLA"
    }
}

#[cfg(test)]
mod tests {
    use super::SlotMaterialConfig;

    #[test]
    fn slot_material_names_are_exact_and_unknown_is_never_pla() {
        assert_eq!(SlotMaterialConfig::for_material_name("PETG").unwrap().material.name, "PETG");
        assert_eq!(SlotMaterialConfig::for_material_name("asa").unwrap().material.name, "ASA");
        assert_eq!(SlotMaterialConfig::for_material_name("tpu").unwrap().material.name, "TPU");
        for unknown in ["nylon-pa12", "polycarbonate", "steel", "flexible", "petg-cf"] {
            let e = SlotMaterialConfig::for_material_name(unknown).unwrap_err().to_string();
            assert!(e.contains("pla, petg, abs, asa, tpu"), "{unknown}: {e}");
        }
    }
}
