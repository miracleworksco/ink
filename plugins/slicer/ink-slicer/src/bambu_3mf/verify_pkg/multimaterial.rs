//! Multi-material / multi-nozzle Bambu `.gcode.3mf` metadata and per-slot verification.

use super::gcode_scan::verify_entries;
use super::{Bambu3mfExpectations, BambuMultiMaterial3mfVerification, MotionModal, find_param};
use crate::bambu_3mf::read_ink_3mf;
use crate::bambu_3mf::x2d_gcode::{PRINT_BODY_END, PRINT_BODY_START};
use crate::error::Result;
use crate::multimaterial::{
    HeaterAddressing, MmPlan, TOOLCHANGE_BLOCK_END, TOOLCHANGE_BLOCK_START,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn verify_multimaterial_3mf_with(
    bytes: &[u8],
    mm_plan: &MmPlan,
    exp: &Bambu3mfExpectations,
    verified_core: Option<&str>,
    scheduled: Option<super::Scheduled<'_>>,
) -> Result<BambuMultiMaterial3mfVerification> {
    let base_plan = &mm_plan.zones[0].stage1.plan;
    let mut agg_machine = base_plan.machine.clone();
    agg_machine.max_volumetric_flow_mm3_s = mm_plan
        .zones
        .iter()
        .map(|z| mm_plan.max_flow_for_slot(z.slot))
        .fold(agg_machine.max_volumetric_flow_mm3_s, f64::max);
    agg_machine.retraction_mm = mm_plan
        .zones
        .iter()
        .flat_map(|z| {
            [
                z.slot_profile.retraction_mm,
                z.slot_profile.park_retraction_mm,
            ]
        })
        .flatten()
        .fold(agg_machine.retraction_mm, f64::max);
    let expected_layers = mm_plan
        .layers
        .iter()
        .filter(|l| !l.order.is_empty() || l.tower)
        .count();

    let entries = read_ink_3mf(bytes)?;
    let mut base = verify_entries(
        &entries,
        &agg_machine,
        &base_plan.material,
        expected_layers,
        exp,
    )?;

    let entry = |name: &str| {
        entries
            .get(name)
            .and_then(|b| std::str::from_utf8(b).ok())
            .unwrap_or("")
    };
    let gcode = entry("Metadata/plate_1.gcode");
    if let Some(core) = verified_core {
        // The scheduler verifies every source line, including M400, and
        // separately checks inserted barriers and guarded heater windows.
        // Compare that exact source to the core, then bind the *complete*
        // scheduled stream to the G-code read back from this archive.
        let motion = if let Some(s) = &scheduled {
            if gcode != s.schedule.text || s.schedule.switches != mm_plan.tool_changes {
                return Err(crate::SlicerError::VerificationFailed(
                    "archived G-code differs from the verified heater schedule".into(),
                ));
            }
            s.source
        } else {
            gcode
        };
        super::compare_core(&mut base, motion, core);
    }
    let mut failures = base.failure_reasons.clone();

    let unique_slots: BTreeSet<usize> = mm_plan.zones.iter().map(|z| z.slot).collect();
    let expected_filament_slots = unique_slots.len();

    // 1. Verify slice_info.config multi-filament entries and switcher metadata.
    let slice_xml = entry("Metadata/slice_info.config");
    let slice_info_filament_count = slice_xml.matches("<filament ").count();
    if slice_info_filament_count != expected_filament_slots {
        failures.push(format!(
            "slice_info.config has {slice_info_filament_count} <filament> entries, expected {expected_filament_slots}"
        ));
    }
    let switcher = expected_filament_slots > 1 && exp.printer_model_id.as_deref() != Some("N10");
    if !slice_xml.contains(&format!(
        "key=\"has_filament_switcher\" value=\"{switcher}\""
    )) {
        failures.push("slice_info.config has incorrect has_filament_switcher".into());
    }
    let tc_needle = format!(
        "key=\"toolchange_count\" value=\"{}\"",
        mm_plan.tool_changes
    );
    if !slice_xml.contains(&tc_needle) {
        failures.push(format!("slice_info.config missing {tc_needle}"));
    }

    // 2. Verify project_settings.config multi-filament arrays, filament_map, & prime tower flag.
    let mut project_settings_filament_count = 0usize;
    let mut prime_tower_enabled_in_config = false;
    let mut filament_map: Vec<u32> = Vec::new();
    if let Some(proj_json) = entries
        .get("Metadata/project_settings.config")
        .and_then(|b| std::str::from_utf8(b).ok())
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(proj_json)
    {
        if exp.h3c_palette {
            let supports = mm_plan
                .zones
                .iter()
                .any(|z| crate::bambu_3mf::plan_uses_support(&z.stage1.plan));
            super::palette::check_plate(
                slice_xml,
                gcode,
                &v,
                &(0..expected_filament_slots)
                    .map(|s| mm_plan.nozzle_id_for_slot(s))
                    .collect::<Vec<_>>(),
                supports,
                &mut failures,
            );
            if !super::palette::layers_match(
                slice_xml,
                mm_plan.layers.iter().map(|l| l.order.as_slice()),
            ) {
                failures.push("H3C layer ranges or tools differ from plan".into());
            }
        }
        for arr_key in [
            "filament_type",
            "filament_colour",
            "nozzle_temperature",
            "filament_max_volumetric_speed",
            "filament_map",
            "filament_nozzle_map",
            "filament_ids",
        ] {
            let n = v
                .get(arr_key)
                .and_then(|x| x.as_array())
                .map_or(0, Vec::len);
            if arr_key == "filament_type" {
                project_settings_filament_count = n;
            }
            if n != expected_filament_slots {
                failures.push(format!(
                    "project_settings.config '{arr_key}' has {n} entries, expected {expected_filament_slots}"
                ));
            }
        }
        if let Some(arr) = v.get("filament_map").and_then(|x| x.as_array()) {
            for item in arr {
                let parsed = item
                    .as_str()
                    .and_then(|s| s.parse::<u32>().ok())
                    .or_else(|| item.as_u64().map(|u| u as u32));
                if let Some(m) = parsed {
                    filament_map.push(m);
                }
            }
        }
        for slot in 0..expected_filament_slots {
            let sp = mm_plan.slot_profile(slot);
            let expected_map = mm_plan.filament_map_id(slot);
            let group = mm_plan.nozzle_id_for_slot(slot);
            let filament = slice_xml
                .lines()
                .find(|l| {
                    l.trim_start()
                        .starts_with(&format!("<filament id=\"{}\" ", slot + 1))
                })
                .unwrap_or("");
            if v["filament_nozzle_map"][slot].as_str() != Some(group.to_string().as_str())
                || !filament.contains(&format!("group_id=\"{group}\""))
                || !slice_xml.contains(&format!(
                    "<nozzle id=\"{group}\" extruder_id=\"{expected_map}\" "
                ))
                || sp.tray_info_idx.as_ref().is_some_and(|id| {
                    v["filament_ids"][slot] != *id
                        || !filament.contains(&format!("tray_info_idx=\"{id}\""))
                })
                || sp.color_hex.as_ref().is_some_and(|color| {
                    v["filament_colour"][slot] != *color
                        || !filament.contains(&format!("color=\"{color}\""))
                })
            {
                failures.push(format!("filament or nozzle metadata mismatch for T{slot}"));
            }
            if filament_map.get(slot).copied() != Some(expected_map) {
                failures.push(format!(
                    "project_settings.config filament_map[{slot}] is {:?}, expected {expected_map}",
                    filament_map.get(slot)
                ));
            }
        }
        prime_tower_enabled_in_config =
            v.get("enable_prime_tower").and_then(|x| x.as_str()) == Some("1");
        if mm_plan.layers.iter().any(|l| l.tower) && !prime_tower_enabled_in_config {
            failures.push("project_settings.config enable_prime_tower != \"1\"".into());
        }
    } else {
        failures.push("Metadata/project_settings.config missing or invalid JSON".into());
    }

    // 3. Verify plate_1.json multi-filament colors and contiguous filament_ids 0..N-1.
    let mut plate_json_filament_count = 0usize;
    if let Some(plate_json) = entries
        .get("Metadata/plate_1.json")
        .and_then(|b| std::str::from_utf8(b).ok())
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(plate_json)
    {
        plate_json_filament_count = v
            .get("filament_colors")
            .and_then(|x| x.as_array())
            .map_or(0, Vec::len);
        if plate_json_filament_count != expected_filament_slots {
            failures.push(format!(
                "plate_1.json filament_colors has {plate_json_filament_count} entries, expected {expected_filament_slots}"
            ));
        }
        if v["first_extruder"] != mm_plan.initial_slot
            || unique_slots.iter().any(|&s| {
                mm_plan
                    .slot_profile(s)
                    .color_hex
                    .as_ref()
                    .is_some_and(|c| v["filament_colors"][s] != *c)
            })
        {
            failures.push("plate_1.json filament color or initial tool mismatch".into());
        }
        if let Some(ids) = v.get("filament_ids").and_then(|x| x.as_array()) {
            let parsed_ids: Vec<usize> = ids
                .iter()
                .filter_map(|x| x.as_u64().map(|u| u as usize))
                .collect();
            let expected_ids: Vec<usize> = (0..expected_filament_slots).collect();
            if parsed_ids != expected_ids {
                failures.push(format!(
                    "plate_1.json filament_ids {parsed_ids:?} does not match contiguous {expected_ids:?}"
                ));
            }
        } else {
            failures.push("plate_1.json missing filament_ids".into());
        }
    } else {
        failures.push("Metadata/plate_1.json missing or invalid JSON".into());
    }

    // 4. Independently verify executable T{n}, heater temps, per-slot reach, flow, and shutoff.
    let tools = mm_plan.tool_sequence();
    let seq = serde_json::from_str::<serde_json::Value>(entry("Metadata/filament_sequence.json"))
        .unwrap_or_default();
    if seq["plate_1"]["sequence"]
        != serde_json::json!(tools.iter().map(|s| s + 1).collect::<Vec<_>>())
        || seq["plate_1"]["nozzle_sequence"]
            != serde_json::json!(
                tools
                    .iter()
                    .map(|&s| mm_plan.nozzle_id_for_slot(s))
                    .collect::<Vec<_>>()
            )
    {
        failures.push("filament_sequence.json does not match the planned changes".into());
    }
    let mut actual_tools = vec![mm_plan.initial_slot];
    let palette = exp.printer_model_id.as_deref() == Some("N10")
        && mm_plan.zones.iter().all(|z| {
            z.slot_profile.filament_settings_id.as_deref() == Some(crate::bambu_3mf::h3c::FILAMENT)
        });
    if palette
        && !palette_changes_match(gcode, &tools, |tool| {
            mm_plan
                .slot_profile(tool)
                .park_retraction_mm
                .unwrap_or_default()
        })
    {
        failures
            .push("H3C AMS change, nozzle selection, flush or retraction differs from plan".into());
    }
    let mut debt = BTreeMap::<usize, f64>::new();
    let mut phase = 0u8; // 0 = start, 1 = body, 2 = end
    let mut in_tc_block = false;
    let mut start_selected_slot: Option<usize> = None;
    let mut active_slot = mm_plan.initial_slot;
    let mut observed_toolchanges = 0usize;
    let mut switch_target = None;
    let mut invalid_slot_cmds = 0usize;
    let mut reach_violations = 0usize;
    let mut body_heater_temp_violations = 0usize;
    let mut unknown_heater_moves = 0;
    let mut layer_pos = 0usize;
    let mut seen_first_layer = false;
    let mut modal = MotionModal::new(0.0, 0.0, 0.0);
    let mut per_slot_max_flow_mm3_s: BTreeMap<usize, f64> = BTreeMap::new();
    let mut per_slot_flow_violations = 0usize;
    let mut end_global_hotend_off = false;
    let mut end_heaters_off: BTreeSet<usize> = BTreeSet::new();

    let needs_thermal = {
        let mut min_t = f64::INFINITY;
        let mut max_t = f64::NEG_INFINITY;
        let mut nozzles = BTreeSet::new();
        for z in &mm_plan.zones {
            let t = z.slot_profile.material.nozzle_temp_c;
            min_t = min_t.min(t);
            max_t = max_t.max(t);
            nozzles.insert(mm_plan.nozzle_id_for_slot(z.slot));
        }
        mm_plan.config.thermal_management
            || (max_t - min_t) > 1.0
            || (mm_plan.config.independent_extruders && nozzles.len() > 1)
    };

    let independent_heater_t = |slot: usize| -> Option<usize> {
        match mm_plan.heater_addressing() {
            HeaterAddressing::ActiveOnly => None,
            HeaterAddressing::BambuDualSwapped => filament_map
                .get(slot)
                .map(|&m| (m as usize) % 2)
                .or_else(|| mm_plan.heater_t_for_slot(slot)),
            HeaterAddressing::DirectToolIndex => filament_map
                .get(slot)
                .map(|&m| m.saturating_sub(1) as usize)
                .or_else(|| mm_plan.heater_t_for_slot(slot)),
        }
    };

    let mut targets = crate::multimaterial::Targets::new(mm_plan, independent_heater_t);
    let valid_slot_cmd = |slot: usize| -> bool {
        slot < slice_info_filament_count
            && filament_map.get(slot).copied() == Some(mm_plan.filament_map_id(slot))
    };

    for raw in gcode.lines() {
        let t = raw.trim();
        if t == PRINT_BODY_START {
            phase = 1;
            modal.abs_xyz = true;
            modal.rel_e = true;
            if let Some(s) = start_selected_slot {
                if s != mm_plan.initial_slot {
                    failures.push(format!(
                        "start G-code activated T{s}, expected initial_slot T{}",
                        mm_plan.initial_slot
                    ));
                }
                active_slot = s;
            } else if palette || mm_plan.initial_slot != 0 {
                failures.push(format!(
                    "start G-code did not emit initial T{}",
                    mm_plan.initial_slot
                ));
                active_slot = 0;
            } else {
                active_slot = 0;
            }
            continue;
        }
        if t == PRINT_BODY_END {
            phase = 2;
            in_tc_block = false;
            continue;
        }
        if phase == 1 && t.starts_with("; LAYER:") {
            if seen_first_layer {
                layer_pos += 1;
            } else {
                seen_first_layer = true;
            }
            continue;
        }
        if phase == 1 && t == TOOLCHANGE_BLOCK_START {
            switch_target = None;
            in_tc_block = true;
            continue;
        }
        if phase == 1 && t == TOOLCHANGE_BLOCK_END {
            in_tc_block = false;
            continue;
        }
        if t.is_empty() || t.starts_with(';') {
            continue;
        }
        let code = t.split(';').next().unwrap_or("").trim();
        let mut parts = code.split_whitespace();
        let Some(cmd) = parts.next() else { continue };
        let args: Vec<&str> = parts.collect();

        if scheduled.is_some() && in_tc_block && cmd == "M620.15" {
            switch_target = find_param(&args, 'C');
        }
        if phase <= 1
            && matches!(cmd, "M104" | "M109")
            && let Some(s) = find_param(&args, 'S')
        {
            let cur_slot = if phase == 0 {
                start_selected_slot.unwrap_or(mm_plan.initial_slot)
            } else {
                active_slot
            };
            if !targets.record(cur_slot, &args, s, phase == 0) {
                failures.push(format!("invalid heater address: {code}"));
            }
            continue;
        }

        if phase == 0 {
            if let Some(ts) = cmd.strip_prefix('T')
                && let Ok(slot) = ts.parse::<usize>()
                && slot <= 15
            {
                if !valid_slot_cmd(slot) {
                    invalid_slot_cmds += 1;
                }
                start_selected_slot = Some(slot);
            }
            continue;
        }

        if phase == 2 {
            if cmd == "M104" && find_param(&args, 'S') == Some(0.0) {
                let mut explicit_t = false;
                for tok in &args {
                    if let Some(ts) = tok.strip_prefix('T')
                        && let Ok(ht) = ts.parse::<usize>()
                    {
                        end_heaters_off.insert(ht);
                        explicit_t = true;
                    }
                }
                if !explicit_t {
                    end_global_hotend_off = true;
                }
            }
            continue;
        }

        // H3C unload sentinels belong to the end template only.
        if palette && cmd.starts_with('T') && !in_tc_block {
            invalid_slot_cmds += 1;
            continue;
        }
        // Phase 1 (print body): executable T{n} switches active_slot even inside TOOLCHANGE_BLOCK.
        if let Some(ts) = cmd.strip_prefix('T')
            && let Ok(slot) = ts.parse::<usize>()
            && slot <= 15
        {
            if !valid_slot_cmd(slot) {
                invalid_slot_cmds += 1;
            }
            if slot != active_slot {
                // A T selection alone and a commented VM109 never provide a
                // target. Only the verified stock H-1 change with a preceding
                // indexed preheat carries a print-temperature request.
                if let Some(s) = &scheduled {
                    let print = mm_plan.active_temp_for_slot(slot, layer_pos);
                    let preheat = if layer_pos == 0 {
                        print
                    } else {
                        print - s.schedule.delta
                    };
                    if !palette
                        || !in_tc_block
                        || !valid_slot_cmd(slot)
                        || targets.at(slot) != Some(preheat)
                        || switch_target.take() != Some(print)
                        || !targets.record(slot, &[], print, false)
                    {
                        failures.push(format!("incomplete H3C heater handoff to T{slot}"));
                    }
                }
                if let Some(park) = mm_plan.slot_profile(active_slot).park_retraction_mm
                    && (debt.get(&active_slot).copied().unwrap_or_default() - park).abs() > 1e-4
                {
                    failures.push(format!(
                        "T{active_slot} parked without retracting to {park} mm"
                    ));
                }
                observed_toolchanges += 1;
                actual_tools.push(slot);
                active_slot = slot;
            }
            continue;
        }
        if in_tc_block || modal.apply_modal(cmd, &args) || !matches!(cmd, "G0" | "G1" | "G2" | "G3")
        {
            continue;
        }
        let Ok(mv) = modal.decode(
            i64::from(cmd.as_bytes()[1] - b'0'),
            args.iter().copied(),
            in_tc_block,
        ) else {
            failures.push(format!("invalid motion: {code}"));
            continue;
        };
        if let Some(park) = mm_plan.slot_profile(active_slot).park_retraction_mm {
            let balance = debt.entry(active_slot).or_default();
            if mv.delta_e > 0. && !mv.has_xy {
                let travel = base_plan.machine.retraction_mm;
                let parked = (*balance - park).abs() < 1e-4
                    && (mv.delta_e - (park - travel)).abs() < 1e-4
                    && mm_plan.tower.contains([mv.nx, mv.ny], 1e-6);
                if !parked && (mv.delta_e > travel + 1e-4 || mv.delta_e > *balance + 1e-4) {
                    failures.push(format!("unmatched T{active_slot} recovery from retraction"));
                }
            }
            *balance = (*balance - mv.delta_e).max(0.);
        }
        let ((r_lo, r_hi), r_max_z) = mm_plan.effective_reach_for_slot(active_slot);
        if mv.has_xy
            && (mv.nx < r_lo[0] - 1e-3
                || mv.nx > r_hi[0] + 1e-3
                || mv.ny < r_lo[1] - 1e-3
                || mv.ny > r_hi[1] + 1e-3)
        {
            reach_violations += 1;
        }
        if mv.has_z && (mv.nz < -1e-3 || mv.nz > r_max_z + 1e-3) {
            reach_violations += 1;
        }
        let is_arc = matches!(cmd, "G2" | "G3");
        if cmd != "G0" && (mv.has_xy || is_arc) && mv.delta_e > 0.0 {
            if needs_thermal {
                let expected_t = mm_plan.active_temp_for_slot(active_slot, layer_pos);
                match targets.at(active_slot) {
                    Some(t) if (t - expected_t).abs() <= 5.0 => {}
                    None if active_slot != mm_plan.initial_slot
                        && mm_plan.heater_t_for_slot(active_slot).is_none()
                        && mm_plan.config.independent_extruders =>
                    {
                        unknown_heater_moves += 1;
                    }
                    _ => body_heater_temp_violations += 1,
                }
            }
            let (path_len, _) = modal.move_path_len(cmd, &mv);
            if path_len > 1e-5 {
                let slot_fil = mm_plan
                    .slot_profile(active_slot)
                    .material
                    .filament_area_mm2();
                let q = (modal.cur_feed / 60.0) * ((mv.delta_e * slot_fil) / path_len);
                let entry = per_slot_max_flow_mm3_s.entry(active_slot).or_insert(0.0);
                *entry = entry.max(q);
                if q > mm_plan.max_flow_for_slot(active_slot) * 1.005 {
                    per_slot_flow_violations += 1;
                }
            }
        }
        modal.commit_pos(&mv);
    }

    if actual_tools != tools {
        failures.push("archived T commands differ from planned tool order".into());
    }
    if observed_toolchanges != mm_plan.tool_changes {
        failures.push(format!(
            "packaged plate_1.gcode has {observed_toolchanges} executable T{{n}} toolchanges, expected {}",
            mm_plan.tool_changes
        ));
    }
    if invalid_slot_cmds > 0 {
        failures.push(format!(
            "{invalid_slot_cmds} executable T{{n}} commands reference out-of-range slots or mismatched filament_map entries"
        ));
    }
    if reach_violations > 0 {
        failures.push(format!(
            "{reach_violations} moves in packaged plate_1.gcode violated their active nozzle's reach/Z envelope"
        ));
    }
    if body_heater_temp_violations > 0 {
        failures.push(format!(
            "{body_heater_temp_violations} depositing moves in packaged plate_1.gcode ran with wrong active heater temperature (possible swapped T0/T1 heater mapping)"
        ));
    }
    if per_slot_flow_violations > 0 {
        failures.push(format!(
            "{per_slot_flow_violations} moves exceeded their active slot's volumetric flow ceiling"
        ));
    }
    if !end_global_hotend_off {
        let used_heaters: BTreeSet<usize> = mm_plan
            .zones
            .iter()
            .filter_map(|z| mm_plan.heater_t_for_slot(z.slot))
            .collect();
        if used_heaters.is_empty() {
            let n_nozzles = mm_plan.machine_nozzle_count();
            let all_physical_off =
                n_nozzles > 0 && (0..n_nozzles).all(|ht| end_heaters_off.contains(&ht));
            if !all_physical_off {
                failures
                    .push("end G-code missing global hotend shutoff (M104 S0 / M104 S0 G)".into());
            }
        } else {
            for ht in used_heaters {
                if !end_heaters_off.contains(&ht) {
                    failures.push(format!(
                        "end G-code missing hotend shutoff (M104 S0 T{ht} or global M104 S0) for used heater T{ht}"
                    ));
                }
            }
        }
    }

    Ok(BambuMultiMaterial3mfVerification {
        passed: failures.is_empty(),
        failure_reasons: failures,
        base,
        expected_filament_slots,
        slice_info_filament_count,
        project_settings_filament_count,
        plate_json_filament_count,
        unknown_heater_moves,
        observed_toolchanges,
        prime_tower_enabled_in_config,
        per_slot_max_flow_mm3_s,
        per_slot_flow_violations,
    })
}

// Studio fixed nozzle assignments use H-1. Inspect the selected tool in each
// command, since simply counting T commands misses a stale AMS or sensor target.
pub(in crate::bambu_3mf) fn palette_changes_match(
    gcode: &str,
    tools: &[usize],
    park: impl Fn(usize) -> f64,
) -> bool {
    let Some((start, _)) = gcode.split_once(PRINT_BODY_START) else {
        return false;
    };
    let Some(&initial) = tools.first() else {
        return false;
    };
    let expected_start = [
        format!("M620 S{initial}A"),
        format!("T{initial}"),
        format!("M621 S{initial}A"),
    ];
    let selection = start
        .lines()
        .map(|l| l.split(';').next().unwrap().trim())
        .filter(|l| {
            l.starts_with("M620 S")
                || l.starts_with('T')
                || l.starts_with("M621 S")
                || l.starts_with("M620.6 ")
        });
    let sensor = format!("M620.6 I{initial} H-1 W1");
    if !selection.eq(expected_start
        .iter()
        .chain(&expected_start)
        .chain([&sensor])
        .map(String::as_str))
    {
        return false;
    }
    let mut used = BTreeSet::from([tools[0]]);
    let mut blocks = gcode.split(TOOLCHANGE_BLOCK_START).skip(1);
    for (i, &tool) in tools.iter().enumerate().skip(1) {
        let Some((block, _)) = blocks
            .next()
            .and_then(|s| s.split_once(TOOLCHANGE_BLOCK_END))
        else {
            return false;
        };
        let retract = if used.insert(tool) { 0. } else { park(tool) };
        let select = format!("S{tool}A");
        let expected = [
            format!("M620 Q{}", i + 1),
            format!("M620 {select}"),
            format!("M620.11 P0 I{} E0", tools[i - 1]),
            format!("M620.11 K0 I{} R0", tools[i - 1]),
            format!("T{tool}"),
            format!("M620.10 R{retract}"),
            format!("M621 {select}"),
            format!("M620.6 I{tool} H-1 W1"),
            format!("M620 O{}", i + 1),
        ];
        let lines = block.lines().map(|l| l.split(';').next().unwrap().trim());
        let selection = lines.clone().filter(|l| {
            l.starts_with("M620 ")
                || l.starts_with('T')
                || l.starts_with("M620.10 R")
                || l.starts_with("M620.11 ")
                || l.starts_with("M621 ")
                || l.starts_with("M620.6 ")
        });
        if !selection.eq(expected) {
            return false;
        }
        let mut flush = lines.filter(|l| l.starts_with("M620.10 A"));
        for side in ["A0", "A1"] {
            let Some(line) = flush.next() else {
                return false;
            };
            let words: Vec<_> = line.split_whitespace().collect();
            if !words.contains(&side)
                || find_param(&words, 'L') != Some(0.)
                || find_param(&words, 'H') != Some(0.4)
            {
                return false;
            }
        }
        if flush.next().is_some() {
            return false;
        }
    }
    blocks.next().is_none()
}
