//! Deterministic, fail-closed OrcaSlicer / Bambu Studio / PrusaSlicer G-code template expander.
//!
//! Evaluates real vendor `machine_start_gcode`, `machine_end_gcode`, `filament_start_gcode`,
//! `filament_end_gcode`, `layer_change_gcode`, and `before_layer_change_gcode` templates with:
//!
//! - Nested conditionals: `{if <expr>}...{elsif <expr>}...{else}...{endif}`
//! - Arithmetic, comparisons, boolean logic, ternary `cond ? a : b`, regex `=~` / `!~`,
//!   and built-in functions (`min`, `max`, `int`, `round`, `floor`, `ceil`, `abs`, `float`,
//!   `digits`, `size`, `random`)
//! - Bracket placeholders `[key]`, `[key[idx]]`, and `[key_0]` / `[key_1]`
//! - Fail-closed post-expansion scan rejecting any leftover `{`, `}`, `[`, `]` in non-comment G-code

mod env;
mod eval;
mod expr;
mod multimaterial;
mod regex;
mod stream;

use super::bundle::ResolvedOrcaBundle;
use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use env::TemplateEnv;
use std::fmt::Write;

/// Canonical marker comments delimiting the independently verified print body inside
/// vendor-wrapped G-code programs (Marlin, Klipper, Prusa, Creality, Bambu, QIDI, ...).
pub const CORE_BODY_START: &str = "; INK_SLICER_PRINT_BODY_START";
pub const CORE_BODY_END: &str = "; INK_SLICER_PRINT_BODY_END";

/// Per-layer evaluation context for template expansion (`layer_num`, `layer_z`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerContext {
    pub layer_num: usize,
    pub layer_z: f64,
}

/// Per-filament / per-extruder parameters for multi-material Orca / Bambu template expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotTemplateSpec {
    /// Logical filament / AMS slot index (0-based).
    pub slot: usize,
    /// Physical extruder / nozzle index (0-based: 0=Left, 1=Right on X2D; 0..8 on H3C).
    pub nozzle_id: usize,
    /// Bambu dynamic hotend-remap id (`-1` when not remapped).
    pub hotend_id: i32,
    /// Filament type string (`"PLA"`, `"TPU"`, `"PETG"`, ...).
    pub filament_type: String,
    /// Bambu tray info id (`"GFA00"`, `"GFU01"`, ...).
    pub filament_id: String,
    pub nozzle_temp_c: f64,
    pub initial_layer_nozzle_temp_c: f64,
    pub bed_temp_c: f64,
    pub initial_layer_bed_temp_c: f64,
    pub chamber_temp_c: f64,
    pub flush_temp_c: f64,
    pub max_volumetric_speed_mm3_s: f64,
    pub flush_volumetric_speed_mm3_s: f64,
    pub filament_diameter_mm: f64,
    pub filament_density_g_cm3: f64,
    pub retraction_length_mm: f64,
    pub retract_length_toolchange_mm: f64,
    pub aux_fan_speed_pct: f64,
    pub close_aux_fan_first_x_layers: usize,
    pub aux_fan_full_speed_layer: usize,
    pub first_x_layer_fan_speed_pct: f64,
    pub cooling_before_tower_c: f64,
    pub vitrification_temp_c: f64,
    pub fins_extrude_safe_temp_c: f64,
    /// Bambu ZHopType enum (`0` = Auto Lift, `1` = Normal Lift, `2` = Slope Lift, `3` = Spiral Lift).
    pub z_hop_type_enum: i32,
    pub is_bbl_filament: bool,
}

fn default_vitrification_temp_c(fil_type_upper: &str) -> f64 {
    if fil_type_upper.contains("TPU") {
        45.0
    } else if fil_type_upper.contains("PETG") {
        70.0
    } else if fil_type_upper.contains("ABS") || fil_type_upper.contains("ASA") {
        100.0
    } else if fil_type_upper.contains("PC") || fil_type_upper.contains("PA") {
        110.0
    } else {
        55.0
    }
}

impl SlotTemplateSpec {
    /// Build a sensible default spec for `slot` from a single-material [`PrintPlan`] and
    /// [`crate::profile::MaterialSpec`].
    pub fn from_material(
        slot: usize,
        nozzle_id: usize,
        mat: &crate::profile::MaterialSpec,
        max_volumetric_speed_mm3_s: f64,
        retraction_length_mm: f64,
    ) -> Result<Self> {
        let fil_type = crate::bambu_3mf::bambu_filament_type_for(&mat.name)?.to_string();
        let filament_id = crate::bambu_3mf::bambu_tray_info_idx_for(&mat.name)?.to_string();
        let vit = default_vitrification_temp_c(&fil_type);
        Ok(Self {
            slot,
            nozzle_id,
            hotend_id: -1,
            filament_type: fil_type,
            filament_id,
            nozzle_temp_c: mat.nozzle_temp_c,
            initial_layer_nozzle_temp_c: mat.effective_initial_layer_nozzle_temp_c(),
            bed_temp_c: mat.bed_temp_c,
            initial_layer_bed_temp_c: mat.effective_initial_layer_bed_temp_c(),
            chamber_temp_c: mat.chamber_temp_c.unwrap_or(0.0),
            flush_temp_c: mat.effective_initial_layer_nozzle_temp_c(),
            max_volumetric_speed_mm3_s,
            flush_volumetric_speed_mm3_s: max_volumetric_speed_mm3_s.min(21.0),
            filament_diameter_mm: mat.filament_diameter_mm,
            filament_density_g_cm3: mat.density_g_cm3,
            retraction_length_mm,
            retract_length_toolchange_mm: 2.0,
            aux_fan_speed_pct: if mat.name.to_ascii_uppercase().contains("PLA") {
                70.0
            } else {
                0.0
            },
            close_aux_fan_first_x_layers: 1,
            aux_fan_full_speed_layer: 2,
            first_x_layer_fan_speed_pct: 0.0,
            cooling_before_tower_c: 0.0,
            vitrification_temp_c: vit,
            fins_extrude_safe_temp_c: 0.0,
            z_hop_type_enum: 0,
            is_bbl_filament: true,
        })
    }

    pub fn active_temp_for_layer(&self, layer_num: usize) -> f64 {
        if layer_num == 0 {
            self.initial_layer_nozzle_temp_c
        } else {
            self.nozzle_temp_c
        }
    }

    pub fn filament_area_mm2(&self) -> f64 {
        let r = 0.5 * self.filament_diameter_mm.max(0.5);
        std::f64::consts::PI * r * r
    }
}

/// Job-level multi-extruder state for expanding start/layer/toolchange/end templates.
#[derive(Clone, Debug, PartialEq)]
pub struct MultiExtruderContext {
    pub slots: Vec<SlotTemplateSpec>,
    pub initial_slot: usize,
    /// Currently active slot (updated across layers and at end-of-print).
    pub current_slot: usize,
    /// First-used filament slot per physical nozzle (in actual print appearance order).
    pub first_slot_per_nozzle: Vec<Option<usize>>,
    pub total_toolchanges: usize,
    pub enable_prime_tower: bool,
    pub prime_tower_center_xy: Option<[f64; 2]>,
    pub has_tpu_in_first_layer: bool,
}

/// Per-toolchange evaluation context for expanding `change_filament_gcode`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolchangeContext {
    pub multi: MultiExtruderContext,
    /// 1-based toolchange counter (`1` for the first toolchange in the print).
    pub toolchange_count: usize,
    pub previous_extruder: usize,
    pub next_extruder: usize,
    pub layer_num: usize,
    pub layer_z: f64,
    pub max_layer_z: f64,
    /// Filament length flushed during this toolchange (mm).
    pub flush_length_mm: f64,
    /// Target XY/Z coordinates after the toolchange completes.
    pub after_toolchange_xyz: [f64; 3],
    /// Whether this toolchange is a prime-tower interface layer.
    pub is_prime_tower_interface: bool,
}

/// Fail-closed check: returns `Err` if any non-comment code line (the portion before `;`)
/// contains an unexpanded template delimiter (`{`, `}`, `[`, `]`).
pub fn verify_no_unexpanded_placeholders(gcode: &str) -> Result<()> {
    for (idx, raw) in gcode.lines().enumerate() {
        let code = raw.split(';').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if code.contains(['{', '}', '[', ']']) {
            return Err(SlicerError::InvalidConfig(format!(
                "unexpanded G-code template placeholder on line {}: `{code}`",
                idx + 1
            )));
        }
    }
    Ok(())
}

/// Returns `true` if the non-comment code portion of `raw_line` (before `;`) contains any
/// unexpanded template delimiter (`{`, `}`, `[`, `]`).
pub(crate) fn line_has_unexpanded_placeholder(raw_line: &str) -> bool {
    let code = raw_line.split(';').next().unwrap_or("").trim();
    !code.is_empty() && code.contains(['{', '}', '[', ']'])
}

/// Expand a single Orca/Prusa/Bambu G-code template string against `bundle`, `plan`, and an
/// optional [`LayerContext`], failing closed if any syntax error, unknown variable, or
/// unexpanded placeholder remains in executable G-code.
pub fn expand_template(
    template: &str,
    bundle: &ResolvedOrcaBundle,
    plan: &PrintPlan,
    layer_ctx: Option<LayerContext>,
) -> Result<String> {
    expand_template_opt_mm(template, bundle, plan, layer_ctx, None, None, None)
}

/// Expand a `change_filament_gcode` template against `bundle`, `plan`, and `tc`, failing closed
/// if any unknown variable, syntax error, or unexpanded placeholder remains in executable G-code.
pub fn expand_change_filament_template(
    template: &str,
    bundle: &ResolvedOrcaBundle,
    plan: &PrintPlan,
    tc: &ToolchangeContext,
) -> Result<String> {
    let layer_ctx = Some(LayerContext {
        layer_num: tc.layer_num,
        layer_z: tc.layer_z,
    });
    expand_template_opt_mm(
        template,
        bundle,
        plan,
        layer_ctx,
        Some(tc.max_layer_z),
        Some(&tc.multi),
        Some(tc),
    )
}

pub(crate) fn expand_template_opt_mm(
    template: &str,
    bundle: &ResolvedOrcaBundle,
    plan: &PrintPlan,
    layer_ctx: Option<LayerContext>,
    max_z_override: Option<f64>,
    mm: Option<&MultiExtruderContext>,
    tc: Option<&ToolchangeContext>,
) -> Result<String> {
    let mut env = TemplateEnv::from_bundle(bundle, plan, layer_ctx, max_z_override)?;
    if let Some(mm) = mm {
        env.apply_multi_extruder(bundle, plan, mm);
    }
    if let Some(tc) = tc {
        env.apply_toolchange(tc);
    }
    let nodes = stream::parse_template(template)?;
    let mut out = String::with_capacity(template.len());
    let mut in_comment = false;
    stream::eval_nodes(&nodes, &env, &mut out, &mut in_comment)?;
    verify_no_unexpanded_placeholders(&out)?;
    Ok(out)
}

/// Wrap `core_gcode` (from `compile_gcode` or `compile_nonplanar_gcode`) with `bundle`'s
/// expanded `machine_start_gcode` + `filament_start_gcode` before [`CORE_BODY_START`] and
/// `filament_end_gcode` + `machine_end_gcode` after [`CORE_BODY_END`], inserting explicit
/// `G21` / `G90` / `M83` / `G92 E0` modal state resets at the start of the print body.
pub(super) fn wrap_core_gcode(
    bundle: &ResolvedOrcaBundle,
    plan: &PrintPlan,
    core_gcode: &str,
) -> Result<String> {
    let body_lines = extract_core_body(core_gcode)?;
    let body_max_z = max_body_z(&body_lines);
    let plan_max_z = plan
        .layers
        .last()
        .map_or(plan.settings.layer_height_mm, |l| l.z_gcode_mm);
    let effective_max_z = plan_max_z.max(body_max_z);

    let first_lh = plan
        .layers
        .first()
        .map_or(plan.settings.layer0_height_mm(), |l| l.layer_height_mm);
    let start_ctx = Some(LayerContext {
        layer_num: 0,
        layer_z: first_lh,
    });
    let end_ctx = Some(LayerContext {
        layer_num: plan.layers.len().saturating_sub(1),
        layer_z: effective_max_z,
    });

    let expand_opt = |tpl: Option<&str>, ctx: Option<LayerContext>| -> Result<Option<String>> {
        tpl.map(|t| expand_template_opt_mm(t, bundle, plan, ctx, Some(effective_max_z), None, None))
            .transpose()
    };
    let machine_start = expand_opt(bundle.machine_start_gcode.as_deref(), start_ctx)?;
    let filament_start = expand_opt(bundle.filament_start_gcode.as_deref(), start_ctx)?;
    let filament_end = expand_opt(bundle.filament_end_gcode.as_deref(), end_ctx)?;
    let machine_end = expand_opt(bundle.machine_end_gcode.as_deref(), end_ctx)?;

    let mut out = String::with_capacity(core_gcode.len() + 4096);

    // Preserve leading header metadata comments from core_gcode (before its start commands).
    for line in core_gcode.lines() {
        let t = line.trim();
        if t.starts_with(';') && !t.starts_with("; LAYER:") && t != CORE_BODY_START {
            let _ = writeln!(out, "{line}");
        } else {
            break;
        }
    }
    let _ = writeln!(
        out,
        "; ORCA_PROFILE: {} | {} | {} (bed: {})",
        bundle.machine_profile, bundle.filament_profile, bundle.process_profile, bundle.bed_type
    );

    emit_marked_section(&mut out, "MACHINE_START_GCODE", machine_start.as_deref());
    emit_marked_section(&mut out, "FILAMENT_START_GCODE", filament_start.as_deref());

    let _ = writeln!(out, "{CORE_BODY_START}");
    // Guarantee clean modal state and firmware motion/PA init regardless of what the vendor start
    // sequence left behind.
    let _ = writeln!(out, "G21 ; millimeters");
    let _ = writeln!(out, "G90 ; absolute positioning");
    let _ = writeln!(out, "M83 ; relative extrusion");
    crate::gcode::emit_flavor_motion_init(&mut out, plan);
    let _ = writeln!(out, "G92 E0");
    for line in &body_lines {
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(out, "{CORE_BODY_END}");

    emit_marked_section(&mut out, "FILAMENT_END_GCODE", filament_end.as_deref());
    emit_marked_section(&mut out, "MACHINE_END_GCODE", machine_end.as_deref());

    verify_no_unexpanded_placeholders(&out)?;
    Ok(out)
}

fn emit_marked_section(out: &mut String, label: &str, body: Option<&str>) {
    if let Some(s) = body {
        let _ = writeln!(out, "; {label}_START");
        out.push_str(s);
        if !s.is_empty() && !s.ends_with('\n') {
            out.push('\n');
        }
        let _ = writeln!(out, "; {label}_END");
    }
}

/// Extract the print body lines from `core_gcode`: either strictly between existing
/// `CORE_BODY_START`..`CORE_BODY_END` delimiters, or from the first `; LAYER:` up to
/// `; END GCODE` (inclusive of any `; NONPLANAR_SKIN` pass before `; END GCODE`).
fn extract_core_body(core_gcode: &str) -> Result<Vec<&str>> {
    let mut lines = Vec::new();
    let has_delim = core_gcode.lines().any(|l| l.trim() == CORE_BODY_START);
    if has_delim {
        let mut in_body = false;
        let mut closed = false;
        for line in core_gcode.lines() {
            let t = line.trim();
            if t == CORE_BODY_START {
                in_body = true;
                continue;
            }
            if t == CORE_BODY_END {
                closed = true;
                break;
            }
            if in_body {
                // Skip redundant modal preamble if re-wrapping; start at first `; LAYER:`.
                if lines.is_empty() && !t.starts_with("; LAYER:") {
                    continue;
                }
                lines.push(line);
            }
        }
        if !closed {
            return Err(SlicerError::InvalidConfig(
                "core G-code has CORE_BODY_START without matching CORE_BODY_END".into(),
            ));
        }
    } else {
        let mut in_body = false;
        for line in core_gcode.lines() {
            let t = line.trim();
            if !in_body {
                if t.starts_with("; LAYER:") {
                    in_body = true;
                    lines.push(line);
                }
                continue;
            }
            if t == "; END GCODE" {
                break;
            }
            lines.push(line);
        }
    }
    if lines.is_empty() {
        return Err(SlicerError::InvalidConfig(
            "core G-code contains no sliced layers to wrap".into(),
        ));
    }
    Ok(lines)
}

fn max_body_z(lines: &[&str]) -> f64 {
    lines
        .iter()
        .map(|l| l.split(';').next().unwrap_or("").trim())
        .filter(|c| matches!(c.split_whitespace().next(), Some("G0" | "G1" | "G2" | "G3")))
        .flat_map(|c| c.split_whitespace().skip(1))
        .filter_map(|t| t.strip_prefix('Z').and_then(|v| v.parse::<f64>().ok()))
        .filter(|v| v.is_finite())
        .fold(0.0, f64::max)
}
