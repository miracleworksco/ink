use super::args::Options;
use super::slice::{Gcode, ModeReports};
use crate::bambu_3mf::{Bambu3mfOptions, write_verified_program};
use crate::preview::{
    PreviewModel, PreviewOptions, export_interactive_html, export_layer_svg,
};
use crate::{SliceStage1, SlicerError};
use std::io::{BufWriter, Write};
use std::path::Path;

/// A detailed plan can run to hundreds of MB. Stream it without a second copy in memory.
fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<String, SlicerError> {
    let file = std::fs::File::create(path).map_err(|e| SlicerError::Io(e.to_string()))?;
    let mut writer = BufWriter::new(file);
    serde_json::to_writer_pretty(&mut writer, value).map_err(|e| SlicerError::Io(e.to_string()))?;
    writer.flush().map_err(|e| SlicerError::Io(e.to_string()))?;
    Ok(path.display().to_string())
}

/// Write `--report`, `--plan`, `--gcode` (withheld on failed verification), then previews and the
/// `--json` summary, and finally report the verification or preview error: `Ok(false)` once it
/// is on stderr (and in the summary's `"passed"`), so the run exits 1, not as a usage error.
pub(super) fn write_outputs(
    opts: &Options,
    sources: Option<&str>,
    stage1: &SliceStage1,
    gcode: &Gcode,
    elapsed_ms: f64,
    gcode_lines: usize,
    reports: ModeReports,
    warnings: &[String],
    verify_json: Option<serde_json::Value>,
    verify_err: Option<SlicerError>,
) -> Result<bool, SlicerError> {
    let run_verify = opts.run_verify;
    let json_stdout = opts.json_stdout;

    // Always write the diagnostic JSON report (embedding independent verification results and
    // witnesses whenever `--verify` was requested, while preserving all `RiskReport` fields).
    let report_written = if let Some(path) = &opts.report_out {
        let mut report_val =
            serde_json::to_value(&stage1.report).map_err(|e| SlicerError::Io(e.to_string()))?;
        if let Some(obj) = report_val.as_object_mut() {
            // The report's coordinates are on the bed: the model's plus this.
            obj.insert(
                "bed_offset_mm".into(),
                serde_json::json!(stage1.plan.bed_offset_mm),
            );
            if run_verify {
                obj.insert("passed".into(), serde_json::json!(verify_err.is_none()));
                obj.insert("verification".into(), serde_json::json!(verify_json));
            }
        }
        Some(write_json(path, &report_val)?)
    } else {
        None
    };

    let plan_written = opts
        .plan_out
        .as_deref()
        .map(|path| write_json(path, &stage1.plan))
        .transpose()?;

    // Refuse to publish production G-code or `.gcode.3mf` when `--verify` was requested and failed.
    let gcode_written = if let Some(path) = &opts.gcode_out {
        if run_verify && verify_err.is_some() {
            if !json_stdout {
                eprintln!(
                    "warning: withholding G-code output ({}) because verification failed",
                    path.display()
                );
            }
            None
        } else {
            std::fs::write(path, gcode.text()).map_err(|e| SlicerError::Io(e.to_string()))?;
            Some(path.display().to_string())
        }
    } else {
        None
    };

    let mut gcode_3mf_written: Option<String> = None;
    let mut gcode_3mf_verify_json: Option<serde_json::Value> = None;
    let mut gcode_3mf_err: Option<SlicerError> = None;
    if let Some(path) = &opts.gcode_3mf_out {
        if run_verify && verify_err.is_some() {
            if !json_stdout {
                eprintln!(
                    "warning: withholding .gcode.3mf output ({}) because verification failed",
                    path.display()
                );
            }
        } else {
            let pkg_opts = Bambu3mfOptions {
                plate: opts.plate_type,
                nozzle_slot: opts.nozzle_slot,
                filament_color_hex: opts.filament_color_hex.clone(),
            };
            // Keep Bambu Lab X2D routed through the hardware-proven built-in X2D start/end
            // packager (Prints #1-6) until golden-verified against a Bambu Studio X2D export;
            // route all other official Bambu profiles (H3C, A1 mini, A1, P1/P2/P3, X1, H2) through
            // the universal template-driven Bambu packager.
            let bundle = opts
                .profile
                .as_ref()
                .filter(|b| b.has_printable_bambu_templates() && !b.is_bambu_x2d());
            let pkg_res =
                write_verified_program(path, &stage1.plan, &gcode.core, bundle, &pkg_opts);
            let label = opts
                .profile
                .as_ref()
                .map(|b| b.machine_profile.as_str())
                .unwrap_or("Bambu X2D");
            match pkg_res {
                Ok((pkg, check)) => {
                    if !json_stdout {
                        println!(
                            "{label} .gcode.3mf: {} ({} bytes, md5={}, {} layers, {} print moves, hardware checks PASSED)",
                            path.display(),
                            pkg.archive_bytes.len(),
                            check.gcode_md5,
                            check.print_body_layers,
                            check.print_body_moves
                        );
                    }
                    gcode_3mf_written = Some(path.display().to_string());
                    gcode_3mf_verify_json = Some(
                        serde_json::to_value(&check).map_err(|e| SlicerError::Io(e.to_string()))?,
                    );
                }
                Err(e) => {
                    gcode_3mf_err = Some(e);
                }
            }
        }
    }

    let (preview_html_written, preview_svg_written, preview_err) =
        write_previews(opts, stage1, gcode.core.text());

    if json_stdout {
        let mode = if opts.recipe.is_some() {
            "directed"
        } else if opts.nonplanar && opts.supports {
            "nonplanar+supports"
        } else if opts.nonplanar {
            "nonplanar"
        } else if opts.supports {
            "supports"
        } else if opts.adaptive {
            "adaptive"
        } else {
            "standard"
        };
        let outputs = serde_json::json!({
            "gcode": gcode_written,
            "gcode_3mf": gcode_3mf_written,
            "plan": plan_written,
            "report": report_written,
            "preview_html": preview_html_written,
            "preview_svg": preview_svg_written,
        });
        // The files this run wrote: `outputs` without the ones it did not.
        let files: serde_json::Map<String, serde_json::Value> = outputs
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut excluded_phases = vec![
            "heating",
            "homing",
            "bed_leveling",
            "purging",
            "shutdown",
            "operator_waits",
        ];
        if opts.gcode_3mf_out.is_some()
            || opts
                .profile
                .as_ref()
                .is_some_and(|b| b.machine_start_gcode.is_some())
        {
            excluded_phases.push("start_end_macros");
        }
        let timing = serde_json::json!({
            "motion_time_s": stage1.report.summary.estimated_time_s,
            "includes_startup_overhead": false,
            "total_time_s": serde_json::Value::Null,
            "excluded_phases": excluded_phases,
        });
        let profile_qualification =
            crate::profile::BuiltInProfile::lookup(&stage1.plan.machine.name)
                .map(|p| p.qualification);
        let mut payload = serde_json::json!({
            "sources": sources,
            "part_name": stage1.plan.part_name,
            "execution":reports.execution,
            "mode": mode,
            "elapsed_ms": elapsed_ms,
            // Every coordinate reported is on the bed: the model's plus `bed_offset_mm`.
            "placement": {
                "bed_offset_mm": stage1.plan.bed_offset_mm,
                "bed_bounds_mm": stage1.plan.bed_bounds_mm,
            },
            "machine": stage1.plan.machine.name,
            "x2d": (stage1.plan.machine.name == "BambuX2D" && run_verify && mode == "standard"
                && opts.gcode_3mf_out.is_some()).then(|| serde_json::json!({
                "source_coverage": super::X2D_COVERAGE,
                "nozzle_mm": stage1.plan.machine.nozzle_diameter_mm,
                "filament_map": opts.nozzle_slot.filament_map_id(),
                "plate": opts.plate_type.plate_json_name(),
            })),
            "material": stage1.plan.material.name,
            "intent": stage1.plan.intent,
            "profile_qualification": profile_qualification,
            "gcode_lines": gcode_lines,
            "outputs": outputs,
            "files": files,
            "summary": stage1.report.summary,
            "timing": timing,
            "warnings": warnings,
            "risk_counts": {
                "overhangs": stage1.report.overhangs.len(),
                "unanchored_walls": stage1.report.unanchored_walls,
                "floating_islands": stage1.report.floating_islands.len(),
                "unsupported_ledges": stage1.report.unsupported_ledges.len(),
                "thin_walls": stage1.report.thin_walls.len(),
                "thermal_hotspots": stage1.report.thermal_hotspots.len(),
            },
            "adaptive": reports.adaptive,
            "arachne": reports.arachne,
            "scarf": reports.scarf,
            "nonplanar": reports.nonplanar,
            "supports": reports.supports,
            "verification": verify_json,
            "printability": reports.printability,
            "bambu_3mf_verification": gcode_3mf_verify_json,
            "passed": verify_err.is_none() && preview_err.is_none() && gcode_3mf_err.is_none(),
        });
        if let Some(obj) = payload.as_object_mut() {
            for (key, v) in [
                ("nesting", reports.nesting),
                ("orientation", reports.orientation),
            ] {
                if let Some(v) = v {
                    obj.insert(key.into(), v);
                }
            }
        }
        let text =
            serde_json::to_string_pretty(&payload).map_err(|e| SlicerError::Io(e.to_string()))?;
        println!("{text}");
    }

    for e in verify_err.iter().chain(&gcode_3mf_err).chain(&preview_err) {
        eprintln!("error: {e}");
    }
    Ok(verify_err.is_none() && preview_err.is_none() && gcode_3mf_err.is_none())
}

/// Write optional previews after verification, `--report`, `--plan`, and `--gcode`, and record
/// any preview failure without suppressing the diagnostic report or `--json` summary.
fn write_previews(
    opts: &Options,
    stage1: &SliceStage1,
    gcode: &str,
) -> (Option<String>, Option<String>, Option<SlicerError>) {
    let json_stdout = opts.json_stdout;
    let mut preview_html_written: Option<String> = None;
    let mut preview_svg_written: Option<String> = None;
    let mut preview_err: Option<SlicerError> = None;
    if opts.preview_html.is_some() || opts.preview_svg.is_some() {
        let t_prev = std::time::Instant::now();
        let model_res = if opts.scarf.is_some() || opts.nonplanar || opts.recipe.is_some() {
            PreviewModel::from_gcode(
                &stage1.plan.part_name,
                gcode,
                stage1.plan.machine.bed_size_mm,
                stage1.plan.material.filament_diameter_mm,
                Some(&stage1.report),
            )
        } else {
            Ok(PreviewModel::from_plan(
                &stage1.plan,
                Some(&stage1.report),
                &PreviewOptions::default(),
            ))
        };
        match model_res {
            Ok(model) => {
                if let Some(path) = &opts.preview_html {
                    let html = export_interactive_html(&model);
                    match std::fs::write(path, &html) {
                        Ok(()) => {
                            preview_html_written = Some(path.display().to_string());
                            if !json_stdout {
                                println!("Preview HTML: {} ({} bytes)", path.display(), html.len());
                            }
                        }
                        Err(e) => {
                            preview_err = Some(SlicerError::Io(e.to_string()));
                        }
                    }
                }
                if let Some(path) = &opts.preview_svg {
                    let layer = opts.preview_layer.unwrap_or(model.layers.len() / 2);
                    match export_layer_svg(&model, layer) {
                        Ok(svg) => match std::fs::write(path, &svg) {
                            Ok(()) => {
                                preview_svg_written = Some(path.display().to_string());
                                if !json_stdout {
                                    println!(
                                        "Preview SVG: {} (layer {layer}, {} bytes)",
                                        path.display(),
                                        svg.len()
                                    );
                                }
                            }
                            Err(e) => {
                                if preview_err.is_none() {
                                    preview_err = Some(SlicerError::Io(e.to_string()));
                                }
                            }
                        },
                        Err(e) => {
                            if preview_err.is_none() {
                                preview_err = Some(e);
                            }
                        }
                    }
                }
                if !json_stdout && preview_err.is_none() {
                    println!(
                        "Preview generated in {:.1} ms",
                        t_prev.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            Err(e) => {
                preview_err = Some(e);
            }
        }
    }
    (preview_html_written, preview_svg_written, preview_err)
}
