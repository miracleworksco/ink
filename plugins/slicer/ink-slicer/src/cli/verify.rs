use super::args::Options;
use crate::adaptive_z::{verify_adaptive_trace, verify_adaptive_with_physical};
use crate::nonplanar::{NonPlanarConfig, plan_volume_mm3, verify_nonplanar_trace};
use crate::seam::verify_scarf_trace_with_config;
use crate::supports::{SupportConfig, SupportPlan, SupportScene, verify_supports_trace};
use crate::verify::{
    Advisory, Beside, Gate, VerificationReport, adaptive_fixed_width_gate,
    adaptive_variable_width_gate, gated_json, labelled, paired_json, part_gate,
    variable_width_gate,
};
use crate::{SliceStage1, SlicerError};

/// Show the gate for variable walls and whenever there is advice to explain.
fn print_gate(quiet: bool, variable: bool, gate: &Gate, origin: &str) {
    print_advice(quiet, variable, gate.scope, origin, &gate.advisory(origin));
}

pub(super) fn print_advice(
    quiet: bool,
    variable: bool,
    scope: &str,
    origin: &str,
    advice: &[Advisory],
) {
    if quiet || (!variable && advice.is_empty()) {
        return;
    }
    println!("Verify gate ({origin}): {scope}");
    for advice in advice {
        println!(
            "Verify advisory ({origin}, {}): {}",
            advice.scope,
            advice.reasons.join("; ")
        );
    }
}

/// The part line every planar mode prints: walls, corners, holes and flow against the SDF.
pub(super) fn print_part(passed: bool, v: &VerificationReport) {
    println!(
        "Verify: passed={} | outer max/mean={:.5}/{:.5} mm | corner max={:.5} mm | hole max={:.5} mm | flow max={:.2}/{:.2} mm3/s (violations={})",
        passed,
        v.outer_wall_max_error_mm,
        v.outer_wall_mean_error_mm,
        v.sharp_corner_max_error_mm,
        v.hole_max_error_mm,
        v.max_observed_flow_mm3_s,
        v.max_allowed_flow_mm3_s,
        v.flow_violations
    );
}

fn to_json<T: serde::Serialize>(v: &T) -> Result<serde_json::Value, SlicerError> {
    serde_json::to_value(v).map_err(|e| SlicerError::Io(e.to_string()))
}

/// Run the mode-appropriate independent verifier on the emitted G-code.
///
/// Returns the verification JSON plus the verification failure (if any); `Err` is reserved for
/// verifier errors that abort the run.
pub(super) fn verify(
    scene: &SupportScene,
    opts: &Options,
    trace: &crate::program::reader::Program,
    stage1: &SliceStage1,
    nonplanar_ctx: Option<(Option<String>, Vec<NonPlanarConfig>)>,
    support_ctx: Option<(SupportPlan, SupportConfig)>,
) -> Result<(Option<serde_json::Value>, Option<SlicerError>), SlicerError> {
    let sdf = &scene.part;
    let arachne = opts.arachne;
    let json_stdout = opts.json_stdout;
    let toolhead = &opts.toolhead;

    let verify_json: Option<serde_json::Value>;
    let mut verify_err: Option<SlicerError> = None;

    if let Some((planar_gcode, configs)) = nonplanar_ctx {
        if configs.len() > 1 {
            let (surfaces, planar, substrate) =
                NonPlanarConfig::verify_schedule(trace, sdf, &stage1.plan, toolhead, &configs)?;
            let supports = support_ctx
                .map(|(plan, cfg)| {
                    verify_supports_trace(
                        &substrate,
                        scene,
                        &stage1.plan,
                        &stage1.report,
                        &plan,
                        &cfg,
                    )
                })
                .transpose()?;
            let mut failures = surfaces
                .iter()
                .flat_map(|v| v.failure_reasons.clone())
                .collect::<Vec<_>>();
            failures.extend_from_slice(&planar.failure_reasons);
            if let Some(s) = &supports {
                failures.extend_from_slice(&s.failure_reasons)
            }
            let passed = planar.passed
                && surfaces.iter().all(|v| v.passed)
                && supports.as_ref().is_none_or(|v| v.passed);
            let value = serde_json::json!({"passed":passed,"surfaces":surfaces,"planar":planar,"supports":supports,"failure_reasons":failures});
            return Ok((
                Some(value),
                (!passed).then(|| SlicerError::VerificationFailed(failures.join("; "))),
            ));
        }
        let np_cfg = &configs[0];
        let (v, v_planar) = verify_nonplanar_trace(
            trace,
            planar_gcode.as_deref(),
            sdf,
            &stage1.plan,
            toolhead,
            np_cfg,
        )?;
        let planar_ok = v_planar.passed;
        let v_sup = support_ctx
            .map(|(sup_plan, sup_cfg)| {
                verify_supports_trace(
                    trace,
                    scene,
                    &stage1.plan,
                    &stage1.report,
                    &sup_plan,
                    &sup_cfg,
                )
            })
            .transpose()?;
        let supports_ok = v_sup.as_ref().is_none_or(|vs| vs.passed);
        let all_passed = v.passed && planar_ok && supports_ok;
        if !json_stdout {
            println!(
                "Verify nonplanar: passed={} (skin={}, planar={}) | surface rms={:.5} mm | toolhead collisions={} | flow violations={} (planar={}) | z_hop_violations={}",
                all_passed,
                v.passed,
                planar_ok,
                v.rms_surface_error_mm,
                v.toolhead_collisions,
                v.flow_violations,
                v_planar.flow_violations,
                v_planar.z_hop_violations
            );
            if let Some(vs) = &v_sup {
                println!(
                    "Verify supports: passed={} | covered={}/{} | part penetrations={} | unanchored={}",
                    vs.passed,
                    vs.covered_targets,
                    vs.target_count,
                    vs.part_penetrations,
                    vs.unanchored_samples
                );
            }
        }
        // `passed` covers the skin, the planar body and the supports: so do the reasons.
        let mut reasons = v.failure_reasons.clone();
        if !planar_ok {
            reasons.extend(labelled("planar", &v_planar.failure_reasons));
        }
        if let Some(vs) = v_sup.as_ref().filter(|vs| !vs.passed) {
            reasons.extend(labelled("supports", &vs.failure_reasons));
        }
        if !all_passed && reasons.is_empty() {
            reasons.push("nonplanar verification failed".into());
        }
        let mut val = to_json(&v)?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("passed".into(), serde_json::json!(all_passed));
            obj.insert("failure_reasons".into(), serde_json::json!(reasons));
            obj.insert(
                "planar_physical_passed".into(),
                serde_json::json!(planar_ok),
            );
            obj.insert(
                "planar_flow_violations".into(),
                serde_json::json!(v_planar.flow_violations),
            );
            obj.insert(
                "planar_z_hop_violations".into(),
                serde_json::json!(v_planar.z_hop_violations),
            );
            obj.insert("planar".into(), serde_json::json!(v_planar));
            if !planar_ok {
                obj.insert(
                    "planar_physical_failure_reasons".into(),
                    serde_json::json!(v_planar.failure_reasons),
                );
            }
            if let Some(vs) = &v_sup {
                obj.insert("nonplanar_passed".into(), serde_json::json!(v.passed));
                obj.insert("supports_passed".into(), serde_json::json!(vs.passed));
                obj.insert(
                    "supports".into(),
                    serde_json::to_value(vs).map_err(|e| SlicerError::Io(e.to_string()))?,
                );
            }
        }
        verify_json = Some(val);
        if !all_passed {
            if let Err(e) = v.into_result() {
                verify_err = Some(e);
            } else if let Some(Err(e)) = v_sup.map(|vs| vs.into_result()) {
                verify_err = Some(e);
            } else {
                verify_err = Some(SlicerError::VerificationFailed(format!(
                    "nonplanar planar-body verification failed: {:?}",
                    v_planar.failure_reasons
                )));
            }
        }
    } else if let Some((sup_plan, sup_cfg)) = support_ctx {
        let v_part = crate::verify::verify_trace(
            trace,
            sdf,
            &stage1.plan,
            plan_volume_mm3(&stage1.plan),
        )?;
        let v_sup = verify_supports_trace(
            trace,
            scene,
            &stage1.plan,
            &stage1.report,
            &sup_plan,
            &sup_cfg,
        )?;
        let gate = part_gate(&v_part, arachne);
        let part_passed = gate.passed;
        let both_passed = part_passed && v_sup.passed;
        if !json_stdout {
            println!(
                "Verify supports: passed={} (part={}, supports={}) | covered={}/{} | part penetrations={} | unanchored={}",
                both_passed,
                part_passed,
                v_sup.passed,
                v_sup.covered_targets,
                v_sup.target_count,
                v_sup.part_penetrations,
                v_sup.unanchored_samples
            );
        }
        print_gate(json_stdout, arachne, &gate, "supports part");
        verify_json = Some(paired_json(
            &v_part,
            &gate,
            "supports part",
            Beside {
                key: "supports",
                origin: "supports",
                passed: v_sup.passed,
                failures: &v_sup.failure_reasons,
                report: to_json(&v_sup)?,
            },
        )?);
        if !part_passed {
            if arachne {
                verify_err = gate.error("physical checks");
            } else if let Err(e) = v_part.into_result() {
                verify_err = Some(e);
            }
        } else if let Err(e) = v_sup.into_result() {
            verify_err = Some(e);
        }
    } else if opts.adaptive {
        // As in adaptive_slice_and_verify, use the plan's geometry. Heights and
        // motion come from the trace, independently of projected preview speeds.
        let (v, gate, arachne_phys_failures) = if arachne {
            let (v, physical) = verify_adaptive_with_physical(trace, sdf, &stage1.plan)?;
            let gate = adaptive_variable_width_gate(&v, &physical);
            (v, gate, variable_width_gate(&physical).failures)
        } else {
            let v = verify_adaptive_trace(trace, sdf, &stage1.plan)?;
            let gate = adaptive_fixed_width_gate(&v);
            (v, gate, Vec::new())
        };
        let adaptive_passed = gate.passed;
        if !json_stdout {
            println!(
                "Verify adaptive: passed={} | outer max={:.5} mm | layers={} ({:.3}..{:.3} mm) | flow violations={}",
                adaptive_passed,
                v.outer_wall_max_error_mm,
                v.parsed_layer_count,
                v.min_layer_height_mm,
                v.max_layer_height_mm,
                v.flow_violations
            );
        }
        print_gate(json_stdout, arachne, &gate, "adaptive");
        let mut val = gated_json(&v, &gate, "adaptive")?;
        if !arachne_phys_failures.is_empty()
            && let Some(obj) = val.as_object_mut()
        {
            obj.insert(
                "physical_failure_reasons".into(),
                serde_json::json!(arachne_phys_failures),
            );
        }
        verify_json = Some(val);
        if !adaptive_passed {
            if arachne {
                verify_err = gate.error("physical adaptive checks");
            } else if let Err(e) = v.into_result() {
                verify_err = Some(e);
            }
        }
    } else if let Some(scarf_cfg) = opts.scarf.as_ref() {
        let v = verify_scarf_trace_with_config(trace, &stage1.plan, scarf_cfg);
        let scarf_passed = v.z_ramps_ok
            && v.flow_violations == 0
            && v.max_volume_rel_error <= 0.005
            && v.missing_scarf_count == 0;
        // The same exact-SDF wall, hole, corner, flow, bed and volume checks as plain G-code;
        // ramps are booked at their layer's Z, so Z stays strictly monotonic outside them.
        let v_part = crate::verify::verify_trace(
            trace,
            sdf,
            &stage1.plan,
            plan_volume_mm3(&stage1.plan),
        )?;
        let gate = part_gate(&v_part, arachne);
        let part_passed = gate.passed;
        if !json_stdout {
            println!(
                "Verify scarf: {} seams | volume error max {:.4}% | z ramps ok={} | flow max={:.2} mm3/s (violations={})",
                v.scarf_count,
                v.max_volume_rel_error * 100.0,
                v.z_ramps_ok,
                v.max_observed_flow_mm3_s,
                v.flow_violations
            );
            print_part(part_passed, &v_part);
        }
        print_gate(json_stdout, arachne, &gate, "scarf part");
        let scarf_failures = if scarf_passed {
            Vec::new()
        } else {
            vec![format!(
                "scarf seam verification failed (z ramps ok={}, flow violations={}, volume error max {:.4}%)",
                v.z_ramps_ok,
                v.flow_violations,
                v.max_volume_rel_error * 100.0
            )]
        };
        verify_json = Some(paired_json(
            &v_part,
            &gate,
            "scarf part",
            Beside {
                key: "report",
                origin: "scarf",
                passed: scarf_passed,
                failures: &scarf_failures,
                report: to_json(&v)?,
            },
        )?);
        if !scarf_passed {
            verify_err = Some(SlicerError::VerificationFailed(
                "scarf seam verification failed".into(),
            ));
        } else if !part_passed {
            verify_err = gate.error("scarf G-code part verification");
        }
    } else {
        let v = crate::verify::verify_trace(
            trace,
            sdf,
            &stage1.plan,
            plan_volume_mm3(&stage1.plan),
        )?;
        let gate = part_gate(&v, arachne);
        let part_passed = gate.passed;
        if !json_stdout {
            print_part(part_passed, &v);
        }
        print_gate(json_stdout, arachne, &gate, "part");
        verify_json = Some(gated_json(&v, &gate, "part")?);
        if !part_passed {
            if arachne {
                verify_err = gate.error("physical checks");
            } else if let Err(e) = v.into_result() {
                verify_err = Some(e);
            }
        }
    }

    Ok((verify_json, verify_err))
}
