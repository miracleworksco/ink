use super::args::Options;
use crate::adaptive_z::adaptive_geometry;
use crate::arachne::{BeadParams, wall_report};
use crate::nonplanar::{NonPlanarConfig, plan_nonplanar_skin, trim_planar_plan};
use crate::program::{CompiledCore, MachineProgram, reader::Program};
use crate::seam::verify_scarf_trace_with_config;
use crate::supports::{
    SupportConfig, SupportMode, SupportPlan, SupportScene, plan_supports, plan_supports_for_scene,
    support_geometry,
};
use crate::{SliceStage1, SlicerError, compile_gcode};

/// Per-mode JSON summaries embedded in the `--json` payload.
pub(super) struct ModeReports {
    pub(super) execution: serde_json::Value,
    pub(super) adaptive: Option<serde_json::Value>,
    pub(super) arachne: Option<serde_json::Value>,
    pub(super) scarf: Option<serde_json::Value>,
    pub(super) nonplanar: Option<serde_json::Value>,
    pub(super) supports: Option<serde_json::Value>,
    pub(super) nesting: Option<serde_json::Value>,
    /// Whether the part prints without supports in its pose (`--verify` only).
    pub(super) printability: Option<serde_json::Value>,
    /// The pose `--orient auto` chose and every pose it scored.
    pub(super) orientation: Option<serde_json::Value>,
}

/// Packages and previews need the core. Readback and plain file output must agree
/// on the final text, which only differs when a profile wraps the core.
pub(super) struct Gcode {
    pub(super) core: CompiledCore<'static>,
    wrapped: Option<String>,
}

impl Gcode {
    pub(super) fn text(&self) -> &str {
        self.wrapped.as_deref().unwrap_or(self.core.text())
    }
}

/// Stage 1 plan plus Stage 2 G-code, with the mode-specific context verification needs.
pub(super) struct Sliced {
    pub(super) trace: Program,
    pub(super) stage1: SliceStage1,
    pub(super) gcode: Gcode,
    pub(super) nonplanar_ctx: Option<(Option<String>, Vec<NonPlanarConfig>)>,
    pub(super) support_ctx: Option<(SupportPlan, SupportConfig)>,
    pub(super) reports: ModeReports,
}

/// Plan the print (planar or adaptive, optionally Arachne walls, optionally tree supports) and
/// compile it to G-code: planar or under a non-planar skin, with plain or scarf seams.
pub(super) fn slice(scene: &SupportScene, opts: &Options) -> Result<Sliced, SlicerError> {
    let sdf = &scene.part;
    let config = &opts.config;
    let toolhead = &opts.toolhead;
    let json_stdout = opts.json_stdout;

    let mut adaptive_schedule_json: Option<serde_json::Value> = None;
    let mut scarf_report_json: Option<serde_json::Value> = None;
    let mut nonplanar_info_json: Option<serde_json::Value> = None;
    let mut supports_info_json: Option<serde_json::Value> = None;

    let mut stage1 = if opts.adaptive {
        let a = adaptive_geometry(sdf, config, &opts.quality)?;
        adaptive_schedule_json = Some(serde_json::json!({
            "layer_count": a.schedule.layers.len(),
            "h_min_mm": a.schedule.h_min_mm,
            "h_max_mm": a.schedule.h_max_mm,
            "target_cusp_mm": a.schedule.target_cusp_mm,
            "quality": a.schedule.quality,
        }));
        SliceStage1 {
            plan: a.plan,
            report: a.report,
        }
    } else if let Some(recipe) = &opts.recipe {
        recipe.plan_geometry(sdf, config, &opts.quality)?
    } else {
        crate::plan::plan_geometry(sdf, config, &opts.quality)?
    };

    let arachne = opts
        .quality
        .variable_walls
        .as_ref()
        .map(|a| BeadParams::new(config, a).map(|bp| wall_report(&stage1, bp)))
        .transpose()?;

    let mut nonplanar_ctx = None;
    let mut support_ctx = None;

    // Supports join the plan first, so every compile below (plain or scarf) prints them.
    if opts.supports {
        let mut sup_cfg = opts.support_config.clone();
        let has_designed = scene.has_designed_supports();
        if opts.support_mode_explicit.is_none() && has_designed {
            sup_cfg.mode = SupportMode::Hybrid;
        } else if opts.support_mode_explicit == Some(SupportMode::Auto)
            && has_designed
            && !json_stdout
        {
            eprintln!(
                "warning: ignoring designed support bodies because `--support-mode auto` was explicitly selected"
            );
        }
        let sup_plan = if has_designed || sup_cfg.mode != SupportMode::Auto {
            plan_supports_for_scene(scene, &stage1.plan, &stage1.report, &sup_cfg)?
        } else {
            plan_supports(sdf, &stage1.plan, &stage1.report, &sup_cfg)?
        };
        stage1.plan = support_geometry(&stage1.plan, &sup_plan, &sup_cfg);
        supports_info_json = Some(serde_json::json!({
            "mode": sup_plan.mode.as_str(),
            "targets": sup_plan.targets.len(),
            "excluded_bridge_targets": sup_plan.excluded_bridge_targets,
            "designed_covered_targets": sup_plan.designed_covered_targets,
            "auto_covered_targets": sup_plan.auto_covered_targets,
            "tips": sup_plan.tips_mm.len(),
            "unsupported_tips": sup_plan.unsupported_tips_mm.len(),
            "unsupported_tips_mm": sup_plan.unsupported_tips_mm,
            "nodes": sup_plan.nodes.len(),
            "part_resting_roots": sup_plan.part_resting_roots,
            "layers": sup_plan.layers.len(),
            "support_volume_mm3": sup_plan.volume_mm3,
            "designed_volume_mm3": sup_plan.designed_volume_mm3,
            "auto_volume_mm3": sup_plan.auto_volume_mm3,
        }));
        support_ctx = Some((sup_plan, sup_cfg));
    }

    let scarf = opts.scarf.as_ref();
    let skin = if opts.nonplanar {
        let mut np_cfg = NonPlanarConfig {
            conformal_passes: opts.conformal_passes,
            ..NonPlanarConfig::default()
        };
        opts.quality.apply_to_nonplanar(&mut np_cfg);
        let planar_gcode = if opts.run_verify {
            Some(compile_gcode(&stage1.plan)?)
        } else {
            None
        };
        let skin = plan_nonplanar_skin(sdf, &stage1.plan, toolhead, &np_cfg)?;
        if skin.paths.is_empty() {
            return Err(SlicerError::InvalidGeometry(format!(
                "--nonplanar found no top surface to finish conformally with the {} toolhead: flat tops already print exactly in planar layers, and a curved top must slope at most {:.1} deg and leave the head clear. Slice without --nonplanar.",
                toolhead.name, skin.theta_max_deg
            )));
        }
        if !json_stdout {
            println!(
                "Non-planar: toolhead={} | passes={} | max_tilt={:.2} deg | area={:.1} mm2",
                toolhead.name, skin.conformal_passes, skin.theta_max_deg, skin.region_area_mm2
            );
        }
        if opts.conformal_passes > 1 && skin.conformal_passes < opts.conformal_passes {
            eprintln!(
                "warning: requested {} conformal passes but fell back to {} pass ({})",
                opts.conformal_passes,
                skin.conformal_passes,
                skin.single_pass_reason
                    .as_deref()
                    .unwrap_or("surface or toolhead clearance prevented two passes")
            );
        }
        let (trimmed, planar_vol) = trim_planar_plan(&stage1.plan, sdf, &skin)?;
        nonplanar_info_json = Some(serde_json::json!({
            "toolhead": toolhead.name,
            "max_safe_tilt_deg": toolhead.max_safe_tilt_deg(),
            "conformal_passes": skin.conformal_passes,
            "single_pass_reason": skin.single_pass_reason,
            "paths": skin.paths.len(),
            "region_area_mm2": skin.region_area_mm2,
            "skin_volume_mm3": skin.volume_mm3,
            "planned_volume_mm3": planar_vol + skin.volume_mm3,
        }));
        stage1.plan = trimmed;
        nonplanar_ctx = Some((planar_gcode, vec![np_cfg]));
        Some(skin)
    } else {
        None
    };
    let directed = opts
        .recipe
        .as_ref()
        .map(|r| r.compile(sdf, &mut stage1.plan, toolhead, scarf))
        .transpose()?;
    let automatic;
    let (program, report) = if let Some(job) = &directed {
        if job.finish.is_some() {
            let mut surfaces = job
                .finishes()
                .map(|(cfg, s)| {
                    serde_json::json!({
                        "toolhead": toolhead.name,
                        "after_layer": cfg.after_layer,
                        "paths": s.paths.len(),
                        "region_area_mm2": s.region_area_mm2,
                        "toolhead_clamped_area_mm2": s.toolhead_clamped_area_mm2,
                        "conformal_passes": s.conformal_passes,
                        "single_pass_reason": s.single_pass_reason,
                        "raster_angle_deg": s.raster_angle_deg,
                    })
                })
                .collect::<Vec<_>>();
            nonplanar_info_json = Some(if surfaces.len() == 1 {
                surfaces.pop().unwrap()
            } else {
                serde_json::json!({"surfaces":surfaces})
            });
            nonplanar_ctx = Some((None, job.finishes().map(|(cfg, _)| cfg.clone()).collect()));
        }
        (&job.program, &job.scarf)
    } else {
        automatic = MachineProgram::compile(&stage1.plan, scarf, skin.as_ref())?;
        (&automatic.0, &automatic.1)
    };
    let scarf_report = scarf.map(|_| report);
    let core = program.serialize(&stage1.plan, &stage1.report.summary);
    let wrapped = opts
        .profile
        .as_ref()
        .filter(|bundle| {
            (opts.gcode_out.is_some() || opts.gcode_3mf_out.is_none())
                && bundle.machine_start_gcode.is_some()
        })
        .map(|bundle| bundle.wrap_core_gcode(&stage1.plan, core.text()))
        .transpose()?;
    let gcode = Gcode { core, wrapped };

    let (trace, evidence) = if let Some(job) = &directed {
        let (trace, e) = job.read_back(&stage1.plan, gcode.text())?;
        (trace, Some(e))
    } else {
        let trace = crate::program::reader::parse_program(gcode.text());
        program.reconcile(&trace)?;
        (trace, None)
    };
    let totals = gcode.core.accounting();
    let measured = crate::program::ProgramAccounting::from_trace(
        &stage1.plan,
        &stage1.report.summary,
        &trace,
    );
    let metrics = |t: &crate::program::ProgramAccounting| {
        serde_json::json!({
            "estimated_time_s":t.summary.estimated_time_s,"moves":t.move_count,"depositing_moves":t.summary.total_line_count+t.summary.total_arc_count,
            "filament_length_mm":t.summary.filament_length_mm,"layers":t.summary.layer_count,
            "max_z_speed_mm_s":t.max_z_speed_mm_s,"skin_max_z_speed_mm_s":t.skin_max_z_speed_mm_s,
        })
    };
    if (totals.summary.estimated_time_s - measured.summary.estimated_time_s).abs() > 1e-6
        || totals.move_count != measured.move_count
        || totals.summary.total_line_count != measured.summary.total_line_count
        || totals.summary.total_arc_count != measured.summary.total_arc_count
        || (totals.skin_max_z_speed_mm_s - measured.skin_max_z_speed_mm_s).abs() > 1e-8
        || totals.summary.layer_count != measured.summary.layer_count
        || (totals.summary.filament_length_mm - measured.summary.filament_length_mm).abs() > 1e-6
        || (totals.max_z_speed_mm_s - measured.max_z_speed_mm_s).abs() > 1e-8
    {
        return Err(SlicerError::VerificationFailed(
            "machine program totals differ from execution trace".into(),
        ));
    }
    let mut execution =
        serde_json::json!({"program":metrics(totals),"readback":metrics(&measured)});
    let trace = if let Some(job) = &directed {
        execution["manufacturing"] = serde_json::json!(evidence);
        job.geometry_trace(&trace)?
    } else {
        trace
    };
    program.project(&mut stage1);
    totals.apply(&mut stage1.plan, &mut stage1.report.summary)?;
    if let (Some(job), Some(evidence)) = (&directed, &evidence) {
        let summary = &mut stage1.report.summary;
        (summary.filament_volume_mm3, summary.filament_mass_g) =
            job.material_totals(&stage1.plan, evidence);
    }

    let mut arachne_report_json = None;
    if let Some(mut a) = arachne {
        a.max_flow_mm3_s = measured.summary.max_volumetric_flow_mm3_s;
        a.flow_violations = measured.flow_violations;
        if !json_stdout {
            println!(
                "Arachne: {} variable wall paths, {} medial beads ({:.1} mm), widths {:.3}..{:.3} mm, flow violations {}",
                a.relaid_loops,
                a.medial_beads,
                a.medial_length_mm,
                a.min_width_mm,
                a.max_width_mm,
                a.flow_violations
            );
        }
        arachne_report_json =
            Some(serde_json::to_value(&a).map_err(|e| SlicerError::Io(e.to_string()))?);
    }
    if let Some(report) = &scarf_report {
        if !json_stdout {
            println!(
                "Scarf: {} loops, max planned volume error {:.4}%",
                report.scarfed_loops,
                report.max_volume_rel_error * 100.0
            );
        }
        let mut val = serde_json::to_value(report).map_err(|e| SlicerError::Io(e.to_string()))?;
        // `--verify` dispatches non-planar and support output to their own verifiers, which
        // only hold scarf ramps to the shared bounds; the ramps' volume, taper and count are
        // checked here, on the planar body (the skin pass carries no ramps).
        if opts.run_verify
            && (opts.nonplanar || opts.supports || directed.is_some())
            && let Some(scarf_cfg) = opts.scarf.as_ref()
        {
            let v = verify_scarf_trace_with_config(&trace, &stage1.plan, scarf_cfg);
            let passed = v.z_ramps_ok
                && v.flow_violations == 0
                && v.max_volume_rel_error <= 0.005
                && v.missing_scarf_count == 0
                && v.scarf_count == report.scarfed_loops;
            if !json_stdout {
                println!(
                    "Verify scarf: passed={passed} | {} seams | volume error max {:.4}% | z ramps ok={} | flow violations={}",
                    v.scarf_count,
                    v.max_volume_rel_error * 100.0,
                    v.z_ramps_ok,
                    v.flow_violations
                );
            }
            if !passed {
                return Err(SlicerError::VerificationFailed(format!(
                    "scarf seam verification failed: {v:?}"
                )));
            }
            if let Some(obj) = val.as_object_mut() {
                obj.insert(
                    "verification".into(),
                    serde_json::to_value(&v).map_err(|e| SlicerError::Io(e.to_string()))?,
                );
            }
        }
        scarf_report_json = Some(val);
    }

    Ok(Sliced {
        trace,
        stage1,
        gcode,
        nonplanar_ctx,
        support_ctx,
        reports: ModeReports {
            execution,
            adaptive: adaptive_schedule_json,
            arachne: arachne_report_json,
            scarf: scarf_report_json,
            nonplanar: nonplanar_info_json,
            supports: supports_info_json,
            nesting: None,
            printability: None,
            orientation: None,
        },
    })
}
