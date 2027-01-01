//! Multi-material G-code: tool changes, standby/active nozzle thermal management,
//! Orca/Bambu `change_filament_gcode` expansion, and rectangular/rounded prime towers.

mod toolchange;

pub(super) use super::tower::Serpentine;
use super::tower::{SUPPORT_RATIO, emit_tower_loop, tower_support_lengths};
pub(crate) use toolchange::{build_multi_extruder_context, plan_needs_thermal_management};
use toolchange::{
    emit_basic_tool_change, emit_nozzle_temp, emit_thermal_pre_ramp, emit_thermal_transition,
};

use super::zones::hex_color;
use super::{MmPlan, ZonePlan};
use crate::error::{Result, SlicerError};
use crate::gcode::validate_plan;
use crate::ops::Job;
use crate::ops::{Event, Feature};
use crate::orca_profile::{ResolvedOrcaBundle, ToolchangeContext};
use crate::plan::{LayerPlan, PathRole};
use crate::profile::bead_cross_section_area_mm2;
use crate::seam::ScarfReport;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Delimiters marking an expanded vendor `change_filament_gcode` macro inside multi-material G-code.
pub const TOOLCHANGE_BLOCK_START: &str = "; TOOLCHANGE_BLOCK_START";
pub const TOOLCHANGE_BLOCK_END: &str = "; TOOLCHANGE_BLOCK_END";

/// Planned accounting of the compiled multi-material G-code.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MmGcodeReport {
    pub tool_changes: usize,
    pub purges: usize,
    pub purge_e_mm: f64,
    pub tower_layers: usize,
    pub scarf: Option<ScarfReport>,
    /// Total filament length extruded into the prime tower (walls + support + purges, mm).
    #[serde(default)]
    pub prime_tower_e_mm: f64,
    /// Total filament volume extruded into the prime tower (mm^3).
    #[serde(default)]
    pub prime_tower_volume_mm3: f64,
    /// Total filament length (mm) per logical slot `0..slot_count` (part + prime tower).
    #[serde(default)]
    pub per_slot_e_mm: Vec<f64>,
    /// Total filament volume (mm^3) per logical slot `0..slot_count`.
    #[serde(default)]
    pub per_slot_volume_mm3: Vec<f64>,
    /// Total filament mass (g) per logical slot `0..slot_count`.
    #[serde(default)]
    pub per_slot_mass_g: Vec<f64>,
    /// Number of layers that used SDF-native alternating-layer mechanical interlocks.
    #[serde(default)]
    pub interlocked_layers: usize,
}

#[derive(Clone, Debug)]
pub struct MmGcode {
    pub gcode: String,
    pub report: MmGcodeReport,
    pub estimated_time_s: f64,
    pub(crate) checkpoints: Vec<(usize, u32, u64)>,
}

/// Compile an interleaved multi-material plan to standalone G-code with tool changes,
/// optional standby/active thermal management, and a rectangular/rounded prime tower.
pub fn compile_multimaterial_gcode(plan: &MmPlan) -> Result<MmGcode> {
    compile_multimaterial_inner(plan, None)
}

/// Compile an interleaved multi-material plan using an official Orca/Bambu profile bundle's
/// `change_filament_gcode` template at every toolchange (failing closed if any placeholder
/// remains unexpanded).
pub fn compile_multimaterial_gcode_with_bundle(
    plan: &MmPlan,
    bundle: &ResolvedOrcaBundle,
) -> Result<MmGcode> {
    compile_multimaterial_inner(plan, Some(bundle))
}

fn compile_multimaterial_inner(
    plan: &MmPlan,
    bundle: Option<&ResolvedOrcaBundle>,
) -> Result<MmGcode> {
    plan.check_interface_schedule()?;
    let first = plan
        .zones
        .first()
        .ok_or_else(|| SlicerError::SlicingFailed("multi-material plan has no zones".into()))?;
    let base = &first.stage1.plan;
    validate_plan(base)?;
    let m = &base.machine;
    let tcfg = &plan.config.tower;

    if let Some(b) = bundle
        && plan.tool_changes > 0
        && b.is_bambu()
        && b.change_filament_gcode.is_none()
    {
        return Err(SlicerError::InvalidConfig(format!(
            "Bambu profile '{}' has no change_filament_gcode template for a multi-material job with {} toolchange(s)",
            b.machine_profile, plan.tool_changes
        )));
    }

    let mut writer_plan = base.clone();
    // Use the unified compatible bed and chamber temperatures across all slots (and the initial
    // slot's nozzle temperature) for start G-code and layer-1 bed step-down.
    writer_plan.material = plan.slot_profile(plan.initial_slot).material.clone();
    writer_plan.material.bed_temp_c = plan.bed_temp_c;
    writer_plan.material.initial_layer_bed_temp_c = Some(plan.initial_layer_bed_temp_c);
    writer_plan.material.chamber_temp_c = plan.chamber_temp_c;
    let start_plan = writer_plan.clone();
    // Step down layer-1 temperature using the active slot's physical heater.
    writer_plan.material.initial_layer_nozzle_temp_c = None;
    let needs_thermal = plan_needs_thermal_management(plan);

    let mm_ctx = bundle
        .map(|b| build_multi_extruder_context(plan, Some(b)))
        .transpose()?;
    let palette =
        bundle.is_some_and(|b| crate::bambu_3mf::h3c::palette_cycle(b, plan.tool_changes));

    let slot_count = plan.zones.iter().map(|z| z.slot + 1).max().unwrap_or(1);
    let mut wr = Job::new(base);
    wr.materials = (0..slot_count)
        .map(|slot| {
            (
                &plan.slot_profile(slot).material,
                plan.max_flow_for_slot(slot),
            )
        })
        .collect();
    wr.tower_width = plan.tower.line_width_mm;
    wr.flow_ratio = plan.flow_ratio_for_slot(plan.initial_slot);

    if let Some(ch_c) = plan.chamber_temp_c
        && ch_c > 0.0
    {
        wr.firmware(format!("M141 S{ch_c:.0} ; active chamber temperature"));
    }
    wr.firmware(format!(
        "; MULTIMATERIAL: {} zones, slots {:?}, ordering {:?}, tower [{:.3},{:.3}]-[{:.3},{:.3}] purge {:.2} mm3 interlock {:.2} mm",
        plan.zones.len(),
        plan.zones.iter().map(|z| z.slot).collect::<Vec<_>>(),
        plan.config.ordering,
        plan.tower.lo[0],
        plan.tower.lo[1],
        plan.tower.hi[0],
        plan.tower.hi[1],
        tcfg.purge_volume_mm3,
        plan.config.interlock.depth_mm,
    ));
    for z in &plan.zones {
        wr.firmware(format!(
            "; ZONE: T{} {} material {} nozzle {} color {}",
            z.slot,
            z.name,
            z.slot_profile.material.name,
            plan.nozzle_id_for_slot(z.slot),
            z.color_rgb.map(hex_color).unwrap_or_else(|| "none".into())
        ));
    }

    let needed_tower_s = tower_support_lengths(plan, m)?;

    // Initial thermal setup for multi-nozzle / mixed-temperature safety.
    if needs_thermal {
        let init_ht = plan.heater_t_for_slot(plan.initial_slot);
        let init_temp = plan.active_temp_for_slot(plan.initial_slot, 0);
        if let Some(i_ht) = init_ht {
            let mut parked = BTreeSet::new();
            for z in &plan.zones {
                if let Some(ht) = plan.heater_t_for_slot(z.slot)
                    && ht != i_ht
                    && parked.insert(ht)
                {
                    if plan.config.thermal_management
                        && let Some(st) = z.slot_profile.standby_temp_c
                    {
                        wr.firmware(format!("M104 T{ht} S{st:.0} ; standby preheat"));
                    } else {
                        let t_other = plan.active_temp_for_slot(z.slot, 0);
                        wr.firmware(format!("M104 T{ht} S{t_other:.0} ; preheat heater {ht}"));
                    }
                }
            }
        }
        emit_nozzle_temp(
            &mut wr,
            "M109",
            init_ht,
            init_temp,
            format_args!(" ; initial nozzle"),
        );
    }

    emit_basic_tool_change(
        &mut wr,
        m.flavor,
        plan.initial_slot,
        plan.config.independent_extruders,
    );

    let mut current = plan.initial_slot;
    let mut report = MmGcodeReport {
        per_slot_e_mm: vec![0.0; slot_count],
        per_slot_volume_mm3: vec![0.0; slot_count],
        per_slot_mass_g: vec![0.0; slot_count],
        ..MmGcodeReport::default()
    };

    let base_tower_feed = (base.settings.outer_wall_speed_mm_s * 0.6).max(20.0);

    let mut parked = BTreeSet::new();
    let mut at_tower = false;
    let mut running_max_z = 0.0_f64;
    for (layer_pos, layer) in plan.layers.iter().enumerate() {
        let mut serp = Serpentine::new(&plan.tower);
        let li = layer.index;
        let need_s = needed_tower_s[layer_pos];
        running_max_z = running_max_z.max(layer.z_gcode_mm);
        if layer.interlock_phase.is_some() {
            report.interlocked_layers += 1;
        }
        let layer_plans: Vec<(&ZonePlan, &LayerPlan)> = plan
            .zones
            .iter()
            .filter_map(|z| z.stage1.plan.layers.get(li).map(|l| (z, l)))
            .collect();
        let Some(&(_, ref_layer)) = layer_plans
            .iter()
            .min_by(|a, b| a.1.layer_height_mm.total_cmp(&b.1.layer_height_mm))
        else {
            continue;
        };
        let layer_default_accel = plan.config.quality.accel_for(PathRole::OuterWall, li, m);
        wr.layer(ref_layer);
        if let Some(phase) = layer.interlock_phase {
            wr.firmware(format!("; INTERLOCK_PHASE:{phase:?}"));
        }
        // Step down the actually active slot's nozzle temperature on layer 1 (never blindly
        // cooling an unrelated nozzle when CarryOver starts layer 1 on a different material).
        if layer_pos == 1 {
            let t0 = plan.active_temp_for_slot(current, 0);
            let t1 = plan.active_temp_for_slot(current, 1);
            if (t0 - t1).abs() > 0.5 {
                emit_nozzle_temp(
                    &mut wr,
                    "M104",
                    plan.heater_t_for_slot(current),
                    t1,
                    format_args!(""),
                );
            }
        }
        let lh = layer.layer_height_mm;
        let z = layer.z_gcode_mm;
        let tower_area = bead_cross_section_area_mm2(plan.tower.line_width_mm, lh);
        let mut tower_wall_done = false;

        let mut visit_tower = |wr: &mut Job<'_>,
                               serp: &mut Serpentine,
                               prev_slot: usize,
                               change_to: Option<usize>,
                               fill_support: bool,
                               tower_wall_done: &mut bool,
                               report: &mut MmGcodeReport|
         -> Result<()> {
            let active_slot = change_to.unwrap_or(prev_slot);
            let active_flow_ratio = plan.flow_ratio_for_slot(active_slot);
            let purge_vol_mm3 = change_to
                .map(|s| plan.purge_volume_mm3(prev_slot, s))
                .unwrap_or(0.0);
            wr.flow_ratio = active_flow_ratio;
            let tfeed = if layer_pos == 0 {
                base_tower_feed.min(base.settings.first_layer_speed_mm_s)
            } else {
                base_tower_feed
            };
            wr.events.push(Event::Retract);
            wr.events.push(Event::Lift(z + tcfg.z_hop_mm));
            let entry = serp.point_at(serp.s);
            wr.events.push(Event::CrossTower(entry));
            let mut resume_mm = 0.;
            if let Some(slot) = change_to {
                if palette {
                    // The change and purge run at the planned speed regardless
                    // of the user's current print speed override.
                    wr.firmware("; PALETTE_TOWER_START");
                }
                let park = |tool| plan.slot_profile(tool).park_retraction_mm;
                if let Some(mm) = park(prev_slot) {
                    if !plan.config.independent_extruders || mm < m.retraction_mm {
                        return Err(SlicerError::InvalidConfig("park depth requires independent hotends and must cover the travel retract".into()));
                    }
                    if mm > m.retraction_mm {
                        wr.events.push(Event::ParkDelta(m.retraction_mm - mm));
                    }
                    parked.insert(prev_slot);
                }
                if parked.remove(&slot) {
                    resume_mm = park(slot).unwrap_or_default();
                }
                // The firmware macro is opaque. Keep the existing swap allowance in the program clock.
                wr.control(crate::program::Instruction::ToolChangeStart {
                    slot,
                    estimated_s: if plan.config.independent_extruders {
                        8.
                    } else {
                        35.
                    },
                });
                report.tool_changes += 1;
                if let (Some(b), Some(ctx)) = (bundle, mm_ctx.as_ref())
                    && b.change_filament_gcode.is_some()
                {
                    let (_, prev_max_z) = plan.effective_reach_for_slot(prev_slot);
                    let (_, next_max_z) = plan.effective_reach_for_slot(slot);
                    let z_ceil = m.bed_size_mm[2].min(prev_max_z).min(next_max_z);
                    if running_max_z + 3.0 > z_ceil + 1e-4 {
                        return Err(SlicerError::InvalidGeometry(format!(
                            "layer {}: toolchange lift ({:.2} mm) exceeds nozzle/bed Z ceiling ({:.2} mm)",
                            layer.index,
                            running_max_z + 3.0,
                            z_ceil
                        )));
                    }
                    let fil_area = plan.slot_profile(slot).material.filament_area_mm2();
                    let mut tc_multi = ctx.clone();
                    // A dedicated nozzle changes without flushing another color.
                    // The tower prime is independent of this firmware flush.
                    let dedicated = |slot| {
                        ctx.slots
                            .iter()
                            .all(|s| s.slot == slot || s.nozzle_id != plan.nozzle_id_for_slot(slot))
                    };
                    let flush_len = if b.printer_model_id.as_deref() == Some("N10")
                        && dedicated(prev_slot)
                        && dedicated(slot)
                    {
                        0.
                    } else {
                        purge_vol_mm3 / fil_area
                    };
                    if park(slot).is_some() {
                        let incoming = tc_multi.slots.iter_mut().find(|s| s.slot == slot).unwrap();
                        incoming.retract_length_toolchange_mm = resume_mm;
                    }
                    tc_multi.current_slot = prev_slot;
                    let tc = ToolchangeContext {
                        multi: tc_multi,
                        toolchange_count: report.tool_changes,
                        previous_extruder: prev_slot,
                        next_extruder: slot,
                        layer_num: layer_pos,
                        layer_z: z,
                        max_layer_z: running_max_z,
                        flush_length_mm: flush_len,
                        after_toolchange_xyz: [entry[0], entry[1], z + tcfg.z_hop_mm],
                        is_prime_tower_interface: false,
                    };
                    if let Some(expanded) = b.expand_change_filament_gcode(base, &tc)? {
                        wr.firmware(TOOLCHANGE_BLOCK_START);
                        for line in expanded.lines() {
                            wr.firmware(line);
                        }
                        wr.firmware(TOOLCHANGE_BLOCK_END);
                        // Restore deterministic modal, fan, accel, and absolute XYZ state after
                        // vendor toolchange macro (which may alter M106 P1 / M204 / XY / Z).
                        // Stock N10 keeps absolute XYZ and explicitly restores
                        // relative E inside the switch. Reject a changed macro.
                        if palette {
                            let mut relative = false;
                            for line in expanded.lines() {
                                match line.split(';').next().unwrap().split_whitespace().next() {
                                    Some("M83") => relative = true,
                                    Some("M82") => relative = false,
                                    Some("G91") => {
                                        return Err(SlicerError::InvalidConfig(
                                            "unexpected relative XYZ in H3C switch".into(),
                                        ));
                                    }
                                    _ => {}
                                }
                            }
                            if !relative {
                                return Err(SlicerError::InvalidConfig(
                                    "H3C switch did not restore relative E".into(),
                                ));
                            }
                        } else {
                            wr.firmware("G90");
                            wr.firmware("M83");
                        }
                        wr.events.push(Event::RestoreFan);
                        wr.control(crate::program::Instruction::SetAcceleration(
                            layer_default_accel.round(),
                        ));
                        wr.on_tool_switch(slot, plan.config.independent_extruders);
                        // Return XY to the prime tower FIRST at safe height, then descend to hop Z.
                        wr.events.push(Event::CrossTower(entry));
                        wr.events.push(Event::Lift(z + tcfg.z_hop_mm));
                    } else {
                        emit_thermal_pre_ramp(wr, plan, prev_slot, slot, layer_pos, needs_thermal);
                        emit_basic_tool_change(
                            wr,
                            m.flavor,
                            slot,
                            plan.config.independent_extruders,
                        );
                    }
                } else {
                    emit_thermal_pre_ramp(wr, plan, prev_slot, slot, layer_pos, needs_thermal);
                    emit_basic_tool_change(wr, m.flavor, slot, plan.config.independent_extruders);
                }
                emit_thermal_transition(wr, plan, prev_slot, slot, layer_pos, needs_thermal);
            }
            wr.events.push(Event::Lift(z));
            if resume_mm > m.retraction_mm {
                wr.events
                    .push(Event::ParkDelta(resume_mm - m.retraction_mm));
            }
            wr.source.tool = plan.nozzle_id_for_slot(active_slot);
            wr.source.region = plan.zones.len();
            wr.source.backing = li
                .checked_sub(1)
                .map_or(crate::ops::Backing::Bed, crate::ops::Backing::Layer);
            wr.source.feature = Feature::Tower;
            if let Some(slot) = change_to {
                wr.firmware("; ROLE:PrimeTowerPurge");
                if tcfg.sparse_ribs {
                    wr.firmware(format!("; ROLE:PrimeTowerSupport W:{:.3}", wr.tower_width));
                }
                if palette {
                    wr.firmware("G4 S0");
                }
                wr.firmware(format!("; PURGE_START T{slot} V:{purge_vol_mm3:.4}",));
                wr.source.feature = Feature::Purge;
                serp.purge(wr, purge_vol_mm3, tower_area, tfeed)?;
                wr.source.feature = Feature::Tower;
                wr.firmware("; PURGE_END");
                if tcfg.sparse_ribs {
                    serp.advance_to(wr, serp.anchor(serp.s), tfeed);
                }
                report.purges += 1;
            }
            if fill_support && serp.s < need_s - 1e-6 {
                if tcfg.sparse_ribs {
                    wr.firmware(format!("; ROLE:PrimeTowerSupport W:{:.3}", wr.tower_width));
                } else {
                    wr.firmware("; ROLE:PrimeTowerSupport");
                }
                if tcfg.sparse_ribs && li > 0 {
                    serp.support_grid(wr, need_s, tfeed);
                } else {
                    serp.advance_to(wr, need_s, tfeed);
                }
            }
            if !*tower_wall_done {
                let t = &plan.tower;
                if tcfg.sparse_ribs {
                    if li > 0 {
                        wr.tower_width *= SUPPORT_RATIO;
                    }
                    wr.firmware(format!("; ROLE:PrimeTowerWall W:{:.3}", wr.tower_width));
                } else {
                    wr.firmware("; ROLE:PrimeTowerWall");
                }
                let h = t.line_width_mm - 0.5 * wr.tower_width;
                emit_tower_loop(wr, t, h, tfeed);
                if tcfg.hollow_stabilizing_shell {
                    emit_tower_loop(wr, t, 1.5 * t.line_width_mm, tfeed);
                }
                wr.tower_width = t.line_width_mm;
                *tower_wall_done = true;
                report.tower_layers += 1;
            }
            if palette && change_to.is_some() {
                wr.firmware("; PALETTE_TOWER_END");
                wr.firmware("G4 S0");
                wr.firmware("G92 E0");
            }
            wr.events.push(Event::Retract);
            wr.events.push(Event::Lift(z + tcfg.z_hop_mm));
            Ok(())
        };

        for &slot in &layer.order {
            if slot != current {
                visit_tower(
                    &mut wr,
                    &mut serp,
                    current,
                    Some(slot),
                    false,
                    &mut tower_wall_done,
                    &mut report,
                )?;
                current = slot;
                at_tower = true;
            } else if at_tower {
                wr.events.push(Event::Lift(z + tcfg.z_hop_mm));
            }
            if at_tower {
                at_tower = false;
                // Return over the part at hop height, then drop to the layer.
                if let Some((_, l)) = layer_plans
                    .iter()
                    .find(|(zp, l)| zp.slot == slot && l.has_deposition())
                    && let Some(p) = l.paths.iter().find(|p| p.role != PathRole::Travel)
                    && let Some(s) = p.segments.first()
                {
                    wr.events.push(Event::CrossTower(s.start()));
                }
                wr.events.push(Event::Lift(z));
            }
            wr.firmware(format!("; TOOL:T{slot}"));
            wr.flow_ratio = plan.flow_ratio_for_slot(slot);
            wr.source.tool = plan.nozzle_id_for_slot(slot);
            let mut rows = Vec::new();
            for (region, zp) in plan.zones.iter().enumerate() {
                if zp.slot == slot
                    && let Some(l) = zp.stage1.plan.layers.get(li)
                {
                    if let Some(source) = zp.color_region {
                        if !l.has_deposition() {
                            continue;
                        }
                        if zp.woven {
                            for (i, p) in l.paths.iter().enumerate() {
                                let Some(seg) = p.segments.first() else {
                                    return Err(SlicerError::SlicingFailed(
                                        "empty woven path".into(),
                                    ));
                                };
                                // Visit the circular sectors in angular order.
                                let axis = usize::from(plan.config.optical_raster_y);
                                let cross = 1 - axis;
                                if seg.start()[cross] != seg.end()[cross] {
                                    rows.push((
                                        f64::NEG_INFINITY,
                                        i as f64,
                                        source,
                                        &zp.stage1.plan,
                                        l,
                                        i,
                                    ));
                                    continue;
                                }
                                let x = seg.start()[axis];
                                let y = seg.start()[cross];
                                let along = if seg.end()[axis] > x { x } else { -x };
                                rows.push((y, along, source, &zp.stage1.plan, l, i));
                            }
                            continue;
                        }
                        wr.firmware(format!("; COLOR_REGION:{source}"));
                        wr.source.region = source;
                    } else {
                        wr.source.region = region;
                    }
                    wr.paths(&zp.stage1.plan, l, plan.config.scarf.as_ref());
                }
            }
            // Preserve the paint tag on every piece while traversing
            // contiguous same-spool pieces without lifting or traveling.
            rows.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            // Finish isolated optical patches in raster order. Keep the global
            // sweep for circular sectors and joined same-tool paint spans.
            if !plan.config.optical_stacks.is_empty()
                && rows.iter().all(|row| row.0.is_finite())
                && !rows.array_windows().any(|&[a, b]| {
                    let (_, _, from, _, left, i) = a;
                    let (_, _, to, _, right, j) = b;
                    from != to
                        && left.paths[i].segments[0].end() == right.paths[j].segments[0].start()
                })
            {
                rows.sort_by_key(|row| row.2);
            }
            for (_, _, source, print, l, i) in rows {
                wr.firmware(format!("; COLOR_REGION:{source}"));
                wr.source.region = source;
                wr.path_range(print, l, None, i..i + 1);
            }
        }
        if layer.tower && (!tower_wall_done || serp.s < need_s - 1e-6) {
            visit_tower(
                &mut wr,
                &mut serp,
                current,
                None,
                true,
                &mut tower_wall_done,
                &mut report,
            )?;
            wr.events.push(Event::Lift(z));
            at_tower = true;
        }
    }
    let (mut program, scarf_report) = crate::ops::schedule(wr, &writer_plan, &start_plan)?;
    // Studio counts only G1/2/3 when attaching progress to motion. Its
    // parser counts G0 too. With thousands of rapid moves those clocks
    // drift apart. Emit explicit, feed-controlled G1 travel on the H3C
    // before reconciliation and verification, as the stock writer does.
    if palette {
        crate::bambu_3mf::h3c::cycle::approach(&mut program, bundle.unwrap(), base)?;
        for instruction in &mut program.ops {
            if let crate::program::Instruction::Motion(m) = instruction
                && m.kind == crate::program::Kind::Rapid
            {
                m.kind = crate::program::Kind::Move;
            }
        }
    }
    for instruction in program.instructions() {
        if let crate::program::Instruction::Motion(m) = instruction
            && m.kind == crate::program::Kind::Deposit
        {
            report.per_slot_e_mm[m.material] += m.e;
            if matches!(m.feature, Some(Feature::Tower | Feature::Purge)) {
                report.prime_tower_e_mm += m.e;
                report.prime_tower_volume_mm3 +=
                    m.e * plan.slot_profile(m.material).material.filament_area_mm2();
            }
            if m.feature == Some(Feature::Purge) {
                report.purge_e_mm += m.e;
            }
        }
    }
    if plan.chamber_temp_c.is_some_and(|c| c > 0.0) {
        program.firmware("M141 S0 ; shut off chamber heater");
    }
    // Ensure all used physical heaters are explicitly cooled down on multi-nozzle jobs.
    if needs_thermal {
        let mut heaters = BTreeSet::new();
        for z in &plan.zones {
            if let Some(ht) = plan.heater_t_for_slot(z.slot) {
                heaters.insert(ht);
            }
        }
        for ht in heaters {
            program.firmware(format!("M104 T{ht} S0 ; shut off heater {ht}"));
        }
    }

    // Finalize exact volume & mass accounting per slot and for the prime tower.
    for slot in 0..slot_count {
        let sp = plan.slot_profile(slot);
        let fil_area = sp.material.filament_area_mm2();
        let vol_mm3 = report.per_slot_e_mm[slot] * fil_area;
        let mass_g = (vol_mm3 / 1000.0) * sp.material.density_g_cm3;
        report.per_slot_volume_mm3[slot] = vol_mm3;
        report.per_slot_mass_g[slot] = mass_g;
    }

    if plan.config.scarf.is_some() {
        report.scarf = Some(scarf_report);
    }
    let totals = program.accounting(base, &first.stage1.report.summary);
    let gcode = program.gcode();
    program.reconcile(&crate::program::reader::parse_multimaterial(&gcode, plan))?;
    Ok(MmGcode {
        estimated_time_s: totals.summary.estimated_time_s,
        checkpoints: totals.checkpoints,
        gcode,
        report,
    })
}
