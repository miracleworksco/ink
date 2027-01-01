use super::env::{TemplateEnv, Val, json_to_val};
use super::{MultiExtruderContext, SlotTemplateSpec, ToolchangeContext};
use crate::orca_profile::bundle::ResolvedOrcaBundle;
use crate::plan::PrintPlan;
use serde_json::Value as JsonValue;

impl<'a> TemplateEnv<'a> {
    pub(super) fn apply_multi_extruder(
        &mut self,
        bundle: &ResolvedOrcaBundle,
        plan: &PrintPlan,
        mm: &MultiExtruderContext,
    ) {
        if mm.slots.is_empty() {
            return;
        }
        // The reference spool can be idle on another material's Z stops.
        self.num("total_layer_count", plan.layers.len() as f64);
        let max_slot = mm
            .slots
            .iter()
            .map(|s| s.slot)
            .max()
            .unwrap_or(0)
            .max(mm.initial_slot);
        let n_slots = max_slot + 1;
        let fallback = &mm.slots[0];
        let spec_for = |slot: usize| -> &SlotTemplateSpec {
            mm.slots.iter().find(|s| s.slot == slot).unwrap_or(fallback)
        };
        let dense: Vec<&SlotTemplateSpec> = (0..n_slots).map(spec_for).collect();

        let num_list = |f: fn(&SlotTemplateSpec) -> f64| -> Val {
            Val::List(dense.iter().map(|s| Val::Num(f(s))).collect())
        };
        let str_list = |f: fn(&SlotTemplateSpec) -> String| -> Val {
            Val::List(dense.iter().map(|s| Val::Str(f(s))).collect())
        };

        let num_fields: &[(&str, fn(&SlotTemplateSpec) -> f64)] = &[
            ("nozzle_temperature", |s| s.nozzle_temp_c),
            ("temperature", |s| s.nozzle_temp_c),
            ("nozzle_temperature_initial_layer", |s| {
                s.initial_layer_nozzle_temp_c
            }),
            ("first_layer_temperature", |s| s.initial_layer_nozzle_temp_c),
            ("flush_temperatures", |s| s.flush_temp_c),
            ("bed_temperature", |s| s.bed_temp_c),
            ("bed_temperature_initial_layer", |s| {
                s.initial_layer_bed_temp_c
            }),
            ("first_layer_bed_temperature", |s| {
                s.initial_layer_bed_temp_c
            }),
            ("chamber_temperature", |s| s.chamber_temp_c),
            ("filament_diameter", |s| s.filament_diameter_mm),
            ("filament_density", |s| s.filament_density_g_cm3),
            ("filament_max_volumetric_speed", |s| {
                s.max_volumetric_speed_mm3_s
            }),
            ("flush_volumetric_speeds", |s| {
                s.flush_volumetric_speed_mm3_s
            }),
            ("retraction_length", |s| s.retraction_length_mm),
            ("filament_cooling_before_tower", |s| {
                s.cooling_before_tower_c
            }),
            ("fins_extrude_safe_temp", |s| s.fins_extrude_safe_temp_c),
            ("temperature_vitrification", |s| s.vitrification_temp_c),
            ("additional_cooling_fan_speed", |s| s.aux_fan_speed_pct),
            ("close_additional_fan_first_x_layers", |s| {
                s.close_aux_fan_first_x_layers as f64
            }),
            ("additional_fan_full_speed_layer", |s| {
                s.aux_fan_full_speed_layer as f64
            }),
            ("first_x_layer_fan_speed", |s| s.first_x_layer_fan_speed_pct),
            ("z_hop_types", |s| s.z_hop_type_enum as f64),
            ("filament_nozzle_map", |s| s.nozzle_id as f64),
        ];
        for &(k, f) in num_fields {
            self.vars.insert(k.into(), num_list(f));
        }

        let h3c = bundle.printer_model_id.as_deref() == Some("N10");
        self.list(
            "filament_map",
            dense
                .iter()
                .map(|s| Val::Num(if h3c { 1. } else { (s.nozzle_id + 1) as f64 }))
                .collect(),
        );

        let max_bed_init = mm
            .slots
            .iter()
            .map(|s| s.initial_layer_bed_temp_c)
            .fold(0.0_f64, f64::max);
        let max_chamber = mm
            .slots
            .iter()
            .map(|s| s.chamber_temp_c)
            .fold(0.0_f64, f64::max);
        let min_vit = mm
            .slots
            .iter()
            .map(|s| s.vitrification_temp_c)
            .fold(f64::INFINITY, f64::min);
        let max_aux = mm
            .slots
            .iter()
            .map(|s| s.aux_fan_speed_pct)
            .fold(0.0_f64, f64::max);
        self.num("bed_temperature_initial_layer_single", max_bed_init);
        self.num("overall_chamber_temperature", max_chamber);
        self.num(
            "min_vitrification_temperature",
            if min_vit.is_finite() { min_vit } else { 55.0 },
        );
        self.num("max_additional_fan", max_aux);

        self.vars.insert(
            "filament_type".into(),
            str_list(|s| s.filament_type.clone()),
        );
        self.vars
            .insert("filament_ids".into(), str_list(|s| s.filament_id.clone()));
        self.list(
            "filament_pre_cooling_temperature_nc",
            vec![Val::Num(0.0); n_slots],
        );
        self.list("filament_retract_length_nc", vec![Val::Num(0.0); n_slots]);

        let max_nozzle_id = mm.slots.iter().map(|s| s.nozzle_id).max().unwrap_or(0);
        let raw_nozzle_count = self
            .raw_machine
            .get("nozzle_diameter")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(1);
        let nozzle_slots = raw_nozzle_count.max(max_nozzle_id + 1).max(2);

        let mut nozzle_diams: Vec<Val> = match self.raw_machine.get("nozzle_diameter") {
            Some(JsonValue::Array(a)) if !a.is_empty() => a.iter().map(json_to_val).collect(),
            _ => vec![Val::Num(plan.machine.nozzle_diameter_mm)],
        };
        let default_d = nozzle_diams
            .first()
            .cloned()
            .unwrap_or(Val::Num(plan.machine.nozzle_diameter_mm));
        if nozzle_diams.len() < nozzle_slots {
            nozzle_diams.resize(nozzle_slots, default_d);
        }
        self.list("nozzle_diameter", nozzle_diams.clone());
        self.list("nozzle_diameter_at_nozzle_id", nozzle_diams);

        let mut retract_tc: Vec<Val> = (0..nozzle_slots)
            .map(|nid| {
                let r = mm
                    .slots
                    .iter()
                    .find(|s| s.nozzle_id == nid)
                    .map_or(2.0, |s| s.retract_length_toolchange_mm);
                Val::Num(r)
            })
            .collect();
        if retract_tc.len() < n_slots {
            retract_tc.resize(n_slots, Val::Num(2.0));
        }
        self.list("retract_length_toolchange", retract_tc);

        let mut vol_types: Vec<Val> = match self
            .raw_machine
            .get("nozzle_volume_type")
            .or_else(|| self.raw_machine.get("default_nozzle_volume_type"))
        {
            Some(JsonValue::Array(a)) if !a.is_empty() => a.iter().map(json_to_val).collect(),
            _ => vec![Val::Str("Standard".into()); nozzle_slots],
        };
        if vol_types.len() < nozzle_slots {
            vol_types.resize(nozzle_slots, Val::Str("Standard".into()));
        }
        self.list("nozzle_volume_types", vol_types);

        let init_spec = spec_for(mm.initial_slot);
        let cur_spec = spec_for(mm.current_slot);
        for k in [
            "initial_extruder",
            "initial_no_support_extruder",
            "initial_tool",
            "initial_filament_id",
            "initial_no_support_filament_id",
        ] {
            self.num(k, mm.initial_slot as f64);
        }
        self.num("current_extruder", mm.current_slot as f64);
        self.num("current_filament_id", mm.current_slot as f64);
        self.num("filament_extruder_id", cur_spec.nozzle_id as f64);
        self.num("initial_nozzle_id", init_spec.nozzle_id as f64);
        self.num("initial_no_support_nozzle_id", init_spec.nozzle_id as f64);
        self.num("current_nozzle_id", cur_spec.nozzle_id as f64);
        self.num("initial_no_support_hotend", init_spec.hotend_id as f64);
        self.num("current_hotend", cur_spec.hotend_id as f64);

        let mut first_fil_slots = Vec::with_capacity(nozzle_slots);
        let mut first_hotend_slots = Vec::with_capacity(nozzle_slots);
        let mut used_slots = Vec::with_capacity(nozzle_slots);
        for nid in 0..nozzle_slots {
            let first_for_nid = mm
                .first_slot_per_nozzle
                .get(nid)
                .copied()
                .flatten()
                .and_then(|slot| mm.slots.iter().find(|s| s.slot == slot))
                .or_else(|| mm.slots.iter().find(|s| s.nozzle_id == nid));
            if let Some(s) = first_for_nid {
                first_fil_slots.push(Val::Num(s.slot as f64));
                first_hotend_slots.push(Val::Num(s.hotend_id as f64));
                used_slots.push(Val::Bool(true));
            } else {
                first_fil_slots.push(Val::Num(-1.0));
                first_hotend_slots.push(Val::Num(-1.0));
                used_slots.push(Val::Bool(false));
            }
        }
        self.list("first_non_support_filaments", first_fil_slots.clone());
        self.list("first_non_support_hotend", first_hotend_slots);
        self.list("first_filaments", first_fil_slots);
        self.list("is_extruder_used", used_slots);

        self.flag(
            "is_all_bbl_filament",
            mm.slots.iter().all(|s| s.is_bbl_filament),
        );
        self.flag("has_tpu_in_first_layer", mm.has_tpu_in_first_layer);
        self.num("total_toolchanges", mm.total_toolchanges as f64);
        self.flag("enable_prime_tower", mm.enable_prime_tower);
        self.flag("has_wipe_tower", mm.enable_prime_tower);
        if let Some([tx, ty]) = mm.prime_tower_center_xy {
            self.num("wipe_tower_x", tx);
            self.num("wipe_tower_y", ty);
            self.flag("wipe_tower_center_pos_valid", true);
            self.num("wipe_tower_center_pos_x", tx);
            self.num("wipe_tower_center_pos_y", ty);
        }

        let p = &bundle.process;
        self.num("initial_layer_acceleration", p.accelerations.initial_layer);
        if crate::bambu_3mf::h3c::palette_cycle(bundle, mm.total_toolchanges) {
            self.studio_numbers = true;
            self.num("timelapse_type", 0.);
            self.flag("timelapse_inline_photo", true);
            self.flag("spiral_mode", false);
            // The planner limits travel, but the machine template reads the
            // actual process values (also distinct on the first layer).
            for key in ["travel_acceleration", "initial_layer_travel_acceleration"] {
                self.vars.remove(key);
            }
        } else {
            self.num("travel_acceleration", p.accelerations.travel);
            self.num(
                "initial_layer_travel_acceleration",
                p.accelerations.initial_layer.min(p.accelerations.travel),
            );
        }
        self.vars
            .entry("hotend_cooling_rate".into())
            .or_insert_with(|| Val::List(vec![Val::Num(2.0); nozzle_slots]));
        self.vars
            .entry("hotend_heating_rate".into())
            .or_insert_with(|| Val::List(vec![Val::Num(1.5); nozzle_slots]));
    }

    pub(super) fn apply_toolchange(&mut self, tc: &ToolchangeContext) {
        let fallback = tc.multi.slots.first();
        let find_slot = |slot: usize| tc.multi.slots.iter().find(|s| s.slot == slot).or(fallback);
        let prev = find_slot(tc.previous_extruder);
        let next = find_slot(tc.next_extruder);

        self.num("previous_extruder", tc.previous_extruder as f64);
        self.num("current_extruder", tc.previous_extruder as f64);
        self.num("current_filament_id", tc.previous_extruder as f64);
        self.num("next_extruder", tc.next_extruder as f64);
        self.num("next_filament_id", tc.next_extruder as f64);

        let prev_nozzle = prev.map_or(tc.previous_extruder, |s| s.nozzle_id);
        let next_nozzle = next.map_or(tc.next_extruder, |s| s.nozzle_id);
        let prev_hotend = prev.map_or(-1, |s| s.hotend_id);
        let next_hotend = next.map_or(-1, |s| s.hotend_id);
        self.num("current_nozzle_id", prev_nozzle as f64);
        self.num("next_nozzle_id", next_nozzle as f64);
        self.num("current_hotend", prev_hotend as f64);
        self.num("next_hotend", next_hotend as f64);

        let old_temp = prev.map_or(215.0, |s| s.active_temp_for_layer(tc.layer_num));
        let new_temp = next.map_or(215.0, |s| s.active_temp_for_layer(tc.layer_num));
        self.num("old_filament_temp", old_temp);
        self.num("new_filament_temp", new_temp);

        let e_feed = |spec: Option<&SlotTemplateSpec>| {
            spec.map_or(300.0, |s| {
                ((s.flush_volumetric_speed_mm3_s / s.filament_area_mm2()) * 60.0).max(60.0)
            })
        };
        self.num("old_filament_e_feedrate", e_feed(prev));
        self.num("new_filament_e_feedrate", e_feed(next));
        self.num("flush_length", tc.flush_length_mm.max(0.0));
        self.num("toolchange_count", tc.toolchange_count as f64);
        self.num(
            "new_extruder_retracted_length",
            next.map_or(2.0, |s| s.retract_length_toolchange_mm),
        );

        let [ax, ay, az] = tc.after_toolchange_xyz;
        self.num("x_after_toolchange", ax);
        self.num("y_after_toolchange", ay);
        self.num("z_after_toolchange", az);
        for k in 1..=3 {
            self.vars
                .insert(format!("travel_point_{k}_x"), Val::Num(ax));
            self.vars
                .insert(format!("travel_point_{k}_y"), Val::Num(ay));
        }

        self.flag("is_prime_tower_interface", tc.is_prime_tower_interface);
        self.num("filament_tower_interface_purge_volume", 0.0);
        self.num("filament_tower_interface_print_temp", new_temp);
        self.flag("wipe_avoid_perimeter", false);
        self.num("wipe_avoid_pos_x", 0.0);
        self.num("max_layer_z", tc.max_layer_z);
        self.num("max_print_z", tc.max_layer_z);
    }
}
