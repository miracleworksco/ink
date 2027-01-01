use super::{GcodeFlavor, MaterialSpec, check_pos, check_range};
use crate::error::{Result, SlicerError};
use serde::{Deserialize, Serialize};

/// Physical capabilities of a modern direct-drive 3D printer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MachineSpec {
    pub name: String,
    /// The official printer model an Orca/Bambu machine profile declares (`printer_model`, e.g.
    /// `Bambu Lab X2D`); a user preset's own name (`My X2D Smooth`) need not say its model.
    #[serde(default)]
    pub printer_model: Option<String>,
    /// Lower-left XY origin of the reachable bed in machine coordinates (mm). Defaults to `[0, 0]`
    /// for standard Cartesian/CoreXY printers; non-zero for centered delta beds (e.g. `[-150, -150]`)
    /// or restricted dual-nozzle regions (e.g. X2D right nozzle `[20.5, 0]`).
    #[serde(default)]
    pub bed_origin_mm: [f64; 2],
    pub bed_size_mm: [f64; 3],
    pub nozzle_diameter_mm: f64,
    pub max_volumetric_flow_mm3_s: f64,
    pub max_print_speed_mm_s: f64,
    pub max_travel_speed_mm_s: f64,
    pub max_accel_mm_s2: f64,
    pub retraction_mm: f64,
    pub retraction_speed_mm_s: f64,
    /// Seam wipe: after a closed wall loop, the nozzle retraces this much of the loop's start
    /// (non-extruding, on the bead it just laid) before retracting, so the retract and its
    /// pressure drop land on finished wall instead of at the seam (`0` = stationary retract).
    #[serde(default)]
    pub wipe_distance_mm: f64,
    /// Maximum Z-axis speed (mm/s). Defaults to `20.0` (`F1200.0`).
    #[serde(default = "default_max_z_speed_mm_s")]
    pub max_z_speed_mm_s: f64,
    /// Unretraction (prime) speed (mm/s); `None` uses `retraction_speed_mm_s`.
    #[serde(default)]
    pub deretraction_speed_mm_s: Option<f64>,
    /// Minimum travel distance (mm) that triggers a retraction; `None` uses `1.5`.
    #[serde(default)]
    pub retraction_minimum_travel_mm: Option<f64>,
    /// Percentage (`0..=100`) of retraction performed before wiping; the remainder is
    /// retracted during the wipe inside `; WIPE_RETRACT`. `None` keeps legacy non-extruding
    /// `; WIPE` followed by full stationary retract.
    #[serde(default)]
    pub retract_before_wipe_pct: Option<f64>,
    /// Maximum rated hotend temperature (C) from the printer datasheet, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_nozzle_temp_c: Option<f64>,
    /// Maximum rated heated-bed temperature (C) from the printer datasheet, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bed_temp_c: Option<f64>,
    pub arc_support: bool,
    pub flavor: GcodeFlavor,
}

fn default_max_z_speed_mm_s() -> f64 {
    20.0
}

impl MachineSpec {
    #[allow(clippy::too_many_arguments)]
    fn standard(
        name: &str,
        bed_size_mm: [f64; 3],
        max_volumetric_flow_mm3_s: f64,
        max_print_speed_mm_s: f64,
        max_travel_speed_mm_s: f64,
        max_accel_mm_s2: f64,
        retraction_mm: f64,
        retraction_speed_mm_s: f64,
        flavor: GcodeFlavor,
    ) -> Self {
        Self {
            name: name.into(),
            printer_model: None,
            bed_origin_mm: [0.0, 0.0],
            bed_size_mm,
            nozzle_diameter_mm: 0.40,
            max_volumetric_flow_mm3_s,
            max_print_speed_mm_s,
            max_travel_speed_mm_s,
            max_accel_mm_s2,
            retraction_mm,
            retraction_speed_mm_s,
            wipe_distance_mm: 0.0,
            max_z_speed_mm_s: 20.0,
            deretraction_speed_mm_s: None,
            retraction_minimum_travel_mm: None,
            retract_before_wipe_pct: None,
            max_nozzle_temp_c: None,
            max_bed_temp_c: None,
            arc_support: true,
            flavor,
        }
    }

    fn with_thermal_limits(mut self, max_nozzle_temp_c: f64, max_bed_temp_c: f64) -> Self {
        self.max_nozzle_temp_c = Some(max_nozzle_temp_c);
        self.max_bed_temp_c = Some(max_bed_temp_c);
        self
    }

    /// Bambu Lab X1-class CoreXY direct-drive machine.
    pub fn bambu_x1() -> Self {
        Self::standard(
            "BambuX1",
            [256.0, 256.0, 256.0],
            21.0,
            250.0,
            500.0,
            10_000.0,
            0.8,
            30.0,
            GcodeFlavor::Bambu,
        )
        .with_thermal_limits(300.0, 110.0)
    }

    /// Voron Trident 300 running Klipper with input shaping. Z is `[stepper_z] position_max` in
    /// Voron's own printer configurations: 250 mm on every size of Trident.
    pub fn voron_klipper() -> Self {
        Self::standard(
            "VoronKlipper",
            [300.0, 300.0, 250.0],
            24.0,
            300.0,
            500.0,
            10_000.0,
            0.6,
            40.0,
            GcodeFlavor::Klipper,
        )
        .with_thermal_limits(300.0, 120.0)
    }

    /// Prusa Core One / MK4S-class direct-drive machine.
    pub fn prusa_core() -> Self {
        Self::standard(
            "PrusaCore",
            [250.0, 220.0, 270.0],
            18.0,
            200.0,
            400.0,
            7_000.0,
            0.8,
            35.0,
            GcodeFlavor::Prusa,
        )
        .with_thermal_limits(290.0, 120.0)
    }

    /// Bambu Lab X1 Carbon: 256 mm cube CoreXY, 0.4 mm hardened nozzle, AMS-ready.
    pub fn bambu_x1c() -> Self {
        Self::standard(
            "BambuX1C",
            [256.0, 256.0, 256.0],
            24.0,
            500.0,
            500.0,
            10_000.0,
            0.8,
            30.0,
            GcodeFlavor::Bambu,
        )
        .with_thermal_limits(300.0, 110.0)
    }

    /// Bambu Lab P1S: 256 mm cube enclosed CoreXY, 0.4 mm nozzle, 100 C bed, 300 C hotend.
    pub fn bambu_p1s() -> Self {
        Self::standard(
            "BambuP1S",
            [256.0, 256.0, 256.0],
            24.0,
            500.0,
            500.0,
            10_000.0,
            0.8,
            30.0,
            GcodeFlavor::Bambu,
        )
        .with_thermal_limits(300.0, 100.0)
    }

    /// Bambu Lab X2D: 256 x 256 x 261 mm enclosed CoreXY with dual-nozzle switching toolhead.
    /// Main direct-drive left extruder covers the full 256 x 256 x 261 mm bed (auxiliary Bowden
    /// right nozzle covers X in [20.5, 256] x [0, 256] x [0, 256]).
    ///
    /// Retraction and wipe are Bambu's own X2D values for the direct-drive left nozzle with
    /// Bambu PLA Basic, PETG HF and ABS (`filament_retraction_length` 0.4 mm overriding the
    /// machine's 0.8 mm, 30 mm/s, `filament_wipe_distance` 1 mm); see
    /// [`MachineSpec::bambu_x2d_right_bowden`] for the right nozzle.
    pub fn bambu_x2d() -> Self {
        Self {
            wipe_distance_mm: 1.0,
            ..Self::standard(
                "BambuX2D",
                [256.0, 256.0, 261.0],
                21.0,
                300.0,
                500.0,
                10_000.0,
                0.4,
                30.0,
                GcodeFlavor::Bambu,
            )
            .with_thermal_limits(300.0, 110.0)
        }
    }

    /// The X2D printing on its right (auxiliary, Bowden-fed) nozzle with `material`: Bambu's
    /// Bowden retraction (PLA 3 mm, others the machine's 2 mm, at 20 mm/s) instead of the
    /// left nozzle's direct-drive 0.4 mm, which would leave the Bowden nozzle oozing.
    pub fn bambu_x2d_right_bowden(material: &MaterialSpec) -> Self {
        let retraction_mm = if material.name.eq_ignore_ascii_case("PLA") {
            3.0
        } else {
            2.0
        };
        Self {
            retraction_mm,
            retraction_speed_mm_s: 20.0,
            ..Self::bambu_x2d()
        }
    }

    /// Bambu Lab A1: 256 mm cube bed-slinger. Its acceleration limit is set by the moving
    /// bed (Y axis), so `max_accel_mm_s2` is the Y-axis figure, which bounds every move.
    pub fn bambu_a1() -> Self {
        Self::standard(
            "BambuA1",
            [256.0, 256.0, 256.0],
            22.0,
            500.0,
            500.0,
            10_000.0,
            0.8,
            30.0,
            GcodeFlavor::Bambu,
        )
        .with_thermal_limits(300.0, 100.0)
    }

    /// Bambu Lab A1 mini: 180 mm cube cantilever bed-slinger, 0.4 mm quick-swap nozzle,
    /// 80 C max heatbed (PLA/PETG/TPU; rejects high-bed-temp filaments like ABS).
    pub fn bambu_a1_mini() -> Self {
        Self::standard(
            "BambuA1Mini",
            [180.0, 180.0, 180.0],
            22.0,
            500.0,
            500.0,
            10_000.0,
            0.8,
            30.0,
            GcodeFlavor::Bambu,
        )
        .with_thermal_limits(300.0, 80.0)
    }

    /// Voron 2.4 (300 mm) enclosed CoreXY running Klipper with input shaping and StealthBurner.
    /// The flying gantry costs height: Voron's configurations stop Z 40 mm short of the bed's width
    /// (260 mm; 290 mm in the Manta M8P ones, which not every build reaches).
    pub fn voron_24_300() -> Self {
        Self::standard(
            "Voron24_300",
            [300.0, 300.0, 260.0],
            24.0,
            350.0,
            500.0,
            10_000.0,
            0.5,
            40.0,
            GcodeFlavor::Klipper,
        )
        .with_thermal_limits(300.0, 120.0)
    }

    /// Voron 2.4 (350 mm) running Klipper with input shaping. Z as for [`Self::voron_24_300`]:
    /// 310 mm (340 mm in the Manta M8P configurations).
    pub fn voron_24_klipper() -> Self {
        Self::standard(
            "Voron24Klipper",
            [350.0, 350.0, 310.0],
            28.0,
            400.0,
            500.0,
            12_000.0,
            0.5,
            40.0,
            GcodeFlavor::Klipper,
        )
        .with_thermal_limits(300.0, 120.0)
    }

    /// Prusa CORE One: 250 x 220 x 270 mm enclosed CoreXY.
    pub fn prusa_core_one() -> Self {
        Self::standard(
            "PrusaCoreOne",
            [250.0, 220.0, 270.0],
            22.0,
            300.0,
            400.0,
            10_000.0,
            0.7,
            35.0,
            GcodeFlavor::Prusa,
        )
        .with_thermal_limits(290.0, 120.0)
    }

    /// Prusa MK4S: 250 x 210 x 220 mm bed-slinger with input shaping.
    pub fn prusa_mk4s() -> Self {
        Self::standard(
            "PrusaMK4S",
            [250.0, 210.0, 220.0],
            22.0,
            250.0,
            400.0,
            7_000.0,
            0.7,
            35.0,
            GcodeFlavor::Prusa,
        )
        .with_thermal_limits(290.0, 120.0)
    }

    /// Original Prusa MINI / MINI+: 180 mm cube cantilever bed-slinger with a Bowden extruder and
    /// input shaping. Limits come from Prusa's firmware (`Configuration_MINI.h`: 180 x 180 mm bed,
    /// 280 C nozzle and 100 C bed targets, 12 mm/s Z) and its PrusaSlicer Input Shaper profile
    /// (180 mm height, 2000 mm/s2 default acceleration, 140 mm/s perimeters, 400 mm/s travel,
    /// 2.5 mm retraction at 70/40 mm/s).
    ///
    /// The flow cap is Prusa's PETG limit for this hotend. Its PLA profile allows 14 mm3/s, but
    /// at 220-230 C, hotter than this slicer prints PLA.
    pub fn prusa_mini() -> Self {
        Self {
            max_z_speed_mm_s: 12.0,
            deretraction_speed_mm_s: Some(40.0),
            ..Self::standard(
                "PrusaMINI",
                [180.0, 180.0, 180.0],
                9.0,
                140.0,
                400.0,
                2_000.0,
                2.5,
                70.0,
                GcodeFlavor::Prusa,
            )
            .with_thermal_limits(280.0, 100.0)
        }
    }

    /// Whether this is the built-in Prusa MINI preset, which carries its own start and end G-code
    /// and toolhead. An imported vendor profile brings its own and never matches.
    pub fn is_prusa_mini(&self) -> bool {
        self.name == "PrusaMINI"
    }

    /// The Klipper command that levels this built-in Voron preset: the Trident tilts its bed on
    /// three screws, the 2.4 racks its gantry on four belts. An imported vendor profile brings its
    /// own start G-code and never matches.
    pub fn klipper_leveling(&self) -> Option<&'static str> {
        match self.name.as_str() {
            "VoronKlipper" => Some("Z_TILT_ADJUST"),
            "Voron24_300" | "Voron24Klipper" => Some("QUAD_GANTRY_LEVEL"),
            _ => None,
        }
    }

    /// Look up a preset by CLI name (case-insensitive).
    pub fn preset(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "bambu" | "bambux1" => Self::bambu_x1(),
            "x1c" | "bambux1c" | "bambu-x1c" => Self::bambu_x1c(),
            "p1s" | "bambup1s" | "bambu-p1s" => Self::bambu_p1s(),
            "x2d" | "bambux2d" | "bambu-x2d" => Self::bambu_x2d(),
            "a1" | "bambua1" | "bambu-a1" => Self::bambu_a1(),
            "a1mini" | "a1-mini" | "a1_mini" | "bambua1mini" | "bambu-a1-mini" => {
                Self::bambu_a1_mini()
            }
            "voron" | "voronklipper" | "klipper" => Self::voron_klipper(),
            "voron24-300" | "voron24_300" | "voron24300" | "voron-2.4-300" | "voron24r2-300" => {
                Self::voron_24_300()
            }
            "voron24" | "voron24klipper" | "voron24-350" | "voron24_350" | "voron-2.4-350" => {
                Self::voron_24_klipper()
            }
            "prusa" | "prusacore" => Self::prusa_core(),
            "coreone" | "core-one" | "core_one" | "prusacoreone" | "prusa-core-one" => {
                Self::prusa_core_one()
            }
            "mk4s" | "prusamk4s" | "prusa-mk4s" => Self::prusa_mk4s(),
            "mini" | "prusa-mini" | "prusamini" | "mini+" | "mini-plus" | "prusa-mini-plus" => {
                Self::prusa_mini()
            }
            _ => return None,
        })
    }

    /// Reachable bed XY bounds `(min_xy, max_xy)` in machine coordinates (mm).
    pub fn bed_xy_bounds(&self) -> ([f64; 2], [f64; 2]) {
        (
            self.bed_origin_mm,
            [
                self.bed_origin_mm[0] + self.bed_size_mm[0],
                self.bed_origin_mm[1] + self.bed_size_mm[1],
            ],
        )
    }

    /// The Bambu Lab model this machine is, read exactly (see [`BambuModel::of_name`]) from its
    /// profile's declared `printer_model` when it has one, else from its name.
    pub fn bambu_model(&self) -> Option<BambuModel> {
        BambuModel::of_name(self.printer_model.as_deref().unwrap_or(&self.name))
    }

    /// Whether `xy` (in bed coordinates, mm) lies within `[bed_origin_mm, bed_origin_mm + bed_size_mm]`.
    pub fn contains_bed_xy(&self, xy: [f64; 2]) -> bool {
        let (lo, hi) = self.bed_xy_bounds();
        xy[0].is_finite()
            && xy[1].is_finite()
            && xy[0] >= lo[0]
            && xy[0] <= hi[0]
            && xy[1] >= lo[1]
            && xy[1] <= hi[1]
    }

    /// Effective unretraction speed (mm/s): `deretraction_speed_mm_s` when set, else `retraction_speed_mm_s`.
    pub fn effective_deretraction_speed_mm_s(&self) -> f64 {
        self.deretraction_speed_mm_s
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(self.retraction_speed_mm_s)
    }

    /// Effective minimum travel distance (mm) that triggers retraction; defaults to `1.5`.
    pub fn effective_retraction_minimum_travel_mm(&self) -> f64 {
        self.retraction_minimum_travel_mm.unwrap_or(1.5)
    }

    pub fn validate(&self) -> Result<()> {
        for (axis, &v) in ["X", "Y"].iter().zip(&self.bed_origin_mm) {
            if !v.is_finite() || v.abs() > 5000.0 {
                return Err(SlicerError::InvalidConfig(format!(
                    "machine bed origin {axis} must be finite and in [-5000, 5000] mm, got {v}"
                )));
            }
        }
        for (axis, &v) in ["X", "Y", "Z"].iter().zip(&self.bed_size_mm) {
            if !v.is_finite() || v <= 0.0 || v > 5000.0 {
                return Err(SlicerError::InvalidConfig(format!(
                    "machine bed size {axis} must be finite and in (0, 5000] mm, got {v}"
                )));
            }
        }
        check_range(
            "nozzle_diameter_mm",
            self.nozzle_diameter_mm,
            0.1,
            2.0,
            "[0.1, 2.0] mm",
        )?;
        check_pos("max_volumetric_flow_mm3_s", self.max_volumetric_flow_mm3_s)?;
        check_pos("max_print_speed_mm_s", self.max_print_speed_mm_s)?;
        check_pos("max_travel_speed_mm_s", self.max_travel_speed_mm_s)?;
        check_pos("max_accel_mm_s2", self.max_accel_mm_s2)?;
        check_range("retraction_mm", self.retraction_mm, 0.0, 15.0, "[0, 15] mm")?;
        check_pos("retraction_speed_mm_s", self.retraction_speed_mm_s)?;
        check_range(
            "wipe_distance_mm",
            self.wipe_distance_mm,
            0.0,
            10.0,
            "[0, 10] mm",
        )?;
        check_range(
            "max_z_speed_mm_s",
            self.max_z_speed_mm_s,
            0.5,
            1000.0,
            "[0.5, 1000] mm/s",
        )?;
        if let Some(v) = self.deretraction_speed_mm_s {
            check_pos("deretraction_speed_mm_s", v)?;
        }
        if let Some(v) = self.retraction_minimum_travel_mm {
            check_range("retraction_minimum_travel_mm", v, 0.0, 100.0, "[0, 100] mm")?;
        }
        if let Some(v) = self.retract_before_wipe_pct {
            check_range("retract_before_wipe_pct", v, 0.0, 100.0, "[0, 100] %")?;
        }
        if let Some(v) = self.max_nozzle_temp_c {
            check_range("max_nozzle_temp_c", v, 150.0, 500.0, "[150, 500] C")?;
        }
        if let Some(v) = self.max_bed_temp_c {
            check_range("max_bed_temp_c", v, 0.0, 200.0, "[0, 200] C")?;
        }
        Ok(())
    }
}

/// A Bambu Lab printer model, identified exactly from a machine name: a built-in preset's name
/// (`BambuX1`, `BambuX1C`, `BambuX2D`, `BambuA1`) or an official profile's `Bambu Lab <MODEL>`,
/// optionally followed by ` <d> nozzle` (`Bambu Lab X2D 0.4 nozzle`). Never a substring guess:
/// a name like `my-x2d-clone` or `Bambu Lab X2D Pro` is no Bambu model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BambuModel {
    X1,
    X1C,
    X1E,
    P1P,
    P1S,
    P2S,
    A1,
    A1Mini,
    X2D,
    H2S,
    H2D,
    H2C,
    H3C,
}

impl BambuModel {
    /// Each model with its official name after `Bambu Lab `.
    pub const ALL: [(BambuModel, &'static str); 13] = [
        (Self::X1, "X1"),
        (Self::X1C, "X1 Carbon"),
        (Self::X1E, "X1E"),
        (Self::P1P, "P1P"),
        (Self::P1S, "P1S"),
        (Self::P2S, "P2S"),
        (Self::A1, "A1"),
        (Self::A1Mini, "A1 mini"),
        (Self::X2D, "X2D"),
        (Self::H2S, "H2S"),
        (Self::H2D, "H2D"),
        (Self::H2C, "H2C"),
        (Self::H3C, "H3C"),
    ];

    pub fn of_name(name: &str) -> Option<Self> {
        match name {
            "BambuX1" => return Some(Self::X1),
            "BambuX1C" => return Some(Self::X1C),
            "BambuP1S" => return Some(Self::P1S),
            "BambuX2D" => return Some(Self::X2D),
            "BambuA1" => return Some(Self::A1),
            "BambuA1Mini" => return Some(Self::A1Mini),
            _ => {}
        }
        let rest = name.strip_prefix("Bambu Lab ")?;
        Self::ALL.iter().find_map(|&(m, official)| {
            let tail = rest.strip_prefix(official)?;
            let ok = tail.is_empty()
                || tail
                    .strip_prefix(' ')
                    .and_then(|t| t.strip_suffix(" nozzle"))
                    .and_then(|d| d.parse::<f64>().ok())
                    .is_some_and(|d| d.is_finite() && d > 0.0);
            ok.then_some(m)
        })
    }

    /// Two nozzles (X2D, H2D): left/main is nozzle 0, right/aux nozzle 1.
    pub fn dual_nozzle(self) -> bool {
        matches!(self, Self::X2D | Self::H2D)
    }
}

#[cfg(test)]
mod bambu_model_tests {
    use super::BambuModel;

    #[test]
    fn models_are_read_exactly_not_by_substring() {
        assert_eq!(BambuModel::of_name("BambuX2D"), Some(BambuModel::X2D));
        assert_eq!(BambuModel::of_name("Bambu Lab X2D"), Some(BambuModel::X2D));
        assert_eq!(BambuModel::of_name("Bambu Lab X2D 0.4 nozzle"), Some(BambuModel::X2D));
        assert_eq!(BambuModel::of_name("Bambu Lab H3C 0.4 nozzle"), Some(BambuModel::H3C));
        assert_eq!(BambuModel::of_name("Bambu Lab A1 mini 0.4 nozzle"), Some(BambuModel::A1Mini));
        assert_eq!(BambuModel::of_name("Bambu Lab A1 0.4 nozzle"), Some(BambuModel::A1));
        let mut preset = super::MachineSpec::bambu_x1();
        preset.name = "My X2D Smooth".into();
        assert_eq!(preset.bambu_model(), None, "a preset's name alone does not make it an X2D");
        preset.printer_model = Some("Bambu Lab X2D".into());
        assert_eq!(preset.bambu_model(), Some(BambuModel::X2D), "its declared printer_model does");
        preset.printer_model = Some("Prusa CORE One".into());
        preset.name = "BambuX2D".into();
        assert_eq!(preset.bambu_model(), None, "a declared non-Bambu model is not overridden by the name");
        for loose in ["my-x2d-clone", "x2d", "Bambu Lab X2DX", "Bambu Lab X2D Pro", "Bambu Lab X2D 0.4", "bambu lab x2d", "Voron X2D"] {
            assert_eq!(BambuModel::of_name(loose), None, "{loose}");
        }
    }
}
