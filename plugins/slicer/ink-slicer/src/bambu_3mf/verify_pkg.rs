//! Independent real-hardware safety verifier for packaged Bambu Lab `.gcode.3mf` files.
//!
//! Reads the ZIP bytes back from scratch and validates archive integrity, MD5 checksum,
//! Bambu XML metadata, PNG thumbnail, absence of unexpanded template placeholders,
//! safe nozzle/bed/chamber temperature limits, required X2D start/end safety macros,
//! and every print move inside the delimited print body (bed bounds, monotonic Z,
//! valid G2/G3 arcs, positive extrusion, and strict volumetric flow cap on the 3D path).

mod archive;
mod gcode_scan;
mod multimaterial;
pub(super) use multimaterial::palette_changes_match;
mod palette;

use super::read_ink_3mf;
use super::x2d_gcode::{PRINT_BODY_END, PRINT_BODY_START};

use crate::error::Result;
use crate::multimaterial::MmPlan;
use crate::orca_profile::ResolvedOrcaBundle;
use crate::profile::{MachineSpec, MaterialSpec};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

struct Bambu3mfExpectations {
    pub printer_model: String,
    pub printer_settings_id: String,
    pub printer_model_id: Option<String>,
    pub h3c_palette: bool,
    pub max_nozzle_temp_c: f64,
    pub max_bed_temp_c: f64,
    pub max_chamber_temp_c: f64,
    pub x2d_builtin_macros: bool,
    pub require_dual_hotend_off: bool,
    pub require_part_fan_p1: bool,
    /// Only `true` for multi-material packages that contain vendor/built-in toolchange macros.
    /// Single-nozzle verifiers keep this `false` so `; TOOLCHANGE_BLOCK_START` can never bypass
    /// motion verification.
    pub allow_toolchange_blocks: bool,
    pub expected_toolchange_blocks: Option<usize>,
    pub part_xy_bounds: Option<([f64; 2], [f64; 2])>,
}

impl Bambu3mfExpectations {
    fn x2d() -> Self {
        Self {
            printer_model: "Bambu Lab X2D".into(),
            printer_settings_id: "Bambu Lab X2D 0.4 nozzle".into(),
            printer_model_id: Some("N6".into()),
            h3c_palette: false,
            max_nozzle_temp_c: 300.0,
            max_bed_temp_c: 110.0,
            max_chamber_temp_c: 65.0,
            x2d_builtin_macros: true,
            require_dual_hotend_off: true,
            require_part_fan_p1: true,
            allow_toolchange_blocks: false,
            expected_toolchange_blocks: None,
            part_xy_bounds: None,
        }
    }

    fn from_bundle(bundle: &ResolvedOrcaBundle, material: &MaterialSpec) -> Self {
        let printer_model = bundle
            .printer_model
            .clone()
            .unwrap_or_else(|| bundle.machine.name.clone());
        let nozzle_count = bundle
            .raw_machine()
            .get("nozzle_diameter")
            .and_then(|v| v.as_array())
            .map_or(1, Vec::len);
        let json_num = |m: &serde_json::Map<String, serde_json::Value>, key: &str| -> Option<f64> {
            match m.get(key)? {
                serde_json::Value::Number(n) => n.as_f64(),
                serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
                serde_json::Value::Array(a) => a.first().and_then(|v| match v {
                    serde_json::Value::Number(n) => n.as_f64(),
                    serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
                    _ => None,
                }),
                _ => None,
            }
        };
        let fil_nozzle_hi = json_num(bundle.raw_filament(), "nozzle_temperature_range_high")
            .unwrap_or(material.nozzle_temp_c);
        let active_nozzle_hi = material
            .nozzle_temp_c
            .max(material.effective_initial_layer_nozzle_temp_c())
            .max(fil_nozzle_hi);
        let max_nozzle_temp_c = (active_nozzle_hi + 30.0).clamp(260.0, 350.0);
        let active_bed_hi = material
            .bed_temp_c
            .max(material.effective_initial_layer_bed_temp_c());
        let max_bed_temp_c = (active_bed_hi + 20.0).clamp(80.0, 120.0);
        let supports_chamber = json_num(bundle.raw_machine(), "support_chamber_temp_control")
            .is_some_and(|v| v > 0.5)
            || material.chamber_temp_c.is_some_and(|c| c > 0.0);
        let max_chamber_temp_c = if supports_chamber { 70.0 } else { 0.0 };
        Self {
            printer_model,
            printer_settings_id: bundle.machine_profile.clone(),
            printer_model_id: bundle.printer_model_id.clone(),
            h3c_palette: bundle.printer_model_id.as_deref() == Some("N10")
                && bundle.filament_profile == super::h3c::FILAMENT,
            max_nozzle_temp_c,
            max_bed_temp_c,
            max_chamber_temp_c,
            x2d_builtin_macros: false,
            require_dual_hotend_off: nozzle_count >= 2,
            require_part_fan_p1: material.fan_max_percent > 0.0,
            allow_toolchange_blocks: false,
            expected_toolchange_blocks: None,
            part_xy_bounds: None,
        }
    }

    fn apply_mm_plan(&mut self, mm_plan: &MmPlan, include_chamber: bool) {
        self.allow_toolchange_blocks = true;
        self.expected_toolchange_blocks = Some(mm_plan.tool_changes);
        let mut lo = [f64::INFINITY, f64::INFINITY];
        let mut hi = [f64::NEG_INFINITY, f64::NEG_INFINITY];
        for z in &mm_plan.zones {
            let (zlo, zhi) = z.stage1.plan.bed_bounds_mm;
            lo[0] = lo[0].min(zlo[0]);
            lo[1] = lo[1].min(zlo[1]);
            hi[0] = hi[0].max(zhi[0]);
            hi[1] = hi[1].max(zhi[1]);
            let mat = &z.slot_profile.material;
            let hi_n = mat
                .nozzle_temp_c
                .max(mat.effective_initial_layer_nozzle_temp_c());
            self.max_nozzle_temp_c = self
                .max_nozzle_temp_c
                .max((hi_n + 30.0).clamp(260.0, 350.0));
            let hi_b = mat.bed_temp_c.max(mat.effective_initial_layer_bed_temp_c());
            self.max_bed_temp_c = self.max_bed_temp_c.max((hi_b + 20.0).clamp(80.0, 120.0));
            if include_chamber && mat.chamber_temp_c.is_some_and(|c| c > 0.0) {
                self.max_chamber_temp_c = self.max_chamber_temp_c.max(70.0);
            }
        }
        self.part_xy_bounds = Some((lo, hi));
    }
}

/// Structured report produced by [`verify_bambu_3mf_bytes`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bambu3mfVerification {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    pub zip_entry_count: usize,
    pub md5_matches: bool,
    pub gcode_md5: String,
    pub total_gcode_lines: usize,
    pub print_body_layers: usize,
    pub print_body_moves: usize,
    pub max_nozzle_temp_c: f64,
    pub max_bed_temp_c: f64,
    pub max_chamber_temp_c: f64,
    pub max_observed_flow_mm3_s: f64,
    pub flow_violations: usize,
    pub bed_bounds_ok: bool,
    pub monotonic_z_ok: bool,
    pub unexpanded_placeholders: usize,
    /// Scarf ramps (`; SCARF_UP` .. `; SCARF_BODY`) parsed in the print body.
    #[serde(default)]
    pub scarf_ramps: usize,
    /// Depositing 3D moves of the conformal skin pass (`; NONPLANAR_SKIN`).
    #[serde(default)]
    pub nonplanar_skin_moves: usize,
    /// Whether the print body's motion is exactly the verified core G-code's
    /// ([`verify_bambu_3mf_against_core`]); `None` when not compared.
    #[serde(default)]
    pub body_matches_verified_core: Option<bool>,
    /// Travel Z-hops in the print body and the highest lift (mm).
    #[serde(default)]
    pub z_hop_moves: usize,
    #[serde(default)]
    pub max_z_hop_mm: f64,
    /// Lifts above the declared `z_hop`, moves below the layer, extrusions while lifted.
    #[serde(default)]
    pub z_hop_violations: usize,
    /// `; WIPE_RETRACT` blocks cut off before their `; WIPE_RETRACT_END`, and planar wipe
    /// moves that leave their layer.
    #[serde(default)]
    pub wipe_violations: usize,
}

/// Independent verification report for a multi-material / multi-nozzle Bambu `.gcode.3mf`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BambuMultiMaterial3mfVerification {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    pub base: Bambu3mfVerification,
    pub expected_filament_slots: usize,
    pub slice_info_filament_count: usize,
    pub project_settings_filament_count: usize,
    pub plate_json_filament_count: usize,
    /// Deposits on a separate nozzle with no known per-heater target.
    /// Counted for offline geometry studies. Never proof of a safe cycle.
    #[serde(default)]
    pub unknown_heater_moves: usize,
    pub observed_toolchanges: usize,
    pub prime_tower_enabled_in_config: bool,
    pub per_slot_max_flow_mm3_s: BTreeMap<usize, f64>,
    pub per_slot_flow_violations: usize,
}

/// [`verify_bambu_3mf_bytes`], plus a check that every `G` command of the packaged print body
/// is, in order and verbatim, the `G` commands of `verified_core_gcode` (its layers up to the
/// end sequence): the package then moves the nozzle exactly as the SDF, toolhead-clearance and
/// non-planar verifiers saw, and adds only fan, progress and object-label `M` codes.
pub fn verify_bambu_3mf_against_core(
    bytes: &[u8],
    machine: &MachineSpec,
    material: &MaterialSpec,
    expected_layers: usize,
    verified_core_gcode: &str,
) -> Result<Bambu3mfVerification> {
    verify_against_core_with(
        bytes,
        machine,
        material,
        expected_layers,
        verified_core_gcode,
        crate::program::reader::parse_program(verified_core_gcode).rejection(),
        &Bambu3mfExpectations::x2d(),
    )
}

/// Independently verify a serialized `.gcode.3mf` package for any official Bambu Lab profile
/// bundle, including exact line-for-line `G`-command equivalence against `verified_core_gcode`.
pub fn verify_bambu_3mf_for_bundle(
    bytes: &[u8],
    bundle: &ResolvedOrcaBundle,
    machine: &MachineSpec,
    material: &MaterialSpec,
    expected_layers: usize,
    verified_core_gcode: &str,
) -> Result<Bambu3mfVerification> {
    let exp = Bambu3mfExpectations::from_bundle(bundle, material);
    verify_against_core_with(
        bytes,
        machine,
        material,
        expected_layers,
        verified_core_gcode,
        crate::program::reader::parse_program(verified_core_gcode).rejection(),
        &exp,
    )
}

/// Independently verify a serialized `.gcode.3mf` package for any official Bambu Lab profile
/// bundle (without comparing against an external core G-code string).
pub fn verify_bambu_3mf_bytes_for_bundle(
    bytes: &[u8],
    bundle: &ResolvedOrcaBundle,
    machine: &MachineSpec,
    material: &MaterialSpec,
    expected_layers: usize,
) -> Result<Bambu3mfVerification> {
    let exp = Bambu3mfExpectations::from_bundle(bundle, material);
    gcode_scan::verify_entries(
        &read_ink_3mf(bytes)?,
        machine,
        material,
        expected_layers,
        &exp,
    )
}

/// Independently verify a serialized `.gcode.3mf` package for safe Bambu Lab X2D execution.
pub fn verify_bambu_3mf_bytes(
    bytes: &[u8],
    machine: &MachineSpec,
    material: &MaterialSpec,
    expected_layers: usize,
) -> Result<Bambu3mfVerification> {
    gcode_scan::verify_entries(
        &read_ink_3mf(bytes)?,
        machine,
        material,
        expected_layers,
        &Bambu3mfExpectations::x2d(),
    )
}

/// Independently verify a multi-material Bambu Lab X2D `.gcode.3mf` (built-in X2D packager).
pub fn verify_multimaterial_bambu_3mf_bytes(
    bytes: &[u8],
    mm_plan: &MmPlan,
) -> Result<BambuMultiMaterial3mfVerification> {
    super::thermal::require_cycle(mm_plan, None)?;
    require_known_targets(offline_bytes(bytes, mm_plan)?)
}

/// Bind every archived motion to the verified dual-nozzle program after
/// expanding only the built-in X2D change macros. Keep the independent
/// temperature, reach and tool-order checks on the final archive.
pub fn verify_multimaterial_x2d_against_core(
    bytes: &[u8],
    plan: &MmPlan,
    core: &crate::multimaterial::MmGcode,
    opts: &super::Bambu3mfOptions,
) -> Result<BambuMultiMaterial3mfVerification> {
    super::thermal::require_cycle(plan, None)?;
    let base = &plan
        .zones
        .first()
        .ok_or_else(|| crate::SlicerError::InvalidGeometry("empty X2D plan".into()))?
        .stage1
        .plan;
    let meta = super::BambuProfileMeta::x2d_builtin(
        base,
        opts.plate,
        opts.nozzle_slot,
        &opts.filament_color_hex,
    )?;
    let filaments = super::build_multimaterial_filament_entries(plan, core, &meta, opts)?;
    let expanded = super::x2d_gcode::body::upgrade_bare_x2d_toolchanges(
        plan,
        &filaments,
        &core.gcode,
        &core.checkpoints,
    )?;
    let mut exp = Bambu3mfExpectations::x2d();
    exp.apply_mm_plan(plan, false);
    require_known_targets(multimaterial::verify_multimaterial_3mf_with(
        bytes,
        plan,
        &exp,
        Some(&expanded),
        None,
    )?)
}

fn require_known_targets(
    mut report: BambuMultiMaterial3mfVerification,
) -> Result<BambuMultiMaterial3mfVerification> {
    if report.unknown_heater_moves > 0 {
        report.passed = false;
        report.failure_reasons.push(format!(
            "{} depositing moves lack a confirmed heater target",
            report.unknown_heater_moves
        ));
    }
    Ok(report)
}

/// Offline research only. Does not establish printer readiness.
#[doc(hidden)]
pub fn offline_bytes(bytes: &[u8], mm_plan: &MmPlan) -> Result<BambuMultiMaterial3mfVerification> {
    let mut exp = Bambu3mfExpectations::x2d();
    exp.apply_mm_plan(mm_plan, false);
    multimaterial::verify_multimaterial_3mf_with(bytes, mm_plan, &exp, None, None)
}

/// Independently verify a multi-material Bambu Lab `.gcode.3mf` packaged for any official Bambu
/// profile bundle (`X2D`, `H3C`, `H2D`, `H2C`, `X1C`, `A1`, ...).
pub fn verify_multimaterial_bambu_3mf_for_bundle(
    bytes: &[u8],
    bundle: &ResolvedOrcaBundle,
    mm_plan: &MmPlan,
) -> Result<BambuMultiMaterial3mfVerification> {
    super::thermal::require_cycle(mm_plan, Some(bundle))?;
    require_known_targets(offline_bundle(bytes, bundle, mm_plan)?)
}

/// Offline research only. Does not establish printer readiness.
#[doc(hidden)]
pub fn offline_bundle(
    bytes: &[u8],
    bundle: &ResolvedOrcaBundle,
    mm_plan: &MmPlan,
) -> Result<BambuMultiMaterial3mfVerification> {
    let base_mat = &mm_plan.zones[0].slot_profile.material;
    let mut exp = Bambu3mfExpectations::from_bundle(bundle, base_mat);
    exp.apply_mm_plan(mm_plan, true);
    multimaterial::verify_multimaterial_3mf_with(bytes, mm_plan, &exp, None, None)
}

/// Verify the archived motion and tool schedule against a verified multi-material core.
pub fn verify_multimaterial_bambu_3mf_against_core(
    bytes: &[u8],
    bundle: &ResolvedOrcaBundle,
    mm_plan: &MmPlan,
    verified_core: &crate::multimaterial::MmGcode,
) -> Result<BambuMultiMaterial3mfVerification> {
    super::thermal::require_cycle(mm_plan, Some(bundle))?;
    require_known_targets(offline_core(bytes, bundle, mm_plan, verified_core)?)
}

/// Offline research only. Does not establish printer readiness.
#[doc(hidden)]
pub fn offline_core(
    bytes: &[u8],
    bundle: &ResolvedOrcaBundle,
    mm_plan: &MmPlan,
    verified_core: &crate::multimaterial::MmGcode,
) -> Result<BambuMultiMaterial3mfVerification> {
    let mut exp =
        Bambu3mfExpectations::from_bundle(bundle, &mm_plan.zones[0].slot_profile.material);
    exp.apply_mm_plan(mm_plan, true);
    multimaterial::verify_multimaterial_3mf_with(
        bytes,
        mm_plan,
        &exp,
        Some(&verified_core.gcode),
        None,
    )
}

pub(super) struct Scheduled<'a> {
    pub source: &'a str,
    pub schedule: &'a super::thermal::schedule::Schedule,
}

pub(super) fn scheduled_core(
    bytes: &[u8],
    bundle: &ResolvedOrcaBundle,
    plan: &MmPlan,
    core: &crate::multimaterial::MmGcode,
    schedule: Scheduled<'_>,
) -> Result<BambuMultiMaterial3mfVerification> {
    let mut exp = Bambu3mfExpectations::from_bundle(bundle, &plan.zones[0].slot_profile.material);
    exp.apply_mm_plan(plan, true);
    require_known_targets(multimaterial::verify_multimaterial_3mf_with(
        bytes,
        plan,
        &exp,
        Some(&core.gcode),
        Some(schedule),
    )?)
}

pub(super) fn verify_compiled(
    bytes: &[u8],
    plan: &crate::PrintPlan,
    core: &crate::program::CompiledCore<'_>,
    bundle: Option<&ResolvedOrcaBundle>,
) -> Result<Bambu3mfVerification> {
    let exp = bundle.map_or_else(Bambu3mfExpectations::x2d, |b| {
        Bambu3mfExpectations::from_bundle(b, &plan.material)
    });
    verify_against_core_with(
        bytes,
        &plan.machine,
        &plan.material,
        plan.depositing_layer_count(),
        core.text(),
        core.accounting().rejection.clone(),
        &exp,
    )
}

fn verify_against_core_with(
    bytes: &[u8],
    machine: &MachineSpec,
    material: &MaterialSpec,
    expected_layers: usize,
    verified_core_gcode: &str,
    rejection: Option<String>,
    exp: &Bambu3mfExpectations,
) -> Result<Bambu3mfVerification> {
    let entries = read_ink_3mf(bytes)?;
    let mut v = gcode_scan::verify_entries(&entries, machine, material, expected_layers, exp)?;
    // In-memory rendering also serves diagnostics on corrupt inputs. A verified
    // write must reject an unreadable core even if the archive copied it exactly.
    if let Some(reason) = rejection {
        v.failure_reasons.push(reason);
        v.passed = false;
    }
    let plate = entries
        .get("Metadata/plate_1.gcode")
        .and_then(|b| std::str::from_utf8(b).ok())
        .unwrap_or("");
    compare_core(&mut v, plate, verified_core_gcode);
    Ok(v)
}

fn compare_core(v: &mut Bambu3mfVerification, plate: &str, verified_core_gcode: &str) {
    let body = plate
        .lines()
        .skip_while(|l| l.trim() != PRINT_BODY_START)
        .skip(1)
        .take_while(|l| l.trim() != PRINT_BODY_END);
    let core = verified_core_gcode
        .lines()
        .skip_while(|l| !l.trim().starts_with("; LAYER:"))
        .take_while(|l| l.trim() != "; END GCODE");
    let matches = g_commands(body).eq(g_commands(core));
    if !matches {
        v.failure_reasons
            .push("packaged print body motion differs from the verified core G-code".into());
        v.passed = false;
    }
    v.body_matches_verified_core = Some(matches);
}

fn g_commands<'a>(lines: impl Iterator<Item = &'a str>) -> impl Iterator<Item = &'a str> {
    lines.map(str::trim).filter(|c| {
        c.starts_with('G')
            || c.starts_with("M400")
            || c.starts_with("; PARK ")
            || c.starts_with("; CONFIRM_INSERTION ")
            || c.starts_with("; RESUME ")
            || c.starts_with("; BEGIN_")
            || c.starts_with("; END_")
            || c.starts_with("; NONPLANAR_SKIN")
    })
}

use crate::program::reader::MotionModal;
fn find_param(args: &[&str], prefix: char) -> Option<f64> {
    args.iter()
        .find_map(|tok| tok.strip_prefix(prefix).and_then(|v| v.parse::<f64>().ok()))
}

#[inline]
fn in_bed(p: [f64; 3], bed_origin: [f64; 2], bed: [f64; 3]) -> bool {
    const EPS: f64 = 1e-3;
    p[0] >= bed_origin[0] - EPS
        && p[0] <= bed_origin[0] + bed[0] + EPS
        && p[1] >= bed_origin[1] - EPS
        && p[1] <= bed_origin[1] + bed[1] + EPS
        && p[2] >= -EPS
        && p[2] <= bed[2] + EPS
}
