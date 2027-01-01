//! Plate G-code renderers for official Bambu Lab profiles and built-in X2D single/multi-material.

use super::body::{emit_bambu_print_body, find_first_xy, upgrade_bare_x2d_toolchanges};
use super::config_block::{
    emit_bambu_config_block, emit_bambu_header_block, emit_multimaterial_bambu_config_block,
};
use super::macros::{
    X2dStartParams, emit_x2d_end_gcode, emit_x2d_layer_change, emit_x2d_start_gcode,
};
use super::{BambuFilamentEntry, BambuProfileMeta, BuildPlateType, X2dNozzleSlot};
use crate::error::{Result, SlicerError};
use crate::motion_quality::fan_pwm;
use crate::multimaterial::{MmGcode, MmPlan};
use crate::orca_profile::ResolvedOrcaBundle;
use crate::plan::PrintPlan;
use crate::plan::ProgramAccounting;
use std::fmt::Write;

fn validate_bambu_bundle(
    fn_name: &str,
    bundle: &ResolvedOrcaBundle,
    meta: &BambuProfileMeta,
) -> Result<()> {
    if meta.is_h3c_palette() && !crate::bambu_3mf::h3c::has_stock_rack(bundle) {
        return Err(SlicerError::InvalidConfig(
            "H3C Palette requires the stock nine-hotend 0.4 mm rack".into(),
        ));
    }
    if !bundle.is_bambu() {
        return Err(SlicerError::InvalidConfig(format!(
            "{fn_name} requires a Bambu Lab profile (got vendor '{}' / model '{}')",
            bundle.vendor, meta.printer_model
        )));
    }
    if bundle
        .machine_start_gcode
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
        || bundle
            .machine_end_gcode
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(SlicerError::InvalidConfig(format!(
            "Bambu profile '{}' is missing machine_start_gcode or machine_end_gcode templates",
            bundle.machine_profile
        )));
    }
    Ok(())
}

fn emit_bundle_start_preamble(
    out: &mut String,
    plan: &PrintPlan,
    total_min: u64,
    expanded_start: &str,
    standby: Option<(&MmPlan, &[BambuFilamentEntry])>,
    first_xy: Option<(f64, f64)>,
    envelope: Option<&[String; 4]>,
) {
    let _ = writeln!(out, "; EXECUTABLE_BLOCK_START");
    let _ = writeln!(out, "M73 P0 R{total_min}");
    if let Some(limits) = envelope {
        for command in limits {
            writeln!(out, "{command}").unwrap();
        }
        out.push_str("M106 S0\nM106 P2 S0\nM106 P10 S0\n");
    }
    let _ = writeln!(out, "; FEATURE: Custom");
    let _ = writeln!(out, "; MACHINE_START_GCODE_START");
    out.push_str(expanded_start);
    if !expanded_start.ends_with('\n') {
        out.push('\n');
    }
    let _ = writeln!(out, "; MACHINE_START_GCODE_END");
    if let Some((mm_plan, filaments)) = standby {
        emit_multimaterial_standby_preamble(out, mm_plan, filaments);
    }

    // Guarantee clean modal state and safe XY approach above the prime line before the verified
    // print body begins (strictly outside PRINT_BODY_START..PRINT_BODY_END so core motion matches
    // line for line).
    if envelope.is_some() {
        out.push_str("G90\nG21\nM83\nM981 S1 P20000\n");
    } else {
        let _ = writeln!(out, "G21 ; millimeters");
        let _ = writeln!(out, "G90 ; absolute positioning");
        let _ = writeln!(out, "M83 ; relative extrusion");
    }
    let _ = writeln!(out, "M204 S{:.0}", plan.machine.max_accel_mm_s2);
    if envelope.is_some() {
        // The coordinated approach and its retraction are part of the
        // verified H3C core. The initial lift follows this preamble.
        return;
    }
    let _ = writeln!(out, "G92 E0");
    let clear_z = 2.0_f64.min(plan.machine.bed_size_mm[2]);
    let travel = "G0";
    let _ = writeln!(
        out,
        "{travel} Z{clear_z:.2} F1200 ; clear prime line before XY approach"
    );
    if let Some((fx, fy)) = first_xy {
        let _ = writeln!(
            out,
            "{travel} X{fx:.4} Y{fy:.4} F12000.0 ; safe XY approach above bed"
        );
    }
}

fn emit_profile_layer_hooks(
    out: &mut String,
    idx: usize,
    before: Option<String>,
    lc: Option<String>,
    aux_pwm: Option<u8>,
    aux_start_layer: usize,
) {
    let mut emitted_m73_l = false;
    let mut emitted_m991 = false;
    if let Some(before) = before
        && !before.trim().is_empty()
    {
        out.push_str(&before);
        if !before.ends_with('\n') {
            out.push('\n');
        }
    }
    if let Some(lc) = lc
        && !lc.trim().is_empty()
    {
        for line in lc.lines() {
            let code = line.split(';').next().unwrap_or("").trim();
            if code.starts_with("M73 ") && code.contains('L') {
                emitted_m73_l = true;
            }
            if code.starts_with("M991") {
                emitted_m991 = true;
            }
        }
        out.push_str(&lc);
        if !lc.ends_with('\n') {
            out.push('\n');
        }
    }
    if let Some(pwm) = aux_pwm {
        if idx == 0 {
            let _ = writeln!(out, "M106 P2 S0");
        } else if idx == aux_start_layer {
            let _ = writeln!(out, "M106 P2 S{pwm}");
        }
    }
    if !emitted_m73_l {
        let _ = writeln!(out, "M73 L{}", idx + 1);
    }
    if !emitted_m991 {
        let _ = writeln!(out, "M991 S0 P{idx} ; notify layer change");
    }
}

fn emit_bundle_end_epilogue(out: &mut String, expanded_end: &str) {
    let _ = writeln!(out, "M73 P100 R0");
    let _ = writeln!(out, "; MACHINE_END_GCODE_START");
    let _ = writeln!(out, "; FEATURE: Custom");
    out.push_str(expanded_end);
    if !expanded_end.ends_with('\n') {
        out.push('\n');
    }
    let _ = writeln!(out, "; MACHINE_END_GCODE_END");
}

fn bundle_aux_fan_config(plan: &PrintPlan, bundle: &ResolvedOrcaBundle) -> (Option<u8>, usize) {
    let q = &plan.motion_quality;
    let close_layers = q.close_fan_first_layers.unwrap_or(1);
    let aux_pwm = (!bundle.template_owns_aux_fan())
        .then(|| q.aux_fan_pct.filter(|&p| p > 0.0).map(fan_pwm))
        .flatten();
    let aux_start_layer = q.aux_fan_start_layer.max(close_layers).max(1);
    (aux_pwm, aux_start_layer)
}

/// Render complete multi-material Bambu Lab `Metadata/plate_1.gcode` for any official Bambu Lab
/// profile bundle (`X2D`, `H3C`, `H2D`, `H2C`, `X1C`, `A1`, ...).
pub(crate) fn render_multimaterial_bambu_plate_gcode(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    bundle: &ResolvedOrcaBundle,
    meta: &BambuProfileMeta,
    filaments: &[BambuFilamentEntry],
    est_time_s: f64,
) -> Result<String> {
    validate_bambu_bundle("render_multimaterial_bambu_plate_gcode", bundle, meta)?;
    let plan = &mm_plan.zones[0].stage1.plan;
    // Tool-change lifts are temporary travel, not model height.
    let max_layer_z = mm_plan
        .layers
        .last()
        .map_or(plan.settings.layer_height_mm, |l| l.z_gcode_mm);
    let total_time_s = est_time_s.max(1.0);
    let total_min = (total_time_s / 60.0).ceil() as u64;

    let mm_ctx = crate::multimaterial::emit_multi_extruder_context(mm_plan, Some(bundle))?;
    // Mesh the tower as well as the part. The first zone alone excludes it.
    let mut start_plan = plan.clone();
    if mm_plan.layers.first().is_some_and(|l| l.tower) {
        let (lo, hi) = &mut start_plan.bed_bounds_mm;
        for axis in 0..2 {
            lo[axis] = lo[axis].min(mm_plan.tower.lo[axis]);
            hi[axis] = hi[axis].max(mm_plan.tower.hi[axis]);
        }
    }
    let expanded_start =
        bundle.expand_start_gcode_for_multimaterial(&start_plan, &mm_ctx, Some(max_layer_z))?;

    let mut layer_start_slots: Vec<usize> = Vec::with_capacity(mm_plan.layers.len());
    let mut active_cursor = mm_plan.initial_slot;
    for l in &mm_plan.layers {
        layer_start_slots.push(active_cursor);
        if let Some(&last_slot) = l.order.last() {
            active_cursor = last_slot;
        }
    }
    let mut end_ctx = mm_ctx.clone();
    end_ctx.current_slot = active_cursor;
    let expanded_end =
        bundle.expand_end_gcode_for_multimaterial(plan, &end_ctx, Some(max_layer_z))?;

    let mut out = String::with_capacity(
        mm_gcode.gcode.len() + expanded_start.len() + expanded_end.len() + 12_288,
    );
    emit_bambu_header_block(
        &mut out,
        plan,
        filaments,
        meta,
        Some((mm_plan, mm_gcode)),
        mm_plan.layers.len(),
        mm_plan.layers.last().map_or(max_layer_z, |l| l.z_gcode_mm),
        total_time_s,
    );
    emit_multimaterial_bambu_config_block(&mut out, mm_plan, meta, filaments);
    let palette = crate::bambu_3mf::h3c::palette_cycle(bundle, mm_plan.tool_changes);
    let controls = palette
        .then(|| crate::bambu_3mf::h3c::cycle::Controls::resolve(bundle, plan, &mm_ctx))
        .transpose()?;
    let envelope = palette
        .then(|| crate::bambu_3mf::thermal::schedule::envelope(bundle))
        .transpose()?;
    emit_bundle_start_preamble(
        &mut out,
        plan,
        total_min,
        &expanded_start,
        Some((mm_plan, filaments)),
        find_first_xy(&mm_gcode.gcode),
        envelope.as_ref(),
    );

    if palette {
        let z = mm_plan.layers[0].z_gcode_mm + bundle.process.retraction.z_hop_mm;
        let feed = plan.machine.max_travel_speed_mm_s * 60.;
        let z = format!("{z:.4}");
        let z = z
            .trim_end_matches('0')
            .trim_end_matches('.')
            .trim_start_matches('0');
        writeln!(out, "G1 Z{z} F{feed:.0}").unwrap();
    }

    let (aux_pwm, aux_start_layer) = if palette {
        (None, 0)
    } else {
        bundle_aux_fan_config(plan, bundle)
    };
    emit_bambu_print_body(
        &mut out,
        plan,
        if palette { &[] } else { &mm_gcode.checkpoints },
        &mm_gcode.gcode,
        controls.as_ref(),
        |out, idx, z_mm| {
            let mut layer_ctx = mm_ctx.clone();
            layer_ctx.current_slot = layer_start_slots
                .get(idx)
                .copied()
                .unwrap_or(mm_plan.initial_slot);
            let before = bundle.expand_before_layer_change_gcode_for_multimaterial(
                plan,
                &layer_ctx,
                idx,
                z_mm,
                Some(max_layer_z),
            )?;
            let lc = bundle.expand_layer_change_gcode_for_multimaterial(
                plan,
                &layer_ctx,
                idx,
                z_mm,
                Some(max_layer_z),
            )?;
            emit_profile_layer_hooks(out, idx, before, lc, aux_pwm, aux_start_layer);
            Ok(())
        },
    )?;

    if palette {
        if mm_plan.layers.len() > 1 {
            out.push_str("M1003 S0\n");
        }
        crate::bambu_3mf::h3c::finish::emit(&mut out, mm_plan, mm_gcode, bundle)?;
        out.push_str("M106 S0\nM106 P2 S0\nM106 P10 S0\nM981 S0 P20000\n");
    }
    emit_bundle_end_epilogue(&mut out, &expanded_end);
    if palette {
        return crate::bambu_3mf::thermal::schedule::progress(&out, bundle, mm_plan.tool_changes);
    }
    Ok(out)
}

/// Render complete Bambu Lab `Metadata/plate_1.gcode` for ANY official Bambu Lab profile bundle
/// (`A1 mini`, `A1`, `P1S`, `P2S`, `X1C`, `X2D`, `H2D`, `H2C`, `H2S`, `H3C`, ...) by expanding
/// its official start/filament/layer/end templates around `verified_core_gcode`.
pub(crate) fn render_bambu_profile_plate_gcode(
    plan: &PrintPlan,
    accounting: &ProgramAccounting,
    verified_core_gcode: &str,
    bundle: &ResolvedOrcaBundle,
    meta: &BambuProfileMeta,
) -> Result<String> {
    validate_bambu_bundle("render_bambu_profile_plate_gcode", bundle, meta)?;
    let max_layer_z = plan
        .layers
        .last()
        .map_or(plan.settings.layer_height_mm, |l| l.z_gcode_mm)
        .max(accounting.max_body_z);
    let summary = &accounting.summary;
    let total_time_s = summary.estimated_time_s;
    let total_min = (total_time_s / 60.0).ceil() as u64;

    let expanded_start = bundle.expand_start_gcode_with_max_z(plan, Some(max_layer_z))?;
    let expanded_end = bundle.expand_end_gcode_with_max_z(plan, Some(max_layer_z))?;

    let mut out = String::with_capacity(
        verified_core_gcode.len() + expanded_start.len() + expanded_end.len() + 8192,
    );
    // The physical model stops at the last layer. The machine macros still
    // need the higher travel clearance when the nozzle hops.
    let model_z = if meta.is_h3c_palette() {
        plan.layers.last().map_or(max_layer_z, |l| l.z_gcode_mm)
    } else {
        max_layer_z
    };
    emit_bambu_header_block(
        &mut out,
        plan,
        &[BambuFilamentEntry::single(plan, meta, summary)],
        meta,
        None,
        summary.layer_count,
        model_z,
        total_time_s,
    );
    emit_bambu_config_block(&mut out, plan, meta, None);
    emit_bundle_start_preamble(
        &mut out,
        plan,
        total_min,
        &expanded_start,
        None,
        accounting.first_xy,
        None,
    );

    let (aux_pwm, aux_start_layer) = bundle_aux_fan_config(plan, bundle);
    emit_bambu_print_body(
        &mut out,
        plan,
        &accounting.checkpoints,
        verified_core_gcode,
        None,
        |out, idx, z_mm| {
            let before =
                bundle.expand_before_layer_change_gcode(plan, idx, z_mm, Some(max_layer_z))?;
            let lc = bundle.expand_layer_change_gcode(plan, idx, z_mm, Some(max_layer_z))?;
            emit_profile_layer_hooks(out, idx, before, lc, aux_pwm, aux_start_layer);
            Ok(())
        },
    )?;

    emit_bundle_end_epilogue(&mut out, &expanded_end);
    Ok(out)
}

fn x2d_bed_flush_trim(
    plan: &PrintPlan,
    max_flow_mm3_s: f64,
    bed_temp: i32,
    plate: BuildPlateType,
) -> (f64, f64, f64, f64, f64, f64, f64, f64) {
    let (blo, bhi) = plan.bed_bounds_mm;
    let (bed_lo, bed_hi) = plan.machine.bed_xy_bounds();
    let first_min_x = blo[0].clamp(bed_lo[0], bed_hi[0]);
    let first_min_y = blo[1].clamp(bed_lo[1], bed_hi[1]);
    let first_size_x = (bhi[0] - blo[0]).clamp(1.0, (bed_hi[0] - first_min_x).max(1.0));
    let first_size_y = (bhi[1] - blo[1]).clamp(1.0, (bed_hi[1] - first_min_y).max(1.0));
    let flush_vol = max_flow_mm3_s.min(21.0);
    let flush_feed = (flush_vol / 2.4053) * 60.0;
    let dyn_cali_f = flush_vol / 2.4;
    let prime_f = flush_vol / 2.0 / 2.4053;
    let z_trim = match (bed_temp > 70, plate) {
        (true, BuildPlateType::TexturedPei) => -0.003,
        (true, BuildPlateType::SmoothPei) => 0.017,
        (false, BuildPlateType::TexturedPei) => 0.002,
        (false, BuildPlateType::SmoothPei) => 0.022,
    };
    (
        first_min_x,
        first_min_y,
        first_size_x,
        first_size_y,
        flush_feed,
        dyn_cali_f,
        prime_f,
        z_trim,
    )
}

/// Render complete multi-material Bambu Lab X2D `Metadata/plate_1.gcode` using the built-in X2D
/// dual-nozzle start/layer/end templates.
pub(crate) fn render_multimaterial_x2d_plate_gcode(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    plate: BuildPlateType,
    meta: &BambuProfileMeta,
    filaments: &[BambuFilamentEntry],
    est_time_s: f64,
) -> Result<String> {
    let plan = &mm_plan.zones[0].stage1.plan;
    let m = &plan.machine;
    let q = &plan.motion_quality;
    // Tool-change lifts are temporary travel, not model height.
    let max_layer_z = mm_plan
        .layers
        .last()
        .map_or(plan.settings.layer_height_mm, |l| l.z_gcode_mm);

    let init_entry = filaments
        .iter()
        .find(|f| f.slot == mm_plan.initial_slot)
        .unwrap_or(&filaments[0]);
    let bed_temp = filaments.iter().map(|f| f.bed_temp_c).max().unwrap_or(60);
    let init_bed_temp = filaments
        .iter()
        .map(|f| f.init_bed_temp_c)
        .max()
        .unwrap_or(bed_temp);
    let init_nozzle_temp = init_entry.init_nozzle_temp_c;
    let (t0_temp, t0_slot) = filaments
        .iter()
        .find(|f| f.nozzle_id == 0)
        .map_or((init_nozzle_temp, 0), |f| (f.init_nozzle_temp_c, f.slot));
    let (t1_temp, t1_slot) = filaments
        .iter()
        .find(|f| f.nozzle_id == 1)
        .map_or((init_nozzle_temp, 0), |f| (f.init_nozzle_temp_c, f.slot));
    let chamber_temp = mm_plan
        .chamber_temp_c
        .map_or(meta.chamber_temp_c, |c| c.round() as i32);
    let preheat_t = init_entry.filament_map_id % 2;
    let (
        first_min_x,
        first_min_y,
        first_size_x,
        first_size_y,
        flush_feed,
        dyn_cali_f,
        prime_f,
        z_trim,
    ) = x2d_bed_flush_trim(plan, init_entry.max_volumetric_flow_mm3_s, bed_temp, plate);

    let upgraded_body = if mm_plan.tool_changes > 0
        && !mm_gcode
            .gcode
            .contains(crate::multimaterial::TOOLCHANGE_BLOCK_START)
    {
        Some(upgrade_bare_x2d_toolchanges(
            mm_plan,
            filaments,
            &mm_gcode.gcode,
            &mm_gcode.checkpoints,
        )?)
    } else {
        None
    };
    let core_gcode = upgraded_body.as_deref().unwrap_or(&mm_gcode.gcode);

    let total_time_s = est_time_s.max(1.0);
    let total_min = (total_time_s / 60.0).ceil() as u64;
    let mut out = String::with_capacity(core_gcode.len() + 24_576);

    emit_bambu_header_block(
        &mut out,
        plan,
        filaments,
        meta,
        Some((mm_plan, mm_gcode)),
        mm_plan.layers.len(),
        max_layer_z,
        total_time_s,
    );
    emit_multimaterial_bambu_config_block(&mut out, mm_plan, meta, filaments);

    let _ = writeln!(out, "; EXECUTABLE_BLOCK_START");
    let _ = writeln!(out, "M73 P0 R{total_min}");
    let _ = writeln!(out, "; FEATURE: Custom");
    emit_x2d_start_gcode(
        &mut out,
        X2dStartParams {
            bed_temp: init_bed_temp,
            nozzle_temp: init_nozzle_temp,
            chamber_temp,
            fil_type: &init_entry.filament_type,
            preheat_t,
            initial_slot: mm_plan.initial_slot,
            t0_temp,
            t0_slot,
            t1_temp,
            t1_slot,
            nozzle_d: m.nozzle_diameter_mm,
            flush_feed,
            dyn_cali_f,
            prime_f,
            first_min_x,
            first_min_y,
            first_size_x,
            first_size_y,
            max_layer_z,
            z_trim,
            accel: m.max_accel_mm_s2,
        },
    );
    let _ = writeln!(out, "; MACHINE_START_GCODE_END");
    emit_multimaterial_standby_preamble(&mut out, mm_plan, filaments);
    if let Some((fx, fy)) = find_first_xy(core_gcode) {
        let _ = writeln!(
            out,
            "G0 X{fx:.4} Y{fy:.4} F12000.0 ; safe XY approach at Z=1mm"
        );
    }

    let fil_type = init_entry.filament_type.as_str();
    emit_bambu_print_body(
        &mut out,
        plan,
        if upgraded_body.is_some() {
            &[]
        } else {
            &mm_gcode.checkpoints
        },
        core_gcode,
        None,
        |out, idx, _z_mm| {
            emit_x2d_layer_change(out, idx, fil_type, chamber_temp, q);
            Ok(())
        },
    )?;
    let _ = writeln!(out, "M73 P100 R0");
    let _ = writeln!(out, "; MACHINE_END_GCODE_START");
    let _ = writeln!(out, "; FEATURE: Custom");
    emit_x2d_end_gcode(&mut out, max_layer_z);
    Ok(out)
}

/// Render complete Bambu Lab X2D `Metadata/plate_1.gcode` wrapping `verified_core_gcode`.
pub(crate) fn render_x2d_plate_gcode(
    plan: &PrintPlan,
    accounting: &ProgramAccounting,
    verified_core_gcode: &str,
    plate: BuildPlateType,
    nozzle_slot: X2dNozzleSlot,
    filament_color_hex: &str,
) -> Result<String> {
    let m = &plan.machine;
    let mat = &plan.material;
    let q = &plan.motion_quality;
    let (blo, bhi) = plan.bed_bounds_mm;

    if nozzle_slot == X2dNozzleSlot::Right && (blo[0] < 20.5 - 1e-3 || bhi[2] > 256.0 + 1e-3) {
        return Err(SlicerError::InvalidConfig(format!(
            "part bed bounds X=[{:.2}, {:.2}] Z=[{:.2}, {:.2}] exceed X2D right nozzle printable volume (X>=20.5, Z<=256)",
            blo[0], bhi[0], blo[2], bhi[2]
        )));
    }

    let max_layer_z = plan
        .layers
        .last()
        .map_or(plan.settings.layer_height_mm, |l| l.z_gcode_mm)
        .max(accounting.max_body_z);
    let meta = BambuProfileMeta::x2d_builtin(plan, plate, nozzle_slot, filament_color_hex)?;
    let fil_type = meta.filament_type.as_str();
    let bed_temp = mat.bed_temp_c.round() as i32;
    let init_bed_temp = mat.effective_initial_layer_bed_temp_c().round() as i32;
    let init_nozzle_temp = mat.effective_initial_layer_nozzle_temp_c().round() as i32;
    let chamber_temp = meta.chamber_temp_c;
    let preheat_t = nozzle_slot.filament_map_id() % 2;
    let (
        first_min_x,
        first_min_y,
        first_size_x,
        first_size_y,
        flush_feed,
        dyn_cali_f,
        prime_f,
        z_trim,
    ) = x2d_bed_flush_trim(plan, m.max_volumetric_flow_mm3_s, bed_temp, plate);

    let summary = &accounting.summary;
    let total_time_s = summary.estimated_time_s;
    let total_min = (total_time_s / 60.0).ceil() as u64;
    let mut out = String::with_capacity(verified_core_gcode.len() + 20_480);

    emit_bambu_header_block(
        &mut out,
        plan,
        &[BambuFilamentEntry::single(plan, &meta, summary)],
        &meta,
        None,
        summary.layer_count,
        max_layer_z,
        total_time_s,
    );
    emit_bambu_config_block(&mut out, plan, &meta, None);

    let _ = writeln!(out, "; EXECUTABLE_BLOCK_START");
    let _ = writeln!(out, "M73 P0 R{total_min}");
    let _ = writeln!(out, "; FEATURE: Custom");
    emit_x2d_start_gcode(
        &mut out,
        X2dStartParams {
            bed_temp: init_bed_temp,
            nozzle_temp: init_nozzle_temp,
            chamber_temp,
            fil_type,
            preheat_t,
            initial_slot: 0,
            t0_temp: init_nozzle_temp,
            t0_slot: 0,
            t1_temp: init_nozzle_temp,
            t1_slot: 0,
            nozzle_d: m.nozzle_diameter_mm,
            flush_feed,
            dyn_cali_f,
            prime_f,
            first_min_x,
            first_min_y,
            first_size_x,
            first_size_y,
            max_layer_z,
            z_trim,
            accel: m.max_accel_mm_s2,
        },
    );
    let _ = writeln!(out, "; MACHINE_START_GCODE_END");
    if let Some((fx, fy)) = accounting.first_xy {
        let _ = writeln!(
            out,
            "G0 X{fx:.4} Y{fy:.4} F12000.0 ; safe XY approach at Z=1mm"
        );
    }

    emit_bambu_print_body(
        &mut out,
        plan,
        &accounting.checkpoints,
        verified_core_gcode,
        None,
        |out, idx, _z_mm| {
            emit_x2d_layer_change(out, idx, fil_type, chamber_temp, q);
            Ok(())
        },
    )?;
    let _ = writeln!(out, "M73 P100 R0");
    let _ = writeln!(out, "; MACHINE_END_GCODE_START");
    let _ = writeln!(out, "; FEATURE: Custom");
    emit_x2d_end_gcode(&mut out, max_layer_z);
    Ok(out)
}

/// Emit standby preheat commands for any non-initial physical heaters on dual/multi-heater
/// printers (e.g. X2D / H2D using Bambu's `T{(nozzle_id + 1) % 2}` mapping), never emitting
/// `T{n}` standby commands on single-carriage machines (AMS / H3C Vortek).
fn emit_multimaterial_standby_preamble(
    out: &mut String,
    mm_plan: &MmPlan,
    filaments: &[BambuFilamentEntry],
) {
    let Some(init_ht) = mm_plan.heater_t_for_slot(mm_plan.initial_slot) else {
        return;
    };
    let mut handled = std::collections::BTreeSet::new();
    handled.insert(init_ht);
    for f in filaments {
        if let Some(ht) = mm_plan.heater_t_for_slot(f.slot)
            && handled.insert(ht)
        {
            let standby = mm_plan.standby_temp_for_slot(f.slot).round() as i32;
            let _ = writeln!(
                out,
                "M104 S{standby} T{ht} ; standby preheat secondary nozzle"
            );
        }
    }
}
