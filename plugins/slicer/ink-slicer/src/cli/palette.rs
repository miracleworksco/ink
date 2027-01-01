//! Offline identity plate or measured color recipes. Accept a snapshot from the read-only printer adapter.
use super::args::Options;
use crate::bambu_3mf::{
    Bambu3mfOptions, build_multimaterial_bambu_gcode_3mf,
    h3c::{self, COLORS},
    offline, verify_multimaterial_bambu_3mf_against_core,
};
use crate::multimaterial::{
    MultiMaterialPart, compile_multimaterial_gcode_with_bundle, plan_multimaterial,
    verify_multimaterial_gcode,
};
use crate::{Result, SlicerError};
use serde_json::{Value, json};
use std::path::Path;

const IDENTITY: &[usize] = &[0, 1, 2, 3, 4];

pub(super) fn run(opts: &Options, status_path: &Path) -> Result<bool> {
    let bundle = opts.profile.as_ref().unwrap();
    let path = opts.gcode_3mf_out.as_ref().unwrap();
    let bytes = std::fs::read(status_path).map_err(|e| SlicerError::Io(e.to_string()))?;
    let status: Value = serde_json::from_slice(&bytes)
        .map_err(|e| SlicerError::InvalidConfig(format!("invalid H3C status: {e}")))?;
    let mut stacks = std::collections::BTreeMap::new();
    let (part, trays, recipes) = if let Some(path) = &opts.spectrum {
        let palette = if opts.explicit_mixes {
            crate::spectrum::Palette::explicit_mixes(
                &std::fs::read(path).map_err(|e| SlicerError::Io(e.to_string()))?,
            )?
        } else {
            crate::spectrum::Palette::load(path)?
        };
        let mut matched = match &opts.photo {
            Some(options) => palette.photo_file(&opts.input_path, options)?,
            None => palette.quantize_file(&opts.input_path, opts.target.as_deref(), 8)?,
        };
        stacks = matched.optical_stacks;
        let trays = crate::bambu_3mf::assign_palette_tools(&mut matched.recipes)?;
        (matched.part, trays, Some(matched.recipes))
    } else {
        let part = MultiMaterialPart::from_ink_file(&opts.input_path, opts.target.as_deref())?;
        (part, IDENTITY.to_vec(), None)
    };
    let mut mapping = h3c::palette_mapping(&status, &trays)?;
    let mut warnings = Vec::<String>::new();
    if opts.explicit_mixes {
        warnings.push("Experimental CMYKW assignments. Paint identifies the intended target, not a measured result.".into());
    }
    if mapping.iter().any(|m| m["physical_hotend"].is_null()) {
        warnings.push("Status lacks rack data. Physical hotends are unconfirmed.".into());
    } else if mapping
        .iter()
        .any(|m| m["physical_hotend"]["info_reliable"] != true)
    {
        warnings.push("The printer flags hotend identification as unreliable. Confirm installed hotends before any trial.".into());
    }
    let mut config = if recipes.is_some() {
        h3c::spectrum_config(bundle, &trays)?
    } else {
        h3c::palette_config(bundle, &trays)?
    };
    let mut programs = std::collections::BTreeMap::new();
    if !stacks.is_empty() {
        warnings.push("Optical stacks run bottom to top. Recipe weights apply only to woven (*) passes. Solid passes override them. Final color is uncalibrated.".into());
        let mixes = recipes.as_ref().expect("stacks require recipes");
        for (&region, passes) in &stacks {
            let program: String = passes
                .iter()
                .map(|pass| match pass {
                    None => '*',
                    Some(i) => b"CMYKW"[trays[mixes[region][*i].0]] as char,
                })
                .collect();
            programs.insert(region, program);
        }
    }
    config.optical_stacks = stacks;
    config.optical_pass_mm = opts.optical_pass_mm;
    config.optical_raster_y = opts.optical_raster_y;
    config.spectrum_weave = opts.spectrum_weave;
    config.weave_isolated = opts.explicit_mixes && opts.spectrum_weave;
    config.scarf = opts.scarf.clone();
    let mut plan = if let Some(mixes) = &recipes {
        crate::multimaterial::plan_color_sublayers(&part, &config, mixes)?
    } else {
        for zone in &part.zones {
            let rgb = zone.color_rgb.map(|c| c.map(|v| (v * 255.).round() as u8));
            if !COLORS.get(zone.slot).is_some_and(|color| {
                rgb.is_some_and(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}") == *color)
            }) || zone
                .material
                .as_ref()
                .is_some_and(|m| !m.eq_ignore_ascii_case("PLA"))
            {
                return Err(SlicerError::InvalidConfig(format!(
                    "zone {} does not match Palette T{}",
                    zone.name, zone.slot
                )));
            }
        }
        plan_multimaterial(&part, &config)?
    };
    for (slot, entry) in mapping.iter_mut().enumerate() {
        entry["nozzle_group"] = json!(plan.nozzle_id_for_slot(slot));
    }
    let mut retry = false;
    let (core, verification) = loop {
        for slot in 0..trays.len() {
            if !plan.layers.iter().any(|l| l.order.contains(&slot)) {
                return Err(SlicerError::InvalidGeometry(format!(
                    "missing Palette deposition for T{slot}"
                )));
            }
        }
        let core = compile_multimaterial_gcode_with_bundle(&plan, bundle)?;
        let verification = verify_multimaterial_gcode(&core.gcode, &plan, &part)?;
        if !retry
            && !opts.spectrum_weave
            && verification.color_backing_violations > 0
            && verification.failure_reasons.len() == 1
            && let Some(mixes) = &recipes
            && mixes.iter().any(|mix| mix.len() == 1)
            && mixes.iter().any(|mix| mix.len() > 1)
        {
            retry = true;
            plan = crate::multimaterial::plan_uniform_color_sublayers(&part, &config, mixes)?;
            warnings.push("Replanned with solid infill and shared layer heights after Palette verification failed.".into());
            continue;
        }
        break (core, verification);
    };
    if !verification.passed {
        return Err(SlicerError::VerificationFailed(
            verification.failure_reasons.join("; "),
        ));
    }
    if verification.undecided_source_boxes > 0 {
        warnings.push(format!(
            "Source coverage inconclusive in {} material regions.",
            verification.undecided_source_boxes
        ));
    }
    if recipes.is_some()
        && let (Some(stop), Some(last)) =
            (plan.zones[0].stage1.plan.layers.last(), plan.layers.last())
        && stop.index > last.index
    {
        warnings.push(format!(
            "Final {} scheduled layer(s) had no printable paths. Last deposition at Z {:.4} mm, scheduled top {:.4} mm.",
            stop.index - last.index,
            last.z_gcode_mm,
            stop.z_gcode_mm
        ));
    }
    let diagnostic = path.to_string_lossy().ends_with(".offline.zip");
    let options = Bambu3mfOptions::default();
    let package = if diagnostic {
        offline::build_multimaterial_bambu_gcode_3mf(&plan, &core, bundle, &options)?
    } else {
        build_multimaterial_bambu_gcode_3mf(&plan, &core, bundle, &options)?
    };
    let mut check = if diagnostic {
        offline::verify_multimaterial_bambu_3mf_against_core(
            &package.archive_bytes,
            bundle,
            &plan,
            &core,
        )?
    } else {
        verify_multimaterial_bambu_3mf_against_core(&package.archive_bytes, bundle, &plan, &core)?
    };
    if !check.passed {
        return Err(SlicerError::VerificationFailed(
            check.failure_reasons.join("; "),
        ));
    }
    let (bytes, md5, heater_schedule) = if diagnostic {
        let study = offline::checked_palette_diagnostic(&package, &plan, bundle, &core)?;
        if let Some(verified) = study.scheduled_verification {
            check = verified;
        }
        warnings.push(match study.heater_schedule["status"].as_str() {
            Some("native_offline") => "Ink scheduled and verified the final archive. This diagnostic is for offline review only. Do not print.".into(),
            Some("single_tool") => "Single-tool diagnostic only. Do not print.".into(),
            _ => format!("Unscheduled diagnostic. Do not print. {}", study.heater_schedule["reason"]),
        });
        (study.bytes, study.md5, study.heater_schedule)
    } else {
        (package.archive_bytes, package.gcode_md5, Value::Null)
    };
    std::fs::write(path, &bytes).map_err(|e| SlicerError::Io(e.to_string()))?;
    if opts.json_stdout {
        warnings.extend_from_slice(&bundle.warnings);
        println!(
            "{}",
            json!({
                "slicer": "ink-slicer", "offline_diagnostic": diagnostic, "passed": true, "mode": if recipes.is_some() { "h3c-spectrum" } else { "h3c-palette" },
                "machine": bundle.machine_profile, "filament": bundle.filament_profile,
                "plate": bundle.bed_type, "files": {"gcode_3mf": path}, "gcode_md5": md5, "heater_schedule": heater_schedule,
                "optical_stacks": programs, "optical_pass_mm": opts.optical_pass_mm,
                "optical_axis": if opts.optical_raster_y { "Y" } else { "X" }, "spectrum_weave": opts.spectrum_weave, "explicit_mixes": opts.explicit_mixes,
                "photo": opts.photo.as_ref().map(|p| json!({"widthMm":p.width_mm, "cellMm":p.cell_mm, "maxColors":p.max_colors, "dither":p.dither})),
                "summary": {
                    "layer_count": plan.layers.len(), "tool_changes": plan.tool_changes,
                    "deposition": core.report,
                },
                "verification": {
                    "passed": verification.passed, "checked_points": verification.checked_points,
                    "scope": "core_before_machine_cycle",
                    "undecided_source_boxes": verification.undecided_source_boxes,
                    "unknown_heater_moves": verification.unknown_heater_moves,
                    "wrong_zone_points": verification.wrong_zone_points, "leak_points": verification.leak_points,
                    "purges": verification.purges, "max_purge_rel_error": verification.max_purge_rel_error,
                },
                "bambu_3mf_verification": check, "mapping": mapping, "recipes": recipes, "warnings": warnings,
                "submission": {
                    "allowed": false,
                    "reason": if diagnostic { "Do not print. The machine cycle is unverified." } else { "Offline only. Physical printer checks required." }
                }
            })
        );
    } else {
        for warning in &warnings {
            eprintln!("warning: {warning}");
        }
        println!(
            "Verified offline H3C Palette plate with {} layers and {} changes. Submission disabled.",
            plan.layers.len(),
            plan.tool_changes
        );
    }
    Ok(true)
}
