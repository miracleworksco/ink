//! Extra controls for the stock N10 dedicated Palette rack. The layer
//! template alone doesn't include either auxiliary fan or the camera hook.
use super::{ResolvedOrcaBundle, Result, SlicerError, raw_first_f64};
use crate::motion_quality::fan_pwm;
use crate::orca_profile::{MultiExtruderContext, template};
use crate::plan::PrintPlan;
use std::collections::BTreeSet;
use std::fmt::Write;

pub(in crate::bambu_3mf) const CAMERA: [&str; 6] = [
    "M622.1 S1",
    "M1002 judge_flag timelapse_record_flag",
    "M622 J1",
    "M971 S11 C10 O0 T0",
    "M1004 S5 P1",
    "M623",
];

/// Approach the first XY while retracted and clear of the prime line.
/// Keep these motions in the core so they are reconciled and verified just
/// like the rest of the program. The initial lift precedes the layer hook.
pub(crate) fn approach(
    program: &mut crate::program::MachineProgram,
    bundle: &ResolvedOrcaBundle,
    plan: &PrintPlan,
) -> Result<()> {
    use crate::program::{Axes, Instruction, Kind, MachineProgram};
    let bad = || SlicerError::InvalidConfig("unsupported H3C first-layer approach".into());
    let layer = program
        .ops
        .iter()
        .position(|i| matches!(i, Instruction::LayerChange(..)))
        .ok_or_else(bad)?;
    let mut moves = program
        .ops
        .iter()
        .enumerate()
        .skip(layer)
        .filter_map(|(i, op)| match op {
            Instruction::Motion(m) => Some((i, *m)),
            _ => None,
        });
    let (first, z_move) = moves.next().ok_or_else(bad)?;
    let (xy, xy_move) = moves.next().ok_or_else(bad)?;
    let m = &plan.machine;
    let z = z_move.to[2];
    let hop = bundle.process.retraction.z_hop_mm;
    let accel = raw_first_f64(
        &bundle.raw_process,
        "initial_layer_travel_acceleration",
        f64::NAN,
    );
    if z_move.axes != Axes::Z
        || xy_move.axes != Axes::Xy
        || [z_move, xy_move]
            .iter()
            .any(|mv| !matches!(mv.kind, Kind::Move | Kind::Rapid) || mv.e != 0.)
        || [z, hop, accel, m.retraction_mm]
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.)
        || z + 2. * hop >= m.bed_size_mm[2]
        || accel > m.max_accel_mm_s2
    {
        return Err(bad());
    }
    let mut start = MachineProgram::new(m, plan.material.filament_area_mm2());
    let travel = m.max_travel_speed_mm_s * 60.;
    let retract = m.retraction_speed_mm_s * 60.;
    start.travel(None, Some(z + hop), travel, false);
    start.retract(-m.retraction_mm, retract);
    start.travel(Some([xy_move.to[0], xy_move.to[1]]), None, travel, false);
    start.push(Instruction::SetAcceleration(accel));
    start.travel(None, Some(z + 2. * hop), travel, false);
    start.travel(None, Some(z), travel, false);
    start.retract(m.retraction_mm, retract);
    // Retain all layer, fan, feature and first-deposit speed controls.
    program.ops.remove(xy);
    program.ops.splice(first..=first, start.ops.drain(2..));
    program.ops.insert(layer + 1, start.ops.pop().unwrap());
    program.ops.insert(layer, start.ops.pop().unwrap());
    Ok(())
}

pub(in crate::bambu_3mf) struct Controls {
    first: [u8; 2],
    running: [u8; 2],
    change: usize,
    camera: String,
}

impl Controls {
    pub(in crate::bambu_3mf) fn resolve(
        bundle: &ResolvedOrcaBundle,
        plan: &PrintPlan,
        mm: &MultiExtruderContext,
    ) -> Result<Self> {
        let unsupported =
            || SlicerError::InvalidConfig("unsupported H3C fan or timelapse settings".into());
        let machine = bundle.raw_machine();
        let fan = |name| {
            let p = raw_first_f64(bundle.raw_filament(), name, f64::NAN);
            if !(0.0..=100.0).contains(&p) {
                return Err(unsupported());
            }
            Ok(fan_pwm(p))
        };
        if machine
            .get("aux_fan_standard_side")
            .and_then(|v| v.as_str())
            != Some("right")
            || raw_first_f64(machine, "aux_fan_independent_control", 0.) != 1.
            || raw_first_f64(machine, "sync_auxiliary_fan_to_second_fan", 1.) != 0.
            || raw_first_f64(machine, "farthest_point_timelapse", 0.) != 1.
        {
            return Err(unsupported());
        }
        let hook = machine
            .get("time_lapse_gcode")
            .and_then(|v| v.as_str())
            .ok_or_else(unsupported)?;
        let camera =
            template::expand_template_opt_mm(hook, bundle, plan, None, None, Some(mm), None)?;
        let (pre, body) = camera
            .split_once("; SKIPPABLE_START")
            .ok_or_else(unsupported)?;
        let body = body
            .trim_end()
            .strip_suffix("; SKIPPABLE_END")
            .ok_or_else(unsupported)?;
        if pre
            .lines()
            .map(str::trim)
            .any(|s| !s.is_empty() && !s.starts_with(';'))
            || body.contains("; SKIPPABLE_")
            || !body
                .lines()
                .map(|s| s.split(';').next().unwrap_or("").trim())
                .filter(|s| !s.is_empty())
                .eq(CAMERA)
        {
            return Err(unsupported());
        }
        Ok(Self {
            first: [
                fan("first_x_layer_fan_speed")?,
                fan("first_x_layer_optional_fan_speed")?,
            ],
            running: [
                fan("additional_cooling_fan_speed")?,
                fan("optional_cooling_fan_speed")?,
            ],
            change: bundle.process.cooling.close_fan_first_layers,
            camera,
        })
    }

    pub(in crate::bambu_3mf) fn fans(&self, out: &mut String, layer: usize) {
        let [right, left] = if layer < self.change {
            self.first
        } else {
            self.running
        };
        writeln!(out, "M106 P2 S{right}\nM106 P10 S{left}").unwrap();
    }

    pub(in crate::bambu_3mf) fn inline_camera(&self, out: &mut String) {
        writeln!(out, "{}", self.camera.trim_end()).unwrap();
    }
}

/// One inline exposure per layer, at the farthest model endpoint from the
/// camera (0,0). Prefer outer walls. The dedicated tools share one carriage.
/// Never use a purge, retract, travel or a move inside the vendor macro.
pub(in crate::bambu_3mf) fn exposures(lines: &[&str]) -> Result<BTreeSet<usize>> {
    let mut chosen = BTreeSet::new();
    let mut best: Option<(bool, f64, usize)> = None;
    let mut layers = 0;
    let mut outside = false;
    let mut model = false;
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("; LAYER:") {
            if let Some((_, _, j)) = best.take() {
                chosen.insert(j);
            }
            layers += 1;
            model = false;
            outside = false;
        } else if line.starts_with("; TOOL:T") {
            model = true;
        } else if line.starts_with("; TOOLCHANGE ") || line.starts_with("; ROLE:PrimeTower") {
            model = false;
        } else if line.starts_with("; ROLE:") {
            outside = line.starts_with("; ROLE:OuterWall ");
        } else if model && line.starts_with("G1 ") {
            let word = |key: char| {
                line.split_ascii_whitespace()
                    .find_map(|w| w.strip_prefix(key)?.parse::<f64>().ok())
            };
            if let (Some(x), Some(y), Some(e)) = (word('X'), word('Y'), word('E'))
                && e > 0.
            {
                let d = x * x + y * y;
                if best.is_none_or(|(outer, dist, _)| (outside, d) > (outer, dist)) {
                    best = Some((outside, d, i));
                }
            }
        }
    }
    if let Some((_, _, j)) = best {
        chosen.insert(j);
    }
    if chosen.len() != layers {
        return Err(SlicerError::InvalidGeometry(
            "missing H3C model exposure point".into(),
        ));
    }
    Ok(chosen)
}
