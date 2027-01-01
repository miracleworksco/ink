//! Lower planned paths into ordered machine instructions.

use crate::program::{Instruction, MachineProgram, round4};

use crate::gcode::{SeamWipe, ZHop, seam_wipe_feed_mm_min};
use crate::motion_quality::{MotionEmitter, MotionQualityConfig};
use crate::plan::{LayerPlan, PathSegment, PrintPlan, ToolPath};
use crate::profile::{MachineSpec, MaterialSpec};

/// Tracks nozzle and tool state while inserting transitions between paths.
pub(crate) struct ProgramBuilder<'a> {
    pub out: MachineProgram,
    m: &'a MachineSpec,

    pub x: f64,
    pub y: f64,
    pub z: f64,
    has_xy: bool,
    retracted: bool,
    pub current_slot: usize,
    slot_retracted: std::collections::HashMap<usize, bool>,
    motion: MotionEmitter<'a>,
    hop: ZHop,
    retract_when_changing_layer: bool,
    nozzle_temp_c: f64,
    init_nozzle_temp_c: f64,
    bed_temp_c: f64,
    init_bed_temp_c: f64,
    wipe: SeamWipe,
    /// Layer headers written so far: the second one steps down from layer-0 temperatures.
    layers_emitted: usize,
}

impl<'a> ProgramBuilder<'a> {
    /// Modal controls, retraction and travel state for the scheduler.
    pub fn for_plan(plan: &'a PrintPlan) -> Self {
        let q = &plan.motion_quality;
        let m = &plan.machine;
        let mut w = Self::with_quality(m, &plan.material, q);
        w.hop = ZHop::new(
            q.z_hop_mm,
            q.z_hop_slope_deg,
            m.bed_origin_mm,
            m.bed_size_mm,
            m.max_z_speed_mm_s * 60.0,
        );

        w.retract_when_changing_layer = q.retract_when_changing_layer;
        w
    }

    fn with_quality(m: &'a MachineSpec, mat: &MaterialSpec, q: &'a MotionQualityConfig) -> Self {
        Self {
            out: MachineProgram::new(m, mat.filament_area_mm2()),
            m,

            x: 0.0,
            y: 0.0,
            z: 0.0,
            has_xy: false,
            retracted: false,
            current_slot: 0,
            slot_retracted: std::collections::HashMap::new(),
            motion: MotionEmitter::new(q, m),
            hop: ZHop::new(
                0.0,
                None,
                m.bed_origin_mm,
                m.bed_size_mm,
                m.max_z_speed_mm_s * 60.0,
            ),

            retract_when_changing_layer: false,
            nozzle_temp_c: mat.nozzle_temp_c,
            init_nozzle_temp_c: mat.effective_initial_layer_nozzle_temp_c(),
            bed_temp_c: mat.bed_temp_c,
            init_bed_temp_c: mat.effective_initial_layer_bed_temp_c(),
            wipe: SeamWipe::default(),
            layers_emitted: 0,
        }
    }

    /// Update active extruder retraction state after switching to `new_slot`.
    /// On independent toolchangers (`Klipper`), each physical extruder keeps its own retraction
    /// state so an untouched tool is never spuriously unretracted; on single-nozzle filament
    /// changers (`Bambu`/`Prusa`), the load macro leaves the nozzle primed.
    pub fn on_tool_switch(&mut self, new_slot: usize, independent_extruders: bool) {
        if independent_extruders {
            self.slot_retracted
                .insert(self.current_slot, self.retracted);
            self.current_slot = new_slot;
            self.retracted = *self.slot_retracted.get(&new_slot).unwrap_or(&false);
        } else {
            self.current_slot = new_slot;
            self.retracted = false;
        }
    }

    pub fn layer_header(&mut self, layer: &LayerPlan) {
        if self.has_xy
            && self.retract_when_changing_layer
            && self.m.retraction_mm > 0.0
            && !self.retracted
        {
            (self.x, self.y) = self.wipe.emit_retract(
                &mut self.out,
                self.x,
                self.y,
                self.m.retraction_mm,
                self.m.retraction_speed_mm_s * 60.0,
                seam_wipe_feed_mm_min(self.m),
                self.m.retract_before_wipe_pct,
            );
            self.retracted = true;
        }
        self.wipe.clear();
        self.hop.land(&mut self.out);
        self.hop.set_layer(layer.z_gcode_mm, layer.index);
        self.out.push(Instruction::LayerChange(
            layer.index,
            format!(
                "; LAYER:{} Z:{:.4} Z_SAMPLE:{:.4} H:{:.4}",
                layer.index, layer.z_gcode_mm, layer.z_sample_mm, layer.layer_height_mm,
            ),
        ));
        // The first header after layer 0's steps down to nominal temperatures, even when the
        // plan's layer 1 was trimmed away and never emitted.
        self.layers_emitted += 1;
        if self.layers_emitted == 2 {
            if (self.init_nozzle_temp_c - self.nozzle_temp_c).abs() > 0.5 {
                self.out.temperature("M104", self.nozzle_temp_c, "");
            }
            if (self.init_bed_temp_c - self.bed_temp_c).abs() > 0.5 {
                self.out.temperature("M140", self.bed_temp_c, "");
            }
        }

        let z_feed = self.m.max_z_speed_mm_s * 60.0;
        self.out.travel(None, Some(layer.z_gcode_mm), z_feed, true);
        self.z = layer.z_gcode_mm;
    }

    /// Arm the seam wipe for the path just emitted (see [`SeamWipe`]).
    pub fn arm_seam_wipe(&mut self, path: &ToolPath) {
        if self.m.retraction_mm > 0.0 {
            self.wipe.arm(
                path,
                self.m.wipe_distance_mm,
                self.m.retract_before_wipe_pct.is_some(),
            );
        } else {
            self.wipe.clear();
        }
    }

    /// Arm a backward wipe along the solid-skin line segment just emitted (for intra-path
    /// retractions on wipe-retract profiles).
    pub fn arm_solid_skin_line_wipe(&mut self, start: [f64; 2], end: [f64; 2]) {
        if self.m.retraction_mm > 0.0 && self.m.retract_before_wipe_pct.is_some() {
            self.wipe
                .arm_backward_line(start, end, self.m.wipe_distance_mm);
        }
    }

    /// Before `path`'s moves: its feature's acceleration.
    pub fn begin_path(&mut self, path: &ToolPath, index: usize) {
        self.motion.path(&mut self.out, path, index);
    }

    pub fn role_comment(&mut self, path: &ToolPath) {
        if matches!(
            path.role,
            crate::plan::PathRole::Support | crate::plan::PathRole::SupportInterface
        ) && let Some(PathSegment::Line { width_mm, .. }) = path.segments.first()
        {
            self.out.push(Instruction::Feature(
                Some(path.role),
                format!("; ROLE:{} W:{width_mm:.4}", path.role.as_str()),
            ));
        } else if let Some(iso) = path.target_iso_level_mm {
            self.out.push(Instruction::Feature(
                Some(path.role),
                format!("; ROLE:{} ISO:{:.5}", path.role.as_str(), iso),
            ));
        } else {
            self.out.push(Instruction::Feature(
                Some(path.role),
                format!("; ROLE:{}", path.role.as_str()),
            ));
        }
        match path.role {
            crate::plan::PathRole::Support => {
                self.out.firmware("; TYPE:Support");
            }
            crate::plan::PathRole::SupportInterface => {
                self.out.firmware("; TYPE:Support interface");
            }
            _ => {}
        }
    }

    pub fn retract(&mut self) {
        self.retract_toward(None, self.m.max_travel_speed_mm_s * 60.0);
    }

    fn retract_toward(&mut self, target: Option<(f64, f64)>, travel_feed_mm_min: f64) {
        let r = self.m.retraction_mm;
        if r > 0.0 && !self.retracted {
            (self.x, self.y) = self.wipe.emit_retract(
                &mut self.out,
                self.x,
                self.y,
                r,
                self.m.retraction_speed_mm_s * 60.0,
                seam_wipe_feed_mm_min(self.m),
                self.m.retract_before_wipe_pct,
            );
            self.retracted = true;
            if let Some((tx, ty)) = target {
                (self.x, self.y) =
                    self.hop
                        .lift_toward(&mut self.out, self.x, self.y, tx, ty, travel_feed_mm_min);
            } else {
                self.hop.lift(&mut self.out);
            }
        }
    }

    pub fn unretract(&mut self) {
        let r = self.m.retraction_mm;
        if r > 0.0 && self.retracted {
            self.hop.land(&mut self.out);
            self.out
                .retract(r, self.m.effective_deretraction_speed_mm_s() * 60.);
            self.retracted = false;
        }
    }

    /// The planned travel `start -> end`. The planner chose `retract` for the straight route from
    /// `start`; when the nozzle is elsewhere (a scarf's overlap tail ends past the seam), the move
    /// it really makes was never checked for air, so it retracts unless it is a micro-move.
    pub fn planned_travel(
        &mut self,
        start: [f64; 2],
        end: [f64; 2],
        feed_mm_s: f64,
        retract: bool,
    ) {
        let off_route =
            self.has_xy && (self.x - round4(start[0])).hypot(self.y - round4(start[1])) > 0.05;
        let long = (self.x - round4(end[0])).hypot(self.y - round4(end[1]))
            > self.m.effective_retraction_minimum_travel_mm();
        self.travel(end, feed_mm_s, retract || (off_route && long));
    }

    pub fn travel(&mut self, end: [f64; 2], feed_mm_s: f64, retract: bool) {
        let ex = round4(end[0]);
        let ey = round4(end[1]);
        let f = (feed_mm_s.min(self.m.max_travel_speed_mm_s) * 60.0).max(600.0);
        if retract {
            self.retract_toward(Some((ex, ey)), f);
        }
        self.out.travel(Some([ex, ey]), None, f, true);
        self.x = ex;
        self.y = ey;
        self.has_xy = true;
    }

    /// Non-extruding Z move (used for scarf ramp starts and tool-change hops).
    pub fn move_z(&mut self, z: f64) {
        let z = round4(z);
        let z_feed = self.m.max_z_speed_mm_s * 60.0;
        self.out.travel(None, Some(z), z_feed, false);
        self.z = z;
        self.hop.moved_to(z);
    }

    /// Move to `start` (retracting on long hops) and unretract, as `compile_gcode` does
    /// before every extruding segment.
    pub fn ensure_at(&mut self, start: [f64; 2]) {
        let sx = round4(start[0]);
        let sy = round4(start[1]);
        let d = (self.x - sx).hypot(self.y - sy);
        if !self.has_xy || d > 0.02 {
            let travel_feed = self.m.max_travel_speed_mm_s * 60.0;
            if self.has_xy && d > self.m.effective_retraction_minimum_travel_mm() {
                self.retract_toward(Some((sx, sy)), travel_feed);
            }
            self.out.travel(Some([sx, sy]), None, travel_feed, true);
            self.x = sx;
            self.y = sy;
            self.has_xy = true;
        }
        self.unretract();
    }

    /// Move to `round4(start)` to full 4-decimal precision (no 0.02 mm skip), used before
    /// `; SCARF_UP` so the up-ramp starts at the exact XY that `; SCARF_BODY` closes back onto.
    pub fn ensure_at_exact(&mut self, start: [f64; 2]) {
        self.ensure_at(start);
        let sx = round4(start[0]);
        let sy = round4(start[1]);
        if (self.x - sx).hypot(self.y - sy) > 1e-5 {
            let travel_feed = self.m.max_travel_speed_mm_s * 60.0;
            self.out.travel(Some([sx, sy]), None, travel_feed, true);
            self.x = sx;
            self.y = sy;
            self.has_xy = true;
        }
    }

    pub fn deposit(
        &mut self,
        op: &crate::ops::Operation,
        to: [f64; 3],
        center: Option<([f64; 2], bool)>,
        fil_area: f64,
        xyz: bool,
        dry: bool,
        conformal: bool,
    ) -> f64 {
        self.wipe.clear();
        let [x, y, z] = to;
        let arc = center.map(|(center, ccw)| {
            (
                crate::gcode::arc_offsets(self.x, self.y, round4(x), round4(y), center),
                ccw,
            )
        });
        if arc.is_some_and(|((i, j), _)| i.hypot(j) < 1e-4) {
            return 0.;
        }
        let e = self
            .out
            .deposit([x, y], xyz.then_some(z), arc, op, fil_area, dry, conformal);
        [self.x, self.y, self.z] = self.out.position();
        e
    }

    // Explicit transfer back to the planar schedule. A skin ends with its
    // own wipe/retract, so adopt that debt without a second retract.
    pub fn leave_skin(&mut self, z: f64) {
        self.retracted = self.m.retraction_mm > 0.;
        self.wipe.clear();
        self.move_z(z);
    }

    pub fn explicit_z(&mut self, z: f64) {
        self.move_z(z);
        self.hop.moved_to(0.);
    }

    /// Hand off to a conformal pass, using any armed wipe before the lift.
    pub fn prepare_skin(&mut self) -> bool {
        if self.retracted {
            self.hop.land(&mut self.out);
        } else if self.has_xy
            && self.m.retraction_mm > 0.0
            && self
                .m
                .retract_before_wipe_pct
                .is_some_and(|pct| pct < 100.0 - 1e-6)
        {
            (self.x, self.y) = self.wipe.emit_retract(
                &mut self.out,
                self.x,
                self.y,
                self.m.retraction_mm,
                self.m.retraction_speed_mm_s * 60.0,
                seam_wipe_feed_mm_min(self.m),
                self.m.retract_before_wipe_pct,
            );
            self.retracted = true;
        }
        self.retracted
    }
}
