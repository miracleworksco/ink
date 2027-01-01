//! Read the emitted G-code and check its modal, tool-change, thermal, and extrusion state.

use super::geometry::{Geometry, OuterPoint};
use super::{Extrusion, MmPlan, MmVerification};
use crate::multimaterial::ToolOrdering;
use crate::multimaterial::emit::{
    TOOLCHANGE_BLOCK_END, TOOLCHANGE_BLOCK_START, plan_needs_thermal_management,
};
use crate::multimaterial::plan::{TowerMove, classify_box_move};
use crate::plan::PrintPlan;
use std::collections::{BTreeMap, HashMap};

pub(super) struct Scan {
    pub(super) extrusion: Extrusion,
    pub(super) color_violations: usize,
    pub(super) backing_examples: Vec<String>,
    pub(super) outer_pts: Vec<OuterPoint>,
    pub(super) z_height_violations: usize,
    pub(super) bad_extrusion_moves: usize,
    pub(super) mid_print_homing_moves: usize,
    pub(super) tower_extrusions_after_last_change: usize,
    pub(super) tower_boundary_crossings: usize,
}

pub(super) fn scan_gcode(
    gcode: &str,
    plan: &MmPlan,
    base: &PrintPlan,
    mut geometry: Option<&mut Geometry<'_>>,
    v: &mut MmVerification,
) -> Scan {
    let mut color = super::color::ColorScan::new(plan);
    let m = &base.machine;
    let lh = base.settings.layer_height_mm;
    let tower = plan.tower;
    let (plo, phi) = base.bed_bounds_mm;
    let layer_z_by_idx: HashMap<usize, f64> = plan
        .layers
        .iter()
        .map(|l| (l.index, l.z_gcode_mm))
        .collect();
    let last_change_layer_idx: Option<usize> = plan
        .layers
        .iter()
        .rev()
        .find(|l| l.tool_changes > 0)
        .map(|l| l.index);
    let needs_thermal = plan_needs_thermal_management(plan);
    let max_slot_retract_mm = plan
        .zones
        .iter()
        .filter_map(|z| z.slot_profile.retraction_mm)
        .fold(m.retraction_mm, f64::max);

    let (mut x, mut y, mut z) = (0.0f64, 0.0f64, 0.0f64);
    let mut modal = crate::program::reader::MotionModal::new(x, y, z);
    let mut layer_z = 0.0f64;
    let mut layer_idx = 0usize;
    let mut tool = plan.initial_slot;
    let mut prev_tool = plan.initial_slot;
    let mut started = false;
    let mut in_purge = false;
    let mut in_tc_block = false;
    let mut tc_block_count = 0usize;
    let mut pending_tc_slot: Option<usize> = None;
    let mut tc_block_saw_target_tool = false;
    let mut retract_debt = [0.0_f64; 16];
    let mut pos_xy_known = true;
    let mut pos_z_known = true;
    let mut purge_e = 0.0;
    let mut purge_target = 0.0;
    let mut role = None;
    let mut max_dep_z = 0.0f64;
    // What the current run of low travel has passed over: the tower, the part.
    let mut low_path = [false; 2];
    let mut tower_extrusions_after_last_change = 0usize;
    let mut tower_boundary_crossings = 0usize;
    let mut targets = crate::multimaterial::Targets::new(plan, |s| plan.heater_t_for_slot(s));
    let mut layer_tool_seq: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut extrusion = Extrusion::new(v.per_tool_e_mm.len());
    let mut outer_pts = Vec::new();
    let mut seen_layer = false;
    let mut in_end_gcode = false;
    let mut in_scarf_ramp = false;
    let mut prev_layer_dep_z: Option<f64> = None;
    let mut z_height_violations = 0usize;
    let mut bad_extrusion_moves = 0usize;
    let mut mid_print_homing_moves = 0usize;

    for raw in gcode.lines() {
        let line = raw.trim();
        if line == TOOLCHANGE_BLOCK_START {
            if in_tc_block || pending_tc_slot.is_none() || !seen_layer {
                v.toolchange_block_violations += 1;
            }
            in_tc_block = true;
            tc_block_count += 1;
            tc_block_saw_target_tool = false;
            continue;
        }
        if line == TOOLCHANGE_BLOCK_END {
            if !in_tc_block {
                v.toolchange_block_violations += 1;
            } else {
                if !tc_block_saw_target_tool {
                    v.toolchange_block_violations += 1;
                }
                in_tc_block = false;
                pending_tc_slot = None;
                // Position is unknown after a vendor toolchange macro until explicit abs XYZ.
                pos_xy_known = false;
                pos_z_known = false;
            }
            continue;
        }
        if let Some(c) = line.strip_prefix(';') {
            let c = c.trim();
            if let Some(rest) = c.strip_prefix("LAYER:") {
                if in_tc_block {
                    v.toolchange_block_violations += 1;
                }
                seen_layer = true;
                if let Some(idx_s) = rest.split_whitespace().next()
                    && let Ok(li) = idx_s.parse::<usize>()
                {
                    layer_idx = li;
                }
                if let Some(zt) = rest.split_whitespace().find_map(|t| t.strip_prefix("Z:"))
                    && let Ok(zz) = zt.parse::<f64>()
                {
                    layer_z = zz;
                }
                if let Some(scan) = &mut color {
                    scan.region = None;
                    if layer_z_by_idx
                        .get(&layer_idx)
                        .is_none_or(|&z| (layer_z - z).abs() > 1e-4)
                    {
                        scan.violations += 1;
                    }
                }
            } else if let Some(rest) = c.strip_prefix("COLOR_REGION:")
                && let Some(scan) = &mut color
            {
                scan.region = rest.parse().ok();
            } else if let Some(rest) = c.strip_prefix("TOOLCHANGE T") {
                if in_tc_block {
                    v.toolchange_block_violations += 1;
                }
                pending_tc_slot = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<usize>().ok());
            } else if let Some(rest) = c.strip_prefix("PURGE_START") {
                if in_tc_block {
                    v.toolchange_block_violations += 1;
                }
                pending_tc_slot = None;
                in_purge = true;
                purge_e = 0.0;
                purge_target = rest
                    .split_whitespace()
                    .find_map(|t| t.strip_prefix("V:"))
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(0.0);
            } else if c.starts_with("PURGE_END") {
                in_purge = false;
                v.purges += 1;
                let fil = plan.slot_profile(tool).material.filament_area_mm2();
                let actual_vol = purge_e * fil;
                let planned_vol = plan.purge_volume_mm3(prev_tool, tool);
                let expected_vol = if planned_vol > 0.0 {
                    planned_vol
                } else {
                    purge_target
                };
                if expected_vol > 0.0 {
                    let err = (actual_vol - expected_vol).abs() / expected_vol;
                    v.max_purge_rel_error = v.max_purge_rel_error.max(err);
                    if purge_target > 0.0 && (purge_target - expected_vol).abs() > 1e-2 {
                        let comment_err = (purge_target - expected_vol).abs() / expected_vol;
                        v.max_purge_rel_error = v.max_purge_rel_error.max(comment_err);
                    }
                }
                if prev_tool != tool {
                    v.per_pair_purged_mm3
                        .entry((prev_tool, tool))
                        .or_default()
                        .push(actual_vol);
                }
            } else if let Some(r) = c.strip_prefix("ROLE:") {
                role = r
                    .split_whitespace()
                    .next()
                    .and_then(crate::PathRole::from_label);
            } else if c.starts_with("SCARF_UP") {
                in_scarf_ramp = true;
            } else if c.starts_with("SCARF_BODY") || c.starts_with("SCARF_END") {
                in_scarf_ramp = false;
            } else if c == "END GCODE" {
                in_end_gcode = true;
                if in_tc_block {
                    v.toolchange_block_violations += 1;
                }
            }
            continue;
        }
        let code = line.split(';').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if code.contains(['{', '}', '[', ']']) {
            v.unexpanded_placeholders += 1;
        }
        let mut parts = code.split_whitespace();
        let Some(cmd) = parts.next() else {
            continue;
        };
        let args: Vec<&str> = parts.collect();

        // Modal coordinate and extrusion tracking everywhere.
        if modal.apply_modal(cmd, &args) {
            continue;
        }
        // Reject mid-print probes except Vortek G387 docking inside toolchange blocks.
        if seen_layer && !in_end_gcode {
            let cmd_u = cmd.to_ascii_uppercase();
            let is_homing_or_probe = cmd_u == "G28"
                || cmd_u == "G29"
                || cmd_u.starts_with("G29.")
                || cmd_u.starts_with("G38");
            if is_homing_or_probe && !(in_tc_block && cmd_u == "G387") {
                mid_print_homing_moves += 1;
                if in_tc_block {
                    v.toolchange_block_violations += 1;
                }
                continue;
            }
        }

        // Track both active-only and indexed heater commands, including vendor macros.
        if matches!(cmd, "M104" | "M109")
            && let Some(s) = args.iter().find_map(|tok| {
                tok.strip_prefix('S')
                    .and_then(|val| val.parse::<f64>().ok())
            })
        {
            v.max_nozzle_temp_c = v.max_nozzle_temp_c.max(s);
            if s > 350.0 || (s > 0.0 && s < 100.0) {
                v.temp_violations += 1;
            }
            if !targets.record(tool, &args, s, !seen_layer) {
                v.temp_violations += 1;
            }
            continue;
        }

        if let Some(t) = cmd.strip_prefix('T')
            && let Ok(slot) = t.parse::<usize>()
        {
            // Ignore Bambu unload sentinel tools (`T65279`, `T65535`, `T255`).
            if slot <= 15 {
                if started {
                    prev_tool = tool;
                    v.tool_changes += 1;
                    if !in_tc_block
                        && (!tower.contains([x, y], 1e-6) || z < max_dep_z + 0.5 * lh - 1e-4)
                    {
                        v.tool_change_collisions += 1;
                    }
                    if in_tc_block {
                        if pending_tc_slot == Some(slot) {
                            tc_block_saw_target_tool = true;
                        } else {
                            v.toolchange_block_violations += 1;
                        }
                    }
                }
                started = true;
                tool = slot;
            }
            continue;
        }

        if !matches!(cmd, "G0" | "G1" | "G2" | "G3") {
            continue;
        }

        let Ok(mv) = modal.decode(
            i64::from(cmd.as_bytes()[1] - b'0'),
            args.iter().copied(),
            in_tc_block,
        ) else {
            v.toolchange_block_violations += 1;
            continue;
        };
        modal.commit_pos(&mv);
        let crate::program::reader::ParsedMove {
            nx,
            ny,
            nz,
            i_off,
            j_off,
            has_x,
            has_y,
            has_z,
            has_xy,
            delta_e: de,
            ..
        } = mv;
        let abs_xyz = modal.abs_xyz;
        let cur_feed = modal.cur_feed;
        // Apply macro-specific move checks, including Z-only and relative moves.
        if in_tc_block {
            let (bed_lo, bed_hi) = m.bed_xy_bounds();
            let (_, slot_max_z) = plan.effective_reach_for_slot(tool);
            let z_ceil = m.bed_size_mm[2].min(slot_max_z);
            if has_z && (nz < -1e-3 || nz > z_ceil + 1e-3) {
                v.out_of_bounds_moves += 1;
                v.toolchange_block_violations += 1;
            }
            if has_xy
                && (nx < bed_lo[0] - 5.0
                    || nx > bed_hi[0] + 5.0
                    || ny < bed_lo[1] - 5.0
                    || ny > bed_hi[1] + 5.0)
            {
                v.out_of_bounds_moves += 1;
                v.toolchange_block_violations += 1;
            }
            let over_part = nx >= plo[0] - 0.5
                && nx <= phi[0] + 0.5
                && ny >= plo[1] - 0.5
                && ny <= phi[1] + 0.5;
            if over_part {
                if de > 1e-6 {
                    v.toolchange_block_violations += 1;
                }
                if (has_xy || has_z) && nz < max_dep_z + 0.5 * lh - 1e-4 {
                    v.tool_change_collisions += 1;
                    v.toolchange_block_violations += 1;
                }
            }
            x = nx;
            y = ny;
            z = nz;
            continue;
        }

        if abs_xyz {
            if has_x && has_y {
                pos_xy_known = true;
            }
            if has_z {
                pos_z_known = true;
            }
        }

        if has_z && nz > m.bed_size_mm[2] + 1e-4 {
            v.tool_change_collisions += 1;
            v.out_of_bounds_moves += 1;
        }
        // Check machine bounds and active nozzle reach after print start.
        if seen_layer && (has_xy || has_z) {
            let (bed_lo, bed_hi) = m.bed_xy_bounds();
            let ((rlo, rhi), max_z) = plan.effective_reach_for_slot(tool);
            let xy_ok = !has_xy
                || (nx >= bed_lo[0] - 1e-3
                    && nx <= bed_hi[0] + 1e-3
                    && ny >= bed_lo[1] - 1e-3
                    && ny <= bed_hi[1] + 1e-3
                    && nx >= rlo[0] - 1e-3
                    && nx <= rhi[0] + 1e-3
                    && ny >= rlo[1] - 1e-3
                    && ny <= rhi[1] + 1e-3);
            let z_ok = !has_z || (nz >= -1e-3 && nz <= m.bed_size_mm[2].min(max_z) + 1e-3);
            if !xy_ok || !z_ok {
                v.out_of_bounds_moves += 1;
            }
        }

        // Rapid moves (`G0`) must NEVER carry an extrusion parameter `E`.
        if cmd == "G0" && args.iter().any(|tok| tok.starts_with('E')) {
            bad_extrusion_moves += 1;
        }
        // Stationary positive extrusions outside toolchange blocks cannot exceed max retraction
        // (catches stationary blobs like `G1 E60` while allowing normal unretracts).
        let returning = tower.contains([x, y], 1e-6)
            && (retract_debt[tool] - de - m.retraction_mm).abs() < 1e-4
            && plan
                .slot_profile(tool)
                .park_retraction_mm
                .is_some_and(|r| (de - (r - m.retraction_mm)).abs() < 1e-4);
        if seen_layer
            && !in_end_gcode
            && cmd != "G0"
            && !has_xy
            && de > max_slot_retract_mm + 0.1
            && !returning
        {
            bad_extrusion_moves += 1;
        }

        retract_debt[tool] = (retract_debt[tool] - de).max(0.);
        // Rapid and feed-controlled travel can both cross the part, straight or along an arc
        // (a full circle names no X or Y). An explicit zero E is still a travel, as is a moving
        // retraction.
        let arc_info = matches!(cmd, "G2" | "G3").then_some(([x + i_off, y + j_off], cmd == "G3"));
        let dry_xy = (has_xy || arc_info.is_some()) && (cmd == "G0" || de <= 0.);
        // Grown a hair, so that a touch counts whichever way it rounds.
        let passes_over = |lo: [f64; 2], hi: [f64; 2]| {
            let (lo, hi) = (lo.map(|v| v - 1e-6), hi.map(|v| v + 1e-6));
            classify_box_move([x, y], [nx, ny], arc_info, lo, hi) != TowerMove::Outside
        };
        let over_part = dry_xy && passes_over([plo[0], plo[1]], [phi[0], phi[1]]);
        // Outside scarf ramps, extrusion height cannot fall below already deposited layers.
        if seen_layer
            && !in_end_gcode
            && !in_scarf_ramp
            && (has_xy || has_z)
            && let Some(pz) = prev_layer_dep_z
            && nz < pz - 0.05
        {
            z_height_violations += 1;
            if over_part {
                v.low_tower_travels += 1;
            }
        }

        // Between tower and part the nozzle must lift, in however many moves it gets there.
        if nz >= max_dep_z + 0.5 * lh - 1e-4 {
            low_path = [false; 2];
        } else if dry_xy && started {
            low_path[0] |= passes_over(tower.lo, tower.hi);
            low_path[1] |= over_part;
            if low_path == [true; 2] {
                v.low_tower_travels += 1;
                low_path = [false; 2];
            }
        }

        if cmd != "G0" && has_xy && de > 0.0 {
            low_path = [false; 2];
            if !pos_xy_known || !pos_z_known || !abs_xyz {
                v.toolchange_block_violations += 1;
            }
            if let Some(scan) = &mut color
                && layer_z_by_idx.get(&layer_idx).is_none_or(|&expected| {
                    (nz - expected).abs() > 1e-4 || (z - expected).abs() > 1e-4
                })
            {
                scan.violations += 1;
            }
            if seen_layer && !in_scarf_ramp {
                if let Some(&exp_z) = layer_z_by_idx.get(&layer_idx)
                    && (nz - exp_z).abs() > 0.05
                {
                    z_height_violations += 1;
                }
                if let Some(pz) = prev_layer_dep_z
                    && nz < pz - 1e-4
                {
                    z_height_violations += 1;
                }
                prev_layer_dep_z = Some(prev_layer_dep_z.map_or(nz, |p| p.max(nz)));
            }
            max_dep_z = max_dep_z.max(nz);
            if tool < v.per_tool_e_mm.len() {
                v.per_tool_e_mm[tool] += de;
            }

            // Verify the last commanded temperature of the active physical heater.
            if seen_layer && needs_thermal {
                let expected_t = plan.active_temp_for_slot(tool, layer_idx);
                match targets.at(tool) {
                    Some(t) if (t - expected_t).abs() <= 5.0 => {}
                    None if tool != plan.initial_slot
                        && plan.heater_t_for_slot(tool).is_none()
                        && plan.config.independent_extruders =>
                    {
                        v.unknown_heater_moves += 1;
                    }
                    _ => v.temp_violations += 1,
                }
            }

            let (move_pts, path_len) = sample_move(cmd, [x, y], [nx, ny], [i_off, j_off]);

            // Per-slot volumetric flow check against the active slot's real limit.
            if seen_layer && path_len > 1e-5 {
                let slot_fil = plan.slot_profile(tool).material.filament_area_mm2();
                let q = (cur_feed / 60.0) * ((de * slot_fil) / path_len);
                if tool < v.per_tool_max_flow_mm3_s.len() {
                    v.per_tool_max_flow_mm3_s[tool] = v.per_tool_max_flow_mm3_s[tool].max(q);
                }
                let q_cap = plan.max_flow_for_slot(tool);
                if q > q_cap * 1.005 {
                    v.flow_violations += 1;
                }
            }

            let tower_class = plan.classify_tower_move([x, y], [nx, ny], arc_info);

            if in_purge {
                purge_e += de;
                if let Some(last_tc) = last_change_layer_idx
                    && layer_idx > last_tc
                {
                    tower_extrusions_after_last_change += 1;
                }
                if tower_class != TowerMove::Inside {
                    tower_boundary_crossings += 1;
                    v.wrong_zone_points += 1;
                }
                for &pt in &move_pts {
                    if !tower.contains(pt, 0.02) {
                        v.wrong_zone_points += 1;
                    }
                }
            } else if tower_class == TowerMove::Inside {
                if let Some(last_tc) = last_change_layer_idx
                    && layer_idx > last_tc
                {
                    tower_extrusions_after_last_change += 1;
                } else if last_change_layer_idx.is_none() && seen_layer {
                    tower_extrusions_after_last_change += 1;
                }
            } else {
                if tower_class == TowerMove::Crossing {
                    tower_boundary_crossings += 1;
                    v.wrong_zone_points += 1;
                }
                // Part extrusion: record completeness & per-layer tool ordering.
                if seen_layer {
                    let seq = layer_tool_seq.entry(layer_idx).or_default();
                    if seq.last().copied() != Some(tool) {
                        seq.push(tool);
                    }
                    extrusion.record(layer_idx, tool, de);
                }

                let owner = if let Some(scan) = &mut color {
                    scan.deposit(
                        plan,
                        layer_idx,
                        tool,
                        nz,
                        de,
                        path_len,
                        [x, y],
                        &move_pts,
                        role,
                    )
                } else {
                    tool
                };
                if let Some(geometry) = geometry.as_deref_mut() {
                    let section = de * plan.slot_profile(tool).material.filament_area_mm2()
                        / (path_len * plan.flow_ratio_for_slot(tool));
                    geometry.check_deposition(
                        v,
                        layer_idx,
                        layer_z,
                        owner,
                        [x, y],
                        &move_pts,
                        section,
                    );
                }
                if geometry.is_some()
                    && role == Some(crate::PathRole::OuterWall)
                    && !tower.contains([nx, ny], 1e-6)
                {
                    for &pt in &move_pts {
                        if !tower.contains(pt, 1e-6) {
                            outer_pts.push((layer_z, layer_idx, owner, pt));
                        }
                    }
                }
            }
        }
        x = nx;
        y = ny;
        z = nz;
    }

    // EOF inside an unclosed toolchange block is a hard P0 soundness failure!
    if in_tc_block {
        v.toolchange_block_violations += 1;
    }
    if tc_block_count > plan.tool_changes {
        v.toolchange_block_violations += 1;
    }

    v.prime_tower_terminates_cleanly = tower_extrusions_after_last_change == 0;

    // Independently check CarryOver toolchange minimization across layers.
    let mut carryover_ok = true;
    if plan.config.ordering == ToolOrdering::CarryOver {
        let mut prev_end: Option<usize> = None;
        for seq in layer_tool_seq.values() {
            if seq.is_empty() {
                continue;
            }
            if let Some(pe) = prev_end
                && seq.contains(&pe)
                && seq[0] != pe
            {
                carryover_ok = false;
            }
            prev_end = seq.last().copied();
        }
    }
    v.toolchange_ordering_minimized = carryover_ok;

    let mut backing_examples = Vec::new();
    let color_violations = color.map_or(0, |mut scan| {
        backing_examples = std::mem::take(&mut scan.examples);
        v.color_backing_violations = scan.backing_violations;
        scan.finish()
            + usize::from(v.purges != plan.tool_changes)
            + plan
                .layers
                .iter()
                .filter(|l| layer_tool_seq.get(&l.index).map_or(&[][..], Vec::as_slice) != l.order)
                .count()
    });
    Scan {
        backing_examples,
        color_violations,
        extrusion,
        outer_pts,
        z_height_violations,
        bad_extrusion_moves,
        mid_print_homing_moves,
        tower_extrusions_after_last_change,
        tower_boundary_crossings,
    }
}

fn sample_move(cmd: &str, from: [f64; 2], to: [f64; 2], offset: [f64; 2]) -> (Vec<[f64; 2]>, f64) {
    // Sample interior and endpoint of every depositing line or arc at <= 0.5 mm spacing.
    let [x, y] = from;
    let [nx, ny] = to;
    let [i_off, j_off] = offset;
    let mut move_pts: Vec<[f64; 2]> = Vec::new();
    let path_len = if matches!(cmd, "G2" | "G3") {
        let cx = x + i_off;
        let cy = y + j_off;
        let r = i_off.hypot(j_off);
        if r > 1e-6 {
            let a0 = (y - cy).atan2(x - cx);
            let a1 = (ny - cy).atan2(nx - cx);
            let ccw = cmd == "G3";
            let sweep = crate::arc_fit::arc_sweep_angle(a0, a1, ccw);
            let sagitta_step = 2.0 * (2.0 * r * 0.002).sqrt();
            let arc_step = 0.5f64.min(sagitta_step).max(0.01);
            let n = ((r * sweep / arc_step).ceil() as usize).max(2);
            for i in 1..=n {
                let u = i as f64 / n as f64;
                let a = if ccw { a0 + u * sweep } else { a0 - u * sweep };
                move_pts.push([cx + r * a.cos(), cy + r * a.sin()]);
            }
            r * sweep
        } else {
            move_pts.push([nx, ny]);
            0.0
        }
    } else {
        let len = (nx - x).hypot(ny - y);
        let n = ((len / 0.5).ceil() as usize).max(2);
        for i in 1..=n {
            let u = i as f64 / n as f64;
            move_pts.push([x + u * (nx - x), y + u * (ny - y)]);
        }
        len
    };

    (move_pts, path_len)
}
