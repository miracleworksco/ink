/// Serialize a study without an executable plate or 3MF relationships.
pub fn trace_zip(package: &super::Bambu3mfPackage) -> crate::Result<Vec<u8>> {
    trace(package, None, None)
}

pub struct Diagnostic {
    pub bytes: Vec<u8>,
    pub md5: String,
    pub heater_schedule: serde_json::Value,
    /// Final readback, distinct from the geometry-only source. The diagnostic
    /// retains no executable member even when the readback succeeded.
    pub scheduled_verification: Option<super::BambuMultiMaterial3mfVerification>,
}

/// Independent geometry verification precedes scheduling. The resulting
/// archive retains a text study, never an executable G-code plate.
pub fn palette_trace(
    package: &super::Bambu3mfPackage,
    plan: &super::MmPlan,
    bundle: &super::ResolvedOrcaBundle,
) -> crate::Result<Vec<u8>> {
    Ok(palette_diagnostic(package, plan, bundle)?.bytes)
}

fn schedule(
    plan: &super::MmPlan,
    bundle: &super::ResolvedOrcaBundle,
    source: &str,
) -> std::result::Result<super::thermal::schedule::Schedule, String> {
    if !super::h3c::palette_cycle(bundle, plan.tool_changes) {
        return Err("Requires the stock H3C Palette rack and GFA20.".into());
    }
    let schedule = super::thermal::schedule::Job {
        initial: plan.initial_slot,
        nozzles: &plan
            .zones
            .iter()
            .map(|z| (z.slot, plan.nozzle_id_for_slot(z.slot)))
            .collect(),
        layers: &plan
            .layers
            .iter()
            .map(|l| l.order.as_slice())
            .collect::<Vec<_>>(),
        parameters: &timing_parameters(bundle),
    }
    .compute(source)?;
    if schedule.switches != plan.tool_changes {
        return Err("heater and slice plan disagree on tool changes".into());
    }
    Ok(schedule)
}

/// Build a fresh experimental plate from the planned part, never an imported
/// diagnostic. The ordinary multi-heater export gate remains closed. Callers
/// must qualify this candidate against the independent Studio control.
#[cfg(feature = "h3c-optical-trial")]
pub fn scheduled_palette_candidate(
    part: &crate::multimaterial::MultiMaterialPart,
    plan: &super::MmPlan,
    bundle: &super::ResolvedOrcaBundle,
) -> crate::Result<(
    super::Bambu3mfPackage,
    super::BambuMultiMaterial3mfVerification,
)> {
    use crate::SlicerError::VerificationFailed;
    use crate::multimaterial::{
        compile_multimaterial_gcode_with_bundle, verify_multimaterial_gcode,
    };
    let core = compile_multimaterial_gcode_with_bundle(plan, bundle)?;
    let geometry = verify_multimaterial_gcode(&core.gcode, plan, part)?;
    if !geometry.passed {
        return Err(VerificationFailed(geometry.failure_reasons.join("; ")));
    }
    let opts = super::Bambu3mfOptions::default();
    let source = super::build_offline_bambu(plan, &core, bundle, &opts)?;
    let bare = super::verify_pkg::offline_core(&source.archive_bytes, bundle, plan, &core)?;
    if !bare.passed {
        return Err(VerificationFailed(bare.failure_reasons.join("; ")));
    }
    let scheduled = schedule(plan, bundle, &source.plate_gcode).map_err(VerificationFailed)?;
    finalize(&source, plan, &core, bundle, &scheduled)
}

fn finalize(
    source: &super::Bambu3mfPackage,
    plan: &super::MmPlan,
    core: &super::MmGcode,
    bundle: &super::ResolvedOrcaBundle,
    scheduled: &super::thermal::schedule::Schedule,
) -> crate::Result<(
    super::Bambu3mfPackage,
    super::BambuMultiMaterial3mfVerification,
)> {
    let opts = super::Bambu3mfOptions::default();
    let base = &plan.zones[0].stage1.plan;
    let meta = super::BambuProfileMeta::from_bundle(bundle, base, &opts.filament_color_hex)?;
    let filaments = super::build_multimaterial_filament_entries(plan, core, &meta, &opts)?;
    let package = super::metadata::assemble_multimaterial_bambu_3mf_package(
        plan,
        core,
        base,
        scheduled.text.clone(),
        &meta,
        &filaments,
        f64::from(scheduled.seconds),
    )?;
    let report = super::verify_pkg::scheduled_core(
        &package.archive_bytes,
        bundle,
        plan,
        core,
        super::verify_pkg::Scheduled {
            source: &source.plate_gcode,
            schedule: scheduled,
        },
    )?;
    if !report.passed {
        return Err(crate::SlicerError::VerificationFailed(
            report.failure_reasons.join("; "),
        ));
    }
    Ok((package, report))
}

pub fn palette_diagnostic(
    package: &super::Bambu3mfPackage,
    plan: &super::MmPlan,
    bundle: &super::ResolvedOrcaBundle,
) -> crate::Result<Diagnostic> {
    diagnostic(package, plan, bundle, None)
}

/// Run the same archive readback as the engineering trial, then strip the
/// executable and its relationships. No external process or printer access.
pub fn checked_palette_diagnostic(
    package: &super::Bambu3mfPackage,
    plan: &super::MmPlan,
    bundle: &super::ResolvedOrcaBundle,
    core: &super::MmGcode,
) -> crate::Result<Diagnostic> {
    diagnostic(package, plan, bundle, Some(core))
}

fn diagnostic(
    package: &super::Bambu3mfPackage,
    plan: &super::MmPlan,
    bundle: &super::ResolvedOrcaBundle,
    core: Option<&super::MmGcode>,
) -> crate::Result<Diagnostic> {
    use serde_json::json;
    let parameters = timing_parameters(bundle);
    let nozzles: std::collections::BTreeMap<_, _> = plan
        .zones
        .iter()
        .map(|z| (z.slot, plan.nozzle_id_for_slot(z.slot)))
        .collect();
    let layers: Vec<_> = plan.layers.iter().map(|l| l.order.as_slice()).collect();
    let mut md5 = package.gcode_md5.clone();
    let mut scheduled = None;
    let mut checked = None;
    let heater_schedule = if plan.tool_changes == 0 {
        json!({"status": "single_tool"})
    } else {
        match schedule(plan, bundle, &package.plate_gcode) {
            Ok(result) => {
                md5 = super::md5::md5_hex_upper(result.text.as_bytes());
                if let Some(core) = core {
                    checked = Some(finalize(package, plan, core, bundle, &result)?);
                } else {
                    scheduled = Some(result.text);
                }
                json!({
                    "status": "native_offline", "preheats": result.switches, "cooldowns": result.switches,
                    "timed_moves": result.moves, "timeline_seconds": result.seconds,
                    "source_md5": package.gcode_md5, "toolpaths_md5": md5,
                    "scheduled_text_checked": true, "machine_cycle_certified": false,
                })
            }
            Err(reason) => json!({"status": "unsupported", "reason": reason}),
        }
    };
    let context = json!({
        "initial": plan.initial_slot,
        "nozzles": nozzles,
        "layers": layers, "heater_schedule": heater_schedule,
        "parameters": parameters,
    });
    let bytes = trace(
        checked.as_ref().map_or(package, |(p, _)| p),
        Some(context.to_string().as_bytes()),
        scheduled.as_deref(),
    )?;
    Ok(Diagnostic {
        bytes,
        md5,
        heater_schedule,
        scheduled_verification: checked.map(|(_, v)| v),
    })
}

fn trace(
    package: &super::Bambu3mfPackage,
    context: Option<&[u8]>,
    scheduled: Option<&str>,
) -> crate::Result<Vec<u8>> {
    // A renamed 3MF can still be sent to hardware. Strip the package
    // relationships and executable member before writing a study.
    let mut entries = super::read_ink_3mf(&package.archive_bytes)?;
    if let Some(text) = scheduled {
        let key = "Metadata/plate_1.gcode";
        if entries
            .get(key)
            .is_none_or(|v| v != package.plate_gcode.as_bytes())
            || super::md5::md5_hex_upper(package.plate_gcode.as_bytes()) != package.gcode_md5
        {
            return Err(crate::SlicerError::VerificationFailed(
                "offline input differs from its verified plate".into(),
            ));
        }
        entries.insert(key.into(), text.as_bytes().to_vec());
        entries.insert(
            format!("{key}.md5"),
            super::md5::md5_hex_upper(text.as_bytes()).into_bytes(),
        );
    }
    let mut files = entries
        .iter()
        .filter_map(|(key, value)| {
            let name = match key.as_str() {
                "Metadata/plate_1.gcode" => "Metadata/toolpaths.txt",
                "Metadata/plate_1.gcode.md5" => "Metadata/toolpaths.txt.md5",
                "Metadata/model_settings.config" => return None,
                name if name.starts_with("Metadata/") && !name.ends_with(".rels") => name,
                _ => return None,
            };
            Some((name, value.as_slice()))
        })
        .collect::<Vec<_>>();
    if let Some(data) = context {
        files.push(("Metadata/scheduler.json", data));
    }
    ink_io::export::zip_3mf(&files).map_err(crate::SlicerError::InvalidConfig)
}

pub use super::verify_pkg::{
    offline_bundle as verify_multimaterial_bambu_3mf_for_bundle,
    offline_bytes as verify_multimaterial_bambu_3mf_bytes,
    offline_core as verify_multimaterial_bambu_3mf_against_core,
};
pub use super::{
    build_offline_bambu as build_multimaterial_bambu_gcode_3mf,
    build_offline_x2d as build_multimaterial_x2d_gcode_3mf,
};

pub(super) fn timing_parameters(
    bundle: &super::ResolvedOrcaBundle,
) -> serde_json::Map<String, serde_json::Value> {
    let mut parameters = serde_json::Map::new();
    for source in [bundle.raw_machine(), bundle.raw_filament()] {
        for (key, value) in source {
            if key.starts_with("hotend_")
                || key.starts_with("machine_max_")
                || key.starts_with("ams_filament_")
                || key.starts_with("filament_pre")
                || matches!(
                    key.as_str(),
                    "enable_pre_heating"
                        | "handle_hotend_as_extruder"
                        | "has_filament_switcher"
                        | "extruder_type"
                        | "printer_extruder_variant"
                        | "filament_extruder_variant"
                        | "min_temperature_when_ec"
                        | "machine_hotend_change_time"
                        | "retract_length_toolchange"
                        | "machine_switch_extruder_time"
                        | "machine_load_filament_time"
                        | "machine_unload_filament_time"
                        | "machine_prepare_compensation_time"
                        | "physical_extruder_map"
                        | "nozzle_temperature"
                        | "default_ams_type"
                )
            {
                parameters.insert(key.clone(), value.clone());
            }
        }
    }
    parameters
}
