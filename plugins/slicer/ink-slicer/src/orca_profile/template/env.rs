use super::{LayerContext, default_vitrification_temp_c};
use crate::error::{Result, SlicerError};
use crate::orca_profile::bundle::ResolvedOrcaBundle;
use crate::plan::PrintPlan;
use serde_json::{Map, Value as JsonValue};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Val {
    Num(f64),
    Bool(bool),
    Str(String),
    List(Vec<Val>),
}

impl Val {
    pub(super) fn as_bool(&self) -> bool {
        match self {
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0 && !n.is_nan(),
            Val::Str(s) => {
                let t = s.trim();
                !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false")
            }
            Val::List(v) => match v.as_slice() {
                [] => false,
                [one] => one.as_bool(),
                many => many.iter().any(Val::as_bool),
            },
        }
    }

    pub(super) fn as_num(&self) -> Result<f64> {
        match self {
            Val::Num(n) => Ok(*n),
            Val::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Val::Str(s) => {
                let t = s.trim();
                t.parse::<f64>()
                    .or_else(|_| t.strip_suffix('%').unwrap_or("").trim().parse::<f64>())
                    .map_err(|_| {
                        SlicerError::InvalidConfig(format!(
                            "template expression expected number, got string '{s}'"
                        ))
                    })
            }
            Val::List(v) => v
                .first()
                .ok_or_else(|| {
                    SlicerError::InvalidConfig(
                        "template expression indexed empty list as number".into(),
                    )
                })?
                .as_num(),
        }
    }

    pub(super) fn as_string(&self) -> Result<String> {
        match self {
            Val::Str(s) => Ok(s.clone()),
            Val::Num(n) => format_num(*n),
            Val::Bool(b) => Ok(if *b { "1" } else { "0" }.into()),
            Val::List(v) => match v.first() {
                Some(first) => first.as_string(),
                None => Ok(String::new()),
            },
        }
    }

    pub(super) fn index(&self, idx: i64) -> Result<Val> {
        match self {
            Val::List(items) => {
                if items.is_empty() {
                    return Err(SlicerError::InvalidConfig(format!(
                        "template index [{idx}] into empty list"
                    )));
                }
                if idx >= 0 && (idx as usize) < items.len() {
                    Ok(items[idx as usize].clone())
                } else if idx >= 0 {
                    // Match OrcaSlicer's ConfigOptionVector::get_at fallback to element 0.
                    Ok(items[0].clone())
                } else {
                    Err(SlicerError::InvalidConfig(format!(
                        "negative template index [{idx}]"
                    )))
                }
            }
            // Orca stores some 1-extruder options as scalars while templates index [0].
            scalar => {
                if idx >= 0 {
                    Ok(scalar.clone())
                } else {
                    Err(SlicerError::InvalidConfig(format!(
                        "negative template index [{idx}]"
                    )))
                }
            }
        }
    }

    pub(super) fn scalar_view(&self) -> &Val {
        match self {
            Val::List(v) if !v.is_empty() => &v[0],
            other => other,
        }
    }
}

fn format_num(n: f64) -> Result<String> {
    if !n.is_finite() {
        return Err(SlicerError::InvalidConfig(format!(
            "template expression produced non-finite number {n}"
        )));
    }
    let n = if n.abs() < 1e-12 { 0.0 } else { n };
    if (n - n.round()).abs() < 1e-9 && n.abs() < 1e15 {
        return Ok(format!("{}", n.round() as i64));
    }
    let mut s = format!("{n:.6}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".into();
    }
    Ok(s)
}

pub(super) struct TemplateEnv<'a> {
    // Template precision affects the executable calibration feed in H3C macros.
    pub(super) studio_numbers: bool,
    pub(super) vars: HashMap<String, Val>,
    pub(super) raw_machine: &'a Map<String, JsonValue>,
    pub(super) raw_filament: &'a Map<String, JsonValue>,
    pub(super) raw_process: &'a Map<String, JsonValue>,
}

impl<'a> TemplateEnv<'a> {
    pub(super) fn render(&self, value: &Val) -> Result<String> {
        if self.studio_numbers
            && let Val::Num(n) = value.scalar_view()
            && n.is_finite()
            && n.abs() >= 0.0001
            && n.abs() < 1e6
        {
            // Stock placeholders use six significant digits (defaultfloat).
            let places = (5. - n.abs().log10().floor()) as usize;
            let mut text = format!("{n:.places$}");
            if text.contains('.') {
                text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
            }
            return Ok(text);
        }
        value.as_string()
    }

    pub(super) fn num(&mut self, k: &str, v: f64) {
        self.vars.insert(k.into(), Val::Num(v));
    }
    pub(super) fn num1(&mut self, k: &str, v: f64) {
        self.vars.insert(k.into(), Val::List(vec![Val::Num(v)]));
    }
    pub(super) fn flag(&mut self, k: &str, v: bool) {
        self.vars.insert(k.into(), Val::Bool(v));
    }
    pub(super) fn text(&mut self, k: &str, v: impl Into<String>) {
        self.vars.insert(k.into(), Val::Str(v.into()));
    }
    pub(super) fn text1(&mut self, k: &str, v: impl Into<String>) {
        self.vars
            .insert(k.into(), Val::List(vec![Val::Str(v.into())]));
    }
    pub(super) fn list(&mut self, k: &str, v: Vec<Val>) {
        self.vars.insert(k.into(), Val::List(v));
    }
    fn xy_pair(&mut self, k: &str, x: f64, y: f64, flat_aliases: bool) {
        self.list(k, vec![Val::Num(x), Val::Num(y)]);
        if flat_aliases {
            self.vars.insert(format!("{k}_0"), Val::Num(x));
            self.vars.insert(format!("{k}_1"), Val::Num(y));
        }
    }

    pub(super) fn from_bundle(
        bundle: &'a ResolvedOrcaBundle,
        plan: &PrintPlan,
        layer_ctx: Option<LayerContext>,
        max_z_override: Option<f64>,
    ) -> Result<Self> {
        let m = &plan.machine;
        let mat = &plan.material;
        let p = &bundle.process;
        let ext = bundle.extruder_idx;

        let raw_m = &bundle.raw_machine;
        let raw_f = &bundle.raw_filament;
        let raw_p = &bundle.raw_process;
        let mut env = Self {
            studio_numbers: false,
            vars: HashMap::new(),
            raw_machine: raw_m,
            raw_filament: raw_f,
            raw_process: raw_p,
        };

        let bed_temp = mat.bed_temp_c;
        let bed_temp_init = mat.effective_initial_layer_bed_temp_c();
        let nozzle_temp = mat.nozzle_temp_c;
        let nozzle_temp_init = mat.effective_initial_layer_nozzle_temp_c();
        let chamber_temp = mat.chamber_temp_c.unwrap_or(0.0);

        let plan_max_z = plan
            .layers
            .last()
            .map_or(plan.settings.layer_height_mm, |l| l.z_gcode_mm);
        let max_layer_z = max_z_override.map_or(plan_max_z, |z| z.max(plan_max_z));
        let first_lh = plan
            .layers
            .first()
            .map_or(plan.settings.layer0_height_mm(), |l| l.layer_height_mm);
        let layer_num = layer_ctx.map_or(0, |c| c.layer_num);
        let layer_z = layer_ctx.map_or(max_layer_z, |c| c.layer_z);

        let (blo, bhi) = plan.bed_bounds_mm;
        let (bed_lo, bed_hi) = m.bed_xy_bounds();
        let first_min_x = blo[0].clamp(bed_lo[0], bed_hi[0]);
        let first_min_y = blo[1].clamp(bed_lo[1], bed_hi[1]);
        let first_max_x = bhi[0].clamp(bed_lo[0], bed_hi[0]);
        let first_max_y = bhi[1].clamp(bed_lo[1], bed_hi[1]);

        let num_extruders = raw_m
            .get("nozzle_diameter")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(1)
            .max(ext + 1);

        let raw_num = |map: &Map<String, JsonValue>, key: &str, default: f64| -> f64 {
            map.get(key)
                .and_then(|v| json_to_val(v).as_num().ok())
                .filter(|x| x.is_finite())
                .unwrap_or(default)
        };
        let raw_str = |map: &Map<String, JsonValue>, key: &str| -> String {
            map.get(key)
                .and_then(|v| json_to_val(v).as_string().ok())
                .unwrap_or_default()
        };

        // --- Temperatures ---
        env.num1("bed_temperature_initial_layer", bed_temp_init);
        env.num("bed_temperature_initial_layer_single", bed_temp_init);
        env.num1("first_layer_bed_temperature", bed_temp_init);
        env.num1("bed_temperature", bed_temp);
        env.num1("nozzle_temperature_initial_layer", nozzle_temp_init);
        env.num1("first_layer_temperature", nozzle_temp_init);
        env.num1("nozzle_temperature", nozzle_temp);
        env.num1("temperature", nozzle_temp);
        env.num1("flush_temperatures", nozzle_temp_init);
        env.num1("idle_temperature", raw_num(raw_f, "idle_temperature", 0.0));

        for base in [
            "hot_plate_temp",
            "textured_plate_temp",
            "cool_plate_temp",
            "eng_plate_temp",
            "textured_cool_plate_temp",
            "supertack_plate_temp",
        ] {
            let init_key = format!("{base}_initial_layer");
            env.num1(base, raw_num(raw_f, base, bed_temp));
            env.vars.insert(
                init_key.clone(),
                Val::List(vec![Val::Num(raw_num(raw_f, &init_key, bed_temp_init))]),
            );
        }

        env.num1("chamber_temperature", chamber_temp);
        env.num("overall_chamber_temperature", chamber_temp);
        env.flag("hold_chamber_temp_for_flat_print", false);
        env.num1(
            "nozzle_temperature_range_low",
            raw_num(raw_f, "nozzle_temperature_range_low", 190.0),
        );
        env.num1(
            "nozzle_temperature_range_high",
            raw_num(raw_f, "nozzle_temperature_range_high", 240.0),
        );

        // --- Geometry & print bounds ---
        env.xy_pair("first_layer_print_min", first_min_x, first_min_y, true);
        env.xy_pair("first_layer_print_max", first_max_x, first_max_y, true);
        env.xy_pair(
            "first_layer_print_size",
            (first_max_x - first_min_x).max(0.0),
            (first_max_y - first_min_y).max(0.0),
            true,
        );
        env.xy_pair(
            "first_layer_center_no_wipe_tower",
            0.5 * (first_min_x + first_max_x),
            0.5 * (first_min_y + first_max_y),
            true,
        );

        let pa = &bundle.printable_area;
        env.xy_pair("print_bed_max", pa.max_mm[0], pa.max_mm[1], false);
        env.xy_pair("print_bed_min", pa.min_mm[0], pa.min_mm[1], false);
        let pa_size = pa.size_mm();
        env.xy_pair("print_bed_size", pa_size[0], pa_size[1], false);
        let area_str = pa
            .polygon_mm
            .iter()
            .map(|pt| format!("{}x{}", pt[0], pt[1]))
            .collect::<Vec<_>>()
            .join(",");
        env.text("printable_area", area_str);
        env.num("printable_height", m.bed_size_mm[2]);
        env.num("max_print_height", m.bed_size_mm[2]);
        env.num("max_layer_z", max_layer_z);
        env.num("max_print_z", max_layer_z);
        env.num("total_layer_count", plan.depositing_layer_count() as f64);
        env.num("first_layer_height", first_lh);
        env.num("initial_layer_print_height", first_lh);
        env.num("layer_height", plan.settings.layer_height_mm);
        env.num("layer_num", layer_num as f64);
        env.num("layer_z", layer_z);
        env.num("z_offset", raw_num(raw_m, "z_offset", 0.0));

        // --- Extruder / filament / bed / speed ---
        for k in [
            "initial_extruder",
            "initial_no_support_extruder",
            "initial_tool",
            "current_extruder",
            "initial_filament_id",
            "initial_no_support_filament_id",
            "current_filament_id",
        ] {
            env.num(k, 0.0);
        }
        for k in [
            "filament_extruder_id",
            "initial_nozzle_id",
            "initial_no_support_nozzle_id",
            "current_nozzle_id",
        ] {
            env.num(k, ext as f64);
        }
        env.num("initial_no_support_hotend", -1.0);
        env.num("current_hotend", -1.0);
        env.num1("filament_map", (ext + 1) as f64);

        let slot_count = num_extruders.max(2);
        let first_fil_slots: Vec<Val> = (0..slot_count)
            .map(|i| Val::Num(if i == ext { 0.0 } else { -1.0 }))
            .collect();
        env.list("first_non_support_filaments", first_fil_slots.clone());
        env.list("first_non_support_hotend", vec![Val::Num(-1.0); slot_count]);
        env.list("first_filaments", first_fil_slots);
        env.list(
            "is_extruder_used",
            (0..slot_count).map(|i| Val::Bool(i == ext)).collect(),
        );

        let nozzle_diameters: Vec<Val> = match raw_m.get("nozzle_diameter") {
            Some(JsonValue::Array(a)) if !a.is_empty() => a.iter().map(json_to_val).collect(),
            _ => vec![Val::Num(m.nozzle_diameter_mm); num_extruders],
        };
        env.list("nozzle_diameter", nozzle_diameters.clone());
        env.list("nozzle_diameter_at_nozzle_id", nozzle_diameters);

        let fil_type_str = {
            let raw_t = raw_str(raw_f, "filament_type");
            if raw_t.trim().is_empty() {
                mat.name.clone()
            } else {
                raw_t
            }
        };
        let fil_type_upper = fil_type_str.to_ascii_uppercase();
        env.text1("filament_type", fil_type_str);
        let filament_id = {
            let raw_id = raw_str(raw_f, "filament_id");
            if raw_id.trim().is_empty() {
                crate::bambu_3mf::bambu_tray_info_idx_for(&mat.name)?.to_string()
            } else {
                raw_id
            }
        };
        env.text1("filament_ids", filament_id);
        let is_bbl_fil = bundle.filament_profile.starts_with("Bambu ")
            || raw_str(raw_f, "filament_vendor")
                .to_ascii_lowercase()
                .contains("bambu");
        env.flag("is_all_bbl_filament", is_bbl_fil);
        env.flag("has_tpu_in_first_layer", fil_type_upper.contains("TPU"));
        let vit_temp = raw_num(
            raw_f,
            "temperature_vitrification",
            default_vitrification_temp_c(&fil_type_upper),
        );
        env.num1("temperature_vitrification", vit_temp);
        env.num("min_vitrification_temperature", vit_temp);
        env.num1(
            "fins_extrude_safe_temp",
            raw_num(raw_f, "fins_extrude_safe_temp", 0.0),
        );
        env.text("curr_bed_type", bundle.bed_type.clone());

        let outer_vol_speed =
            (p.speeds.outer_wall * p.line_widths.outer_wall * plan.settings.layer_height_mm)
                .min(m.max_volumetric_flow_mm3_s)
                .max(1.0);
        env.num("outer_wall_volumetric_speed", outer_vol_speed);
        env.num1("filament_max_volumetric_speed", m.max_volumetric_flow_mm3_s);
        env.num1(
            "flush_volumetric_speeds",
            m.max_volumetric_flow_mm3_s.min(21.0),
        );
        env.num1("filament_density", mat.density_g_cm3);
        env.num1("filament_diameter", mat.filament_diameter_mm);
        env.num1("retraction_length", m.retraction_mm);
        env.num1("z_hop", p.retraction.z_hop_mm);
        for k in [
            "has_wipe_tower",
            "enable_prime_tower",
            "spiral_mode",
            "wipe_tower_center_pos_valid",
            "long_retraction_when_ec",
            "scan_first_layer",
        ] {
            env.flag(k, false);
        }
        for k in [
            "wipe_tower_x",
            "wipe_tower_y",
            "wipe_tower_center_pos_x",
            "wipe_tower_center_pos_y",
            "total_toolchanges",
        ] {
            env.num(k, 0.0);
        }
        let long_retract_cut = raw_f
            .get("enable_long_retraction_when_cut")
            .or_else(|| raw_m.get("long_retractions_when_cut"))
            .map(|v| json_to_val(v).as_bool())
            .unwrap_or(false);
        env.flag("long_retraction_when_cut", long_retract_cut);
        let retract_cut_dist = raw_num(
            raw_f,
            "retraction_distances_when_cut",
            raw_num(raw_m, "retraction_distances_when_cut", 18.0),
        );
        env.num("retraction_distance_when_cut", retract_cut_dist);
        env.num("retraction_distance_when_ec", retract_cut_dist);
        env.num1("retraction_distances_when_cut", retract_cut_dist);
        env.num1("additional_cooling_fan_speed", p.cooling.aux_fan_percent);
        env.num("max_additional_fan", p.cooling.aux_fan_percent);
        env.num1(
            "close_additional_fan_first_x_layers",
            raw_num(
                raw_f,
                "close_additional_fan_first_x_layers",
                p.cooling.close_fan_first_layers as f64,
            ),
        );
        env.num1(
            "additional_fan_full_speed_layer",
            raw_num(
                raw_f,
                "additional_fan_full_speed_layer",
                p.cooling.full_fan_speed_layer as f64,
            ),
        );
        env.num1(
            "first_x_layer_fan_speed",
            raw_num(raw_f, "first_x_layer_fan_speed", 0.0),
        );
        env.num("curr_y_acceleration_limit", m.max_accel_mm_s2);
        let cooling_filter = raw_p
            .get("cooling_filter_enabled")
            .or_else(|| raw_m.get("cooling_filter_enabled"))
            .map(|v| json_to_val(v).as_bool())
            .unwrap_or(false);
        env.flag("cooling_filter_enabled", cooling_filter);
        env.num("travel_speed", p.speeds.travel);
        env.num("initial_layer_speed", p.speeds.initial_layer);
        env.num("outer_wall_speed", p.speeds.outer_wall);
        env.num("default_acceleration", p.accelerations.default);
        env.num("outer_wall_acceleration", p.accelerations.outer_wall);
        env.num1("pressure_advance", mat.pressure_advance.unwrap_or(0.0));

        // Vendor/firmware metadata & common Orca/Bambu/Prusa profile options.
        env.flag(
            "support_air_filtration",
            raw_m
                .get("support_air_filtration")
                .map(|v| json_to_val(v).as_bool())
                .unwrap_or(false),
        );
        env.list(
            "activate_air_filtration",
            vec![Val::Bool(
                raw_f
                    .get("activate_air_filtration")
                    .map(|v| json_to_val(v).as_bool())
                    .unwrap_or(false),
            )],
        );
        let exhaust_pct = raw_num(raw_f, "during_print_exhaust_fan_speed", 0.0);
        env.num1(
            "during_print_exhaust_fan_speed_num",
            (exhaust_pct.clamp(0.0, 100.0) * 2.55).round(),
        );
        env.text("printer_notes", raw_str(raw_m, "printer_notes"));
        env.text1("filament_notes", raw_str(raw_f, "filament_notes"));
        env.text(
            "printer_model",
            bundle.printer_model.clone().unwrap_or_default(),
        );
        env.text("printer_preset", bundle.machine_profile.clone());
        env.text("print_preset", bundle.process_profile.clone());
        env.text("plate_name", "plate_1");
        env.text("print_sequence", "by layer");
        let bed_mesh_algo = raw_str(raw_m, "bed_mesh_algo");
        env.text(
            "bed_mesh_algo",
            if bed_mesh_algo.is_empty() {
                "lagrange".into()
            } else {
                bed_mesh_algo
            },
        );

        Ok(env)
    }

    pub(super) fn get(&self, key: &str) -> Result<Val> {
        if let Some(v) = self.vars.get(key) {
            return Ok(v.clone());
        }
        // Handle `_0` / `_1` flat-indexed aliases like `first_layer_print_min_0`.
        if let Some((base, suffix)) = key.rsplit_once('_')
            && let Ok(idx) = suffix.parse::<i64>()
            && let Some(base_val) = self.vars.get(base)
        {
            return base_val.index(idx);
        }
        // Fallback into resolved raw profile maps (process -> filament -> machine).
        for map in [self.raw_process, self.raw_filament, self.raw_machine] {
            if let Some(jv) = map.get(key) {
                return Ok(json_to_val(jv));
            }
        }
        Err(SlicerError::InvalidConfig(format!(
            "unknown G-code template variable '{key}'"
        )))
    }
}

pub(super) fn json_to_val(v: &JsonValue) -> Val {
    match v {
        JsonValue::Null => Val::Str(String::new()),
        JsonValue::Bool(b) => Val::Bool(*b),
        JsonValue::Number(n) => Val::Num(n.as_f64().unwrap_or(0.0)),
        JsonValue::String(s) => {
            let t = s.trim();
            if t == "nil" {
                Val::Str(String::new())
            } else if let Ok(n) = t.parse::<f64>()
                && n.is_finite()
            {
                Val::Num(n)
            } else {
                Val::Str(s.clone())
            }
        }
        JsonValue::Array(arr) => Val::List(arr.iter().map(json_to_val).collect()),
        JsonValue::Object(_) => Val::Str(v.to_string()),
    }
}
