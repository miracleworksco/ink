//! Built-in Bambu Lab X2D 0.4 mm start, layer-change, and end G-code macros.

use crate::motion_quality::{MotionQualityConfig, fan_pwm};
use std::fmt::Write;

pub(super) struct X2dStartParams<'a> {
    pub bed_temp: i32,
    pub nozzle_temp: i32,
    pub chamber_temp: i32,
    pub fil_type: &'a str,
    pub preheat_t: u32,
    pub initial_slot: usize,
    pub t0_temp: i32,
    pub t0_slot: usize,
    pub t1_temp: i32,
    pub t1_slot: usize,
    pub nozzle_d: f64,
    pub flush_feed: f64,
    pub dyn_cali_f: f64,
    pub prime_f: f64,
    pub first_min_x: f64,
    pub first_min_y: f64,
    pub first_size_x: f64,
    pub first_size_y: f64,
    pub max_layer_z: f64,
    pub z_trim: f64,
    pub accel: f64,
}

pub(super) fn emit_x2d_start_gcode(out: &mut String, p: X2dStartParams<'_>) {
    let _ = write!(
        out,
        "\
;======== X2D start gcode ==========
;M1002 set_flag extrude_cali_flag=1
;M1002 set_flag g29_before_print_flag=1
;M1002 set_flag auto_cali_toolhead_offset_flag=1
;M1002 set_flag build_plate_detect_flag=1

M140 S{bed_temp} ; heat heatbed first
M993 A0 B0 C0 ; nozzle cam detection not allowed
M400

;===== printer start sound =====
M17
M400 S1
M1006 S1
M1006 A53 B9 L50 C53 D9 M50 E53 F9 N50
M1006 A56 B9 L50 C56 D9 M50 E56 F9 N50
M1006 A61 B9 L50 C61 D9 M50 E61 F9 N50
M1006 A53 B9 L50 C53 D9 M50 E53 F9 N50
M1006 A56 B9 L50 C56 D9 M50 E56 F9 N50
M1006 A61 B18 L50 C61 D18 M50 E61 F18 N50
M1006 W

M1012.1 T1100
M620 M ; enable remap
M622.1 S0
G383.4

;===== avoid end stop =====
G91
G380 S2 Z22 F1200
G380 S2 Z-12 F1200
G90

;===== reset machine status =====
M204 S{accel:.0}
M630 S0 P1
G90
M17 D ; reset motor current to default
M960 S5 P1 ; turn on logo lamp
M220 S100 ; reset feedrate
M1002 set_gcode_claim_speed_level: 5
M221 S100 ; reset flowrate
M73.2 R1.0 ; reset left time magnitude
G29.1 Z0.0 ; clear z-trim value first
M983.1 M1
M982.2 S1 ; turn on cog noise reduction

;===== set airduct mode =====
",
        bed_temp = p.bed_temp,
        accel = p.accel,
    );
    if p.chamber_temp >= 40 {
        out.push_str(
            "\
M145 P1 ; heating airduct mode
M106 P2 S0 ; auxiliary fan off
M106 P10 S255 ; filter fan on
",
        );
    } else {
        out.push_str(
            "\
M145 P0 ; cooling airduct mode
M106 P2 S255
M106 P10 S255
M106 P3 S127
M1002 gcode_claim_action : 29
M191 S0 ; wait for chamber temp
M106 P2 S102
M106 P10 S102
M142 P6 R30 S40 U0.6 V0.8 ; PLA/PETG exhaust chamber autocooling
",
        );
    }
    let _ = write!(
        out,
        "\n;===== start to heat heatbed & hotend =====\nM1002 gcode_claim_action : 2\nM1002 set_filament_type:{}\n",
        p.fil_type
    );
    if p.chamber_temp >= 40 {
        let _ = writeln!(out, "M145 P1");
        let _ = writeln!(out, "M141 S{}", p.chamber_temp);
    }
    let _ = write!(
        out,
        "\
G29.2 S0 ; avoid invalid abl data

;===== first homing =====
M1002 gcode_claim_action : 13
G28 X T300 R
G150.1 F8000 ; wipe nozzle
G150.3
M972 S24 P0
M1002 gcode_claim_action : 74 ; heatbed foreign object detection
M972 S26 P0 C0
G90
M83
G1 Y128 F30000
G1 X128
G28 Z P0 T400
M400

;===== optical bed & plate detection =====
M1002 gcode_claim_action : 11
M104 S0 T0
M104 S0 T1
M562 P1 E0 B1
M562 P2 E0 B1
M18 E
M400 P200
M1028 S1
M972 S19 P0 ; heatbed detection
M972 S31 P0 ; toolhead camera dirt detection
M1002 gcode_claim_action : 73 ; build plate alignment detection
M972 S34 P0 ; print plate deviation detection
M1028 S0
M562 P1 E1 B1
M562 P2 E1 B1
M17 D
M104 S{nozzle_temp} T{preheat_t} ; preheat mapped hotend
",
        nozzle_temp = p.nozzle_temp,
        preheat_t = p.preheat_t,
    );
    if p.max_layer_z >= 145.0 {
        let _ = writeln!(out, "G151 P{} M", p.preheat_t);
        let _ = writeln!(out, "M1002 gcode_claim_action : 75");
        let _ = writeln!(out, "G3811 Z{:.2}", p.max_layer_z);
    }
    let _ = write!(
        out,
        "\n\
;===== prepare print temperature and material =====
M104 S{preheat_idle} A
M400
M211 X0 Y0 Z0 ; turn off soft endstop
M975 S1 ; turn on input shaping
G29.2 S0
G150.3
M620.10 A0 F{flush_feed:.2} H{nozzle_d:.2} T{nozzle_temp} P{nozzle_temp} S1
M620.10 A1 F{flush_feed:.2} H{nozzle_d:.2} T{nozzle_temp} P{nozzle_temp} S1
M620.11 P0 L0 I0 B-1 E0
M620.11 K0 I0 B-1 R0
M620 S{slot}A H-1 B ; load filament if AMS present
M620.22 I{slot} P1
M1002 gcode_claim_action : 4
M1002 set_filament_type:UNKNOWN
M400
T{slot} H-1
M400
M628 S0
M629
M400
M1002 set_filament_type:{fil_type}
M621 S{slot}A B
M104 S{nozzle_temp}
M400
M106 P1 S0
M400
G29.2 S1

;===== auto extrude calibration =====
M975 S1
M1002 judge_flag extrude_cali_flag
M622 J0
  M983.3 F{dyn_cali_f:.2} A0.4
M623
",
        preheat_idle = (p.nozzle_temp - 40).max(140),
        flush_feed = p.flush_feed,
        nozzle_d = p.nozzle_d,
        nozzle_temp = p.nozzle_temp,
        slot = p.initial_slot,
        fil_type = p.fil_type,
        dyn_cali_f = p.dyn_cali_f,
    );
    for j in [1u8, 2] {
        let _ = write!(
            out,
            "\
M622 J{j}
  M1002 set_filament_type:{fil_type}
  M1002 gcode_claim_action : 8
  M109 S{nozzle_temp}
  G90
  M83
  M983.3 F{dyn_cali_f:.2} A0.4
  M400
  M106 P1 S255
  M400 S5
  M106 P1 S0
  G150.3
M623
",
            fil_type = p.fil_type,
            nozzle_temp = p.nozzle_temp,
            dyn_cali_f = p.dyn_cali_f,
        );
    }
    let _ = write!(
        out,
        "\n\
M83
G1 E-3 F1800
M400 P500
G150.2
G150.1 F8000
G150.2
G150.1 F8000
G91
G1 Y-16 F12000 ; move away from waste chute
G90
M400
M104 S{cool_temp} A

;===== wipe nozzle =====
M1002 gcode_claim_action : 14
G150 T{nozzle_temp}
M400
M109 S140 A
M106 S0
G91
G1 Z5 F1200
G90
M400
G150.1
",
        cool_temp = (p.nozzle_temp - 80).max(140),
        nozzle_temp = p.nozzle_temp,
    );
    if p.chamber_temp >= 40 {
        let _ = writeln!(out, "M1002 gcode_claim_action : 49");
        let _ = writeln!(out, "M191 S{}", p.chamber_temp);
    }
    let _ = write!(
        out,
        "\n\
;===== z offset calibration =====
M190 S{bed_temp}
G383 O0 M1 T140
M400
G90
M83
G0 Y200 F18000

;===== bed leveling =====
M1002 gcode_claim_action : 54
M190 S{bed_temp}
M109 S140 A
M106 S0
M1002 judge_flag g29_before_print_flag
",
        bed_temp = p.bed_temp,
    );
    for j in [1u8, 2] {
        let _ = write!(
            out,
            "\
M622 J{j}
  M1002 gcode_claim_action : 1
  G29 A{j} X{:.2} Y{:.2} I{:.2} J{:.2} R
  M400
M623
",
            p.first_min_x, p.first_min_y, p.first_size_x, p.first_size_y
        );
    }
    let _ = write!(
        out,
        "\
M622 J0
  G28 R
M623
G29.2 S1

M104 S{nozzle_temp} A
;===== mech mode sweep =====
M1002 gcode_claim_action : 3
G90
G1 X128 Y128 F20000
G1 Z5 F1200
M400 P200
M970.3 Q1 A5 K0 O1
M974 Q1 S2 P0
M970.3 Q0 A7 K0 O1
M970.2 Q0 W73 K1 Z0.01
M974 Q0 S2 P0
M975 S1
M400

M104 S{nozzle_temp} A
G150.3

;===== xy offset calibration =====
M1002 judge_flag auto_cali_toolhead_offset_flag
M622 J0
  M1012.5 N1 R1
M623
",
        nozzle_temp = p.nozzle_temp,
    );
    for (j, g383_cmd) in [(1u8, "G383 O1"), (2u8, "G383.3")] {
        let _ = write!(
            out,
            "\
M622 J{j}
  M1002 gcode_claim_action : 39
  M141 S0
  M620.17 T0 S{t0_temp} L{t0_slot}
  M620.17 T1 S{t1_temp} L{t1_slot}
  M620 D-1
  {g383_cmd} T{nozzle_temp} L0
  M141 S{chamber_temp}
M623
",
            t0_temp = p.t0_temp,
            t0_slot = p.t0_slot,
            t1_temp = p.t1_temp,
            t1_slot = p.t1_slot,
            nozzle_temp = p.nozzle_temp,
            chamber_temp = p.chamber_temp,
        );
    }
    let _ = write!(
        out,
        "\n\
M104 S{nozzle_temp} A
G150.3 ; wait at waste chute
M140 S{bed_temp}
M190 S{bed_temp}
M960 S1 P0
M960 S2 P0
M106 S0
M1002 gcode_claim_action : 255
M400
M975 S1
M983.4 S0

;===== switch active tool =====
M211 X0 Y0 Z0
G91
G1 Z6 F1200
G90
M1002 set_filament_type:{fil_type}
M620 S{slot}A H-1 B
M620.22 I{slot} P1
M400
T{slot} H-1
M400
M628 S0
M629
M400
M621 S{slot}A B

;===== plate Z-trim =====
G29.1 Z{z_trim:.3}

;===== nozzle load line =====
M1002 gcode_claim_action : 51
G29.2 S1 ; ensure z mesh comp on
G90
M83
M400 P50
M500 D1
M400 S3
M109 S{nozzle_temp}
G0 X100 Y0 F24000
M400
G130 O0 X100 Y-0.2 Z0.6 F{prime_f:.3} L40 E12 D4
G90
M83
G1 Z1 F1200
M400
M1002 gcode_claim_action : 0
G29.99
M620.6 I{slot} H-1 W1 ; enable AMS air printing detect
M1015.3 S0 ; disable TPU clog detect
",
        nozzle_temp = p.nozzle_temp,
        bed_temp = p.bed_temp,
        fil_type = p.fil_type,
        slot = p.initial_slot,
        z_trim = p.z_trim,
        prime_f = p.prime_f,
    );
    if p.fil_type == "PLA" || p.fil_type == "PETG" {
        let _ = writeln!(
            out,
            "M1015.4 S1 K1 H{:.2} ; enable E air printing detect",
            p.nozzle_d
        );
    } else {
        let _ = writeln!(out, "M1015.4 S0 K0 H{:.2}", p.nozzle_d);
    }
    let _ = write!(
        out,
        "\
;VT{slot} H-1
G21 ; millimeters
G90 ; absolute positioning
M83 ; relative extrusion
M204 S{accel:.0}
G92 E0
",
        slot = p.initial_slot,
        accel = p.accel,
    );
}

pub(super) fn emit_x2d_layer_change(
    out: &mut String,
    layer_idx: usize,
    fil_type: &str,
    chamber_temp: i32,
    q: &MotionQualityConfig,
) {
    let layer_1based = layer_idx + 1;
    let close_layers = q.close_fan_first_layers.unwrap_or(1);
    let aux = q.aux_fan_pct.map(fan_pwm);
    if chamber_temp < 40 {
        if layer_idx == 0 {
            let _ = writeln!(out, "M106 P2 S0");
            let _ = writeln!(out, "M106 P10 S0");
        } else if layer_idx == close_layers.max(1) {
            if fil_type == "PLA" {
                if aux.is_none() {
                    let _ = writeln!(out, "M106 P2 S178");
                }
                let _ = writeln!(out, "M106 P10 S178");
                let _ = writeln!(out, "M142 P1 R30 S40 U0.70 V1.0 O45");
            } else {
                let _ = writeln!(out, "M142 P1 R45 S50 U0.50 V0.5 O50");
            }
        }
    } else if aux.is_some() && layer_idx == 0 {
        let _ = writeln!(out, "M106 P2 S0");
    }
    if let Some(pwm) = aux
        && layer_idx == q.aux_fan_start_layer.max(close_layers).max(1)
    {
        let _ = writeln!(out, "M106 P2 S{pwm}");
    }
    let _ = writeln!(out, "M73 L{layer_1based}");
    let _ = writeln!(out, "M991 S0 P{layer_idx} ; notify layer change");
}

pub(super) fn emit_x2d_end_gcode(out: &mut String, max_layer_z: f64) {
    // The right nozzle reaches Z=256 and the left 261. Never lift past 256 or drop below the print.
    let ceiling = max_layer_z.max(256.0);
    let z_lift_small = (max_layer_z + 0.4).min(ceiling);
    let z_lift_clear = (max_layer_z + 10.0).min(ceiling);
    let drop_delta = 80.0 - 0.5 * max_layer_z;
    let z_hi = (max_layer_z + if drop_delta > 0.0 { drop_delta } else { 4.0 }).min(ceiling);
    let z_lo = (z_hi - 2.0).max(max_layer_z);
    // Unloading to the AMS, wiping and dropping the bed all carry the nozzle across the print or
    // bring the two back together, so without a full lift it stays put with the filament loaded.
    let clear = crate::gcode::clears_print(max_layer_z, z_lift_clear);
    // Four decimals, as the layers are written: rounding shorter could go below the top.
    let _ = write!(
        out,
        "\
;======== X2D end gcode ==========
M400 ; wait for buffer to clear
G92 E0 ; zero extruder
M211 Z1
G90
G1 Z{z_lift_small:.4} F900 ; lower bed slightly
G1 Z{z_lift_clear:.4} F900 ; clear part
M140 S0 ; turn off bed
M141 S0 ; turn off chamber heating
M106 S0 ; turn off fan
M106 P1 S0 ; turn off part cooling fan
M106 P2 S0 ; turn off auxiliary fan
M106 P3 S0 ; turn off chamber fan
M106 P10 S0 ; turn off remote fan
"
    );
    if clear {
        out.push_str(
            "
; pull back filament to AMS
M620 S65279 B
T65279
G150.1 F8000
M621 S65279 B
M620 S65535 B
T65535
G150.1 F8000
M621 S65535 B
G150.3
",
        );
    }
    out.push_str(
        "
M104 S0 T0 ; turn off hotend 0
M104 S0 T1 ; turn off hotend 1
M400
",
    );
    if clear {
        let _ = write!(
            out,
            "\
M17 S
M17 Z0.4 ; reduce z current while parking bed
G1 Z{z_hi:.4} F600
G1 Z{z_lo:.4}
M400 P100
M17 R ; restore z current
"
        );
    }
    out.push_str(
        "\
M220 S100 ; reset feedrate
M201.2 K1.0 ; reset acc magnitude
M73.2 R1.0 ; reset left time magnitude
M1002 set_gcode_claim_speed_level : 0
M1015.3 S0 ; disable clog detect
M1015.4 S0 K0 ; disable air printing detect

;===== printer finish sound =====
M17
M400 S1
M1006 S1
M1006 A53 B10 L50 C53 D10 M50 E53 F10 N50
M1006 A57 B10 L50 C57 D10 M50 E57 F10 N50
M1006 A0 B15 L0 C0 D15 M0 E0 F15 N0
M1006 A53 B10 L50 C53 D10 M50 E53 F10 N50
M1006 A57 B10 L50 C57 D10 M50 E57 F10 N50
M1006 A0 B15 L0 C0 D15 M0 E0 F15 N0
M1006 A48 B10 L50 C48 D10 M50 E48 F10 N50
M1006 A0 B15 L0 C0 D15 M0 E0 F15 N0
M1006 A60 B10 L50 C60 D10 M50 E60 F10 N50
M1006 W
M400
M18
",
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn x2d_end_moves_off_a_print_only_after_a_real_lift() {
        for (top, parks) in [
            (20.0, true),
            (254.0, true),
            (254.5, false),
            (256.0, false),
            (258.0, false),
            (260.004, false),
            (261.0, false),
        ] {
            let mut end = String::new();
            super::emit_x2d_end_gcode(&mut end, top);
            let heights: Vec<f64> = end
                .lines()
                .filter_map(|l| l.strip_prefix("G1 Z")?.split(' ').next()?.parse().ok())
                .collect();
            assert!(heights.iter().all(|z| *z >= top), "{top}: {heights:?}");
            let across: Vec<_> = ["T65279", "T65535", "G150.1", "G150.3"]
                .iter()
                .filter_map(|m| end.find(&format!("\n{m}")))
                .collect();
            assert_eq!(across.len(), if parks { 4 } else { 0 }, "{top}: {end}");
            if parks {
                let clear = format!("G1 Z{:.4} F900 ; clear part", (top + 10.0).min(256.0));
                assert!(end.find(&clear).unwrap() < *across.iter().min().unwrap(), "{end}");
            }
            for done in ["M140 S0", "M104 S0 T0", "M104 S0 T1", "M106 S0", "\nM18"] {
                assert!(end.contains(done), "{top}: no {done} in {end}");
            }
        }
    }
}
