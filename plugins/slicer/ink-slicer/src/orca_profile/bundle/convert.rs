use super::ResolvedOrcaBundle;
use crate::error::{Result, SlicerError};
use crate::motion_quality::{MotionQualityConfig, SeamPosition, WallOrder};
use crate::orca_profile::template::{self, LayerContext, MultiExtruderContext, ToolchangeContext};
use crate::plan::PrintPlan;
use crate::profile::{GcodeFlavor, InfillPattern, PrintIntent, ProcessOverrides, SliceConfig};
use serde_json::{Map, Value};

impl ResolvedOrcaBundle {
    /// The slicer configuration this bundle describes, validated by [`SliceConfig::derive`].
    pub fn to_slice_config(&self) -> Result<SliceConfig> {
        let p = &self.process;
        let w = &p.line_widths;
        let infill_pattern = if p.sparse_infill_pattern.contains("cubic") {
            InfillPattern::Cubic
        } else {
            InfillPattern::Gyroid
        };
        let config = SliceConfig {
            machine: self.machine.clone(),
            material: self.material.clone(),
            intent: PrintIntent::Everyday,
            infill_pattern,
            enable_arcs: p.arc_fitting,
            layer_height_override_mm: Some(p.layer_height_mm),
            wall_count_override: Some(p.wall_loops),
            infill_density_override: Some(p.sparse_infill_density),
            process_overrides: Some(ProcessOverrides {
                outer_wall_width_mm: w.outer_wall,
                inner_wall_width_mm: w.inner_wall,
                skin_width_mm: w.top_surface,
                infill_width_mm: w.sparse_infill,
                top_skin_thickness_mm: p.top_skin_thickness_mm,
                bottom_skin_thickness_mm: p.bottom_skin_thickness_mm,
                outer_wall_speed_mm_s: p.speeds.outer_wall,
                inner_wall_speed_mm_s: p.speeds.inner_wall,
                skin_speed_mm_s: p.speeds.top_surface.min(p.speeds.internal_solid_infill),
                infill_speed_mm_s: p.speeds.sparse_infill,
                first_layer_speed_mm_s: p.speeds.initial_layer,
                initial_layer_height_mm: Some(p.initial_layer_height_mm),
                initial_layer_line_width_mm: Some(w.initial_layer),
                initial_layer_infill_speed_mm_s: Some(p.speeds.initial_layer_infill),
                slow_down_min_speed_mm_s: Some(p.cooling.slow_down_min_speed_mm_s),
                close_fan_first_layers: Some(p.cooling.close_fan_first_layers),
                full_fan_speed_layer: Some(p.cooling.full_fan_speed_layer),
                infill_wall_overlap: Some(p.infill_wall_overlap),
                only_one_wall_top: Some(p.only_one_wall_top),
                internal_solid_width_mm: Some(w.internal_solid_infill),
                internal_solid_speed_mm_s: Some(p.speeds.internal_solid_infill),
                xy_contour_compensation_mm: (p.accuracy.xy_contour_mm.abs() > 1e-9)
                    .then_some(p.accuracy.xy_contour_mm),
            }),
            ..SliceConfig::default()
        };
        config.derive().map_err(|e| {
            SlicerError::InvalidConfig(format!(
                "Orca profiles '{}' + '{}' + '{}': {e}",
                self.machine_profile, self.filament_profile, self.process_profile
            ))
        })?;
        Ok(config)
    }

    /// Parse per-extruder printable XY envelopes and Z ceilings from the resolved machine JSON's
    /// `extruder_printable_area` and `extruder_printable_height` arrays (e.g. Bambu Lab X2D,
    /// H2D, H2C). Returns one `Option<(([x_lo, y_lo], [x_hi, y_hi]), max_z)>` per declared
    /// extruder preserving exact nozzle indices (`None` for any malformed slot), or empty if
    /// the machine profile does not declare per-extruder limits.
    pub fn extruder_reach_bounds(&self) -> Vec<Option<(([f64; 2], [f64; 2]), f64)>> {
        let raw = self.raw_machine();
        let areas: Vec<Option<([f64; 2], [f64; 2])>> = raw
            .get("extruder_printable_area")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|item| {
                        let s = item.as_str()?;
                        let mut lo = [f64::INFINITY, f64::INFINITY];
                        let mut hi = [f64::NEG_INFINITY, f64::NEG_INFINITY];
                        let mut count = 0usize;
                        for pair in s.split(',') {
                            let (xs, ys) = pair.trim().split_once('x')?;
                            let x: f64 = xs.trim().parse().ok()?;
                            let y: f64 = ys.trim().parse().ok()?;
                            if x.is_finite() && y.is_finite() {
                                lo[0] = lo[0].min(x);
                                lo[1] = lo[1].min(y);
                                hi[0] = hi[0].max(x);
                                hi[1] = hi[1].max(y);
                                count += 1;
                            }
                        }
                        (count >= 2).then_some((lo, hi))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let heights: Vec<Option<f64>> = raw
            .get("extruder_printable_height")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|item| match item {
                        Value::String(s) => s.trim().parse::<f64>().ok(),
                        Value::Number(n) => n.as_f64(),
                        _ => None,
                    })
                    .map(|opt| opt.filter(|v| v.is_finite() && *v > 0.0))
                    .collect()
            })
            .unwrap_or_default();
        let n = areas.len().max(heights.len());
        if n == 0 {
            return Vec::new();
        }
        let default_xy = self.machine.bed_xy_bounds();
        let default_z = self.machine.bed_size_mm[2];
        (0..n)
            .map(|i| {
                let area_entry = areas.get(i).copied();
                let height_entry = heights.get(i).copied();
                // If an entry exists in an array but failed to parse, return `None` at index `i`
                // rather than silently falling back or shifting subsequent nozzle indices.
                if area_entry.is_some_and(|a| a.is_none())
                    || height_entry.is_some_and(|h| h.is_none())
                {
                    return None;
                }
                let xy = area_entry.flatten().unwrap_or(default_xy);
                let z = height_entry.flatten().unwrap_or(default_z);
                Some((xy, z))
            })
            .collect()
    }

    /// Map this resolved Orca/Bambu bundle into Layer 2's [`MotionQualityConfig`]: per-role
    /// accelerations, overhang slowdown + cooling, span-aligned bridge strands, travel Z-hop,
    /// seam alignment, first-layer elephant-foot compensation, filament flow ratio, and
    /// auxiliary cooling fan.
    pub fn to_motion_quality(&self) -> Result<MotionQualityConfig> {
        let p = &self.process;
        let a = &p.accelerations;
        let pos = |v: f64, hi: f64| (v.is_finite() && v > 0.0).then_some(v.clamp(1.0, hi));
        let j = &p.jerks;
        // Orca writes no jerk at all unless `default_jerk` is set.
        let jerk = |v: f64| {
            (j.default.is_finite() && j.default > 0.0 && v.is_finite() && v > 0.0)
                .then_some(v.clamp(0.5, 100.0))
        };
        let outer_accel = pos(a.outer_wall, 100_000.0);
        let default_accel = pos(a.default, 100_000.0);
        let bridge_accel = pos(a.bridge, 100_000.0).or_else(|| {
            outer_accel
                .or(default_accel)
                .map(|v| (0.5 * v).clamp(1.0, 100_000.0))
        });
        let overhang_speeds_mm_s = p.overhang.speeds_mm_s.map(|o| {
            o.filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(0.0)
                .min(1_000.0)
        });
        let overhang_fan_threshold_deg = match p.overhang.fan_threshold_percent {
            Some(pct) if pct.is_finite() && pct > 0.0 && p.layer_height_mm > 0.0 => {
                ((pct.clamp(0.0, 100.0) / 100.0) * p.line_widths.outer_wall / p.layer_height_mm)
                    .atan()
                    .to_degrees()
                    .clamp(0.0, 90.0)
            }
            Some(pct) if pct.is_finite() => 0.0,
            // `None` means Orca's "bridge" threshold: disable overhang fan boost on ordinary overhangs.
            None | Some(_) => 90.0,
        };
        let seam_position = match p.seam.position.trim().to_ascii_lowercase().as_str() {
            "aligned" => SeamPosition::Aligned,
            "back" | "rear" => SeamPosition::FixedBack,
            "nearest" => SeamPosition::Nearest,
            _ => SeamPosition::Aligned,
        };
        let wall_order = match p.wall_sequence.trim().to_ascii_lowercase().as_str() {
            "inner-outer-inner wall" | "inner/outer/inner" => WallOrder::InnerOuterInner,
            "outer wall/inner wall" | "outer/inner" => WallOrder::OuterFirst,
            _ => WallOrder::InnerFirst,
        };
        let bridge_speed_mm_s = if p.speeds.bridge.is_finite() && p.speeds.bridge > 0.0 {
            p.speeds.bridge.clamp(1.0, 1_000.0)
        } else {
            50.0
        };
        let bridge_fan_pct = p
            .overhang
            .fan_speed_percent
            .max(p.cooling.fan_max_percent)
            .clamp(0.0, 100.0);
        let z_hop_type_lc = p.retraction.z_hop_type.trim().to_ascii_lowercase();
        let z_hop_slope_deg = (z_hop_type_lc.contains("slope")
            || z_hop_type_lc.contains("auto")
            || z_hop_type_lc.contains("spiral"))
        .then_some(45.0);

        let q = MotionQualityConfig {
            variable_walls: None,
            default_accel_mm_s2: default_accel,
            initial_layer_accel_mm_s2: pos(a.initial_layer, 100_000.0),
            outer_wall_accel_mm_s2: outer_accel,
            inner_wall_accel_mm_s2: pos(a.inner_wall, 100_000.0),
            top_surface_accel_mm_s2: pos(a.top_surface, 100_000.0),
            bridge_accel_mm_s2: bridge_accel,
            travel_accel_mm_s2: pos(a.travel, 100_000.0),
            bridge_speed_mm_s,
            top_surface_speed_mm_s: pos(p.speeds.top_surface, 1_000.0),
            nonplanar_skin_speed_mm_s: None,
            enable_overhang_speed: p.overhang.enabled,
            overhang_speeds_mm_s,
            overhang_fan_pct: p.overhang.fan_speed_percent.clamp(0.0, 100.0),
            overhang_fan_threshold_deg,
            enable_bridge_paths: true,
            bridge_flow_ratio: p.bridge_flow,
            bridge_fan_pct,
            support_interface_fan_pct: Some(bridge_fan_pct),
            z_hop_mm: p.retraction.z_hop_mm.clamp(0.0, 5.0),
            z_hop_slope_deg,
            retract_when_changing_layer: p.retraction.retract_when_changing_layer,
            reduce_infill_retraction: p.reduce_infill_retraction,
            retract_interior_solids: true,
            avoid_crossing_walls: p.reduce_crossing_wall,
            seam_position,
            wall_order,
            only_one_wall_top: p.only_one_wall_top,
            preserve_outer_wall_speed: true,
            elephant_foot_compensation_mm: p.accuracy.elephant_foot_mm.clamp(0.0, 0.5),
            filament_flow_ratio: p.accuracy.flow_ratio,
            aux_fan_pct: Some(p.cooling.aux_fan_percent.clamp(0.0, 100.0)),
            aux_fan_start_layer: p.cooling.close_fan_first_layers.max(1),
            slow_down_min_speed_mm_s: pos(p.cooling.slow_down_min_speed_mm_s, 1_000.0),
            close_fan_first_layers: Some(p.cooling.close_fan_first_layers),
            default_jerk_mm_s: jerk(j.default),
            initial_layer_jerk_mm_s: jerk(j.initial_layer),
            outer_wall_jerk_mm_s: jerk(j.outer_wall),
            inner_wall_jerk_mm_s: jerk(j.inner_wall),
            top_surface_jerk_mm_s: jerk(j.top_surface),
            infill_jerk_mm_s: jerk(j.infill),
            travel_jerk_mm_s: jerk(j.travel),
        };
        q.validate()?;
        Ok(q)
    }

    /// Whether this bundle represents a Bambu Lab printer profile.
    pub fn is_bambu(&self) -> bool {
        self.vendor.eq_ignore_ascii_case("BBL")
            || self.machine.flavor == GcodeFlavor::Bambu
            || self
                .printer_model
                .as_deref()
                .is_some_and(|m| m.starts_with("Bambu Lab"))
    }

    /// Whether this bundle specifically targets the Bambu Lab X2D (`N6`).
    pub fn is_bambu_x2d(&self) -> bool {
        self.printer_model_id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case("N6"))
            || self.machine.bambu_model() == Some(crate::profile::BambuModel::X2D)
    }

    /// Whether the profile's own G-code templates already manage auxiliary / chamber fans
    /// (`M106 P2`, `M106 P10`, or firmware chamber autocooling `M142`) so the packager must
    /// NOT emit fallback `M106 P2` overrides that would fight the template.
    pub(crate) fn template_owns_aux_fan(&self) -> bool {
        [
            self.machine_start_gcode.as_deref(),
            self.filament_start_gcode.as_deref(),
            self.before_layer_change_gcode.as_deref(),
            self.layer_change_gcode.as_deref(),
            self.machine_end_gcode.as_deref(),
            self.filament_end_gcode.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|tpl| {
            has_gcode_cmd(tpl, "M142")
                || tpl.lines().any(|line| {
                    let stripped = strip_braced_blocks(line.split(';').next().unwrap_or(""));
                    let mut toks = stripped.split_whitespace();
                    toks.next().is_some_and(|c| c.eq_ignore_ascii_case("M106"))
                        && toks
                            .any(|t| t.eq_ignore_ascii_case("P2") || t.eq_ignore_ascii_case("P10"))
                })
        })
    }

    /// Whether this bundle carries real printable Bambu start and end G-code templates
    /// (homing `G28` in start G-code and bed + hotend shutoff `M140` / `M104` in end G-code),
    /// rather than an absent or minimal synthetic stub.
    pub fn has_printable_bambu_templates(&self) -> bool {
        if !self.is_bambu() {
            return false;
        }
        let has_start = self
            .machine_start_gcode
            .as_deref()
            .is_some_and(|s| has_gcode_cmd(s, "G28"));
        let has_end = self
            .machine_end_gcode
            .as_deref()
            .is_some_and(|s| has_gcode_cmd(s, "M104") && has_gcode_cmd(s, "M140"));
        has_start && has_end
    }

    /// Raw resolved JSON map for the machine profile.
    pub(crate) fn raw_machine(&self) -> &Map<String, Value> {
        &self.raw_machine
    }

    /// Raw resolved JSON map for the filament profile.
    pub(crate) fn raw_filament(&self) -> &Map<String, Value> {
        &self.raw_filament
    }

    fn expand_pair(
        &self,
        first: Option<&str>,
        second: Option<&str>,
        plan: &PrintPlan,
        ctx: Option<LayerContext>,
        max_z_override: Option<f64>,
        mm: Option<&MultiExtruderContext>,
    ) -> Result<String> {
        let mut out = String::new();
        for tpl in [first, second].into_iter().flatten() {
            let expanded =
                template::expand_template_opt_mm(tpl, self, plan, ctx, max_z_override, mm, None)?;
            if !out.is_empty() && !out.ends_with('\n') && !expanded.is_empty() {
                out.push('\n');
            }
            out.push_str(&expanded);
        }
        template::verify_no_unexpanded_placeholders(&out)?;
        Ok(out)
    }

    fn expand_layer_hook(
        &self,
        tpl: Option<&str>,
        plan: &PrintPlan,
        layer_num: usize,
        layer_z: f64,
        max_z_override: Option<f64>,
        mm: Option<&MultiExtruderContext>,
    ) -> Result<Option<String>> {
        let Some(t) = tpl else {
            return Ok(None);
        };
        let ctx = Some(LayerContext { layer_num, layer_z });
        let expanded =
            template::expand_template_opt_mm(t, self, plan, ctx, max_z_override, mm, None)?;
        Ok(Some(expanded))
    }

    /// Expand this bundle's `machine_start_gcode` and `filament_start_gcode` templates for `plan`.
    /// Fails closed if any unknown variable, syntax error, or unexpanded placeholder remains.
    pub fn expand_start_gcode(&self, plan: &PrintPlan) -> Result<String> {
        self.expand_start_gcode_with_max_z(plan, None)
    }

    /// Expand `machine_start_gcode` and `filament_start_gcode`, using `max_z_override` when a
    /// non-planar skin pass reaches above the last planar layer.
    pub(crate) fn expand_start_gcode_with_max_z(
        &self,
        plan: &PrintPlan,
        max_z_override: Option<f64>,
    ) -> Result<String> {
        self.expand_start_impl(plan, None, max_z_override)
    }

    fn expand_start_impl(
        &self,
        plan: &PrintPlan,
        mm: Option<&MultiExtruderContext>,
        max_z_override: Option<f64>,
    ) -> Result<String> {
        let first_lh = plan
            .layers
            .first()
            .map_or(plan.settings.layer0_height_mm(), |l| l.layer_height_mm);
        let ctx = Some(LayerContext {
            layer_num: 0,
            layer_z: first_lh,
        });
        self.expand_pair(
            self.machine_start_gcode.as_deref(),
            self.filament_start_gcode.as_deref(),
            plan,
            ctx,
            max_z_override,
            mm,
        )
    }

    /// Expand this bundle's `filament_end_gcode` and `machine_end_gcode` templates for `plan`.
    /// Fails closed if any unknown variable, syntax error, or unexpanded placeholder remains.
    pub fn expand_end_gcode(&self, plan: &PrintPlan) -> Result<String> {
        self.expand_end_gcode_with_max_z(plan, None)
    }

    /// Expand `filament_end_gcode` and `machine_end_gcode`, using `max_z_override` when a
    /// non-planar skin pass reaches above the last planar layer.
    pub(crate) fn expand_end_gcode_with_max_z(
        &self,
        plan: &PrintPlan,
        max_z_override: Option<f64>,
    ) -> Result<String> {
        self.expand_end_impl(plan, None, max_z_override)
    }

    fn expand_end_impl(
        &self,
        plan: &PrintPlan,
        mm: Option<&MultiExtruderContext>,
        max_z_override: Option<f64>,
    ) -> Result<String> {
        let plan_max_z = plan
            .layers
            .last()
            .map_or(plan.settings.layer_height_mm, |l| l.z_gcode_mm);
        let max_z = max_z_override.map_or(plan_max_z, |z| z.max(plan_max_z));
        let ctx = Some(LayerContext {
            layer_num: plan.layers.len().saturating_sub(1),
            layer_z: max_z,
        });
        self.expand_pair(
            self.filament_end_gcode.as_deref(),
            self.machine_end_gcode.as_deref(),
            plan,
            ctx,
            Some(max_z),
            mm,
        )
    }

    /// Expand `layer_change_gcode` for a specific layer, if defined by this machine profile.
    pub fn expand_layer_change_gcode(
        &self,
        plan: &PrintPlan,
        layer_num: usize,
        layer_z: f64,
        max_z_override: Option<f64>,
    ) -> Result<Option<String>> {
        self.expand_layer_hook(
            self.layer_change_gcode.as_deref(),
            plan,
            layer_num,
            layer_z,
            max_z_override,
            None,
        )
    }

    /// Expand `before_layer_change_gcode` for a specific layer, if defined by this machine profile.
    pub fn expand_before_layer_change_gcode(
        &self,
        plan: &PrintPlan,
        layer_num: usize,
        layer_z: f64,
        max_z_override: Option<f64>,
    ) -> Result<Option<String>> {
        self.expand_layer_hook(
            self.before_layer_change_gcode.as_deref(),
            plan,
            layer_num,
            layer_z,
            max_z_override,
            None,
        )
    }

    /// Expand `change_filament_gcode` for a multi-extruder / multi-material toolchange.
    /// Fails closed if any unknown variable, syntax error, or unexpanded placeholder remains.
    pub fn expand_change_filament_gcode(
        &self,
        plan: &PrintPlan,
        tc: &ToolchangeContext,
    ) -> Result<Option<String>> {
        let Some(t) = self.change_filament_gcode.as_deref() else {
            return Ok(None);
        };
        let expanded = template::expand_change_filament_template(t, self, plan, tc)?;
        if crate::bambu_3mf::h3c::palette_cycle(self, tc.multi.total_toolchanges) {
            // Studio's G-code editor retains the modal feed between the
            // matching Z lifts. Keep the first explicit command. Any other
            // physical move invalidates the previous feed witness.
            let mut prior = "";
            let mut out = String::with_capacity(expanded.len());
            for line in expanded.lines() {
                let mut emitted = line;
                if line.trim_start().starts_with('G') {
                    if line.starts_with("G1 Z")
                        && line == prior
                        && let Some((lift, feed)) = line.split_once(" F")
                        && feed.parse::<u32>().is_ok()
                    {
                        emitted = lift;
                    }
                    prior = line;
                }
                out.push_str(emitted);
                out.push('\n');
            }
            return Ok(Some(out));
        }
        Ok(Some(expanded))
    }

    /// Expand `machine_start_gcode` and `filament_start_gcode` with full multi-extruder context
    /// (per-slot nozzle temps, filament types, prime tower flags, and first-layer TPU/extruder
    /// usage). Fails closed on any unexpanded placeholder.
    pub fn expand_start_gcode_for_multimaterial(
        &self,
        plan: &PrintPlan,
        mm: &MultiExtruderContext,
        max_z_override: Option<f64>,
    ) -> Result<String> {
        self.expand_start_impl(plan, Some(mm), max_z_override)
    }

    /// Expand `filament_end_gcode` and `machine_end_gcode` with multi-extruder context.
    pub fn expand_end_gcode_for_multimaterial(
        &self,
        plan: &PrintPlan,
        mm: &MultiExtruderContext,
        max_z_override: Option<f64>,
    ) -> Result<String> {
        self.expand_end_impl(plan, Some(mm), max_z_override)
    }

    /// Expand `layer_change_gcode` with multi-extruder context for a specific layer.
    pub fn expand_layer_change_gcode_for_multimaterial(
        &self,
        plan: &PrintPlan,
        mm: &MultiExtruderContext,
        layer_num: usize,
        layer_z: f64,
        max_z_override: Option<f64>,
    ) -> Result<Option<String>> {
        self.expand_layer_hook(
            self.layer_change_gcode.as_deref(),
            plan,
            layer_num,
            layer_z,
            max_z_override,
            Some(mm),
        )
    }

    /// Expand `before_layer_change_gcode` with multi-extruder context for a specific layer.
    pub fn expand_before_layer_change_gcode_for_multimaterial(
        &self,
        plan: &PrintPlan,
        mm: &MultiExtruderContext,
        layer_num: usize,
        layer_z: f64,
        max_z_override: Option<f64>,
    ) -> Result<Option<String>> {
        self.expand_layer_hook(
            self.before_layer_change_gcode.as_deref(),
            plan,
            layer_num,
            layer_z,
            max_z_override,
            Some(mm),
        )
    }

    /// Wrap `core_gcode` (from `compile_gcode` or `compile_nonplanar_gcode`) with this bundle's
    /// expanded start/end templates delimited by [`crate::orca_profile::CORE_BODY_START`] and
    /// [`crate::orca_profile::CORE_BODY_END`], preserving `G21`/`G90`/`M83`/`G92 E0` state reset
    /// at the start of the print body.
    pub fn wrap_core_gcode(&self, plan: &PrintPlan, core_gcode: &str) -> Result<String> {
        crate::supports::check_interface_schedule(plan.settings.requires_distinct_interface)?;
        template::wrap_core_gcode(self, plan, core_gcode)
    }
}

fn strip_braced_blocks(code: &str) -> String {
    let mut stripped = String::with_capacity(code.len());
    let mut depth = 0usize;
    for ch in code.chars() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => stripped.push(ch),
            _ => {}
        }
    }
    stripped
}

fn has_gcode_cmd(template_text: &str, cmd: &str) -> bool {
    template_text.lines().any(|raw| {
        let code = raw.split(';').next().unwrap_or("");
        strip_braced_blocks(code).split_whitespace().next() == Some(cmd)
    })
}
