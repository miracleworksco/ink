use super::{
    Accuracy, Cooling, LineWidths, OverhangSlowdown, ProcessSpec, ResolvedOrcaBundle, Retraction,
    RoleAccelerations, RoleJerks, RoleSpeeds, ScarfSeam, Seam,
};
use crate::error::{Result, SlicerError};
use crate::orca_profile::values::{FloatOrPercent, PrintableArea, Profile, parse_bool};
use crate::profile::{GcodeFlavor, MachineSpec, MaterialSpec};
use crate::toolhead::ToolheadEnvelope;
use serde_json::Value;

/// Orca's `BedType` enum, in declaration order (some machine models store the index).
const BED_TYPES: [&str; 7] = [
    "Default Plate",
    "Cool Plate",
    "Engineering Plate",
    "High Temp Plate",
    "Textured PEI Plate",
    "Textured Cool Plate",
    "Supertack Plate",
];

/// A bed type by name or Orca enum index (`"4"`), `Default Plate` excluded.
fn bed_type_name(raw: &str) -> Option<&'static str> {
    let t = raw.trim();
    let name = match t.parse::<usize>() {
        Ok(i) => BED_TYPES.get(i).copied(),
        Err(_) => BED_TYPES
            .iter()
            .copied()
            .find(|b| b.eq_ignore_ascii_case(t)),
    };
    name.filter(|n| *n != BED_TYPES[0])
}

/// Orca's `Preset::get_default_bed_type`: the machine's (or its model's) `default_bed_type`;
/// an unreadable one is the high-temp plate; none at all is the cool plate for the X1 / P1
/// families (model ids `BL-P001`, `BL-P002`, `C13`) and the high-temp plate otherwise.
pub(in crate::orca_profile) fn default_bed_type(raw: &str, model_id: &str) -> &'static str {
    match bed_type_name(raw) {
        Some(n) => n,
        None if raw.trim().is_empty() && matches!(model_id, "BL-P001" | "BL-P002" | "C13") => {
            "Cool Plate"
        }
        None => "High Temp Plate",
    }
}

/// A bed type's filament temperature key and Orca's default for that key.
fn bed_temp_key(bed_type: &str) -> Result<(String, &'static str, f64)> {
    let t = bed_type_name(bed_type).unwrap_or("");
    Ok(match t {
        "Cool Plate" => (t.into(), "cool_plate_temp", 35.0),
        "Engineering Plate" => (t.into(), "eng_plate_temp", 45.0),
        "High Temp Plate" => (t.into(), "hot_plate_temp", 45.0),
        "Textured PEI Plate" => (t.into(), "textured_plate_temp", 45.0),
        "Textured Cool Plate" => (t.into(), "textured_cool_plate_temp", 40.0),
        "Supertack Plate" => (t.into(), "supertack_plate_temp", 35.0),
        _ => {
            return Err(SlicerError::InvalidConfig(format!(
                "unknown bed type '{bed_type}' (expected one of {})",
                BED_TYPES[1..].join(", ")
            )));
        }
    })
}

/// Everything the bundle builder needs besides the three resolved profiles.
pub(in crate::orca_profile) struct Context {
    pub vendor: String,
    pub extruder_variant: String,
    pub printer_model_id: Option<String>,
    pub bed_type: String,
    pub toolhead: Option<ToolheadEnvelope>,
    pub warnings: Vec<String>,
}

fn positive(what: &str, profile: &Profile, v: f64) -> Result<f64> {
    if v.is_finite() && v > 0.0 {
        Ok(v)
    } else {
        Err(SlicerError::InvalidConfig(format!(
            "{} profile '{}': {what} must be > 0, got {v}",
            profile.kind.as_str(),
            profile.name
        )))
    }
}

/// Orca's width for one role (`Flow::extrusion_width`): the role's own width, `0` falling back
/// to `line_width`; a percentage of the nozzle; `0` throughout meaning the automatic width
/// (the nozzle for top surfaces, 1.125 nozzles for everything else).
fn line_width(p: &Profile, key: &str, nozzle: f64) -> Result<f64> {
    let own = p.fop(key)?.unwrap_or(FloatOrPercent::Abs(0.0));
    let v = if own == FloatOrPercent::Abs(0.0) {
        p.fop("line_width")?.unwrap_or(FloatOrPercent::Abs(0.0))
    } else {
        own
    };
    Ok(match v {
        FloatOrPercent::Percent(_) => v.resolve(nozzle),
        FloatOrPercent::Abs(w) if w > 0.0 => w,
        _ if key == "top_surface_line_width" => nozzle,
        _ => 1.125 * nozzle,
    })
}

/// Read a per-variant machine/filament key at `p.variant.unwrap_or(p.extruder)` (falling back
/// to index 0), handling Orca's comma-separated entries and `"nil"` sentinels.
fn variant_raw(p: &Profile, key: &str) -> Option<String> {
    let idx = p.variant.unwrap_or(p.extruder);
    let mut slots: Vec<Option<String>> = Vec::new();
    let push = |s: &str, out: &mut Vec<Option<String>>| {
        for part in s.split(',') {
            let t = part.trim();
            out.push((!t.is_empty() && t != "nil").then(|| t.to_string()));
        }
    };
    let scalar = |v: &Value| -> Option<String> {
        match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some((if *b { "1" } else { "0" }).to_string()),
            _ => None,
        }
    };
    match p.map.get(key)? {
        Value::Array(a) => {
            for elem in a {
                match scalar(elem) {
                    Some(s) => push(&s, &mut slots),
                    None => slots.push(None),
                }
            }
        }
        v => push(&scalar(v)?, &mut slots),
    }
    match slots.get(idx) {
        Some(slot) => slot.clone(),
        None => slots.first().cloned().flatten(),
    }
}

fn variant_fop(p: &Profile, key: &str) -> Result<Option<FloatOrPercent>> {
    match variant_raw(p, key) {
        None => Ok(None),
        Some(s) => FloatOrPercent::parse(&s).map(Some).ok_or_else(|| {
            SlicerError::InvalidConfig(format!(
                "{} profile '{}': {key} = '{s}' is not a number or percentage",
                p.kind.as_str(),
                p.name
            ))
        }),
    }
}

fn variant_num(p: &Profile, key: &str) -> Result<Option<f64>> {
    Ok(variant_fop(p, key)?.map(|(FloatOrPercent::Abs(v) | FloatOrPercent::Percent(v))| v))
}

fn variant_flag(p: &Profile, key: &str) -> Result<Option<bool>> {
    match variant_raw(p, key) {
        None => Ok(None),
        Some(s) => parse_bool(&s).map(Some).ok_or_else(|| {
            SlicerError::InvalidConfig(format!(
                "{} profile '{}': {key} = '{s}' is not a boolean",
                p.kind.as_str(),
                p.name
            ))
        }),
    }
}

/// A G-code template verbatim (not trimmed), picking the selected extruder slot when
/// array-valued (falling back to index 0, and returning `None` if empty).
fn template(p: &Profile, key: &str) -> Option<String> {
    match p.map.get(key)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Array(a) => a
            .get(p.extruder)
            .or_else(|| a.first())
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        _ => None,
    }
}

pub(in crate::orca_profile) fn build(
    machine: &Profile,
    filament: &Profile,
    process: &Profile,
    mut ctx: Context,
) -> Result<ResolvedOrcaBundle> {
    let warn = &mut ctx.warnings;

    // --- Machine geometry -------------------------------------------------------------------
    let nozzle = positive(
        "nozzle_diameter",
        machine,
        machine.num_or("nozzle_diameter", 0.4)?,
    )?;
    let area_points = machine.list("printable_area");
    let printable_area = if area_points.is_empty() {
        PrintableArea::parse(&["0x0,200x0,200x200,0x200".to_string()])
    } else {
        PrintableArea::parse(&area_points)
    }
    .ok_or_else(|| {
        SlicerError::InvalidConfig(format!(
            "machine profile '{}': printable_area {area_points:?} is not a polygon of 'XxY' points",
            machine.name
        ))
    })?;
    let extruder_printable_area = match machine.raw("extruder_printable_area") {
        Some(s) => Some(
            PrintableArea::parse(std::slice::from_ref(&s)).ok_or_else(|| {
                SlicerError::InvalidConfig(format!(
                    "machine profile '{}': extruder_printable_area '{s}' is not a polygon",
                    machine.name
                ))
            })?,
        ),
        None => None,
    };
    let mut height = positive(
        "printable_height",
        machine,
        machine.num_or("printable_height", 100.0)?,
    )?;
    if let Some(h) = machine.num("extruder_printable_height")?
        && h > 0.0
    {
        height = height.min(h);
    }
    let (bed_origin, [w, d]) = match &extruder_printable_area {
        Some(ea) => {
            let min_x = printable_area.min_mm[0].max(ea.min_mm[0]);
            let min_y = printable_area.min_mm[1].max(ea.min_mm[1]);
            let max_x = printable_area.max_mm[0].min(ea.max_mm[0]);
            let max_y = printable_area.max_mm[1].min(ea.max_mm[1]);
            if !(max_x > min_x && max_y > min_y) {
                return Err(SlicerError::InvalidConfig(format!(
                    "machine profile '{}': extruder_printable_area {:?}..{:?} does not intersect printable_area {:?}..{:?}",
                    machine.name,
                    ea.min_mm,
                    ea.max_mm,
                    printable_area.min_mm,
                    printable_area.max_mm
                )));
            }
            ([min_x, min_y], [max_x - min_x, max_y - min_y])
        }
        None => (printable_area.min_mm, printable_area.size_mm()),
    };

    // --- Machine kinematics -----------------------------------------------------------------
    let travel = positive(
        "travel_speed",
        process,
        process.num_or("travel_speed", 120.0)?,
    )?;
    let mut max_speed = machine
        .num_or("machine_max_speed_x", 500.0)?
        .min(machine.num_or("machine_max_speed_y", 500.0)?);
    if max_speed <= 0.0 {
        warn.push(format!(
            "machine '{}' states no X/Y speed limit; capping at its travel speed {travel} mm/s",
            machine.name
        ));
        max_speed = travel;
    }
    let mut max_accel = f64::INFINITY;
    for (key, orca_default) in [
        ("machine_max_acceleration_extruding", 1500.0),
        ("machine_max_acceleration_x", 1000.0),
        ("machine_max_acceleration_y", 1000.0),
    ] {
        let v = machine.num_or(key, orca_default)?;
        if v > 0.0 {
            max_accel = max_accel.min(v);
        }
    }
    if !max_accel.is_finite() {
        max_accel = positive(
            "default_acceleration (the machine states no acceleration limit)",
            process,
            process.num_or("default_acceleration", 500.0)?,
        )?;
        warn.push(format!(
            "machine '{}' states no acceleration limit; using the process default {max_accel} mm/s^2",
            machine.name
        ));
    }
    let max_z_speed = match machine.num("machine_max_speed_z")? {
        Some(v) if v.is_finite() && v > 0.0 => v.clamp(0.5, 1000.0),
        _ => 20.0,
    };
    let max_volumetric = positive(
        "filament_max_volumetric_speed",
        filament,
        filament.num_or("filament_max_volumetric_speed", 2.0)?,
    )?;

    // --- Retraction: a filament value overrides the machine's unless it is `nil` ------------
    let pick = |fkey: &str, mkey: &str, default: f64| -> Result<f64> {
        Ok(match filament.num(fkey)? {
            Some(v) => v,
            None => machine.num_or(mkey, default)?,
        })
    };
    let retract_len = pick("filament_retraction_length", "retraction_length", 0.8)?;
    let retract_speed = pick("filament_retraction_speed", "retraction_speed", 30.0)?;
    let deretract = match pick("filament_deretraction_speed", "deretraction_speed", 0.0)? {
        v if v > 0.0 => v,
        _ => retract_speed,
    };
    let min_travel = match variant_num(filament, "filament_retraction_minimum_travel")? {
        Some(v) => v,
        None => variant_num(machine, "retraction_minimum_travel")?.unwrap_or(1.5),
    }
    .clamp(0.0, 100.0);
    let retract_before_wipe_pct = match variant_fop(filament, "filament_retract_before_wipe")?
        .or(variant_fop(machine, "retract_before_wipe")?)
    {
        Some(FloatOrPercent::Percent(v) | FloatOrPercent::Abs(v)) if v.is_finite() => {
            Some(v.clamp(0.0, 100.0))
        }
        _ => None,
    };
    let retract_when_changing_layer =
        match variant_flag(filament, "filament_retract_when_changing_layer")? {
            Some(b) => b,
            None => variant_flag(machine, "retract_when_changing_layer")?.unwrap_or(true),
        };
    let wipe_on = match filament.flag("filament_wipe")? {
        Some(b) => b,
        None => machine.flag("wipe")?.unwrap_or(false),
    };
    let wipe = if wipe_on {
        pick("filament_wipe_distance", "wipe_distance", 1.0)?
    } else {
        0.0
    };
    let z_hop = pick("filament_z_hop", "z_hop", 0.4)?;
    let z_hop_type = variant_raw(filament, "filament_z_hop_types")
        .or_else(|| variant_raw(machine, "z_hop_types"))
        .unwrap_or_else(|| "Normal Lift".into());

    let printer_model = machine.text("printer_model");
    let gcode_flavor = machine
        .text("gcode_flavor")
        .unwrap_or_else(|| "marlin".into());
    let bambu = ctx.vendor == "BBL"
        || printer_model
            .as_deref()
            .is_some_and(|m| m.starts_with("Bambu Lab"));
    let flavor = if gcode_flavor.eq_ignore_ascii_case("klipper") {
        GcodeFlavor::Klipper
    } else if bambu {
        GcodeFlavor::Bambu
    } else {
        GcodeFlavor::Prusa
    };

    let machine_spec = MachineSpec {
        name: machine.name.clone(),
        printer_model: printer_model.clone(),
        bed_origin_mm: bed_origin,
        bed_size_mm: [w, d, height],
        nozzle_diameter_mm: nozzle,
        max_volumetric_flow_mm3_s: max_volumetric,
        max_print_speed_mm_s: max_speed,
        max_travel_speed_mm_s: travel.min(max_speed),
        max_accel_mm_s2: max_accel,
        retraction_mm: retract_len,
        retraction_speed_mm_s: retract_speed,
        wipe_distance_mm: wipe,
        max_z_speed_mm_s: max_z_speed,
        deretraction_speed_mm_s: Some(deretract),
        retraction_minimum_travel_mm: Some(min_travel),
        retract_before_wipe_pct,
        max_nozzle_temp_c: None,
        max_bed_temp_c: None,
        arc_support: true,
        flavor,
    };

    // --- Material ---------------------------------------------------------------------------
    let (bed_type, bed_key, bed_default) = bed_temp_key(&ctx.bed_type)?;
    let bed_temp = filament.num_or(bed_key, bed_default)?;
    let bed_init_key = format!("{bed_key}_initial_layer");
    let initial_layer_bed_temp = filament
        .num(&bed_init_key)?
        .filter(|v| v.is_finite() && (0.0..=160.0).contains(v));
    if bed_temp <= 0.0 {
        warn.push(format!(
            "filament '{}' sets {bed_key} = 0: Orca treats '{bed_type}' as unsupported for it",
            filament.name
        ));
    }
    let layer_cooling = filament
        .flag("slow_down_for_layer_cooling")?
        .unwrap_or(true);
    let slow_down_layer_time = filament.num_or("slow_down_layer_time", 5.0)?;
    let fan_cooling_layer_time = filament
        .num("fan_cooling_layer_time")?
        .filter(|v| v.is_finite() && *v > 0.0);
    let fan_max = filament.num_or("fan_max_speed", 100.0)?;
    let mut fan_min = filament.num_or("fan_min_speed", 20.0)?;
    if fan_min > fan_max {
        warn.push(format!(
            "filament '{}' sets fan_min_speed {fan_min}% above fan_max_speed {fan_max}%; using {fan_max}% for both",
            filament.name
        ));
        fan_min = fan_max;
    }
    let nozzle_temp = filament.num_or("nozzle_temperature", 200.0)?;
    let initial_layer_nozzle_temp = filament
        .num("nozzle_temperature_initial_layer")?
        .filter(|v| v.is_finite() && (150.0..=450.0).contains(v));
    let chamber_temp = filament
        .num("chamber_temperature")?
        .or(filament.num("chamber_temperatures")?)
        .filter(|v| v.is_finite() && (0.0..=100.0).contains(v));
    let pressure_advance = match filament.flag("enable_pressure_advance")? {
        Some(false) => None,
        Some(true) => filament
            .num("pressure_advance")?
            .filter(|v| v.is_finite() && (0.0..=2.0).contains(v)),
        None => filament
            .num("pressure_advance")?
            .filter(|v| v.is_finite() && *v > 0.0 && *v <= 2.0),
    };
    let xy_hole = process.num_or("xy_hole_compensation", 0.0)?;
    let mat_name = filament
        .text("filament_type")
        .unwrap_or_else(|| "PLA".into());
    let raw_density = filament.num_or("filament_density", 0.0)?;
    let density_g_cm3 = if raw_density.is_finite() && raw_density > 0.0 {
        raw_density
    } else if raw_density == 0.0 {
        let fallback = match mat_name.trim().to_ascii_uppercase().as_str() {
            "ABS" | "ASA" => 1.04,
            "PETG" => 1.27,
            "TPU" | "TPE" => 1.21,
            "PA" | "PA-CF" | "NYLON" => 1.14,
            "PC" => 1.20,
            _ => 1.24,
        };
        warn.push(format!(
            "filament '{}' leaves filament_density at 0; using default {fallback} g/cm^3 for {mat_name}",
            filament.name
        ));
        fallback
    } else {
        positive("filament_density", filament, raw_density)?
    };
    let material = MaterialSpec {
        name: mat_name,
        nozzle_temp_c: nozzle_temp,
        bed_temp_c: bed_temp,
        min_layer_time_s: if layer_cooling {
            slow_down_layer_time
        } else {
            0.0
        },
        fan_min_percent: fan_min,
        fan_max_percent: fan_max,
        filament_diameter_mm: filament.num_or("filament_diameter", 1.75)?,
        density_g_cm3,
        hole_xy_compensation_mm: xy_hole,
        initial_layer_nozzle_temp_c: initial_layer_nozzle_temp,
        initial_layer_bed_temp_c: initial_layer_bed_temp,
        fan_cooling_layer_time_s: fan_cooling_layer_time,
        chamber_temp_c: chamber_temp,
        pressure_advance,
    };

    // --- Process ----------------------------------------------------------------------------
    let layer_height = positive(
        "layer_height",
        process,
        process.num_or("layer_height", 0.2)?,
    )?;
    let top_layers = process.count_or("top_shell_layers", 4)?;
    let bottom_layers = process.count_or("bottom_shell_layers", 3)?;
    let outer_wall_speed = process.num_or("outer_wall_speed", 60.0)?;
    let default_accel = process.num_or("default_acceleration", 500.0)?;
    let accel = |key: &str, orca_default: f64| -> Result<f64> {
        let v = process
            .fop(key)?
            .unwrap_or(FloatOrPercent::Abs(orca_default))
            .resolve(default_accel);
        Ok(if v > 0.0 { v } else { default_accel })
    };
    let max_jerk = ["machine_max_jerk_x", "machine_max_jerk_y"]
        .into_iter()
        .filter_map(|k| machine.num(k).transpose())
        .collect::<Result<Vec<f64>>>()?
        .into_iter()
        .filter(|v| *v > 0.0)
        .fold(f64::INFINITY, f64::min);
    let default_jerk = process.num_or("default_jerk", 0.0)?.max(0.0);
    let jerk = |key: &str, orca_default: f64| -> Result<f64> {
        let v = process.num_or(key, orca_default)?;
        Ok(if v > 0.0 { v } else { default_jerk }.min(max_jerk))
    };
    let jerks = RoleJerks {
        default: default_jerk.min(max_jerk),
        initial_layer: jerk("initial_layer_jerk", 9.0)?,
        outer_wall: jerk("outer_wall_jerk", 9.0)?,
        inner_wall: jerk("inner_wall_jerk", 9.0)?,
        top_surface: jerk("top_surface_jerk", 9.0)?,
        infill: jerk("infill_jerk", 9.0)?,
        travel: jerk("travel_jerk", 12.0)?,
    };
    let mut overhang_speeds = [None; 4];
    for (q, slot) in overhang_speeds.iter_mut().enumerate() {
        let key = format!("overhang_{}_4_speed", q + 1);
        let v = process
            .fop(&key)?
            .map_or(0.0, |v| v.resolve(outer_wall_speed));
        *slot = (v > 0.0).then_some(v);
    }
    let seam_slope = process
        .text("seam_slope_type")
        .unwrap_or_else(|| "none".into());
    let pattern = process
        .text("sparse_infill_pattern")
        .unwrap_or_else(|| "crosshatch".into());
    if pattern != "gyroid" && !pattern.contains("cubic") {
        warn.push(format!(
            "infill pattern '{pattern}' has no ink-slicer equivalent; slicing gyroid at the same density"
        ));
    }
    let process_spec = ProcessSpec {
        layer_height_mm: layer_height,
        initial_layer_height_mm: process.num_or("initial_layer_print_height", 0.2)?,
        line_widths: LineWidths {
            default: line_width(process, "line_width", nozzle)?,
            initial_layer: line_width(process, "initial_layer_line_width", nozzle)?,
            outer_wall: line_width(process, "outer_wall_line_width", nozzle)?,
            inner_wall: line_width(process, "inner_wall_line_width", nozzle)?,
            top_surface: line_width(process, "top_surface_line_width", nozzle)?,
            internal_solid_infill: line_width(process, "internal_solid_infill_line_width", nozzle)?,
            sparse_infill: line_width(process, "sparse_infill_line_width", nozzle)?,
        },
        wall_loops: process.count_or("wall_loops", 2)?,
        top_shell_layers: top_layers,
        bottom_shell_layers: bottom_layers,
        top_skin_thickness_mm: (top_layers as f64 * layer_height)
            .max(process.num_or("top_shell_thickness", 0.0)?),
        bottom_skin_thickness_mm: (bottom_layers as f64 * layer_height)
            .max(process.num_or("bottom_shell_thickness", 0.0)?),
        sparse_infill_density: process.num_or("sparse_infill_density", 20.0)? / 100.0,
        sparse_infill_pattern: pattern,
        speeds: RoleSpeeds {
            initial_layer: process.num_or("initial_layer_speed", 30.0)?,
            initial_layer_infill: process.num_or("initial_layer_infill_speed", 60.0)?,
            outer_wall: outer_wall_speed,
            inner_wall: process.num_or("inner_wall_speed", 60.0)?,
            top_surface: process.num_or("top_surface_speed", 100.0)?,
            internal_solid_infill: process.num_or("internal_solid_infill_speed", 100.0)?,
            sparse_infill: process.num_or("sparse_infill_speed", 100.0)?,
            bridge: process.num_or("bridge_speed", 25.0)?,
            gap_infill: process.num_or("gap_infill_speed", 30.0)?,
            travel,
        },
        accelerations: RoleAccelerations {
            default: default_accel,
            initial_layer: accel("initial_layer_acceleration", 300.0)?,
            outer_wall: accel("outer_wall_acceleration", 500.0)?,
            inner_wall: accel("inner_wall_acceleration", 10000.0)?,
            top_surface: accel("top_surface_acceleration", 500.0)?,
            bridge: match process.fop("bridge_acceleration")? {
                Some(fop) => {
                    let v = fop.resolve(default_accel);
                    if v > 0.0 { v } else { 0.0 }
                }
                None => 0.0,
            },
            travel: {
                let mut t = accel("travel_acceleration", 10000.0)?;
                if let Some(cap) = machine.num("machine_max_acceleration_travel")?
                    && cap > 0.0
                    && t > 0.0
                {
                    t = t.min(cap);
                }
                t
            },
        },
        jerks,
        overhang: OverhangSlowdown {
            enabled: process.flag("enable_overhang_speed")?.unwrap_or(true),
            speeds_mm_s: overhang_speeds,
            fan_speed_percent: filament.num_or("overhang_fan_speed", 100.0)?,
            fan_threshold_percent: match filament.fop("overhang_fan_threshold") {
                Ok(Some(v)) => Some(v.resolve(100.0)),
                _ => None,
            },
        },
        cooling: Cooling {
            fan_min_percent: fan_min,
            fan_max_percent: fan_max,
            close_fan_first_layers: filament.count_or("close_fan_the_first_x_layers", 1)?,
            full_fan_speed_layer: filament.count_or("full_fan_speed_layer", 0)?,
            aux_fan_percent: filament.num_or("additional_cooling_fan_speed", 0.0)?,
            slow_down_layer_time_s: slow_down_layer_time,
            slow_down_min_speed_mm_s: filament.num_or("slow_down_min_speed", 10.0)?,
            fan_cooling_layer_time_s: fan_cooling_layer_time,
        },
        retraction: Retraction {
            length_mm: retract_len,
            speed_mm_s: retract_speed,
            deretraction_speed_mm_s: deretract,
            wipe_distance_mm: wipe,
            z_hop_mm: z_hop,
            minimum_travel_mm: min_travel,
            retract_before_wipe_pct,
            retract_when_changing_layer,
            z_hop_type,
        },
        seam: Seam {
            position: process
                .text("seam_position")
                .unwrap_or_else(|| "aligned".into()),
            scarf: if seam_slope.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(ScarfSeam {
                    applies_to: seam_slope,
                    length_mm: process.num_or("seam_slope_min_length", 20.0)?,
                })
            },
        },
        accuracy: Accuracy {
            flow_ratio: filament.num_or("filament_flow_ratio", 1.0)?,
            elephant_foot_mm: process.num_or("elefant_foot_compensation", 0.0)?,
            xy_hole_mm: xy_hole,
            xy_contour_mm: process.num_or("xy_contour_compensation", 0.0)?,
        },
        bridge_flow: match process.num("bridge_flow")? {
            Some(v) if v != 0.0 => v,
            _ => 1.0,
        },
        infill_wall_overlap: match process.fop("infill_wall_overlap")? {
            Some(FloatOrPercent::Percent(p)) if p.is_finite() => (p / 100.0).clamp(0.0, 1.0),
            Some(FloatOrPercent::Abs(v)) if v.is_finite() => {
                (if v > 1.0 { v / 100.0 } else { v }).clamp(0.0, 1.0)
            }
            _ => 0.15,
        },
        only_one_wall_top: process.flag("only_one_wall_top")?.unwrap_or(false),
        wall_sequence: process
            .text("wall_sequence")
            .unwrap_or_else(|| "inner wall/outer wall".into()),
        reduce_infill_retraction: process.flag("reduce_infill_retraction")?.unwrap_or(true),
        reduce_crossing_wall: process.flag("reduce_crossing_wall")?.unwrap_or(false),
        arc_fitting: process.flag("enable_arc_fitting")?.unwrap_or(false),
    };

    Ok(ResolvedOrcaBundle {
        vendor: ctx.vendor,
        machine_profile: machine.name.clone(),
        filament_profile: filament.name.clone(),
        process_profile: process.name.clone(),
        extruder_idx: machine.extruder,
        extruder_variant: ctx.extruder_variant,
        printer_model,
        printer_model_id: ctx.printer_model_id,
        gcode_flavor,
        bed_type,
        printable_area,
        extruder_printable_area,
        machine: machine_spec,
        material,
        process: process_spec,
        nonplanar_head: machine.text("nonplanar_head"),
        toolhead: ctx.toolhead,
        machine_start_gcode: template(machine, "machine_start_gcode"),
        machine_end_gcode: template(machine, "machine_end_gcode"),
        filament_start_gcode: template(filament, "filament_start_gcode"),
        filament_end_gcode: template(filament, "filament_end_gcode"),
        layer_change_gcode: template(machine, "layer_change_gcode"),
        before_layer_change_gcode: template(machine, "before_layer_change_gcode"),
        change_filament_gcode: template(machine, "change_filament_gcode"),
        warnings: ctx.warnings,
        raw_machine: machine.map.clone(),
        raw_filament: filament.map.clone(),
        raw_process: process.map.clone(),
    })
}
