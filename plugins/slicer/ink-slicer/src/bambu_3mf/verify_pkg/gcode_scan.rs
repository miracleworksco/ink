//! Single-plate hardware-safety and kinematic/volumetric G-code scanner.

use super::archive::verify_archive_and_header;
use super::{Bambu3mfExpectations, Bambu3mfVerification, MotionModal, find_param, in_bed};
use crate::bambu_3mf::x2d_gcode::{PRINT_BODY_END, PRINT_BODY_START};
use crate::error::Result;
use crate::multimaterial::{TOOLCHANGE_BLOCK_END, TOOLCHANGE_BLOCK_START};
use crate::profile::{MachineSpec, MaterialSpec};
use crate::seam::ScarfRampGuard;
use std::collections::BTreeMap;

pub(super) fn verify_entries(
    entries: &BTreeMap<String, Vec<u8>>,
    machine: &MachineSpec,
    material: &MaterialSpec,
    expected_layers: usize,
    exp: &Bambu3mfExpectations,
) -> Result<Bambu3mfVerification> {
    let mut failures = Vec::new();
    let header = verify_archive_and_header(entries, exp, expected_layers, &mut failures);

    let gcode_bytes = entries
        .get("Metadata/plate_1.gcode")
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let gcode = std::str::from_utf8(gcode_bytes).unwrap_or("");
    if exp.expected_toolchange_blocks.unwrap_or(0) == 0
        && let Err(err) = super::super::thermal::check_single_body(gcode)
    {
        failures.push(err.to_string());
    }
    let total_gcode_lines = gcode.lines().count();
    let max_hop = header.max_hop;

    // Scan entire G-code for hardware safety invariants.
    let mut unexpanded_placeholders = 0usize;
    let mut max_nozzle_temp_c = 0.0f64;
    let mut max_bed_temp_c = 0.0f64;
    let mut max_chamber_temp_c = 0.0f64;

    let mut seen_start_marker = false;
    let mut seen_end_marker = false;
    let mut in_body = false;
    let mut in_tc_block = false;
    let mut tc_block_allowed_here = false;
    let mut tc_block_count = 0usize;
    let mut tc_block_violations = 0usize;
    let mut pos_xy_known = true;
    let mut pos_z_known = true;

    let mut has_g28 = false;
    let mut has_mesh_on = false;
    let mut last_g29_2_enabled: Option<bool> = None;
    let mut has_bed_level_probe = false;
    let mut has_z_trim = false;
    let mut has_ams_load = false;
    let mut has_prime_line = false;
    let mut has_wait_nozzle = false;
    let mut has_part_fan_p1 = false;
    let mut has_end_bed_off = false;
    let mut has_end_hotend_off = false;
    let mut has_end_t0_off = false;
    let mut has_end_t1_off = false;
    let mut has_end_motors_off = false;
    let mut has_end_motor_current_lowered = false;
    let mut has_dyn_flow_cali = false;
    let mut pa_overrides = 0usize;
    let mut body_pa_overrides = 0usize;

    // Print body kinematic & volumetric scan.
    let fil_area = material.filament_area_mm2();
    let q_max = machine.max_volumetric_flow_mm3_s;
    let bed_origin = machine.bed_origin_mm;
    let bed = machine.bed_size_mm;
    let mut modal = MotionModal::new(
        bed_origin[0] + 0.5 * bed[0],
        bed_origin[1] + 0.5 * bed[1],
        1.0,
    );
    // Recover the single-material body from the actual ZIP entry. Tool-change
    // macros also need park limits and per-slot state, using the same decoder.
    let trace = (!exp.allow_toolchange_blocks).then(|| {
        crate::program::reader::parse_plate(gcode, [modal.cur_x, modal.cur_y, modal.cur_z])
    });
    if let Some(reason) = trace.as_ref().and_then(|t| t.rejection()) {
        failures.push(reason);
    }
    let mut replay = trace.as_ref().into_iter().flat_map(|t| &t.moves).peekable();
    let mut prev_print_z: Option<f64> = None;
    let mut print_body_layers = 0usize;
    let mut print_body_moves = 0usize;
    let mut bed_bounds_ok = true;
    let mut monotonic_z_ok = true;
    let mut positive_e_ok = true;
    let mut invalid_arcs = 0usize;
    let mut flow_violations = 0usize;
    let mut max_observed_flow_mm3_s = 0.0f64;
    let mut scarf = ScarfRampGuard::default();
    let mut in_skin = false;
    let mut excursion = None;
    let mut nonplanar_skin_moves = 0usize;
    let mut layers_after_skin = 0usize;
    let max_retract_mm = machine.retraction_mm;
    let mut retracted = false;
    let mut hop_from: Option<f64> = None;
    let mut expect_layer_z = false;
    let mut in_wipe_retract = false;
    let mut wipe_violations = 0usize;
    let mut wipe_retract_e_sum = 0.0f64;
    let mut current_retract_e_total = 0.0f64;
    let mut z_hop_moves = 0usize;
    let mut max_z_hop_mm = 0.0f64;
    let mut z_hop_violations = 0usize;
    let mut mid_print_homing_moves = 0usize;

    for (line, raw) in gcode.lines().enumerate() {
        let trimmed = raw.trim();
        if in_body && let Some(c) = trimmed.strip_prefix(';') {
            let c = c.trim();
            // A block is cut off by anything but its own end.
            if c == "WIPE_RETRACT_END" {
                in_wipe_retract = false;
            } else if c == "WIPE_RETRACT"
                || c.starts_with("ROLE:")
                || c.starts_with("LAYER:")
                || c.starts_with("SCARF_")
                || c.starts_with("NONPLANAR_SKIN")
                || c == "END GCODE"
            {
                wipe_violations += usize::from(std::mem::take(&mut in_wipe_retract));
            }
            if c == "BEGIN_INSERT" || c.starts_with("BEGIN_CURVE ") {
                if excursion
                    .replace((modal.cur_x, modal.cur_y, modal.cur_z))
                    .is_some()
                {
                    failures.push("nested excursion".into())
                }
            } else if c == "END_INSERT" || c == "END_CURVE" {
                if excursion.take() != Some((modal.cur_x, modal.cur_y, modal.cur_z)) {
                    failures.push("incomplete excursion".into())
                }
            } else if c == "END_SKIN" {
                if !in_skin {
                    failures.push("unexpected end of skin".into())
                }
                in_skin = false;
            }
            if c == "WIPE_RETRACT" {
                in_wipe_retract = true;
                wipe_retract_e_sum = 0.0;
            } else if c.starts_with("NONPLANAR_SKIN") {
                in_skin = true;
            } else if in_skin && c.starts_with("LAYER:") {
                layers_after_skin += 1;
            } else if !in_skin && c.starts_with("LAYER:") {
                expect_layer_z = true;
            }
            if !in_skin {
                scarf.comment(c, modal.cur_z);
            }
        }
        if trimmed == PRINT_BODY_START {
            seen_start_marker = true;
            in_body = true;
            modal.abs_xyz = true;
            modal.rel_e = true;
            pos_xy_known = true;
            pos_z_known = true;
            tc_block_allowed_here = false;
            continue;
        }
        if trimmed == PRINT_BODY_END {
            if in_tc_block {
                tc_block_violations += 1;
                in_tc_block = false;
            }
            seen_end_marker = true;
            in_body = false;
            tc_block_allowed_here = false;
            wipe_violations += usize::from(std::mem::take(&mut in_wipe_retract));
            continue;
        }
        if in_body && trimmed.starts_with("; TOOLCHANGE T") {
            if in_tc_block {
                tc_block_violations += 1;
            } else if exp.allow_toolchange_blocks {
                tc_block_allowed_here = true;
            }
            continue;
        }
        if in_body && (trimmed.starts_with("; LAYER:") || trimmed.starts_with("; PURGE_START")) {
            if in_tc_block {
                tc_block_violations += 1;
                in_tc_block = false;
            }
            tc_block_allowed_here = false;
        }
        if trimmed == TOOLCHANGE_BLOCK_START {
            if !exp.allow_toolchange_blocks || !in_body || in_tc_block || !tc_block_allowed_here {
                tc_block_violations += 1;
            } else {
                in_tc_block = true;
                tc_block_allowed_here = false;
                tc_block_count += 1;
            }
            continue;
        }
        if trimmed == TOOLCHANGE_BLOCK_END {
            if !exp.allow_toolchange_blocks || !in_tc_block {
                tc_block_violations += 1;
            } else {
                in_tc_block = false;
                pos_xy_known = false;
                pos_z_known = false;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        let code = trimmed.split(';').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if code.contains(['{', '}', '[', ']']) {
            unexpanded_placeholders += 1;
        }

        let mut parts = code.split_whitespace();
        let Some(cmd) = parts.next() else { continue };
        if in_body && !in_tc_block && cmd.starts_with(['T', 't']) {
            failures.push(format!("unscheduled tool selection in print body: {cmd}"));
        }
        let motion = matches!(cmd, "G0" | "G1" | "G2" | "G3");
        let args: Vec<&str> = if in_body && motion && trace.is_some() {
            Vec::new()
        } else {
            parts.collect()
        };

        // Check temperatures everywhere in the file.
        if matches!(cmd, "M104" | "M109")
            && let Some(s) = find_param(&args, 'S')
        {
            max_nozzle_temp_c = max_nozzle_temp_c.max(s);
            if cmd == "M109" && s >= 150.0 {
                has_wait_nozzle = true;
            }
            if cmd == "M104" && s == 0.0 && seen_end_marker {
                has_end_hotend_off = true;
                if args.contains(&"T0") {
                    has_end_t0_off = true;
                }
                if args.contains(&"T1") {
                    has_end_t1_off = true;
                }
            }
        }
        if matches!(cmd, "M140" | "M190")
            && let Some(s) = find_param(&args, 'S')
        {
            max_bed_temp_c = max_bed_temp_c.max(s);
            if cmd == "M140" && s == 0.0 && seen_end_marker {
                has_end_bed_off = true;
            }
        }
        if matches!(cmd, "M141" | "M191")
            && let Some(s) = find_param(&args, 'S')
        {
            max_chamber_temp_c = max_chamber_temp_c.max(s);
        }

        if cmd == "M900" {
            pa_overrides += 1;
            if in_body {
                body_pa_overrides += 1;
            }
        }
        if !seen_start_marker {
            if cmd == "M983.3" {
                has_dyn_flow_cali = true;
            }
            if cmd == "G28" {
                has_g28 = true;
            } else if cmd == "G29.2" {
                if args.contains(&"S1") {
                    last_g29_2_enabled = Some(true);
                    has_mesh_on = true;
                } else if args.contains(&"S0") {
                    last_g29_2_enabled = Some(false);
                }
            } else if cmd == "G29.1" {
                has_z_trim = true;
            } else if cmd == "G29" || cmd.starts_with("G29.") {
                has_bed_level_probe = true;
            } else if cmd == "M620" {
                has_ams_load = true;
            } else if cmd == "G130" {
                has_prime_line = true;
            }
        } else if seen_end_marker {
            if cmd == "M18" || cmd == "M84" {
                has_end_motors_off = true;
            } else if cmd == "M17"
                && args.iter().any(|tok| {
                    tok.strip_prefix('X')
                        .or_else(|| tok.strip_prefix('Y'))
                        .or_else(|| tok.strip_prefix('Z'))
                        .and_then(|s| s.parse::<f64>().ok())
                        .is_some_and(|v| v > 0.0 && v < 1.0)
                })
            {
                has_end_motor_current_lowered = true;
            }
        }

        if in_body && in_tc_block {
            let cmd_u = cmd.to_ascii_uppercase();
            if (cmd_u == "G28"
                || cmd_u == "G29"
                || cmd_u.starts_with("G29.")
                || cmd_u.starts_with("G38"))
                && cmd_u != "G387"
            {
                mid_print_homing_moves += 1;
                tc_block_violations += 1;
                continue;
            }
            if !modal.apply_modal(cmd, &args) && matches!(cmd, "G0" | "G1" | "G2" | "G3") {
                let Ok(mv) = modal.decode(
                    i64::from(cmd.as_bytes()[1] - b'0'),
                    args.iter().copied(),
                    in_tc_block,
                ) else {
                    failures.push(format!("invalid motion: {code}"));
                    continue;
                };
                if mv.has_z && (mv.nz < -1e-3 || mv.nz > bed[2] + 1e-3) {
                    bed_bounds_ok = false;
                }
                // Allow bed bounds plus Bambu park/chute clearance margin during toolchange.
                if mv.has_xy
                    && (mv.nx < bed_origin[0] - 10.0
                        || mv.nx > bed_origin[0] + bed[0] + 25.0
                        || mv.ny < bed_origin[1] - 10.0
                        || mv.ny > bed_origin[1] + bed[1] + 25.0)
                {
                    bed_bounds_ok = false;
                }
                if let Some((plo, phi)) = exp.part_xy_bounds {
                    let over_part = mv.nx > plo[0] + 0.2
                        && mv.nx < phi[0] - 0.2
                        && mv.ny > plo[1] + 0.2
                        && mv.ny < phi[1] - 0.2;
                    if over_part {
                        if mv.delta_e > 1e-6 {
                            tc_block_violations += 1;
                        }
                        if (mv.has_xy || mv.has_z)
                            && let Some(pz) = prev_print_z
                            && mv.nz < pz + 0.05
                        {
                            tc_block_violations += 1;
                        }
                    }
                }
                modal.commit_pos(&mv);
            }
        } else if in_body {
            if cmd == "M106" && args.contains(&"P1") {
                has_part_fan_p1 = true;
            }
            let cmd_u = cmd.to_ascii_uppercase();
            if cmd_u == "G28"
                || cmd_u == "G29"
                || cmd_u.starts_with("G29.")
                || cmd_u.starts_with("G38")
            {
                mid_print_homing_moves += 1;
                continue;
            }
            if !motion {
                if trace.is_none() {
                    modal.apply_modal(cmd, &args);
                }
                continue;
            }
            tc_block_allowed_here = false;
            let mv = if trace.is_some() {
                let Some(m) = replay.next_if(|m| m.line == line) else {
                    failures.push(format!("unreadable motion: {code}"));
                    continue;
                };
                modal.cur_feed = m.feed_mm_min;
                m.into()
            } else {
                let Ok(mv) = modal.decode(
                    i64::from(cmd.as_bytes()[1] - b'0'),
                    args.iter().copied(),
                    false,
                ) else {
                    failures.push(format!("invalid motion: {code}"));
                    continue;
                };
                mv
            };
            if !modal.abs_xyz && ((mv.has_xy && !pos_xy_known) || (mv.has_z && !pos_z_known)) {
                tc_block_violations += 1;
            }
            if modal.abs_xyz && mv.has_x && mv.has_y {
                pos_xy_known = true;
            }
            if modal.abs_xyz && mv.has_z {
                pos_z_known = true;
            }
            let is_arc = matches!(cmd, "G2" | "G3");
            let moving = mv.has_xy || mv.has_z || is_arc;
            if cmd == "G0" {
                if mv.has_e {
                    positive_e_ok = false;
                }
                wipe_violations += usize::from(std::mem::take(&mut in_wipe_retract));
            }
            if in_wipe_retract && mv.has_z && !in_skin {
                wipe_violations += 1;
            }
            if moving && !in_bed([mv.nx, mv.ny, mv.nz], bed_origin, bed) {
                bed_bounds_ok = false;
            }
            let depositing = cmd != "G0" && (mv.has_xy || is_arc) && mv.delta_e > 0.0;
            if depositing && (!pos_xy_known || !pos_z_known) {
                tc_block_violations += 1;
            }
            let booked_z = if in_skin {
                mv.nz
            } else {
                scarf.motion(mv.nz, depositing)
            };
            if in_wipe_retract && mv.delta_e > 1e-9 {
                positive_e_ok = false;
            }
            if depositing {
                if !in_skin {
                    if hop_from.take().is_some() {
                        z_hop_violations += 1;
                    }
                    expect_layer_z = false;
                }
                retracted = false;
                in_wipe_retract = false;
                current_retract_e_total = 0.0;
            } else {
                if mv.delta_e < -1e-9 {
                    retracted = true;
                    if !moving {
                        current_retract_e_total += -mv.delta_e;
                    }
                } else if mv.delta_e > 1e-9 {
                    if !in_skin && hop_from.is_some() {
                        z_hop_violations += 1;
                    }
                    if !moving && mv.delta_e > max_retract_mm + 0.1 {
                        positive_e_ok = false;
                    }
                    retracted = false;
                    in_wipe_retract = false;
                    current_retract_e_total = 0.0;
                }
                if mv.has_z && !in_skin && excursion.is_none() && !scarf.in_ramp() {
                    let is_layer_change = if !mv.has_xy {
                        std::mem::take(&mut expect_layer_z)
                    } else {
                        false
                    };
                    if let Some(layer_z) = prev_print_z {
                        let below_layer = mv.nz < layer_z - 1e-6;
                        if below_layer {
                            z_hop_violations += 1;
                        }
                        let lift = match hop_from {
                            Some(z0) if mv.nz <= z0 + 1e-6 => {
                                if mv.nz < z0 - 1e-6 && !below_layer {
                                    z_hop_violations += 1;
                                }
                                hop_from = None;
                                None
                            }
                            Some(z0) => Some(mv.nz - z0),
                            None if mv.nz < modal.cur_z - 1e-6 => {
                                if !below_layer {
                                    z_hop_violations += 1;
                                }
                                monotonic_z_ok = false;
                                None
                            }
                            None if is_layer_change && mv.nz > modal.cur_z + 1e-6 => None,
                            None if retracted && mv.nz > modal.cur_z + 1e-6 => {
                                hop_from = Some(modal.cur_z);
                                z_hop_moves += 1;
                                Some(mv.nz - modal.cur_z)
                            }
                            None if mv.has_xy && mv.nz > modal.cur_z + 1e-6 => {
                                z_hop_violations += 1;
                                None
                            }
                            None => None,
                        };
                        if let Some(h) = lift {
                            max_z_hop_mm = max_z_hop_mm.max(h);
                            if h > max_hop + 1e-4 {
                                z_hop_violations += 1;
                            }
                        }
                    }
                }
            }
            if cmd != "G0" && moving && mv.delta_e < -1e-6 {
                let mag = -mv.delta_e;
                wipe_retract_e_sum += mag;
                current_retract_e_total += mag;
                let legal = in_wipe_retract
                    && mv.has_z == in_skin
                    && hop_from.is_none()
                    && max_retract_mm > 0.0
                    && wipe_retract_e_sum <= max_retract_mm + 1e-3
                    && current_retract_e_total <= max_retract_mm + 1e-3;
                if !legal {
                    positive_e_ok = false;
                }
                if is_arc && !modal.move_path_len(cmd, &mv).1 {
                    invalid_arcs += 1;
                }
            }
            if depositing {
                print_body_moves += 1;
                if excursion.is_some() {
                    // Checked below for flow, without creating a planar layer.
                } else if in_skin {
                    nonplanar_skin_moves += 1;
                } else {
                    if let Some(pz) = prev_print_z {
                        if booked_z < pz - 1e-6 {
                            monotonic_z_ok = false;
                        }
                        if (booked_z - pz).abs() > 1e-4 {
                            print_body_layers += 1;
                        }
                    } else {
                        print_body_layers += 1;
                    }
                    prev_print_z = Some(booked_z);
                }

                let (path_len, arc_ok) = modal.move_path_len(cmd, &mv);
                if !arc_ok {
                    invalid_arcs += 1;
                }
                if path_len > 1e-6 {
                    let q = (modal.cur_feed / 60.0) * ((mv.delta_e * fil_area) / path_len);
                    max_observed_flow_mm3_s = max_observed_flow_mm3_s.max(q);
                    if q > q_max * 1.001 {
                        flow_violations += 1;
                    }
                }
            }
            modal.commit_pos(&mv);
        }
    }

    if replay.next().is_some() {
        failures.push("unconsumed print-body motion".into());
    }
    scarf.finish();
    if in_tc_block {
        tc_block_violations += 1;
    }
    if tc_block_violations > 0 {
        failures.push(format!(
            "{tc_block_violations} TOOLCHANGE_BLOCK safety/framing violations in packaged G-code"
        ));
    }
    if let Some(exp_tc) = exp.expected_toolchange_blocks
        && tc_block_count != exp_tc
    {
        failures.push(format!(
            "packaged plate_1.gcode has {tc_block_count} TOOLCHANGE_BLOCK sections, expected {exp_tc}"
        ));
    }
    if mid_print_homing_moves > 0 {
        failures.push(format!(
            "{mid_print_homing_moves} illegal mid-print homing/probing command(s) (G28/G29/G38) inside packaged print body"
        ));
    }
    if scarf.violations > 0 {
        failures.push(format!(
            "{} scarf ramp violations in packaged print body (ramp left its band above the layer below, descended, or was never closed at layer Z)",
            scarf.violations
        ));
    }
    if excursion.is_some() {
        failures.push("unterminated excursion".into())
    }
    if layers_after_skin > 0 {
        failures.push(format!(
            "{layers_after_skin} planar layers follow the non-planar skin marker without an END_SKIN transition"
        ));
    }
    if exp.x2d_builtin_macros {
        if pa_overrides > 0 {
            failures.push(format!(
                "{pa_overrides} M900 pressure-advance overrides: the X2D sets pressure advance from its own M983.3 dynamic flow calibration"
            ));
        }
    } else if body_pa_overrides > 0 {
        failures.push(format!(
            "{body_pa_overrides} M900 pressure-advance overrides inside the print body"
        ));
    }
    if unexpanded_placeholders > 0 {
        failures.push(format!(
            "{unexpanded_placeholders} unexpanded template placeholders found in G-code"
        ));
    }
    if max_nozzle_temp_c > exp.max_nozzle_temp_c || max_nozzle_temp_c < 150.0 {
        failures.push(format!(
            "max nozzle temperature {max_nozzle_temp_c:.1} C out of safe {} range [150, {:.0}] C",
            exp.printer_model, exp.max_nozzle_temp_c
        ));
    }
    if max_bed_temp_c > exp.max_bed_temp_c {
        failures.push(format!(
            "max bed temperature {max_bed_temp_c:.1} C exceeds safe {} limit {:.0} C",
            exp.printer_model, exp.max_bed_temp_c
        ));
    }
    if max_chamber_temp_c > exp.max_chamber_temp_c {
        failures.push(format!(
            "max chamber temperature {max_chamber_temp_c:.1} C exceeds safe {} limit {:.0} C",
            exp.printer_model, exp.max_chamber_temp_c
        ));
    }

    let mut safety_checks: Vec<(bool, &str)> = vec![
        (
            seen_start_marker && seen_end_marker,
            "print body start/end delimiters",
        ),
        (has_g28, "homing (G28) in start G-code"),
        (has_wait_nozzle, "nozzle temperature wait (M109)"),
        (
            has_end_bed_off,
            "bed heater shutoff (M140 S0) in end G-code",
        ),
        (
            has_end_motors_off || (!exp.x2d_builtin_macros && has_end_motor_current_lowered),
            "motor disable / idle current reduction (M18/M84/M17) in end G-code",
        ),
    ];
    if exp.h3c_palette && exp.expected_toolchange_blocks.is_some_and(|n| n > 0) {
        safety_checks.push((
            super::palette::fan_groups(gcode),
            "H3C part and auxiliary fan sequence",
        ));
    } else if exp.require_part_fan_p1 {
        safety_checks.push((has_part_fan_p1, "Bambu indexed part cooling fan (M106 P1)"));
    }
    if exp.require_dual_hotend_off {
        safety_checks.push((
            has_end_t0_off && has_end_t1_off,
            "both hotends shutoff (M104 S0 T0/T1)",
        ));
    } else {
        safety_checks.push((has_end_hotend_off, "hotend shutoff (M104 S0) in end G-code"));
    }
    if exp.x2d_builtin_macros {
        safety_checks.extend([
            (has_mesh_on, "bed-mesh compensation enable (G29.2 S1)"),
            (has_z_trim, "build-plate Z-trim (G29.1)"),
            (has_ams_load, "AMS/filament load macro (M620)"),
            (has_prime_line, "X2D nozzle load line (G130)"),
            (
                has_dyn_flow_cali,
                "dynamic flow / pressure-advance calibration (M983.3)",
            ),
        ]);
    } else {
        let mesh_active = last_g29_2_enabled.unwrap_or(has_bed_level_probe);
        safety_checks.push((
            mesh_active,
            "active bed-mesh compensation (final G29.2 S1 or G29 probe) in start G-code",
        ));
    }
    for (ok, desc) in safety_checks {
        if !ok {
            failures.push(format!(
                "missing required {} safety element: {desc}",
                exp.printer_model
            ));
        }
    }
    // An AMS travel lift once made a 0.60 mm plate report 3.60 mm. Compare
    // the two-decimal header to deposited layers, excluding toolchange motion.
    if exp.h3c_palette
        && let Some(z) = prev_print_z
    {
        let mut heights = gcode
            .lines()
            .take_while(|l| *l != "; HEADER_BLOCK_END")
            .filter_map(|l| l.strip_prefix("; max_z_height: "));
        let header = heights.next();
        if !header
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|v| (v - z).abs() <= 0.005 + 1e-6)
            || heights.next().is_some()
        {
            failures.push(format!(
                "H3C max_z_height must appear once and match the final layer {z}, found {}",
                header.unwrap_or("no value")
            ));
        }
    }
    if print_body_layers != expected_layers {
        failures.push(format!(
            "packaged print body has {print_body_layers} layers, expected {expected_layers}"
        ));
    }
    if print_body_moves == 0 {
        failures.push("packaged print body contains zero depositing moves".into());
    }
    if !bed_bounds_ok {
        failures.push("packaged print move exceeded X2D bed bounds".into());
    }
    if !monotonic_z_ok {
        failures.push("packaged print body layer Z is not monotonic".into());
    }
    if z_hop_violations > 0 {
        failures.push(format!(
            "{z_hop_violations} Z-hop violations in packaged print body (lift above the declared z_hop {max_hop:.3} mm, move below the layer, or extrusion while lifted)"
        ));
    }
    if !positive_e_ok {
        failures.push(
            "packaged print body contains negative extrusion on a printing move outside a wipe, extrusion inside one, or E on a rapid move"
                .into(),
        );
    }
    wipe_violations += usize::from(in_wipe_retract);
    if wipe_violations > 0 {
        failures.push(format!(
            "{wipe_violations} WIPE_RETRACT blocks in the packaged print body are cut off before their end or leave their layer"
        ));
    }
    if invalid_arcs > 0 {
        failures.push(format!(
            "{invalid_arcs} invalid G2/G3 arcs in packaged G-code"
        ));
    }
    if flow_violations > 0 {
        failures.push(format!(
            "{flow_violations} volumetric flow violations in packaged G-code (max {max_observed_flow_mm3_s:.3} > {q_max:.3} mm3/s)"
        ));
    }

    Ok(Bambu3mfVerification {
        passed: failures.is_empty(),
        failure_reasons: failures,
        zip_entry_count: entries.len(),
        md5_matches: header.md5_matches,
        gcode_md5: header.computed_md5,
        total_gcode_lines,
        print_body_layers,
        print_body_moves,
        max_nozzle_temp_c,
        max_bed_temp_c,
        max_chamber_temp_c,
        max_observed_flow_mm3_s,
        flow_violations,
        bed_bounds_ok,
        monotonic_z_ok,
        unexpanded_placeholders,
        scarf_ramps: scarf.ramps,
        nonplanar_skin_moves,
        body_matches_verified_core: None,
        z_hop_moves,
        max_z_hop_mm,
        z_hop_violations,
        wipe_violations,
    })
}
