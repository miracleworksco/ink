//! Print-body translation (layer notifications, Bambu feature labels, fan index remapping),
//! core G-code inspection helpers, and built-in X2D bare-toolchange upgrading.

use super::{BambuFilamentEntry, PRINT_BODY_END, PRINT_BODY_START};
use crate::error::{Result, SlicerError};
use crate::multimaterial::MmPlan;
use crate::plan::{PathRole, PrintPlan};
use std::fmt::Write;

fn emit_progress(out: &mut String, updates: &mut &[(usize, u32, u64)], line: usize) {
    if let Some((&(index, pct, rem), rest)) = updates.split_first()
        && index == line
    {
        *updates = rest;
        let _ = writeln!(out, "M73 P{pct} R{rem}");
    }
}

pub(super) fn emit_bambu_print_body<F>(
    out: &mut String,
    plan: &PrintPlan,
    checkpoints: &[(usize, u32, u64)],
    verified_core_gcode: &str,
    controls: Option<&crate::bambu_3mf::h3c::cycle::Controls>,
    mut on_layer_change: F,
) -> Result<()>
where
    F: FnMut(&mut String, usize, f64) -> Result<()>,
{
    let _ = writeln!(out, "{PRINT_BODY_START}");
    let body_lines = extract_core_body_lines(verified_core_gcode)?;
    let exposures = controls
        .map(|_| crate::bambu_3mf::h3c::cycle::exposures(&body_lines))
        .transpose()?
        .unwrap_or_default();
    let mut emitted_layer_idx = 0usize;
    let mut part_fan = 0;
    let mut recovery_pending = false;
    let mut pending_start = None;
    let mut object_open = false;
    let mut layer_settings = plan.settings.clone();

    let mut updates = checkpoints;

    for (line, raw) in body_lines.into_iter().enumerate() {
        emit_progress(out, &mut updates, line);
        let trimmed = raw.trim();
        if let Some(z) = pending_start.take() {
            if !trimmed.starts_with("G1 E-") {
                return Err(SlicerError::InvalidConfig(
                    "H3C missing initial retract".into(),
                ));
            }
            writeln!(out, "{raw}").unwrap();
            on_layer_change(out, 0, z)?;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("; LAYER:") {
            if object_open {
                let _ = writeln!(out, "; stop printing object, unique label id: 1");
                if controls.is_none() {
                    let _ = writeln!(out, "M625");
                }
            }
            let idx = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            layer_settings = plan.settings.for_layer(idx);

            let (z_mm, lh_mm) = plan.layers.get(idx).map_or(
                (plan.settings.layer_height_mm, plan.settings.layer_height_mm),
                |l| (l.z_gcode_mm, l.layer_height_mm),
            );
            let _ = writeln!(out, "; CHANGE_LAYER");
            let _ = writeln!(out, "; Z_HEIGHT: {z_mm:.4}");
            let _ = writeln!(out, "; LAYER_HEIGHT: {lh_mm:.4}");
            if controls.is_some() && emitted_layer_idx == 0 {
                pending_start = Some(z_mm);
            } else {
                on_layer_change(out, emitted_layer_idx, z_mm)?;
            }
            emitted_layer_idx += 1;
            recovery_pending = controls.is_some() && emitted_layer_idx == 2;
            let _ = writeln!(out, "{raw}");
            let _ = writeln!(out, "; start printing object, unique label id: 1");
            if controls.is_none() {
                let _ = writeln!(out, "M624 AQAAAAAAAAA=");
            }
            object_open = true;
            continue;
        }

        // Studio enables recovery on the second layer, after any fan
        // changes and before the next move, even if the fan is unchanged.
        if recovery_pending
            && !trimmed.is_empty()
            && !trimmed.starts_with(';')
            && trimmed != "M107"
            && !trimmed.starts_with("M106 S")
        {
            out.push_str("M1003 S1\n");
            recovery_pending = false;
        }

        if let Some(rest) = trimmed.strip_prefix("; ROLE:") {
            let mut toks = rest.split_whitespace();
            let role_tok = toks.next().unwrap_or("");
            if let Some(role) = PathRole::from_label(role_tok) {
                let _ = writeln!(out, "; FEATURE: {}", bambu_feature_name(role));
                let width = match role {
                    PathRole::Support | PathRole::SupportInterface => toks
                        .find_map(|t| t.strip_prefix("W:")?.parse::<f64>().ok())
                        .or(plan.settings.support_width_mm)
                        .unwrap_or(plan.settings.inner_wall_width_mm),
                    PathRole::Bridge => plan.machine.nozzle_diameter_mm,
                    PathRole::InnerWall | PathRole::HoleInnerWall => {
                        layer_settings.inner_wall_width_mm
                    }
                    PathRole::BottomSkin | PathRole::TopSkin => layer_settings.skin_width_mm,
                    PathRole::InternalSolid => layer_settings
                        .internal_solid_width_mm
                        .unwrap_or(layer_settings.skin_width_mm),
                    PathRole::Infill => layer_settings.infill_width_mm,
                    _ => layer_settings.outer_wall_width_mm,
                };
                let _ = writeln!(out, "; LINE_WIDTH: {width:.2}");
            } else if role_tok == crate::nonplanar::NONPLANAR_ROLE
                || role_tok == crate::nonplanar::LEVELING_ROLE
            {
                let is_np = role_tok == crate::nonplanar::NONPLANAR_ROLE;
                let feature = if is_np {
                    "Top surface"
                } else {
                    "Internal solid infill"
                };
                let width = toks
                    .find_map(|t| t.strip_prefix("W:").and_then(|v| v.parse::<f64>().ok()))
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or_else(|| {
                        if is_np {
                            plan.settings.skin_width_mm
                        } else {
                            plan.settings
                                .internal_solid_width_mm
                                .unwrap_or(plan.settings.skin_width_mm)
                        }
                    });
                let _ = writeln!(out, "; FEATURE: {feature}");
                let _ = writeln!(out, "; LINE_WIDTH: {width:.2}");
            } else if role_tok == "PrimeTowerWall"
                || role_tok == "PrimeTowerSupport"
                || role_tok == "PrimeTowerPurge"
            {
                let _ = writeln!(out, "; FEATURE: Prime tower");
                let _ = writeln!(
                    out,
                    "; LINE_WIDTH: {:.2}",
                    toks.find_map(|t| t.strip_prefix("W:")?.parse::<f64>().ok())
                        .unwrap_or(plan.settings.outer_wall_width_mm)
                );
            }
            let _ = writeln!(out, "{raw}");
            continue;
        }

        if let Some(c) = controls {
            if trimmed == "; PALETTE_TOWER_START" {
                out.push_str("M220 B\nM220 S100\n");
                continue;
            } else if trimmed == "; PALETTE_TOWER_END" {
                out.push_str("M220 R\n");
                continue;
            } else if trimmed.starts_with("; TOOLCHANGE T") {
                writeln!(out, "M106 S{part_fan}").unwrap();
            } else if trimmed == "M107" || trimmed.starts_with("M106 S") {
                part_fan = if trimmed == "M107" {
                    0
                } else {
                    trimmed[6..]
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse().ok())
                        .ok_or_else(|| {
                            SlicerError::InvalidConfig("invalid H3C fan command".into())
                        })?
                };
                // Studio addresses the N10 part fan without P, then both auxiliaries.
                writeln!(out, "M106 S{part_fan}").unwrap();
                c.fans(out, emitted_layer_idx - 1);
                if recovery_pending {
                    out.push_str("M1003 S1\n");
                    recovery_pending = false;
                }
                continue;
            }
            if exposures.contains(&line) {
                writeln!(out, "{raw}").unwrap();
                c.inline_camera(out);
                continue;
            }
        }

        // Translate standard M106/M107 to Bambu's explicit P1 part-cooling fan index.
        if trimmed == "M107" || trimmed.starts_with("M107 ") || trimmed.starts_with("M107;") {
            let _ = writeln!(out, "M106 P1 S0");
            continue;
        }
        if let Some(after) = trimmed.strip_prefix("M106 ")
            && !after.contains('P')
        {
            let _ = writeln!(out, "M106 P1 {after}");
            continue;
        }

        let _ = writeln!(out, "{raw}");
    }
    if object_open {
        let _ = writeln!(out, "; stop printing object, unique label id: 1");
        if controls.is_none() {
            let _ = writeln!(out, "M625");
        }
    }
    let _ = writeln!(out, "{PRINT_BODY_END}");
    Ok(())
}

/// Upgrade bare `M620 S{n}A / T{n} / M621 S{n}A` toolchange sequences into the built-in Bambu Lab
/// X2D dual-nozzle toolchange macro (running `max_layer_z + 3.0` lift, waste-chute park & wipe,
/// `T{n} H-1`, `M628`/`M629`, temperature handover, and deterministic `G90`/`M83`/`M106`/`M204`
/// restore).
pub(in crate::bambu_3mf) fn upgrade_bare_x2d_toolchanges(
    mm_plan: &MmPlan,
    filaments: &[BambuFilamentEntry],
    core_gcode: &str,
    mut checkpoints: &[(usize, u32, u64)],
) -> Result<String> {
    let base = &mm_plan.zones[0].stage1.plan;
    let m = &base.machine;
    let z_feed = m.max_z_speed_mm_s * 60.0;
    let travel_feed = m.max_travel_speed_mm_s * 60.0;
    let mut out = String::with_capacity(core_gcode.len() + mm_plan.tool_changes * 768);

    let mut running_max_z = 0.0_f64;
    let mut cur_x = 0.5 * (mm_plan.tower.lo[0] + mm_plan.tower.hi[0]);
    let mut cur_y = 0.5 * (mm_plan.tower.lo[1] + mm_plan.tower.hi[1]);
    let mut cur_z = base.settings.layer_height_mm;
    let mut last_fan_pwm: u8 = 0;
    let mut last_accel = m.max_accel_mm_s2;
    let mut layer_pos = 0usize;
    let mut seen_first_layer = false;
    let mut cur_slot = mm_plan.initial_slot;
    let mut skip_bare_tc = false;
    let mut upgraded_count = 0usize;

    // The upgrade expands one tool selection into many lines. Anchor progress
    // to the original program before replacing any commands.
    let mut body_start = None;
    for (n, line) in core_gcode.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("; LAYER:") {
            body_start.get_or_insert(n);
        }
        if let Some(start) = body_start {
            emit_progress(&mut out, &mut checkpoints, n - start);
        }
        if skip_bare_tc {
            let code = trimmed.split(';').next().unwrap_or("").trim();
            let cmd = code.split_whitespace().next().unwrap_or("");
            let is_bare_tc_line = matches!(cmd, "M620" | "M621" | "M104" | "M109")
                || cmd
                    .strip_prefix('T')
                    .is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()));
            if is_bare_tc_line {
                continue;
            }
            skip_bare_tc = false;
        }

        if let Some(rest) = trimmed.strip_prefix("; TOOLCHANGE T")
            && let Ok(next_slot) = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .parse::<usize>()
        {
            let next_entry = filaments
                .iter()
                .find(|f| f.slot == next_slot)
                .ok_or_else(|| {
                    SlicerError::InvalidConfig(format!(
                        "toolchange targets unknown filament slot {next_slot}"
                    ))
                })?;
            let (_, prev_max_z) = mm_plan.effective_reach_for_slot(cur_slot);
            let (_, next_max_z) = mm_plan.effective_reach_for_slot(next_slot);
            let z_ceil = m.bed_size_mm[2].min(prev_max_z).min(next_max_z);
            let lift_z = running_max_z + 3.0;
            if lift_z > z_ceil + 1e-4 {
                return Err(SlicerError::InvalidGeometry(format!(
                    "X2D toolchange lift Z={lift_z:.2} mm exceeds nozzle/bed ceiling {z_ceil:.2} mm"
                )));
            }
            let prev_ht = mm_plan.heater_t_for_slot(cur_slot);
            let next_ht = mm_plan.heater_t_for_slot(next_slot);
            let next_temp = mm_plan.active_temp_for_slot(next_slot, layer_pos).round() as i32;
            let flush_vol = next_entry.max_volumetric_flow_mm3_s.min(21.0);
            let flush_feed = (flush_vol / 2.4053) * 60.0;

            let _ = write!(
                out,
                "{line}\n{}\nM620 S{next_slot}A B H-1\nM400\nM106 P1 S0\nG90\nM83\nG1 Z{lift_z:.3} F1200 ; safe +3mm lift above running max Z\nG1 Y256 F18000 ; park at waste chute\n",
                crate::multimaterial::TOOLCHANGE_BLOCK_START
            );
            if let (Some(p_ht), Some(n_ht)) = (prev_ht, next_ht)
                && p_ht != n_ht
            {
                let standby = mm_plan.standby_temp_for_slot(cur_slot).round() as i32;
                let _ = writeln!(out, "M104 S{standby} T{p_ht} ; standby previous nozzle");
                let _ = writeln!(out, "M104 S{next_temp} T{n_ht} ; heat next nozzle");
            } else if let Some(n_ht) = next_ht {
                let _ = writeln!(out, "M104 S{next_temp} T{n_ht}");
            } else {
                let _ = writeln!(out, "M104 S{next_temp}");
            }
            let _ = write!(
                out,
                "\
M620.10 A0 F{flush_feed:.2} H{d:.2} T{next_temp} P{next_temp} S1
M620.10 A1 F{flush_feed:.2} H{d:.2} T{next_temp} P{next_temp} S1
T{next_slot} H-1
M400
M1002 set_filament_type:{fil_type}
M628 S0
M629
M400
M621 S{next_slot}A B
",
                d = m.nozzle_diameter_mm,
                fil_type = next_entry.filament_type,
            );
            if let Some(n_ht) = next_ht {
                let _ = writeln!(out, "M109 S{next_temp} T{n_ht}");
            } else {
                let _ = writeln!(out, "M109 S{next_temp}");
            }
            let _ = write!(
                out,
                "\
G150.1 F8000 ; wipe nozzle
G150.3
G1 Y240 F18000 ; clear chute
{tc_end}
G90
M83
M106 P1 S{last_fan_pwm}
M204 S{last_accel:.0}
G0 X{cur_x:.4} Y{cur_y:.4} F{travel_feed:.1}
G1 Z{cur_z:.4} F{z_feed:.1}
",
                tc_end = crate::multimaterial::TOOLCHANGE_BLOCK_END,
            );

            cur_slot = next_slot;
            upgraded_count += 1;
            skip_bare_tc = true;
            continue;
        }

        if trimmed.starts_with("; LAYER:") {
            if seen_first_layer {
                layer_pos += 1;
            } else {
                seen_first_layer = true;
            }
            if let Some(lp) = mm_plan.layers.get(layer_pos) {
                running_max_z = running_max_z.max(lp.z_gcode_mm);
            }
        } else {
            let code = trimmed.split(';').next().unwrap_or("").trim();
            let mut parts = code.split_whitespace();
            if let Some(cmd) = parts.next() {
                match cmd {
                    "G0" | "G1" | "G2" | "G3" => {
                        for tok in parts {
                            if let Some(v) =
                                tok.strip_prefix('X').and_then(|s| s.parse::<f64>().ok())
                            {
                                cur_x = v;
                            } else if let Some(v) =
                                tok.strip_prefix('Y').and_then(|s| s.parse::<f64>().ok())
                            {
                                cur_y = v;
                            } else if let Some(v) =
                                tok.strip_prefix('Z').and_then(|s| s.parse::<f64>().ok())
                            {
                                cur_z = v;
                            }
                        }
                    }
                    "M106" => {
                        for tok in parts {
                            if let Some(v) =
                                tok.strip_prefix('S').and_then(|s| s.parse::<f64>().ok())
                            {
                                last_fan_pwm = v.round().clamp(0.0, 255.0) as u8;
                            }
                        }
                    }
                    "M107" => last_fan_pwm = 0,
                    "M204" => {
                        for tok in parts {
                            if let Some(v) =
                                tok.strip_prefix('S').and_then(|s| s.parse::<f64>().ok())
                            {
                                last_accel = v;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let _ = writeln!(out, "{line}");
    }

    if upgraded_count != mm_plan.tool_changes {
        return Err(SlicerError::InvalidConfig(format!(
            "upgraded {upgraded_count} X2D toolchange blocks, expected {}",
            mm_plan.tool_changes
        )));
    }
    Ok(out)
}

fn extract_core_body_lines(core_gcode: &str) -> Result<Vec<&str>> {
    let mut lines = Vec::new();
    let mut in_body = false;
    for line in core_gcode.lines() {
        let trimmed = line.trim();
        if !in_body {
            if trimmed.starts_with("; LAYER:") {
                in_body = true;
                lines.push(line);
            }
            continue;
        }
        if trimmed == "; END GCODE" || trimmed == PRINT_BODY_END {
            break;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return Err(SlicerError::InvalidConfig(
            "core G-code contains no sliced layers to package".into(),
        ));
    }
    Ok(lines)
}

pub(super) fn find_first_xy(core_gcode: &str) -> Option<(f64, f64)> {
    let mut in_body = false;
    for line in core_gcode.lines() {
        let trimmed = line.trim();
        if !in_body {
            if trimmed.starts_with("; LAYER:") {
                in_body = true;
            }
            continue;
        }
        let code = trimmed.split(';').next().unwrap_or("").trim();
        if !code.starts_with("G0 ") && !code.starts_with("G1 ") {
            continue;
        }
        let mut x = None;
        let mut y = None;
        for tok in code.split_whitespace().skip(1) {
            if let Some(v) = tok.strip_prefix('X') {
                x = v.parse::<f64>().ok();
            } else if let Some(v) = tok.strip_prefix('Y') {
                y = v.parse::<f64>().ok();
            }
        }
        if let (Some(x), Some(y)) = (x, y) {
            return Some((x, y));
        }
    }
    None
}

fn bambu_feature_name(role: PathRole) -> &'static str {
    match role {
        PathRole::OuterWall | PathRole::HoleOuterWall => "Outer wall",
        PathRole::InnerWall | PathRole::HoleInnerWall => "Inner wall",
        PathRole::ThinWall => "Gap infill",
        PathRole::BottomSkin => "Bottom surface",
        PathRole::InternalSolid => "Internal solid infill",
        PathRole::TopSkin => "Top surface",
        PathRole::Infill => "Sparse infill",
        PathRole::Support => "Support",
        PathRole::SupportInterface => "Support interface",
        PathRole::Travel => "Travel",
        PathRole::Bridge => "Bridge",
    }
}
