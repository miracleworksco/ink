//! Start and end G-code of the Prusa MINI / MINI+, after PrusaSlicer's own MINI Input Shaper
//! profile: firmware checks, cool-nozzle mesh leveling, a purge line, and a presented bed.

use super::{PARK_LIFT_MM, clears_print};
use crate::plan::{PathSegment, PrintPlan};
use crate::program::{Instruction, MachineProgram};

/// Nozzle temperature while probing: too cool to ooze on the sheet (Prusa's value).
const PROBE_C: f64 = 170.0;
/// Y of the purge line inside the sheet, and the clear strip it needs in front of the print.
const PURGE_Y_MM: f64 = 2.0;
const PURGE_STRIP_MM: f64 = 5.0;
/// Y of Prusa's purge line, just off the front of the sheet: within the axis travel (-3 mm) and
/// clear of a part that covers the whole bed.
const FULL_BED_PURGE_Y_MM: f64 = -2.0;

/// Pressure advance (s) Prusa sets for this Bowden path and a 0.4 mm nozzle.
fn pressure_advance_s(material: &str) -> Option<f64> {
    match material.to_ascii_uppercase().as_str() {
        "PLA" => Some(0.27),
        "PETG" => Some(0.36),
        "ABS" => Some(0.19),
        _ => None,
    }
}

/// Lowest Y anything prints at, and where the first bead starts.
pub(super) fn footprint(plan: &PrintPlan) -> (f64, Option<[f64; 2]>) {
    let mut front = plan.bed_bounds_mm.0[1];
    let mut first = None;
    for path in plan.layers.iter().flat_map(|l| &l.paths) {
        for segment in &path.segments {
            let (start, reach) = match segment {
                PathSegment::Line { start, end, .. } => (*start, start[1].min(end[1])),
                PathSegment::Arc {
                    start,
                    center,
                    radius_mm,
                    ..
                } => (*start, center[1] - radius_mm),
                PathSegment::Travel { .. } => continue,
            };
            first.get_or_insert(start);
            front = front.min(reach);
        }
    }
    (front, first)
}

pub(super) fn start(out: &mut MachineProgram, plan: &PrintPlan) {
    let (m, mat) = (&plan.machine, &plan.material);
    let bed = mat.effective_initial_layer_bed_temp_c();
    let nozzle = mat.effective_initial_layer_nozzle_temp_c();
    let (front, first) = footprint(plan);
    let purge_y = if front >= PURGE_STRIP_MM {
        PURGE_Y_MM
    } else {
        FULL_BED_PURGE_Y_MM
    };
    let (travel, z) = (m.max_travel_speed_mm_s, m.max_z_speed_mm_s);

    out.firmware("M862.3 P \"MINI\" ; printer model check");
    out.firmware(format!(
        "M862.1 P{} ; nozzle diameter check",
        m.nozzle_diameter_mm
    ));
    out.firmware("M862.5 P2 ; g-code level check");
    out.firmware("M862.6 P\"Input shaper\" ; firmware feature check");
    out.firmware("M201 X4000 Y4000 Z400 E5000 ; acceleration limits");
    out.firmware(format!(
        "M203 X{travel:.0} Y{travel:.0} Z{z:.0} E80 ; speed limits"
    ));
    out.firmware("M205 X8 Y8 Z2 E10 ; jerk limits");
    out.firmware("G21 ; millimeters");
    out.firmware("G90 ; absolute positioning");
    out.firmware("M83 ; relative extrusion");
    out.temperature("M104", PROBE_C, " ; nozzle warm, not oozing, for leveling");
    out.temperature("M140", bed, " ; set bed temp");
    out.firmware(format!("M109 R{PROBE_C:.0} ; wait for leveling temp"));
    out.temperature("M190", bed, " ; wait for bed");
    out.firmware("M569 S1 X Y ; quiet motor mode for probing");
    out.firmware("M204 T1250 ; gentle travel while probing");
    out.firmware("G28 ; home all axes");
    out.firmware("G29 ; mesh bed leveling");
    out.temperature("M104", nozzle, " ; set nozzle temp");
    out.firmware("G92 E0");
    out.firmware(format!("G1 X5 Y{purge_y} Z3 F2400 ; purge line start"));
    out.temperature("M109", nozzle, " ; wait for nozzle");
    out.firmware("G1 X10 Z0.2 F1000");
    out.firmware("G1 X70 E8 F900 ; purge line");
    out.firmware("G1 X140 E10 F700");
    // Carry the pressure away with the filament pulled back, and prime again only over the first
    // bead: a Bowden nozzle would otherwise string across the bed and start starved.
    let (pull, prime) = (
        m.retraction_speed_mm_s * 60.0,
        m.effective_deretraction_speed_mm_s() * 60.0,
    );
    out.firmware(format!("G1 E-{} F{pull:.0}", m.retraction_mm));
    out.firmware("G1 X145 F6000 ; wipe");
    out.firmware("G1 Z2 F720");
    out.firmware("M569 S0 X Y ; full-power motor mode");
    out.firmware("M572 W0.06 ; pressure advance smoothing");
    if mat.pressure_advance.is_none()
        && let Some(pa) = pressure_advance_s(&mat.name)
    {
        out.firmware(format!("M572 S{pa} ; pressure advance"));
    }
    if let Some([x, y]) = first {
        out.firmware(format!("G1 X{x:.3} Y{y:.3} F9000 ; first bead"));
    }
    let layer_z = plan.layers.first().map_or(0.2, |l| l.z_gcode_mm);
    out.firmware(format!("G1 Z{layer_z:.3} F720"));
    out.firmware(format!("G1 E{} F{prime:.0}", m.retraction_mm));
}

pub(super) fn end(out: &mut MachineProgram, plan: &PrintPlan) {
    let m = &plan.machine;
    let top = plan
        .layers
        .last()
        .map_or(5.0, |l| l.z_gcode_mm)
        .max(plan.bed_bounds_mm.1[2]);
    let lift = |mm: f64| (top + mm).min(m.bed_size_mm[2]);
    out.push(Instruction::End);
    out.firmware("M73 P100 R0");
    out.temperature("M104", 0.0, " ; nozzle off");
    out.temperature("M140", 0.0, " ; bed off");
    out.push(Instruction::SetFan(0));
    out.firmware(format!(
        "G1 E-{} F{:.0}",
        m.retraction_mm,
        m.retraction_speed_mm_s * 60.0
    ));
    let clear = lift(PARK_LIFT_MM);
    out.firmware(format!("G1 Z{clear:.3} F720 ; lift off the print"));
    if clears_print(top, clear) {
        out.firmware("G1 X170 Y170 F4200 ; park and present the bed");
        out.firmware(format!(
            "G1 Z{:.3} F720 ; make room to take the print",
            lift(50.0)
        ));
    }
    out.firmware("G4 ; wait for moves to finish");
    out.firmware("M572 S0 ; reset pressure advance");
    out.firmware("M569 S1 X Y ; quiet motor mode");
    out.firmware("M84 ; disable motors");
}

/// Remaining-time reports (`M73`) between layers, from the scheduled motion time.
pub(crate) fn report_progress(program: &mut MachineProgram) {
    let seconds = |op: &Instruction| match op {
        Instruction::Motion(m) => m.duration_s,
        Instruction::ToolChangeStart { estimated_s, .. } => *estimated_s,
        _ => 0.0,
    };
    let body = program
        .ops
        .iter()
        .take_while(|op| !matches!(op, Instruction::End));
    let total: f64 = body.map(seconds).sum();
    let mut elapsed = 0.0;
    let mut shown = None;
    let ops = std::mem::take(&mut program.ops);
    program.ops.reserve(ops.len() + 128);
    for op in ops {
        if matches!(op, Instruction::LayerChange(..)) && total > 0.0 {
            let percent = (100.0 * elapsed / total).clamp(0.0, 99.0) as u32;
            let minutes = ((total - elapsed) / 60.0).ceil().max(1.0) as u64;
            if shown.replace((percent, minutes)) != Some((percent, minutes)) {
                program.firmware(format!("M73 P{percent} R{minutes}"));
            }
        }
        elapsed += seconds(&op);
        program.ops.push(op);
    }
}
