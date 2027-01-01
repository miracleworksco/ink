use super::{check_nonneg, check_pos, check_range};
use crate::error::{Result, SlicerError};
use serde::{Deserialize, Serialize};

/// Physical properties of the filament material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialSpec {
    pub name: String,
    pub nozzle_temp_c: f64,
    pub bed_temp_c: f64,
    pub min_layer_time_s: f64,
    pub fan_min_percent: f64,
    pub fan_max_percent: f64,
    pub filament_diameter_mm: f64,
    pub density_g_cm3: f64,
    /// Radial expansion applied exclusively to internal hole contours (mm)
    /// to compensate for thermal/extrusion inward shrinkage without distorting outer walls.
    pub hole_xy_compensation_mm: f64,
    /// Optional layer-0 nozzle temperature (C); `None` uses `nozzle_temp_c`.
    #[serde(default)]
    pub initial_layer_nozzle_temp_c: Option<f64>,
    /// Optional layer-0 bed temperature (C); `None` uses `bed_temp_c`.
    #[serde(default)]
    pub initial_layer_bed_temp_c: Option<f64>,
    /// Upper layer-time threshold (s) for Orca's smooth fan interpolation across
    /// `[min_layer_time_s .. fan_cooling_layer_time_s]`; `None` keeps legacy throttle-only ramp.
    #[serde(default)]
    pub fan_cooling_layer_time_s: Option<f64>,
    /// Target active chamber temperature (C); `None` falls back to packager material defaults.
    #[serde(default)]
    pub chamber_temp_c: Option<f64>,
    /// Linear/pressure advance factor (s) when enabled by the filament profile.
    #[serde(default)]
    pub pressure_advance: Option<f64>,
}

impl MaterialSpec {
    #[allow(clippy::too_many_arguments)]
    fn standard(
        name: &str,
        nozzle_temp_c: f64,
        bed_temp_c: f64,
        min_layer_time_s: f64,
        fan_min_percent: f64,
        fan_max_percent: f64,
        density_g_cm3: f64,
        hole_xy_compensation_mm: f64,
    ) -> Self {
        Self {
            name: name.into(),
            nozzle_temp_c,
            bed_temp_c,
            min_layer_time_s,
            fan_min_percent,
            fan_max_percent,
            filament_diameter_mm: 1.75,
            density_g_cm3,
            hole_xy_compensation_mm,
            initial_layer_nozzle_temp_c: None,
            initial_layer_bed_temp_c: None,
            fan_cooling_layer_time_s: None,
            chamber_temp_c: None,
            pressure_advance: None,
        }
    }

    pub fn pla() -> Self {
        Self::standard("PLA", 215.0, 60.0, 6.0, 70.0, 100.0, 1.24, 0.10)
    }

    pub fn petg() -> Self {
        Self::standard("PETG", 245.0, 80.0, 8.0, 20.0, 50.0, 1.27, 0.12)
    }

    pub fn abs() -> Self {
        Self::standard("ABS", 260.0, 100.0, 10.0, 0.0, 25.0, 1.04, 0.15)
    }

    /// The most of it a standard 0.4 mm hotend melts (mm3/s): the least of this and the machine's own limit is what a
    /// print may ask for. No limit is known for a material that is none of ours.
    pub fn melt_limit_mm3_s(&self) -> f64 {
        match self.name.as_str() {
            "PLA" => 21.0,
            "PETG" => 14.0,
            "ABS" | "ASA" => 16.0,
            _ => f64::INFINITY,
        }
    }

    /// Effective layer-0 nozzle temperature (C).
    pub fn effective_initial_layer_nozzle_temp_c(&self) -> f64 {
        self.initial_layer_nozzle_temp_c
            .unwrap_or(self.nozzle_temp_c)
    }

    /// Effective layer-0 bed temperature (C).
    pub fn effective_initial_layer_bed_temp_c(&self) -> f64 {
        self.initial_layer_bed_temp_c.unwrap_or(self.bed_temp_c)
    }

    /// Filament cross-sectional area in mm^2.
    pub fn filament_area_mm2(&self) -> f64 {
        let r = 0.5 * self.filament_diameter_mm;
        std::f64::consts::PI * r * r
    }

    pub fn validate(&self) -> Result<()> {
        check_range(
            "nozzle_temp_c",
            self.nozzle_temp_c,
            150.0,
            450.0,
            "[150, 450] C",
        )?;
        check_range("bed_temp_c", self.bed_temp_c, 0.0, 160.0, "[0, 160] C")?;
        check_nonneg("min_layer_time_s", self.min_layer_time_s)?;
        if !self.fan_min_percent.is_finite()
            || !self.fan_max_percent.is_finite()
            || self.fan_min_percent < 0.0
            || self.fan_max_percent > 100.0
            || self.fan_min_percent > self.fan_max_percent
        {
            return Err(SlicerError::InvalidConfig(format!(
                "fan min/max must be finite with 0 <= min <= max <= 100, got {}..{}",
                self.fan_min_percent, self.fan_max_percent
            )));
        }
        check_range(
            "filament_diameter_mm",
            self.filament_diameter_mm,
            1.0,
            3.5,
            "[1.0, 3.5] mm",
        )?;
        check_pos("density_g_cm3", self.density_g_cm3)?;
        check_range(
            "hole_xy_compensation_mm",
            self.hole_xy_compensation_mm,
            -0.5,
            0.5,
            "[-0.5, 0.5] mm",
        )?;
        if let Some(t) = self.initial_layer_nozzle_temp_c {
            check_range(
                "initial_layer_nozzle_temp_c",
                t,
                150.0,
                450.0,
                "[150, 450] C",
            )?;
        }
        if let Some(t) = self.initial_layer_bed_temp_c {
            check_range("initial_layer_bed_temp_c", t, 0.0, 160.0, "[0, 160] C")?;
        }
        if let Some(t) = self.fan_cooling_layer_time_s {
            check_nonneg("fan_cooling_layer_time_s", t)?;
        }
        if let Some(t) = self.chamber_temp_c {
            check_range("chamber_temp_c", t, 0.0, 100.0, "[0, 100] C")?;
        }
        if let Some(pa) = self.pressure_advance {
            check_range("pressure_advance", pa, 0.0, 2.0, "[0, 2.0]")?;
        }
        Ok(())
    }
}
