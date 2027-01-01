//! Bambu Lab `.gcode.3mf` packager and hardware-safety verifier.
//!
//! Packages `ink-slicer`'s independently verified toolpaths into a standards-compliant
//! `.gcode.3mf` archive compatible with Bambu Studio, OrcaSlicer, PancakeSlicer, and
//! Bambu Lab X2D LAN printing (`Metadata/plate_1.gcode`, `Metadata/plate_1.gcode.md5`,
//! `Metadata/slice_info.config`, `Metadata/model_settings.config`, `Metadata/plate_1.png`,
//! and minimal 3MF XML).

pub mod h3c;
pub(crate) mod md5;
mod metadata;
mod palette_tools;
mod png_thumb;
pub(crate) mod thermal;
mod verify_pkg;
mod x2d_gcode;
mod zip_reader;
pub(crate) use x2d_gcode::raw_first_f64;
pub use zip_reader::read_ink_3mf;

pub use palette_tools::assign_palette_tools;

/// Benchmarks only. These routines check geometry and packaging without
/// certifying the machine cycle. Never submit their output to a printer.
pub mod offline;

use crate::error::{Result, SlicerError};
use crate::multimaterial::{MmGcode, MmPlan};
use crate::orca_profile::ResolvedOrcaBundle;
use crate::plan::PrintPlan;
use crate::program::CompiledCore;
use crate::risk::PrintSummary;
use std::collections::BTreeSet;
use std::path::Path;

pub use verify_pkg::{
    Bambu3mfVerification, BambuMultiMaterial3mfVerification, verify_bambu_3mf_against_core,
    verify_bambu_3mf_bytes, verify_bambu_3mf_bytes_for_bundle, verify_bambu_3mf_for_bundle,
    verify_multimaterial_bambu_3mf_against_core, verify_multimaterial_bambu_3mf_bytes,
    verify_multimaterial_bambu_3mf_for_bundle,verify_multimaterial_x2d_against_core,
};
use x2d_gcode::{BambuFilamentEntry, BambuProfileMeta};
pub use x2d_gcode::{BuildPlateType, PRINT_BODY_END, PRINT_BODY_START, X2dNozzleSlot};

pub(crate) fn bambu_tray_info_idx_for(material_name: &str) -> Result<&'static str> {
    Ok(x2d_gcode::bambu_filament(material_name)?.tray_info_idx)
}

pub(crate) fn bambu_filament_type_for(material_name: &str) -> Result<&'static str> {
    Ok(x2d_gcode::bambu_filament(material_name)?.fil_type)
}

/// Packaging options for Bambu Lab `.gcode.3mf` export.
#[derive(Clone, Debug)]
pub struct Bambu3mfOptions {
    pub plate: BuildPlateType,
    pub nozzle_slot: X2dNozzleSlot,
    pub filament_color_hex: String,
}

impl Default for Bambu3mfOptions {
    fn default() -> Self {
        Self {
            plate: BuildPlateType::TexturedPei,
            nozzle_slot: X2dNozzleSlot::Left,
            filament_color_hex: "#E8590C".into(),
        }
    }
}

/// Packaged `.gcode.3mf` bytes plus the rendered `Metadata/plate_1.gcode` and its MD5.
#[derive(Clone, Debug)]
pub struct Bambu3mfPackage {
    pub archive_bytes: Vec<u8>,
    pub plate_gcode: String,
    pub gcode_md5: String,
    pub thumbnail_png: Vec<u8>,
}

/// Build a complete Bambu Lab X2D `.gcode.3mf` archive in memory from a `PrintPlan`,
/// `PrintSummary`, and verified single-material core G-code.
pub fn build_x2d_gcode_3mf(
    plan: &PrintPlan,
    summary: &PrintSummary,
    verified_core_gcode: &str,
    opts: &Bambu3mfOptions,
) -> Result<Bambu3mfPackage> {
    build_package(
        plan,
        &CompiledCore::read(plan, summary, verified_core_gcode),
        None,
        opts,
    )
}

/// Build a complete Bambu Lab `.gcode.3mf` archive in memory for ANY official Bambu Lab profile
/// (`A1 mini`, `A1`, `P1P`, `P1S`, `P2S`, `P3C`, `X1`, `X1C`, `X1E`, `X2D`, `H2S`, `H2D`, `H2C`,
/// `H3C`, ...) and ANY nozzle diameter (`0.2` / `0.4` / `0.6` / `0.8` mm) using the profile's own
/// official start, filament, layer-change, and end G-code templates.
pub fn build_bambu_gcode_3mf(
    plan: &PrintPlan,
    summary: &PrintSummary,
    verified_core_gcode: &str,
    bundle: &ResolvedOrcaBundle,
    opts: &Bambu3mfOptions,
) -> Result<Bambu3mfPackage> {
    build_package(
        plan,
        &CompiledCore::read(plan, summary, verified_core_gcode),
        Some(bundle),
        opts,
    )
}

fn build_package(
    plan: &PrintPlan,
    core: &CompiledCore<'_>,
    bundle: Option<&ResolvedOrcaBundle>,
    opts: &Bambu3mfOptions,
) -> Result<Bambu3mfPackage> {
    crate::supports::check_interface_schedule(plan.settings.requires_distinct_interface)?;
    let accounting = core.accounting();
    let (meta, plate_gcode) = if let Some(bundle) = bundle {
        let meta = BambuProfileMeta::from_bundle(bundle, plan, &opts.filament_color_hex)?;
        let plate = x2d_gcode::render_bambu_profile_plate_gcode(
            plan,
            accounting,
            core.text(),
            bundle,
            &meta,
        )?;
        (meta, plate)
    } else {
        if plan.machine.bambu_model() != Some(crate::profile::BambuModel::X2D) {
            return Err(SlicerError::InvalidConfig(format!(
                "build_x2d_gcode_3mf only packages Bambu Lab X2D plans (got machine '{}')",
                plan.machine.name
            )));
        }
        if (plan.machine.nozzle_diameter_mm - 0.40).abs() > 0.01 {
            return Err(SlicerError::InvalidConfig(format!(
                "build_x2d_gcode_3mf only supports 0.40 mm X2D nozzles (got {:.2} mm)",
                plan.machine.nozzle_diameter_mm
            )));
        }
        let meta = BambuProfileMeta::x2d_builtin(
            plan,
            opts.plate,
            opts.nozzle_slot,
            &opts.filament_color_hex,
        )?;
        let plate = x2d_gcode::render_x2d_plate_gcode(
            plan,
            accounting,
            core.text(),
            opts.plate,
            opts.nozzle_slot,
            &opts.filament_color_hex,
        )?;
        (meta, plate)
    };
    thermal::check_single_body(&plate_gcode)?;
    metadata::assemble_bambu_3mf_package(plan, accounting, plate_gcode, &meta)
}

/// Build a complete multi-material / multi-nozzle Bambu Lab `.gcode.3mf` archive in memory for
/// any official Bambu Lab profile bundle (X2D dual-nozzle, H3C multi-nozzle Vortek, H2D, H2C,
/// X1C AMS, ...), emitting truthful per-extruder metadata in `slice_info.config`,
/// `project_settings.config`, `model_settings.config`, `plate_1.json`, and `filament_sequence.json`.
pub fn build_multimaterial_bambu_gcode_3mf(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    bundle: &ResolvedOrcaBundle,
    opts: &Bambu3mfOptions,
) -> Result<Bambu3mfPackage> {
    thermal::require_cycle(mm_plan, Some(bundle))?;
    build_offline_bambu(mm_plan, mm_gcode, bundle, opts)
}

/// Offline research only. Does not establish printer readiness.
#[doc(hidden)]
pub fn build_offline_bambu(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    bundle: &ResolvedOrcaBundle,
    opts: &Bambu3mfOptions,
) -> Result<Bambu3mfPackage> {
    mm_plan.check_interface_schedule()?;
    let base = mm_plan
        .zones
        .first()
        .ok_or_else(|| SlicerError::InvalidGeometry("multi-material plan has no zones".into()))?
        .stage1
        .plan
        .clone();
    let meta = BambuProfileMeta::from_bundle(bundle, &base, &opts.filament_color_hex)?;
    let filaments = build_multimaterial_filament_entries(mm_plan, mm_gcode, &meta, opts)?;
    validate_contiguous_bambu_slots(mm_plan, &filaments)?;
    if mm_plan.tool_changes > 0 {
        if bundle
            .change_filament_gcode
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            return Err(SlicerError::InvalidConfig(format!(
                "Bambu multi-material bundle '{}' is missing change_filament_gcode for {} toolchanges",
                bundle.machine_profile, mm_plan.tool_changes
            )));
        }
        let block_count = mm_gcode
            .gcode
            .lines()
            .filter(|l| l.trim() == crate::multimaterial::TOOLCHANGE_BLOCK_START)
            .count();
        if block_count != mm_plan.tool_changes {
            return Err(SlicerError::InvalidConfig(format!(
                "multi-material Bambu bundle packaging requires G-code compiled with compile_multimaterial_gcode_with_bundle (found {block_count} TOOLCHANGE_BLOCK_START blocks, expected {})",
                mm_plan.tool_changes
            )));
        }
    }
    let est_time_s = mm_gcode.estimated_time_s;
    let plate_gcode = x2d_gcode::render_multimaterial_bambu_plate_gcode(
        mm_plan, mm_gcode, bundle, &meta, &filaments, est_time_s,
    )?;
    if mm_plan.tool_changes == 0 {
        thermal::check_single_body(&plate_gcode)?;
    }
    metadata::assemble_multimaterial_bambu_3mf_package(
        mm_plan,
        mm_gcode,
        &base,
        plate_gcode,
        &meta,
        &filaments,
        est_time_s,
    )
}

/// Build a complete multi-material Bambu Lab X2D `.gcode.3mf` archive using the built-in X2D
/// dual-nozzle start/layer/end templates (no external profile directory required).
pub fn build_multimaterial_x2d_gcode_3mf(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    opts: &Bambu3mfOptions,
) -> Result<Bambu3mfPackage> {
    thermal::require_cycle(mm_plan, None)?;
    build_offline_x2d(mm_plan, mm_gcode, opts)
}

/// Offline research only. Does not establish printer readiness.
#[doc(hidden)]
pub fn build_offline_x2d(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    opts: &Bambu3mfOptions,
) -> Result<Bambu3mfPackage> {
    mm_plan.check_interface_schedule()?;
    let base = &mm_plan
        .zones
        .first()
        .ok_or_else(|| SlicerError::InvalidGeometry("multi-material plan has no zones".into()))?
        .stage1
        .plan;
    if base.machine.bambu_model() != Some(crate::profile::BambuModel::X2D) {
        return Err(SlicerError::InvalidConfig(format!(
            "build_multimaterial_x2d_gcode_3mf only packages Bambu Lab X2D plans (got machine '{}')",
            base.machine.name
        )));
    }
    let meta =
        BambuProfileMeta::x2d_builtin(base, opts.plate, opts.nozzle_slot, &opts.filament_color_hex)?;
    let filaments = build_multimaterial_filament_entries(mm_plan, mm_gcode, &meta, opts)?;
    validate_contiguous_bambu_slots(mm_plan, &filaments)?;
    for f in &filaments {
        if f.nozzle_id >= 2 {
            return Err(SlicerError::InvalidConfig(format!(
                "slot {} maps to nozzle_id {}, but Bambu Lab X2D only has 2 nozzles (0=left, 1=right)",
                f.slot, f.nozzle_id
            )));
        }
    }
    let est_time_s = mm_gcode.estimated_time_s;
    let plate_gcode = x2d_gcode::render_multimaterial_x2d_plate_gcode(
        mm_plan, mm_gcode, opts.plate, &meta, &filaments, est_time_s,
    )?;
    if mm_plan.tool_changes == 0 {
        thermal::check_single_body(&plate_gcode)?;
    }
    metadata::assemble_multimaterial_bambu_3mf_package(
        mm_plan,
        mm_gcode,
        base,
        plate_gcode,
        &meta,
        &filaments,
        est_time_s,
    )
}

/// Build, independently verify, and write a Bambu Lab X2D `.gcode.3mf` file to disk.
pub fn write_verified_x2d_gcode_3mf(
    path: &Path,
    plan: &PrintPlan,
    summary: &PrintSummary,
    verified_core_gcode: &str,
    opts: &Bambu3mfOptions,
) -> Result<(Bambu3mfPackage, Bambu3mfVerification)> {
    write_verified_program(
        path,
        plan,
        &CompiledCore::read(plan, summary, verified_core_gcode),
        None,
        opts,
    )
}

/// Build, independently verify, and write a Bambu Lab `.gcode.3mf` file to disk for any official
/// Bambu Lab profile bundle.
pub fn write_verified_bambu_gcode_3mf(
    path: &Path,
    plan: &PrintPlan,
    summary: &PrintSummary,
    verified_core_gcode: &str,
    bundle: &ResolvedOrcaBundle,
    opts: &Bambu3mfOptions,
) -> Result<(Bambu3mfPackage, Bambu3mfVerification)> {
    write_verified_program(
        path,
        plan,
        &CompiledCore::read(plan, summary, verified_core_gcode),
        Some(bundle),
        opts,
    )
}

/// Package the executable stream, then independently verify the archived print body.
pub fn write_verified_program(
    path: &Path,
    plan: &PrintPlan,
    core: &CompiledCore<'_>,
    bundle: Option<&ResolvedOrcaBundle>,
    opts: &Bambu3mfOptions,
) -> Result<(Bambu3mfPackage, Bambu3mfVerification)> {
    let pkg = build_package(plan, core, bundle, opts)?;
    let check = verify_pkg::verify_compiled(&pkg.archive_bytes, plan, core, bundle)?;
    let label = bundle.map_or("Bambu X2D", |b| b.machine_profile.as_str());
    if !check.passed {
        return Err(SlicerError::VerificationFailed(format!(
            "{label} .gcode.3mf hardware safety check failed: {}",
            check.failure_reasons.join("; ")
        )));
    }
    std::fs::write(path, &pkg.archive_bytes).map_err(|e| SlicerError::Io(e.to_string()))?;
    Ok((pkg, check))
}

/// Whether `plan` contains any support or support-interface toolpaths.
pub(crate) fn plan_uses_support(plan: &PrintPlan) -> bool {
    plan.layers.iter().any(|l| {
        l.paths.iter().any(|p| {
            matches!(
                p.role,
                crate::plan::PathRole::Support | crate::plan::PathRole::SupportInterface
            ) && !p.segments.is_empty()
        })
    })
}

fn validate_contiguous_bambu_slots(
    mm_plan: &MmPlan,
    filaments: &[BambuFilamentEntry],
) -> Result<()> {
    if filaments.is_empty() {
        return Err(SlicerError::InvalidGeometry(
            "multi-material plan has no filament slots".into(),
        ));
    }
    for (idx, f) in filaments.iter().enumerate() {
        if f.slot != idx {
            let slots: Vec<usize> = filaments.iter().map(|e| e.slot).collect();
            return Err(SlicerError::InvalidConfig(format!(
                "Bambu .gcode.3mf requires contiguous filament slots 0..{} so T{{n}}, filament_map, slice_info, and plate_1.json stay aligned (got {:?})",
                filaments.len(),
                slots
            )));
        }
    }
    for zone in &mm_plan.zones {
        if &zone.slot_profile != mm_plan.slot_profile(zone.slot) {
            return Err(SlicerError::InvalidConfig(format!(
                "conflicting profiles for T{}",
                zone.slot
            )));
        }
    }
    if mm_plan.initial_slot >= filaments.len() {
        return Err(SlicerError::InvalidConfig(format!(
            "initial_slot {} out of range for {} contiguous filaments",
            mm_plan.initial_slot,
            filaments.len()
        )));
    }
    for l in &mm_plan.layers {
        for &slot in &l.order {
            if slot >= filaments.len() {
                return Err(SlicerError::InvalidConfig(format!(
                    "layer {} references slot {} outside contiguous filaments 0..{}",
                    l.index,
                    slot,
                    filaments.len()
                )));
            }
        }
    }
    Ok(())
}

fn default_slot_palette(slot: usize, fallback: &str) -> String {
    const PALETTE: [&str; 8] = [
        "#E8590C", "#1A1A1A", "#2F9E44", "#1971C2", "#F08C00", "#7048E8", "#E03131", "#868E96",
    ];
    if slot == 0 && !fallback.is_empty() {
        fallback.to_string()
    } else {
        PALETTE[slot % PALETTE.len()].to_string()
    }
}

fn build_multimaterial_filament_entries(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    meta: &BambuProfileMeta,
    opts: &Bambu3mfOptions,
) -> Result<Vec<BambuFilamentEntry>> {
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for zp in &mm_plan.zones {
        if !seen.insert(zp.slot) {
            continue;
        }
        let sp = &zp.slot_profile;
        let mat = &sp.material;
        let fil = x2d_gcode::bambu_filament(&mat.name)?;
        let fil_type = fil.fil_type.to_string();
        let tray_info_idx = sp
            .tray_info_idx
            .clone()
            .unwrap_or_else(|| fil.tray_info_idx.to_string());
        let filament_settings_id = sp.filament_settings_id.clone().unwrap_or_else(|| {
            if zp.slot == 0 && !meta.filament_settings_id.is_empty() {
                meta.filament_settings_id.clone()
            } else {
                fil.x2d_preset.to_string()
            }
        });
        let color_hex = sp
            .color_hex
            .clone()
            .or_else(|| {
                zp.color_rgb.map(|c| {
                    let b = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                    format!("#{:02X}{:02X}{:02X}", b(c[0]), b(c[1]), b(c[2]))
                })
            })
            .unwrap_or_else(|| default_slot_palette(zp.slot, &opts.filament_color_hex));
        let nozzle_id = mm_plan.nozzle_id_for_slot(zp.slot);
        let used_mm = mm_gcode
            .report
            .per_slot_e_mm
            .get(zp.slot)
            .copied()
            .unwrap_or(0.0);
        let used_vol = mm_gcode
            .report
            .per_slot_volume_mm3
            .get(zp.slot)
            .copied()
            .unwrap_or_else(|| used_mm * mat.filament_area_mm2());
        let used_g = mm_gcode
            .report
            .per_slot_mass_g
            .get(zp.slot)
            .copied()
            .unwrap_or_else(|| (used_vol / 1000.0) * mat.density_g_cm3);
        entries.push(BambuFilamentEntry {
            slot: zp.slot,
            nozzle_id,
            filament_map_id: mm_plan.filament_map_id(zp.slot),
            filament_type: fil_type,
            tray_info_idx,
            filament_settings_id,
            color_hex,
            nozzle_temp_c: mat.nozzle_temp_c.round() as i32,
            init_nozzle_temp_c: mat.effective_initial_layer_nozzle_temp_c().round() as i32,
            bed_temp_c: mat.bed_temp_c.round() as i32,
            init_bed_temp_c: mat.effective_initial_layer_bed_temp_c().round() as i32,
            density_g_cm3: mat.density_g_cm3,
            filament_diameter_mm: mat.filament_diameter_mm,
            max_volumetric_flow_mm3_s: mm_plan.max_flow_for_slot(zp.slot),
            flow_ratio: mm_plan.flow_ratio_for_slot(zp.slot),
            chamber_temp_c: mat.chamber_temp_c.unwrap_or(0.0).round() as i32,
            used_mm,
            used_volume_mm3: used_vol,
            used_g,
        });
    }
    entries.sort_by_key(|e| e.slot);
    Ok(entries)
}
