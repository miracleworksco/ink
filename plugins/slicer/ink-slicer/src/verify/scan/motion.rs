//! G-code commands, machine position, retraction, layer accounting, and flow checks.

use super::{ArcPath, GcodeScan, Move};
use crate::arc_fit::arc_sweep_angle;
use crate::contour::hypot2;
use crate::plan::PathRole;
use crate::program::reader::{Control, Event, Program};
use crate::verify::bed::{arc_extrema, commanded_axes_in_bed, in_bed};

impl GcodeScan<'_> {
    pub(in crate::verify) fn consume(&mut self, program: &Program, substrate: bool) {
        self.gcode_line_count = program.line_count;
        if !program.rejected.is_empty() {
            self.inside_bed_bounds = false;
            self.positive_extrusion_ok = false;
            return;
        }
        for (n, event) in program.events() {
            if substrate && Some(n) == program.skin_line {
                break;
            }
            match event {
                Event::Control(Control::Comment(c)) => self.comment(c),
                Event::Control(_) => {}
                Event::Motion(m) => {
                    self.cur_feed = m.feed_mm_min;
                    [self.cur_x, self.cur_y, self.cur_z] = m.from;
                    if m.extrudes() {
                        self.net_extruded_mm += m.e;
                    }
                    self.apply_move(Move {
                        cmd: match m.arc {
                            Some(true) => "G3",
                            Some(false) => "G2",
                            None if m.rapid => "G0",
                            _ => "G1",
                        },
                        nx: m.to[0],
                        ny: m.to[1],
                        nz: m.to[2],
                        has_x: m.x_word,
                        has_y: m.y_word,
                        has_z: m.z_word,
                        i_off: m.center[0] - m.from[0],
                        j_off: m.center[1] - m.from[1],
                        delta_e: if m.x_word || m.y_word || m.arc.is_some() {
                            m.e
                        } else {
                            m.raw_e
                        },
                    });
                }
            }
        }
    }

    fn comment(&mut self, c: &str) {
        self.scarf.comment(c, self.cur_z);
        if c == "WIPE_RETRACT" {
            self.in_wipe_retract = true;
            self.wipe_retract_e_sum = 0.0;
        } else if c == "WIPE_RETRACT_END" || c == "END GCODE" || c.starts_with("SCARF_") {
            self.in_wipe_retract = false;
        } else if c.starts_with("LAYER:") {
            self.prev_outer_seg = None;
            self.expect_layer_z = true;
            self.in_wipe_retract = false;
        } else if let Some(rest) = c.strip_prefix("ROLE:") {
            self.in_wipe_retract = false;
            let role_tok = rest.split_whitespace().next().unwrap_or("");
            self.cur_role = PathRole::from_label(role_tok);
            if self.cur_role != Some(PathRole::OuterWall) {
                self.prev_outer_seg = None;
            }
        }
    }

    /// Dispatch a parsed motion to travel, Z-only, non-depositing or depositing handling.
    fn apply_move(&mut self, mv: Move<'_>) {
        let Move {
            cmd,
            nx,
            ny,
            nz,
            has_x,
            has_y,
            has_z,
            delta_e,
            ..
        } = mv;
        let bed_origin = self.bed_origin;
        let bed = self.bed;

        let is_arc = matches!(cmd, "G2" | "G3");
        let xy_move = has_x || has_y;
        let depositing = cmd != "G0" && (xy_move || is_arc) && delta_e > 0.0;
        let booked_z = self.scarf.motion(nz, depositing);
        if !depositing
            || !matches!(
                self.cur_role,
                Some(PathRole::InnerWall | PathRole::HoleInnerWall)
            )
            || self.prev_print_z != Some(booked_z)
        {
            self.inner_next_mm = 0.0;
        }
        if depositing {
            if self.hop_from.take().is_some() {
                self.z_hop_violations += 1;
            }
            self.retracted = false;
            self.expect_layer_z = false;
            self.in_wipe_retract = false;
            self.current_retract_e_total = 0.0;
        } else {
            self.track_z(nz, has_z, xy_move, delta_e);
        }

        if cmd == "G0" {
            self.in_wipe_retract = false;
            self.parsed_travel_count += 1;
            if (xy_move || has_z)
                && !commanded_axes_in_bed(nx, ny, nz, has_x, has_y, has_z, bed_origin, bed)
            {
                self.inside_bed_bounds = false;
            }
            self.cur_x = nx;
            self.cur_y = ny;
            self.cur_z = nz;
            return;
        }

        // Retract / unretract or Z-only move (no XY and not a full-circle G2/G3 arc).
        if !xy_move && !is_arc {
            if delta_e < -1e-9 {
                self.current_retract_e_total += -delta_e;
            } else if delta_e > 1e-9 {
                self.current_retract_e_total = 0.0;
                self.in_wipe_retract = false;
            }
            if has_z && !commanded_axes_in_bed(nx, ny, nz, false, false, true, bed_origin, bed) {
                self.inside_bed_bounds = false;
            }
            self.cur_z = nz;
            return;
        }

        // Printing or non-extruding G1/G2/G3 XY move.
        if delta_e <= 0.0 {
            let (cur_x, cur_y, cur_z) = (self.cur_x, self.cur_y, self.cur_z);
            if !in_bed([cur_x, cur_y, cur_z], bed_origin, bed)
                || !in_bed([nx, ny, nz], bed_origin, bed)
            {
                self.inside_bed_bounds = false;
            }
            if is_arc {
                self.check_arc(mv);
            }
            if delta_e < -1e-6 {
                // Negative E on an XY/arc move is permitted exclusively inside an explicit
                // `; WIPE_RETRACT` block on the layer whose total retraction <= max_retract_mm.
                let mag = -delta_e;
                self.wipe_retract_e_sum += mag;
                self.current_retract_e_total += mag;
                let legal = self.in_wipe_retract
                    && !has_z
                    && self.hop_from.is_none()
                    && self.max_retract_mm > 0.0
                    && self.wipe_retract_e_sum <= self.max_retract_mm + 1e-3
                    && self.current_retract_e_total <= self.max_retract_mm + 1e-3;
                if !legal {
                    self.positive_extrusion_ok = false;
                }
            }
            self.cur_x = nx;
            self.cur_y = ny;
            self.cur_z = nz;
            return;
        }

        self.deposit_move(mv, is_arc, booked_z);
    }

    /// Z-hop rules for a non-depositing move to `nz`. A lift (vertical or sloped) is a rise
    /// made while retracted (outside a pure-Z layer-change lift); it may climb at most `max_hop`
    /// and must land back (never lower) before any positive extrusion (including unretraction).
    /// Outside scarf ramps no non-hop move may descend or go below the layer last printed.
    fn track_z(&mut self, nz: f64, has_z: bool, xy_move: bool, delta_e: f64) {
        if delta_e < -1e-9 {
            self.retracted = true;
        } else if delta_e > 1e-9 {
            if self.hop_from.is_some() {
                self.z_hop_violations += 1;
            }
            self.retracted = false;
        }
        if !has_z || self.scarf.in_ramp() {
            return;
        }
        let is_layer_change = if !xy_move {
            std::mem::take(&mut self.expect_layer_z)
        } else {
            false
        };
        let Some(layer_z) = self.prev_print_z else {
            return;
        };
        let below_layer = nz < layer_z - 1e-6;
        if below_layer {
            self.z_hop_violations += 1;
        }
        match self.hop_from {
            Some(z0) if nz <= z0 + 1e-6 => {
                if nz < z0 - 1e-6 && !below_layer {
                    self.z_hop_violations += 1;
                }
                self.hop_from = None;
            }
            Some(z0) => self.check_lift(nz - z0),
            None if nz < self.cur_z - 1e-6 => {
                if !below_layer {
                    self.z_hop_violations += 1;
                }
                self.monotonic_z = false;
            }
            None if is_layer_change && nz > self.cur_z + 1e-6 => {}
            None if self.retracted && nz > self.cur_z + 1e-6 => {
                self.hop_from = Some(self.cur_z);
                self.z_hop_moves += 1;
                self.check_lift(nz - self.cur_z);
            }
            None if xy_move && nz > self.cur_z + 1e-6 => {
                // Sloped Z lift without prior retraction is illegal.
                self.z_hop_violations += 1;
            }
            None => {}
        }
    }

    fn check_lift(&mut self, h: f64) {
        self.max_z_hop = self.max_z_hop.max(h);
        if h > self.max_hop + 1e-4 {
            self.z_hop_violations += 1;
        }
    }

    /// Check a depositing G1/G2/G3 move: layer Z, bed bounds, arc validity, volumetric flow,
    /// and (for outer / hole walls) exact SDF offset accuracy.
    ///
    /// `booked_z` is the layer Z the move counts toward: `nz`, except inside a scarf ramp,
    /// where it is the ramp's layer (see [`crate::seam::ScarfRampGuard`]).
    fn deposit_move(&mut self, mv: Move<'_>, is_arc: bool, booked_z: f64) {
        let Move {
            nx,
            ny,
            nz,
            delta_e,
            ..
        } = mv;
        let bed_origin = self.bed_origin;
        let bed = self.bed;
        let (cur_x, cur_y, cur_z) = (self.cur_x, self.cur_y, self.cur_z);

        if let Some(pz) = self.prev_print_z {
            if booked_z < pz - 1e-6 {
                self.monotonic_z = false;
            }
            if (booked_z - pz).abs() > 1e-4 {
                self.parsed_layer_count += 1;
                self.parsed_layer_zs.push(booked_z);
                self.prev_outer_seg = None;
            }
        } else {
            self.parsed_layer_count += 1;
            self.parsed_layer_zs.push(booked_z);
        }
        self.prev_print_z = Some(booked_z);

        if !in_bed([cur_x, cur_y, cur_z], bed_origin, bed) || !in_bed([nx, ny, nz], bed_origin, bed)
        {
            self.inside_bed_bounds = false;
        }

        let (arc, path_len) = if is_arc {
            self.parsed_arc_count += 1;
            let (cx, cy, r, ccw) = self.check_arc(mv);
            let a0 = (cur_y - cy).atan2(cur_x - cx);
            let a1 = (ny - cy).atan2(nx - cx);
            let sweep = arc_sweep_angle(a0, a1, ccw);
            (
                Some(ArcPath {
                    cx,
                    cy,
                    r,
                    ccw,
                    a0,
                    sweep,
                }),
                r * sweep,
            )
        } else {
            self.parsed_line_count += 1;
            (None, hypot2([cur_x, cur_y], [nx, ny]))
        };

        if path_len > 1e-6 {
            let vol_move = delta_e * self.fil_area;
            let v_mm_s = self.cur_feed / 60.0;
            let q = v_mm_s * (vol_move / path_len);
            if q > self.max_observed_flow {
                self.max_observed_flow = q;
            }
            if q > self.q_max * 1.001 {
                self.flow_violations += 1;
            }
        }

        self.queue_deposition_checks(mv, arc, path_len, booked_z);

        self.cur_x = nx;
        self.cur_y = ny;
        self.cur_z = nz;
    }

    fn check_arc(&mut self, mv: Move<'_>) -> (f64, f64, f64, bool) {
        let Move {
            cmd,
            nx,
            ny,
            nz,
            i_off,
            j_off,
            ..
        } = mv;
        let (cur_x, cur_y) = (self.cur_x, self.cur_y);
        let cx = cur_x + i_off;
        let cy = cur_y + j_off;
        let r_start = i_off.hypot(j_off);
        let r_end = (nx - cx).hypot(ny - cy);
        let mismatch = (r_start - r_end).abs();
        if mismatch > self.max_arc_radius_mismatch {
            self.max_arc_radius_mismatch = mismatch;
        }
        if r_start < 1e-4 || mismatch > 0.002 {
            self.invalid_arc_count += 1;
        }
        let ccw = cmd == "G3";
        if arc_extrema([cur_x, cur_y], [nx, ny], [cx, cy], r_start, ccw)
            .any(|[x, y]| !in_bed([x, y, nz], self.bed_origin, self.bed))
        {
            self.inside_bed_bounds = false;
        }
        (cx, cy, r_start, ccw)
    }
}
