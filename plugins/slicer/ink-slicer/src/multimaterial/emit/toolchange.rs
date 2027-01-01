//! Vendor tool-change context and nozzle heater commands.

use super::MmPlan;
use crate::ops::Job;
use crate::orca_profile::{MultiExtruderContext, ResolvedOrcaBundle, SlotTemplateSpec};
use crate::profile::GcodeFlavor;
use std::collections::BTreeSet;

/// Build the [`MultiExtruderContext`] for expanding official Orca / Bambu multi-extruder G-code
/// templates (`machine_start_gcode`, `layer_change_gcode`, `change_filament_gcode`, `machine_end_gcode`).
pub(crate) fn build_multi_extruder_context(
    plan: &MmPlan,
    bundle: Option<&ResolvedOrcaBundle>,
) -> crate::error::Result<MultiExtruderContext> {
    let mut seen_slots = BTreeSet::new();
    let mut slots = Vec::new();
    let z_hop_enum = bundle.map_or(0, |b| {
        let l = b.process.retraction.z_hop_type.to_ascii_lowercase();
        if l.contains("spiral") {
            3
        } else if l.contains("slope") {
            2
        } else if l.contains("normal") {
            1
        } else {
            0
        }
    });
    for zp in &plan.zones {
        if !seen_slots.insert(zp.slot) {
            continue;
        }
        let sp = &zp.slot_profile;
        let nozzle_id = plan.nozzle_id_for_slot(zp.slot);
        let max_flow = plan.max_flow_for_slot(zp.slot);
        let retract = sp
            .retraction_mm
            .unwrap_or(plan.config.slice.machine.retraction_mm);
        let mut spec =
            SlotTemplateSpec::from_material(zp.slot, nozzle_id, &sp.material, max_flow, retract)?;
        spec.hotend_id = sp.hotend_id;
        spec.z_hop_type_enum = z_hop_enum;
        if let Some(ref tid) = sp.tray_info_idx {
            spec.filament_id = tid.clone();
        }
        if let Some(b) = bundle {
            if sp.filament_settings_id.as_ref() == Some(&b.filament_profile) {
                let get = |key, fallback| {
                    crate::bambu_3mf::raw_first_f64(b.raw_filament(), key, fallback)
                };
                spec.fins_extrude_safe_temp_c =
                    get("fins_extrude_safe_temp", spec.fins_extrude_safe_temp_c);
                spec.vitrification_temp_c =
                    get("temperature_vitrification", spec.vitrification_temp_c);
                let flush = get("filament_flush_temp", 0.);
                spec.flush_temp_c = if flush > 0. {
                    flush
                } else {
                    get("nozzle_temperature_range_high", spec.flush_temp_c)
                };
            }
            spec.aux_fan_speed_pct = b.process.cooling.aux_fan_percent;
            spec.close_aux_fan_first_x_layers = b.process.cooling.close_fan_first_layers;
            spec.aux_fan_full_speed_layer = b.process.cooling.full_fan_speed_layer;
        }
        slots.push(spec);
    }
    slots.sort_by_key(|s| s.slot);
    let has_tpu_in_first_layer = plan.layers.first().is_some_and(|l0| {
        l0.order.iter().any(|&slot| {
            plan.slot_profile(slot)
                .material
                .name
                .to_ascii_uppercase()
                .contains("TPU")
        })
    });
    let max_nid = slots.iter().map(|s| s.nozzle_id).max().unwrap_or(0);
    let mut first_slot_per_nozzle: Vec<Option<usize>> = vec![None; max_nid + 1];
    for layer in &plan.layers {
        for &slot in &layer.order {
            let nid = plan.nozzle_id_for_slot(slot);
            if nid < first_slot_per_nozzle.len() && first_slot_per_nozzle[nid].is_none() {
                first_slot_per_nozzle[nid] = Some(slot);
            }
        }
    }
    Ok(MultiExtruderContext {
        slots,
        initial_slot: plan.initial_slot,
        current_slot: plan.initial_slot,
        first_slot_per_nozzle,
        total_toolchanges: plan.tool_changes,
        enable_prime_tower: plan.layers.iter().any(|l| l.tower),
        prime_tower_center_xy: Some(plan.tower.center()),
        has_tpu_in_first_layer,
    })
}

pub(super) fn emit_basic_tool_change(
    wr: &mut Job<'_>,
    flavor: GcodeFlavor,
    slot: usize,
    independent_extruders: bool,
) {
    match flavor {
        GcodeFlavor::Bambu => {
            wr.firmware(format!("M620 S{slot}A"));
            wr.control(crate::program::Instruction::ChangeTool(slot));
            wr.firmware(format!("M621 S{slot}A"));
        }
        GcodeFlavor::Prusa | GcodeFlavor::Klipper => {
            wr.control(crate::program::Instruction::ChangeTool(slot));
        }
    }
    wr.on_tool_switch(slot, independent_extruders);
}

pub(crate) fn plan_needs_thermal_management(plan: &MmPlan) -> bool {
    if plan.config.thermal_management {
        return true;
    }
    let mut min_t = f64::INFINITY;
    let mut max_t = f64::NEG_INFINITY;
    let mut nozzles = BTreeSet::new();
    for z in &plan.zones {
        let t = z.slot_profile.material.nozzle_temp_c;
        min_t = min_t.min(t);
        max_t = max_t.max(t);
        nozzles.insert(plan.nozzle_id_for_slot(z.slot));
    }
    (max_t - min_t) > 1.0 || (plan.config.independent_extruders && nozzles.len() > 1)
}

pub(super) fn emit_thermal_pre_ramp(
    wr: &mut Job<'_>,
    plan: &MmPlan,
    prev_slot: usize,
    next_slot: usize,
    layer_idx: usize,
    needs_thermal: bool,
) {
    if !needs_thermal {
        return;
    }
    let next_active = plan.active_temp_for_slot(next_slot, layer_idx);
    let prev_active = plan.active_temp_for_slot(prev_slot, layer_idx);
    let prev_ht = plan.heater_t_for_slot(prev_slot);
    let next_ht = plan.heater_t_for_slot(next_slot);
    if prev_ht == next_ht && (next_active - prev_active).abs() > 0.5 {
        emit_nozzle_temp(
            wr,
            "M104",
            next_ht,
            next_active,
            format_args!(" ; pre-ramp nozzle temperature for T{next_slot}"),
        );
    }
}

pub(super) fn emit_thermal_transition(
    wr: &mut Job<'_>,
    plan: &MmPlan,
    prev_slot: usize,
    next_slot: usize,
    layer_idx: usize,
    needs_thermal: bool,
) {
    if !needs_thermal {
        return;
    }
    let prev_sp = plan.slot_profile(prev_slot);
    let next_active = plan.active_temp_for_slot(next_slot, layer_idx);
    let prev_active = plan.active_temp_for_slot(prev_slot, layer_idx);
    let prev_ht = plan.heater_t_for_slot(prev_slot);
    let next_ht = plan.heater_t_for_slot(next_slot);
    if let (Some(p_ht), Some(n_ht)) = (prev_ht, next_ht)
        && p_ht != n_ht
    {
        if plan.config.thermal_management
            && let Some(standby) = prev_sp.standby_temp_c
        {
            wr.firmware(format!(
                "M104 T{p_ht} S{standby:.0} ; standby inactive nozzle"
            ));
        }
        wr.firmware(format!(
            "M109 T{n_ht} S{next_active:.0} ; heat active nozzle for T{next_slot}"
        ));
    } else if (next_active - prev_active).abs() > 0.5 {
        emit_nozzle_temp(
            wr,
            "M109",
            next_ht,
            next_active,
            format_args!(" ; adjust nozzle temperature for T{next_slot}"),
        );
    }
}

pub(super) fn emit_nozzle_temp(
    wr: &mut Job<'_>,
    command: &str,
    heater: Option<usize>,
    temp: f64,
    suffix: std::fmt::Arguments<'_>,
) {
    wr.firmware(match heater {
        Some(ht) => format!("{command} T{ht} S{temp:.0}{suffix}"),
        None => format!("{command} S{temp:.0}{suffix}"),
    });
}
