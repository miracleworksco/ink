//! The `ink-slicer` command line: parse options, slice, verify, and write outputs.

mod args;
mod palette;
const X2D_COVERAGE: &str = "x2d-planar-source-v1";
mod output;
mod paths;
mod slice;
mod verify;

use crate::SlicerError;
use crate::nesting::{NestLayout, NestScene};
use crate::orca_profile::{OrcaProfileLibrary, ProfileEntry, ProfileKind};
use crate::orient::{Orientation, PoseScore};
use crate::profile::BuiltInProfile;
use crate::supports::SupportScene;
use slice::Sliced;
use std::path::Path;

fn list_builtin_profiles(json: bool) -> Result<bool, SlicerError> {
    let profiles = BuiltInProfile::all();
    if json {
        println!(
            "{}",
            serde_json::json!({
                "passed": true,
                "profiles": profiles,
            })
        );
    } else {
        println!("Built-in printer profiles ({}):", profiles.len());
        for p in &profiles {
            let b = p.machine.bed_size_mm;
            let control = if p.qualification.hardware_qualified_control {
                "hardware-qualified"
            } else if p.qualification.managed_service_drivers.is_empty() {
                "export-only"
            } else {
                "unqualified-service"
            };
            println!(
                "  {:<12} {:<28} {:>3.0}x{:>3.0}x{:>3.0} mm  nozzle {:.2} mm  bed <= {:>3.0} C  [{control}]",
                p.id,
                p.display_name,
                b[0],
                b[1],
                b[2],
                p.machine.nozzle_diameter_mm,
                p.max_bed_temp_c
            );
        }
    }
    Ok(true)
}

/// `--list-profiles`: every selectable machine, filament and process under `dir`, or with
/// `machine` named, that machine and the filaments and processes usable with it.
fn list_profiles(dir: &Path, machine: Option<&str>, json: bool) -> Result<bool, SlicerError> {
    let lib = OrcaProfileLibrary::from_dir(dir)?;
    for w in &lib.warnings {
        eprintln!("warning: {w}");
    }
    let m = machine
        .map(|q| lib.find(ProfileKind::Machine, q, None))
        .transpose()?;
    let pick = |kind: ProfileKind| -> Vec<&ProfileEntry> {
        lib.list(kind)
            .into_iter()
            .filter(|e| match m {
                None => true,
                Some(m) if kind == ProfileKind::Machine => e.name == m.name,
                Some(m) => lib.is_compatible(e, m),
            })
            .collect()
    };
    let kinds = [
        ("machines", ProfileKind::Machine),
        ("filaments", ProfileKind::Filament),
        ("processes", ProfileKind::Process),
    ];
    if json {
        let mut doc = serde_json::Map::new();
        doc.insert("passed".into(), true.into());
        for (key, kind) in kinds {
            let rows: Vec<_> = pick(kind)
                .iter()
                .map(|e| serde_json::json!({ "vendor": e.vendor, "name": e.name }))
                .collect();
            doc.insert(key.into(), rows.into());
        }
        println!("{}", serde_json::Value::Object(doc));
    } else {
        for (key, kind) in kinds {
            let rows = pick(kind);
            println!("{key} ({}):", rows.len());
            for e in rows {
                println!("  {} / {}", e.vendor, e.name);
            }
        }
    }
    Ok(true)
}

/// Slice one file: `Ok(true)` passed, `Ok(false)` failed with the failure reported, `Err` a
/// failure not yet reported.
pub(crate) fn run(args: &[String]) -> Result<bool, SlicerError> {
    if args == ["--directives-schema"] {
        println!("{}", serde_json::json!(crate::intent::Recipe::schema()));
        return Ok(true);
    }
    if args.is_empty() {
        eprintln!("{}", args::USAGE);
        return Err(SlicerError::InvalidConfig(
            "missing input .ink file path".into(),
        ));
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", args::USAGE);
        return Ok(true);
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        let version = env!("CARGO_PKG_VERSION");
        if args.iter().any(|a| a == "--json") {
            println!(
                "{}",
                serde_json::json!({ "passed": true, "version": version, "source_coverage": X2D_COVERAGE })
            );
        } else {
            println!("ink-slicer {version}");
        }
        return Ok(true);
    }

    let mut opts = match args::parse(args)? {
        args::Command::ListProfiles { dir, machine, json } => {
            return list_profiles(&dir, machine.as_deref(), json);
        }
        args::Command::ListBuiltinProfiles { json } => {
            return list_builtin_profiles(json);
        }
        args::Command::PhotoInk {
            input,
            recipes,
            output,
            photo,
            wall,
            json,
        } => {
            let palette = crate::spectrum::Palette::load(&recipes)?;
            let model = match wall {
                Some(wall) => palette.wrap_ink(
                    &input,
                    &photo,
                    &crate::spectrum::wrap::ArtOptions {
                        wall,
                        ..Default::default()
                    },
                )?,
                None => palette.photo_ink(&input, &photo)?,
            };
            std::fs::write(&output, model).map_err(|e| SlicerError::Io(e.to_string()))?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({"passed":true, "mode":"photo-ink", "files":{"ink":output}})
                );
            } else {
                println!("Wrote {}", output.display());
            }
            return Ok(true);
        }
        args::Command::Slice(opts) => *opts,
    };
    if let Some(p) = &opts.profile {
        for w in &p.warnings {
            eprintln!("warning: {w}");
        }
        if !opts.json_stdout {
            println!(
                "Profiles: '{}' + '{}' + '{}' (extruder {}, {}, {})",
                p.machine_profile,
                p.filament_profile,
                p.process_profile,
                p.extruder_idx,
                p.extruder_variant,
                p.bed_type
            );
        }
    }

    let t0 = std::time::Instant::now();
    if let (Some(_), Some(status)) = (&opts.photo, &opts.h3c_palette) {
        return palette::run(&opts, status);
    }
    if opts.uses_nesting() {
        opts.nest_config.validate(&opts.config.machine)?;
        let selection = opts.nest_selection();
        let mut nest_scene =
            NestScene::from_ink_file(&opts.input_path, &selection, opts.copies, &opts.params)?;
        let from_model = settle_material(&mut nest_scene, &selection, &mut opts)?;
        apply_supports(&mut opts, nest_scene.supports()?)?;
        if let Some(unfit) = unfit_parts(&nest_scene, &opts) {
            return refuse_overflow(&unfit, &opts, serde_json::json!({ "overflow": unfit }));
        }
        let orientation = orient_nest(&mut nest_scene, &opts)?;
        let layout = nest_scene.plan_layout(&opts.config.machine, &opts.nest_config)?;
        return run_nested_slice(&mut nest_scene, &layout, &opts, t0, orientation, from_model);
    }

    // Always partition by `(attr role "support" | "support-interface")` so designed support bodies
    // can never be silently welded into the solid part when `--supports` is omitted.
    let load = |o| {
        SupportScene::from_ink_file_oriented(
            &opts.input_path,
            opts.target.as_deref(),
            &opts.support_bodies,
            o,
            &opts.params,
        )
    };
    let mut loaded_scene = load(Orientation::AsPlaced)?;
    if opts.recipe.is_some()
        && loaded_scene
            .print_plan
            .orient
            .is_some_and(|o| o != Orientation::AsPlaced)
    {
        return Err(SlicerError::InvalidConfig("A print rotation cannot be combined with --directives. Its zones are written for the part as placed.".into()));
    }
    let mut orientation = loaded_scene
        .print_plan
        .orient
        .map(|o| serde_json::json!({"mode":"stated","chosen":o}));
    if orientation.is_none() && opts.orient_auto {
        if loaded_scene.has_designed_supports() {
            return Err(SlicerError::InvalidConfig("--orient auto cannot turn a part with designed support bodies: they are modelled for the part as placed".into()));
        }
        let others = || {
            Orientation::ALL[1..]
                .iter()
                .map(|&o| Ok((o, load(o)?)))
                .collect()
        };
        let (o, scene, scores) =
            crate::orient::choose(loaded_scene, others, |o, sc| pose_score(o, &sc.part, &opts))?;
        if !opts.json_stdout && o != Orientation::AsPlaced {
            println!(
                "Orientation: {} (fewest walls starting over air)",
                o.label()
            );
        }
        loaded_scene = scene;
        orientation = Some(serde_json::json!({ "mode": "auto", "chosen": o, "scores": scores }));
    }
    apply_supports(&mut opts, loaded_scene.print_plan.supports)?;
    if loaded_scene.has_designed_supports() && !opts.supports {
        return Err(SlicerError::InvalidConfig(
            "input .ink contains designed support bodies (`attr role \"support\"` / `\"support-interface\"`); pass --supports, --support-mode designed, or --support-mode hybrid so they print as breakaway supports instead of welding into the part"
                .into(),
        ));
    }
    if let Some(status) = &opts.h3c_palette {
        return palette::run(&opts, status);
    }
    finish_slice(loaded_scene, &opts, t0, None, orientation)
}

/// CLI, recipe and body must describe the same print.
fn apply_supports(opts: &mut args::Options, declared: Option<bool>) -> Result<(), SlicerError> {
    let Some(on) = declared else { return Ok(()) };
    if on == opts.supports {
        return Ok(());
    }
    if !on || opts.support_mode_explicit.is_some() {
        return Err(SlicerError::InvalidConfig(format!(
            "The print options conflict with (attr supports {on})."
        )));
    }
    if opts.adaptive {
        return Err(SlicerError::InvalidConfig(
            "--adaptive cannot be combined with (attr supports true)".into(),
        ));
    }
    if opts.recipe.is_none()
        && opts.support_interface_material.is_none()
        && (opts.gcode_out.is_some() || opts.gcode_3mf_out.is_some())
    {
        crate::supports::check_interface_schedule(
            opts.support_config.is_zero_gap_top() || opts.support_config.is_zero_gap_bottom(),
        )?;
    }
    opts.supports = true;
    Ok(())
}

/// One pose's score for `--orient auto`: the planar risk pass `--verify` judges it by.
fn pose_score(
    o: Orientation,
    part: &crate::SdfField,
    opts: &args::Options,
) -> Result<PoseScore, SlicerError> {
    let stage1 = crate::plan::plan_geometry(part, &opts.config, &opts.quality)?;
    Ok(PoseScore::of(o, &stage1.report, part.size_mm()[2]))
}

/// One filament family per plate (see [`NestScene::settle_material`]): with `--all-printable`
/// and an asked-for material, parts of another family leave the plate; with none asked for, the
/// one family the parts declare becomes the plate's. Returns that family when it was taken from
/// the model.
fn settle_material(
    scene: &mut NestScene,
    selection: &crate::nesting::NestSelection,
    opts: &mut args::Options,
) -> Result<Option<&'static str>, SlicerError> {
    let plate = crate::nesting::material_family(Some(&opts.config.material.name));
    let drop_others = matches!(
        selection,
        crate::nesting::NestSelection::AllPrintable { .. }
    );
    let Some(family) = scene.settle_material(plate, opts.material_explicit, drop_others)? else {
        return Ok(None);
    };
    opts.config.material = match family {
        "pla" => crate::MaterialSpec::pla(),
        "petg" => crate::MaterialSpec::petg(),
        "abs" => crate::MaterialSpec::abs(),
        other => {
            return Err(SlicerError::InvalidConfig(format!(
                "the parts declare {other}, which has no built-in preset (pla|petg|abs): pass --material, or --machine-profile with a {other} filament"
            )));
        }
    };
    opts.config.cap_flow();
    Ok(Some(family))
}

/// With `--orient auto`, the parts no pose fits on the bed, found before any pose is sliced.
fn unfit_parts(scene: &NestScene, opts: &args::Options) -> Option<Vec<crate::OverflowPart>> {
    if !opts.orient_auto {
        return None;
    }
    let unfit = scene.unfit_in_any_pose(&opts.config.machine, &opts.nest_config);
    (!unfit.is_empty()).then_some(unfit)
}

/// Refuse a plate some parts do not fit, naming each with its size and why.
fn refuse_overflow(
    overflow: &[crate::OverflowPart],
    opts: &args::Options,
    nesting: serde_json::Value,
) -> Result<bool, SlicerError> {
    let reasons: Vec<String> = overflow
        .iter()
        .map(|o| format!("{}: {}", o.instance_id, o.reason))
        .collect();
    let msg = format!(
        "cannot slice build plate: {} part(s) exceed {} usable bed: {}",
        overflow.len(),
        opts.config.machine.name,
        reasons.join("; ")
    );
    eprintln!("error: {msg}");
    if opts.json_stdout {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "passed": false,
                "exit_code": 1,
                "error": msg,
                "nesting": nesting,
            }))
            .map_err(|e| SlicerError::Io(e.to_string()))?
        );
    }
    Ok(false)
}

/// `--orient auto` on every part to nest: the `orientation` JSON, or `None` as placed.
fn orient_nest(
    scene: &mut NestScene,
    opts: &args::Options,
) -> Result<Option<serde_json::Value>, SlicerError> {
    if !opts.orient_auto {
        return Ok(None);
    }
    let parts: Vec<_> = scene
        .orient_auto(|o, part| pose_score(o, part, opts))?
        .into_iter()
        .map(|(part, scores)| serde_json::json!({ "part": part, "scores": scores }))
        .collect();
    Ok(Some(serde_json::json!({ "mode": "auto", "parts": parts })))
}

fn finish_slice(
    loaded_scene: SupportScene,
    opts: &args::Options,
    t0: std::time::Instant,
    nesting_json: Option<serde_json::Value>,
    orientation: Option<serde_json::Value>,
) -> Result<bool, SlicerError> {
    if let Some(ref iface_mat) = opts.support_interface_material {
        return finish_dual_nozzle_support_slice(
            &loaded_scene,
            opts,
            iface_mat,
            t0,
            nesting_json,
            orientation,
        );
    }
    let Sliced {
        trace,
        stage1,
        gcode,
        nonplanar_ctx,
        support_ctx,
        mut reports,
    } = slice::slice(&loaded_scene, opts)?;
    reports.nesting = nesting_json;
    reports.orientation = orientation;
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let s = &stage1.report.summary;
    let gcode_lines = gcode.text().lines().count();
    // Every warning, on stderr for people and under `warnings` for `--json` readers. Supports,
    // when asked for, are verified to reach every island; without them say so.
    let mut warnings: Vec<String> = opts
        .profile
        .iter()
        .flat_map(|p| p.warnings.clone())
        .collect();
    if !opts.supports
        && let Some(advice) = stage1.report.unsupported_island_advice()
    {
        warnings.push(advice);
    }
    if stage1.report.unanchored_walls > 0 {
        warnings.push(format!(
            "{} closed walls start without prior-layer bead support",
            stage1.report.unanchored_walls
        ));
    }
    if !opts.json_stdout {
        let profile = opts.profile.as_ref().map_or(0, |p| p.warnings.len());
        for w in &warnings[profile..] {
            eprintln!("Warning: {w}");
        }
        println!(
            "Sliced '{}' in {:.1} ms | {} layers | {:.1} s est | {:.2} g ({:.1} mm) | {} arcs | {} lines | overhangs: {} | islands: {} | thin walls: {}",
            stage1.plan.part_name,
            elapsed_ms,
            s.layer_count,
            s.estimated_time_s,
            s.filament_mass_g,
            s.filament_length_mm,
            s.total_arc_count,
            gcode_lines,
            stage1.report.overhangs.len(),
            stage1.report.floating_islands.len(),
            stage1.report.thin_walls.len()
        );
    }

    let mut verify_json: Option<serde_json::Value> = None;
    let mut verify_err: Option<SlicerError> = None;

    if opts.run_verify {
        (verify_json, verify_err) = verify::verify(
            &loaded_scene,
            opts,
            &trace,
            &stage1,
            nonplanar_ctx,
            support_ctx,
        )?;
        // G-code that matches the part is not yet a print: walls starting over air with nothing
        // under them fail, as `ink print-check` says of the same pose.
        let unsupported = stage1
            .report
            .unsupported_starts()
            .filter(|_| !opts.supports);
        reports.printability = Some(serde_json::json!({
            "passed": unsupported.is_none(),
            "supports": opts.supports,
            "reason": unsupported,
        }));
        if let Some(why) = unsupported {
            let fix = if opts.orient_auto {
                "no axis-aligned face avoids it, so pass --supports"
            } else if !stage1.report.unsupported_ledges.is_empty() {
                "pass --supports, --orient auto to lay the part on a face that needs none, or chamfer the underside to 45 degrees"
            } else {
                "pass --supports, or --orient auto to lay the part on a face that needs none"
            };
            let msg = format!("not printable without supports: {why}; {fix}");
            verify_err = Some(SlicerError::VerificationFailed(match verify_err {
                Some(SlicerError::VerificationFailed(e)) => format!("{e}; {msg}"),
                Some(e) => format!("{e}; {msg}"),
                None => msg,
            }));
        }
    }

    // Release the decoded moves before building the archive or preview.
    drop(trace);
    output::write_outputs(
        opts,
        loaded_scene.part.sources.as_deref(),
        &stage1,
        &gcode,
        elapsed_ms,
        gcode_lines,
        reports,
        &warnings,
        verify_json,
        verify_err,
    )
}

fn finish_dual_nozzle_support_slice(
    loaded_scene: &SupportScene,
    opts: &args::Options,
    iface_mat: &str,
    t0: std::time::Instant,
    nesting_json: Option<serde_json::Value>,
    orientation: Option<serde_json::Value>,
) -> Result<bool, SlicerError> {
    let sdf = &loaded_scene.part;
    let mut stage1 = crate::plan::plan_geometry(sdf, &opts.config, &opts.quality)?;
    let mut sup_cfg = opts.support_config.clone();
    let has_designed = loaded_scene.has_designed_supports();
    if opts.support_mode_explicit.is_none() && has_designed {
        sup_cfg.mode = crate::supports::SupportMode::Hybrid;
    }
    let sup_plan = if has_designed || sup_cfg.mode != crate::supports::SupportMode::Auto {
        crate::supports::plan_supports_for_scene(
            loaded_scene,
            &stage1.plan,
            &stage1.report,
            &sup_cfg,
        )?
    } else {
        crate::supports::plan_supports(sdf, &stage1.plan, &stage1.report, &sup_cfg)?
    };
    stage1.plan = crate::supports::support_geometry(&stage1.plan, &sup_plan, &sup_cfg);

    let mut dual_cfg = crate::multimaterial::DualNozzleSupportConfig::for_machine(
        &opts.config.machine,
        iface_mat,
    )?;
    dual_cfg.scarf = opts.scarf.clone();
    let mm_plan = crate::multimaterial::plan_dual_nozzle_support_interface(
        &stage1, &sup_plan, &sup_cfg, &dual_cfg,
    )?;

    let bundle = opts
        .profile
        .as_ref()
        .filter(|b| b.has_printable_bambu_templates() && !b.is_bambu_x2d());
    if opts.config.machine.flavor == crate::profile::GcodeFlavor::Bambu {
        crate::bambu_3mf::thermal::require_cycle(&mm_plan, bundle)?;
    }
    let mm_gcode = if let Some(b) = bundle {
        crate::multimaterial::compile_multimaterial_gcode_with_bundle(&mm_plan, b)?
    } else {
        crate::multimaterial::compile_multimaterial_gcode(&mm_plan)?
    };
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let gcode_lines = mm_gcode.gcode.lines().count();

    let mut verify_json: Option<serde_json::Value> = None;
    let mut verify_err: Option<SlicerError> = None;
    if opts.run_verify {
        let v = crate::multimaterial::verify_dual_nozzle_support_interface_gcode(
            &mm_gcode.gcode,
            loaded_scene,
            &stage1.plan,
            &stage1.report,
            &sup_plan,
            &sup_cfg,
            &mm_plan,
        )?;
        if !opts.json_stdout {
            verify::print_part(v.part.passed, &v.part);
            verify::print_advice(false, opts.arachne, &v.gate_scope, "part", &v.advisories);
        }
        if !v.passed {
            verify_err = Some(SlicerError::VerificationFailed(
                v.failure_reasons.join("; "),
            ));
        }
        verify_json = Some(serde_json::to_value(&v).map_err(|e| SlicerError::Io(e.to_string()))?);
    }

    let gcode_written = if let Some(path) = &opts.gcode_out {
        if opts.run_verify && verify_err.is_some() {
            None
        } else {
            std::fs::write(path, &mm_gcode.gcode).map_err(|e| SlicerError::Io(e.to_string()))?;
            Some(path.display().to_string())
        }
    } else {
        None
    };

    let mut gcode_3mf_written: Option<String> = None;
    let mut gcode_3mf_verify_json: Option<serde_json::Value> = None;
    let mut gcode_3mf_err: Option<SlicerError> = None;
    if let Some(path) = &opts.gcode_3mf_out
        && !(opts.run_verify && verify_err.is_some())
    {
        let pkg_opts = crate::bambu_3mf::Bambu3mfOptions {
            plate: opts.plate_type,
            nozzle_slot: opts.nozzle_slot,
            ..crate::bambu_3mf::Bambu3mfOptions::default()
        };
        let pkg_res = if let Some(b) = bundle {
            crate::bambu_3mf::build_multimaterial_bambu_gcode_3mf(&mm_plan, &mm_gcode, b, &pkg_opts)
                .and_then(|pkg| {
                    let v = crate::bambu_3mf::verify_multimaterial_bambu_3mf_against_core(
                        &pkg.archive_bytes,
                        b,
                        &mm_plan,
                        &mm_gcode,
                    )?;
                    Ok((pkg, v))
                })
        } else {
            crate::bambu_3mf::build_multimaterial_x2d_gcode_3mf(&mm_plan, &mm_gcode, &pkg_opts)
                .and_then(|pkg| {
                    let v = crate::bambu_3mf::verify_multimaterial_x2d_against_core(
                        &pkg.archive_bytes,
                        &mm_plan,
                        &mm_gcode,
                        &pkg_opts,
                    )?;
                    Ok((pkg, v))
                })
        };
        match pkg_res {
            Ok((pkg, check)) => {
                if !check.passed {
                    gcode_3mf_err = Some(SlicerError::VerificationFailed(format!(
                        "dual-nozzle .gcode.3mf hardware check failed: {}",
                        check.failure_reasons.join("; ")
                    )));
                } else {
                    std::fs::write(path, &pkg.archive_bytes)
                        .map_err(|e| SlicerError::Io(e.to_string()))?;
                    gcode_3mf_written = Some(path.display().to_string());
                }
                gcode_3mf_verify_json =
                    Some(serde_json::to_value(&check).map_err(|e| SlicerError::Io(e.to_string()))?);
            }
            Err(e) => gcode_3mf_err = Some(e),
        }
    }

    let passed = verify_err.is_none() && gcode_3mf_err.is_none();
    if opts.json_stdout {
        let outputs = serde_json::json!({
            "gcode": gcode_written,
            "gcode_3mf": gcode_3mf_written,
        });
        let mut payload = serde_json::json!({
            "part_name": stage1.plan.part_name,
            "sources": sdf.sources,
            "mode": "dual-nozzle-supports",
            "elapsed_ms": elapsed_ms,
            "machine": stage1.plan.machine.name,
            "material": stage1.plan.material.name,
            "interface_material": mm_plan.slot_profile(1).material.name,
            "gcode_lines": gcode_lines,
            "outputs": outputs,
            "summary": {
                "layer_count": mm_plan.layers.len(),
                "estimated_time_s": mm_gcode.estimated_time_s,
                "per_slot_e_mm": mm_gcode.report.per_slot_e_mm,
                "per_slot_mass_g": mm_gcode.report.per_slot_mass_g,
                "prime_tower_volume_mm3": mm_gcode.report.prime_tower_volume_mm3,
            },
            "supports": {
                "mode": sup_plan.mode.as_str(),
                "targets": sup_plan.targets.len(),
                "tips": sup_plan.tips_mm.len(),
                "unsupported_tips": sup_plan.unsupported_tips_mm.len(),
                "support_volume_mm3": sup_plan.volume_mm3,
                "zero_gap_top": sup_cfg.is_zero_gap_top(),
                "zero_gap_bottom": sup_cfg.is_zero_gap_bottom(),
            },
            "multimaterial": {
                "tool_changes": mm_plan.tool_changes,
                "fixed_order_tool_changes": mm_plan.fixed_order_tool_changes,
                "tower_layers": mm_gcode.report.tower_layers,
                "tower": mm_plan.tower,
                "bed_temp_c": mm_plan.bed_temp_c,
                "support_interface_slot": mm_plan.support_interface_slot,
            },
            "verification": verify_json,
            "bambu_3mf_verification": gcode_3mf_verify_json,
            "passed": passed,
        });
        if let Some(obj) = payload.as_object_mut() {
            for (key, v) in [("nesting", nesting_json), ("orientation", orientation)] {
                if let Some(v) = v {
                    obj.insert(key.into(), v);
                }
            }
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| SlicerError::Io(e.to_string()))?
        );
    } else {
        println!(
            "Dual-nozzle supports '{}' ({} + {} interface) in {:.1} ms | {} layers | {} swaps (fixed {}) | tower {} layers | passed={passed}",
            stage1.plan.part_name,
            stage1.plan.material.name,
            mm_plan.slot_profile(1).material.name,
            elapsed_ms,
            mm_plan.layers.len(),
            mm_plan.tool_changes,
            mm_plan.fixed_order_tool_changes,
            mm_gcode.report.tower_layers,
        );
    }
    for e in verify_err.iter().chain(&gcode_3mf_err) {
        eprintln!("error: {e}");
    }
    Ok(passed)
}

fn run_nested_slice(
    nest_scene: &mut NestScene,
    layout: &NestLayout,
    opts: &args::Options,
    t0: std::time::Instant,
    orientation: Option<serde_json::Value>,
    material_from_model: Option<&'static str>,
) -> Result<bool, SlicerError> {
    if layout.has_overflow() {
        let nesting = serde_json::to_value(layout).map_err(|e| SlicerError::Io(e.to_string()))?;
        return refuse_overflow(&layout.overflow, opts, nesting);
    }

    let plate_num = match opts.plate_index {
        Some(p) if p > layout.plate_count => {
            return Err(SlicerError::InvalidConfig(format!(
                "--plate-index {p} out of range: layout has {} plate(s)",
                layout.plate_count
            )));
        }
        Some(p) => p,
        None if layout.plate_count == 1 => 1,
        None => {
            let msg = format!(
                "parts require {} build plates on {}; pass --plate-index 1..={} to slice a specific plate",
                layout.plate_count, layout.machine, layout.plate_count
            );
            eprintln!("error: {msg}");
            if opts.json_stdout {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "passed": false,
                        "exit_code": 1,
                        "error": msg,
                        "nesting": layout,
                    }))
                    .map_err(|e| SlicerError::Io(e.to_string()))?
                );
            }
            return Ok(false);
        }
    };

    let nested_plate = nest_scene.compose_plate(layout, plate_num)?;
    let mut nesting_val =
        serde_json::to_value(layout).map_err(|e| SlicerError::Io(e.to_string()))?;
    if let Some(obj) = nesting_val.as_object_mut() {
        obj.insert("sliced_plate".into(), serde_json::json!(plate_num));
        obj.insert(
            "sdf_disjoint_verified".into(),
            serde_json::json!(nested_plate.sdf_disjoint_verified),
        );
        if let Some(family) = material_from_model {
            obj.insert("material_from_model".into(), serde_json::json!(family));
        }
    }
    let loaded_scene = SupportScene {
        part: nested_plate.field,
        print_plan: Default::default(),
        supports: Vec::new(),
    };
    finish_slice(loaded_scene, opts, t0, Some(nesting_val), orientation)
}

fn nest(args: &[String]) -> Result<bool, SlicerError> {
    if args.is_empty() {
        eprintln!("{}", args::USAGE);
        return Err(SlicerError::InvalidConfig("nest needs an .ink file".into()));
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", args::USAGE);
        return Ok(true);
    }
    let mut opts = match args::parse(args)? {
        args::Command::Slice(opts) => *opts,
        _ => {
            return Err(SlicerError::InvalidConfig("nest needs an .ink file".into()));
        }
    };
    if opts.h3c_palette.is_some() {
        return Err(SlicerError::InvalidConfig(
            "--h3c-palette cannot be combined with ink print nest".into(),
        ));
    }
    if opts.recipe.is_some() {
        return Err(SlicerError::InvalidConfig(
            "--directives cannot be combined with ink print nest".into(),
        ));
    }
    if !opts.support_bodies.is_empty() {
        return Err(SlicerError::InvalidConfig(
            "--support-body / --support-interface-body cannot be combined with ink print nest"
                .into(),
        ));
    }
    opts.nest_config.validate(&opts.config.machine)?;

    let t0 = std::time::Instant::now();
    let selection = opts.nest_selection();
    let mut nest_scene =
        NestScene::from_ink_file(&opts.input_path, &selection, opts.copies, &opts.params)?;
    // A layout alone packs each material on plates of its own; a slice prints one.
    let slicing = opts.requests_slice_output();
    let from_model = if slicing || opts.material_explicit {
        settle_material(&mut nest_scene, &selection, &mut opts)?
    } else {
        None
    };
    apply_supports(&mut opts, nest_scene.supports()?)?;
    if let Some(unfit) = unfit_parts(&nest_scene, &opts) {
        return refuse_overflow(&unfit, &opts, serde_json::json!({ "overflow": unfit }));
    }
    let orientation = orient_nest(&mut nest_scene, &opts)?;
    let layout = nest_scene.plan_layout(&opts.config.machine, &opts.nest_config)?;

    if slicing {
        opts.run_verify = true;
        return run_nested_slice(&mut nest_scene, &layout, &opts, t0, orientation, from_model);
    }

    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let passed = !layout.has_overflow();
    if opts.json_stdout {
        let mut payload =
            serde_json::to_value(&layout).map_err(|e| SlicerError::Io(e.to_string()))?;
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("passed".into(), serde_json::json!(passed));
            obj.insert("mode".into(), serde_json::json!("nest"));
            obj.insert("elapsed_ms".into(), serde_json::json!(elapsed_ms));
            if let Some(v) = orientation {
                obj.insert("orientation".into(), v);
            }
        }
        let text =
            serde_json::to_string_pretty(&payload).map_err(|e| SlicerError::Io(e.to_string()))?;
        println!("{text}");
    } else {
        println!(
            "Nested {} part(s) on {} ({:.0}x{:.0}x{:.0} mm, margin {:.1} mm, spacing {:.1} mm) -> {} plate(s) in {:.1} ms",
            layout.total_parts,
            layout.machine,
            layout.bed_mm[0],
            layout.bed_mm[1],
            layout.bed_mm[2],
            layout.bed_margin_mm,
            layout.spacing_mm,
            layout.plate_count,
            elapsed_ms
        );
        for plate in &layout.plates {
            let gap_str = plate
                .min_part_gap_mm
                .map(|g| format!("{g:.2} mm"))
                .unwrap_or_else(|| "n/a".into());
            let material = plate
                .material
                .as_ref()
                .map_or(String::new(), |m| format!(" ({m})"));
            println!(
                "  Plate {}{material}: {} part(s) | cluster {:.1}x{:.1}x{:.1} mm | util {:.1}% | min gap {} | edge margin {:.2} mm | verified={}",
                plate.plate,
                plate.part_count,
                plate.cluster_size_mm[0],
                plate.cluster_size_mm[1],
                plate.cluster_size_mm[2],
                plate.bed_utilization_pct,
                gap_str,
                plate.min_edge_margin_mm,
                plate.overlap_verified
            );
            for p in &plate.parts {
                let (lo, hi) = p.bed_bounds_mm;
                let pose = match p.orientation {
                    Orientation::AsPlaced => String::new(),
                    o => format!("{}, then ", o.label()),
                };
                println!(
                    "    - {} ({pose}rot {} deg): X [{:.2}, {:.2}] Y [{:.2}, {:.2}] Z [0.00, {:.2}] mm",
                    p.instance_id, p.rotation_z_deg, lo[0], hi[0], lo[1], hi[1], hi[2]
                );
            }
        }
        if !layout.skipped_non_printable.is_empty() {
            println!(
                "  Skipped {} non-printable item(s): {}",
                layout.skipped_non_printable.len(),
                layout
                    .skipped_non_printable
                    .iter()
                    .map(|s| format!("{} ({})", s.name, s.reason))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        for ov in &layout.overflow {
            eprintln!("error: overflow '{}': {}", ov.instance_id, ov.reason);
        }
    }
    Ok(passed)
}

/// Shared entry point for the standalone slicer and the unified Ink runtime.
pub fn run_cli(args: &[String]) -> i32 {
    let action = args.first().map(String::as_str).unwrap_or_default();
    let rest = args.get(1..).unwrap_or_default();
    let result = match action {
        "fit" => fit(rest),
        "nest" => nest(rest),
        "slice" => {
            let mut native = rest.to_vec();
            native.push("--verify".into());
            run(&native)
        }
        // Legacy standalone syntax: ink-slicer print slice FILE --printer ID.
        "print" => return crate::print_server::client::main(rest),
        "print-server" => return crate::print_server::serve(rest),
        "print-bridge" => return crate::print_server::bridge(rest),
        action if crate::print_server::client::answers(action) => {
            return crate::print_server::client::main(args);
        }
        _ if args.iter().any(|a| a == "-h" || a == "--help") => {
            println!("{}\n{}", args::USAGE, args::PHOTO_IMPORT);
            Ok(true)
        }
        _ => run(args),
    };
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("error: {e}");
            let code = match e {
                SlicerError::InvalidConfig(_) | SlicerError::InkLoad(_) | SlicerError::Io(_) => 2,
                _ => 1,
            };
            if action == "fit" || args.iter().any(|a| a == "--json") {
                println!(
                    "{}",
                    serde_json::json!({"passed": false, "exit_code": code, "error": e.to_string()})
                );
            }
            code
        }
    }
}

fn fit(args: &[String]) -> Result<bool, SlicerError> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", args::USAGE);
        return Ok(true);
    }
    let args::Command::Slice(opts) = args::parse(args)? else {
        return Err(SlicerError::InvalidConfig("fit needs an .ink file".into()));
    };
    let part = SupportScene::from_ink_file_oriented(
        &opts.input_path,
        opts.target.as_deref(),
        &opts.support_bodies,
        Orientation::AsPlaced,
        &opts.params,
    )?
    .part;
    let machine = &opts.config.machine;
    let offset = match part.placed_on_bed(machine) {
        Ok(placed) => Some(placed.bed_offset()),
        Err(SlicerError::ExceedsBuildVolume { .. }) => None,
        Err(e) => return Err(e),
    };
    let size = part.size_mm();
    let clearance_mm = [
        machine.bed_size_mm[0] - size[0],
        machine.bed_size_mm[1] - size[1],
        machine.bed_size_mm[2] - size[2],
    ];
    let qualification = BuiltInProfile::lookup(&machine.name).map(|p| p.qualification);
    println!(
        "{}",
        serde_json::json!({
            "passed": offset.is_some(),
            "sources": part.sources,
            "bed_fit": offset.is_some(),
            "machine": machine.name,
            "part_mm": size,
            "bed_mm": machine.bed_size_mm,
            "bed_origin_mm": machine.bed_origin_mm,
            "bed_offset_mm": offset,
            "clearance_mm": clearance_mm,
            "profile_qualification": qualification,
        })
    );
    Ok(offset.is_some())
}
