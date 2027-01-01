use super::{
    Instruction, MachineProgram,
    reader::{Control, Event, Program},
};
use crate::ops::kinematics::Queue;
use crate::{PrintPlan, PrintSummary};

#[derive(Clone, Copy)]
struct Step {
    from: [f64; 3],
    to: [f64; 3],
    duration: f64,
    arc: Option<bool>,
    len: f64,
    xy: bool,
    feed_mm_min: f64,
    e: f64,
    raw_e: f64,
}
enum Tick {
    Layer(usize),
    Skin,
    Swap(f64),
    End,
    Move(Step),
}

impl MachineProgram {
    pub fn accounting(&self, plan: &PrintPlan, planned: &PrintSummary) -> ProgramAccounting {
        let mut at = [0.; 3];
        let ticks = self
            .instructions()
            .iter()
            .enumerate()
            .filter_map(|(n, op)| {
                let tick = match op {
                    Instruction::LayerChange(i, _) => Tick::Layer(*i),
                    Instruction::Skin(_) => Tick::Skin,
                    Instruction::ToolChangeStart { estimated_s, .. } => Tick::Swap(*estimated_s),
                    Instruction::End => Tick::End,

                    Instruction::Motion(m) => {
                        let from = at;
                        at = m.to;

                        Tick::Move(Step {
                            from,
                            to: m.to,
                            arc: m.arc.map(|a| a.1),
                            duration: m.duration_s,
                            len: m.length(from),
                            xy: matches!(m.axes, super::Axes::Xy | super::Axes::Xyz),
                            feed_mm_min: m.feed_mm_min,
                            e: m.e,
                            raw_e: m.e,
                        })
                    }
                    _ => return None,
                };
                Some((n, tick))
            });
        ProgramAccounting::measure(plan, planned, ticks)
    }

    /// Compare every serialized motion, including dry moves, retractions and parks.
    pub fn reconcile(&self, trace: &Program) -> crate::Result<()> {
        use crate::SlicerError::VerificationFailed;
        if let Some(reason) = trace.rejection() {
            return Err(VerificationFailed(reason));
        }
        let mut moves = trace.moves.iter();
        let wrapped = trace.wrapped;
        let start = if wrapped {
            self.ops
                .iter()
                .position(|op| matches!(op, Instruction::LayerChange(..)))
                .unwrap_or(0)
        } else {
            0
        };
        let end = if wrapped {
            // A built-in vendor end sequence starts at its own delimiter, an imported one at End.
            self.ops
                .iter()
                .position(|op| match op {
                    Instruction::Firmware(line) => line == super::reader::CORE_BODY_END,
                    op => matches!(op, Instruction::End),
                })
                .unwrap_or(self.ops.len())
        } else {
            self.ops.len()
        };
        let offset = if wrapped {
            trace
                .controls
                .iter()
                .find_map(|(n, c)| {
                    matches!(c,Control::Comment(s) if s.starts_with("LAYER:")).then_some(*n)
                })
                .ok_or_else(|| VerificationFailed("missing wrapped layer".into()))?
        } else {
            0
        };
        let mut controls = trace
            .controls
            .iter()
            .skip_while(|(n, _)| *n < offset)
            .peekable();
        for (idx, op) in self.ops[start..end].iter().enumerate() {
            let n = idx + offset;
            let control = controls.next_if(|(line, _)| *line == n).map(|(_, c)| c);
            let matches = match op {
                Instruction::LayerChange(_, s)
                | Instruction::Feature(_, s)
                | Instruction::FinishPass(s)
                | Instruction::Skin(s) => {
                    matches!(control, Some(Control::Comment(text)) if text == s.trim_start_matches("; "))
                }
                Instruction::SetFan(p) => {
                    matches!(control, Some(Control::Fan(v)) if *v == f64::from(*p))
                }
                Instruction::SetAcceleration(a) => {
                    matches!(control, Some(Control::Acceleration(v)) if v == a)
                }
                Instruction::SetJerk(j) => matches!(control, Some(Control::Jerk(v)) if v == j),
                Instruction::SetTemperature {
                    command, degrees, ..
                } => {
                    matches!(control, Some(Control::Temperature(k, v)) if v == degrees && command[1..].parse() == Ok(*k))
                }
                Instruction::ToolChangeStart { slot, .. } => {
                    matches!(control, Some(Control::Comment(s)) if *s == format!("TOOLCHANGE T{slot}"))
                }
                Instruction::Park(i) => matches!(control,Some(Control::Park(j)) if j==i),
                Instruction::Pause(k) => matches!(control,Some(Control::Pause(j)) if j==k),
                Instruction::ConfirmInsertion(i) => {
                    matches!(control,Some(Control::ConfirmInsertion(j)) if j==i)
                }
                Instruction::Resume(i) => matches!(control,Some(Control::Resume(j)) if j==i),
                Instruction::ChangeTool(slot) => {
                    matches!(control, Some(Control::Tool(actual)) if slot == actual)
                }
                Instruction::Scarf(phase) => {
                    matches!(control, Some(Control::Comment(s)) if *s == phase.to_string())
                }
                Instruction::Firmware(line) if line.trim_start().starts_with(';') => {
                    matches!(control, Some(Control::Comment(s)) if s == line.trim_start()[1..].trim())
                }
                Instruction::End => {
                    matches!(control, Some(Control::Comment(s)) if s == "END GCODE")
                }
                Instruction::Firmware(line) => trace
                    .firmware
                    .binary_search_by_key(&n, |v| v.0)
                    .is_ok_and(|i| trace.firmware[i].1 == *line),
                Instruction::Motion(_) => true,
            };
            if !matches {
                return Err(VerificationFailed(format!(
                    "machine control mismatch on line {}",
                    n + 1
                )));
            }

            let Instruction::Motion(m) = op else {
                continue;
            };
            let Some(r) = moves.next() else {
                return Err(VerificationFailed("missing motion".into()));
            };
            let arc_ok = match (m.arc, r.arc) {
                (None, None) => true,
                (Some(((i, j), ccw)), Some(dir)) => {
                    ccw == dir && [r.from[0] + i, r.from[1] + j] == r.center
                }
                _ => false,
            };
            if !arc_ok
                || r.line != n
                || m.to != r.to
                || m.e != r.raw_e
                || m.feed_mm_min != r.feed_mm_min
                || (m.kind == super::Kind::Rapid) != r.rapid
                || (m.kind == super::Kind::Deposit && (m.e - r.e).abs() > 1e-9)
            {
                return Err(VerificationFailed(format!(
                    "machine program differs from motion on line {}",
                    n + 1
                )));
            }
        }
        if moves.next().is_some()
            || controls.next().is_some()
            || (!wrapped && trace.line_count != self.ops.len())
            || (wrapped && trace.body_end != offset + end - start)
        {
            return Err(VerificationFailed(
                "unexpected extra machine commands".into(),
            ));
        }
        Ok(())
    }
}

/// Totals for the emitted single-material body, before vendor startup and shutdown.
/// Checkpoints are indexed from the first layer marker, including both skin passes.
pub struct ProgramAccounting {
    pub summary: crate::PrintSummary,
    pub(crate) rejection: Option<String>,
    pub move_count: usize,
    pub flow_violations: usize,
    pub(crate) first_xy: Option<(f64, f64)>,
    pub(crate) max_body_z: f64,
    pub max_z_speed_mm_s: f64,
    pub skin_max_z_speed_mm_s: f64,
    pub(crate) checkpoints: Vec<(usize, u32, u64)>,
    pub(crate) layer_times: Vec<f64>,
}

impl ProgramAccounting {
    pub(crate) fn from_core(plan: &PrintPlan, planned: &PrintSummary, core: &str) -> Self {
        Self::from_trace(plan, planned, &super::reader::parse_program(core))
    }
    pub fn from_trace(plan: &PrintPlan, planned: &PrintSummary, trace: &Program) -> Self {
        // Reconstruct the acceleration envelope from decoded coordinates, arc
        // tangents and modal controls alone. No scheduled velocities are trusted.
        let mut queue = Queue::default();
        let mut speeds = Vec::with_capacity(trace.moves.len());
        let mut accel = plan.machine.max_accel_mm_s2;
        let mut jerk = 5.;
        let mut leveling = false;
        let mut first = true;
        let mut entry = false;
        for (_, event) in trace.events() {
            match event {
                Event::Control(Control::Comment(c)) if c.starts_with("LAYER:") => {
                    entry = !first;
                    if first {
                        // Start code waits for heat after its last move.
                        queue.stop();
                    }
                    first = false;
                }
                Event::Control(Control::Comment(c))
                    if c.starts_with("NONPLANAR_SKIN") || c == "END GCODE" =>
                {
                    queue.stop()
                }
                Event::Control(Control::Pause(_) | Control::Tool(_)) => queue.stop(),
                Event::Control(Control::Acceleration(a)) => accel = *a,
                Event::Control(Control::Jerk(j)) => jerk = *j,
                Event::Motion(m) => {
                    if entry && (m.extrudes() || (m.scarf_ramp && m.x_word && m.y_word)) {
                        queue.stop();
                        entry = false;
                    }
                    if leveling && !m.leveling {
                        queue.stop();
                    }
                    leveling = m.leveling;
                    let speed = m.feed_mm_min / 60.;
                    speeds.push(speed);
                    queue.push(
                        m.from,
                        m.to,
                        m.arc.map(|ccw| (m.center, ccw)),
                        m.length(),
                        m.raw_e,
                        speed,
                        accel,
                        jerk,
                    );
                }
                _ => {}
            }
        }
        let mut times = Vec::new();
        queue.solve(speeds.into_iter(), &mut times);
        drop(queue);
        let mut times = times.into_iter();
        let ticks = trace.events().filter_map(|(n, event)| {
            let tick = match event {
                Event::Control(Control::Comment(c)) if c.starts_with("LAYER:") => {
                    Tick::Layer(c[6..].split_whitespace().next()?.parse().ok()?)
                }
                Event::Control(Control::Comment(c)) if c.starts_with("NONPLANAR_SKIN") => {
                    Tick::Skin
                }
                Event::Control(Control::Comment(c)) if c == "END GCODE" => Tick::End,

                Event::Motion(m) => Tick::Move(Step {
                    from: m.from,
                    to: m.to,
                    arc: m.arc,
                    duration: times.next().unwrap(),
                    len: m.length(),
                    xy: m.x_word && m.y_word,
                    feed_mm_min: m.feed_mm_min,
                    e: m.e,
                    raw_e: m.raw_e,
                }),
                _ => return None,
            };
            Some((n, tick))
        });
        let mut totals = Self::measure(plan, planned, ticks);
        totals.rejection = trace.rejection();
        totals
    }
    fn measure(
        plan: &PrintPlan,
        planned: &PrintSummary,
        ticks: impl Iterator<Item = (usize, Tick)>,
    ) -> Self {
        let mut summary = crate::PrintSummary {
            layer_count: 0,
            estimated_time_s: 0.,
            filament_length_mm: 0.,
            filament_volume_mm3: 0.,
            filament_mass_g: 0.,
            total_arc_count: 0,
            total_line_count: 0,
            total_travel_count: 0,
            retract_count: 0,
            max_volumetric_flow_mm3_s: 0.,
            ..planned.clone()
        };
        let area = plan.material.filament_area_mm2();
        let mut max_z_speed_mm_s = 0f64;
        let mut skin_max_z_speed_mm_s = 0f64;
        let mut move_count = 0;
        let mut flow_violations = 0;
        let mut cooling_layer = None;
        let mut first_xy = None;
        let mut max_body_z = 0f64;
        let mut body_start = None;
        let mut current_layer = None;
        let mut deposited = false;
        let mut retracted = false;
        let mut checkpoints: Vec<(usize, f64)> = Vec::new();
        let mut layer_times = vec![0.; plan.layers.len()];
        let mut checkpoint = false;
        for (n, tick) in ticks {
            let m = match tick {
                Tick::Layer(i) => {
                    body_start.get_or_insert(n);
                    current_layer = Some(i);
                    cooling_layer.get_or_insert(i);
                    deposited = false;
                    checkpoint = true;
                    continue;
                }
                Tick::Skin => {
                    current_layer = None;
                    cooling_layer = None;
                    checkpoint = true;
                    continue;
                }
                Tick::Swap(seconds) => {
                    cooling_layer = current_layer;
                    summary.estimated_time_s += seconds;
                    if let Some(t) = current_layer.and_then(|i| layer_times.get_mut(i)) {
                        *t += seconds;
                    }
                    checkpoint = true;
                    continue;
                }
                Tick::End => break,
                Tick::Move(m) => m,
            };
            let Some(start) = body_start else {
                continue;
            };
            move_count += 1;
            if m.xy {
                first_xy.get_or_insert((m.to[0], m.to[1]));
            }
            max_body_z = max_body_z.max(m.to[2]);
            let len = m.len;
            let raw_e = m.raw_e;
            if len > 0. {
                let vz = (m.to[2] - m.from[2]).abs() * m.feed_mm_min / (60. * len);
                max_z_speed_mm_s = max_z_speed_mm_s.max(vz);
                if current_layer.is_none() {
                    skin_max_z_speed_mm_s = skin_max_z_speed_mm_s.max(vz);
                }
            }
            let speed = m.feed_mm_min / 60.;
            if raw_e < 0. && !retracted {
                summary.retract_count += 1;
                retracted = true;
            } else if raw_e > 0. {
                retracted = false;
            }
            if m.e > 0. && len > 0. {
                if current_layer.is_some() && !deposited {
                    summary.layer_count += 1;
                    deposited = true;
                }
                summary.total_arc_count += usize::from(m.arc.is_some());
                summary.total_line_count += usize::from(m.arc.is_none());
                summary.filament_length_mm += m.e;
                cooling_layer = current_layer;
                let flow = m.e * area * speed / len;
                summary.max_volumetric_flow_mm3_s = summary.max_volumetric_flow_mm3_s.max(flow);
                flow_violations +=
                    usize::from(flow > plan.machine.max_volumetric_flow_mm3_s * 1.001);
            } else if len > 0. {
                summary.total_travel_count += 1;
            }

            if checkpoint
                || checkpoints
                    .last()
                    .is_some_and(|&(_, t)| summary.estimated_time_s - t >= 5.0)
            {
                checkpoints.push((n - start, summary.estimated_time_s));
                checkpoint = false;
            }
            summary.estimated_time_s += m.duration;
            if let Some(time) = cooling_layer.and_then(|i| layer_times.get_mut(i)) {
                *time += m.duration;
            }
        }
        summary.filament_volume_mm3 = summary.filament_length_mm * area;
        summary.filament_mass_g =
            crate::risk::filament_mass_g(summary.filament_volume_mm3, &plan.material);
        let duration = summary.estimated_time_s;
        let mut last = None;
        let checkpoints = checkpoints
            .into_iter()
            .filter_map(|(line, elapsed)| {
                let pct = (100. * elapsed / duration).clamp(0., 99.) as u32;
                let rem = ((duration - elapsed) / 60.).ceil().max(1.) as u64;
                (last.replace((pct, rem)) != Some((pct, rem))).then_some((line, pct, rem))
            })
            .collect();
        Self {
            summary,
            rejection: None,
            checkpoints,
            layer_times,
            move_count,
            flow_violations,
            first_xy,
            max_body_z,
            max_z_speed_mm_s,
            skin_max_z_speed_mm_s,
        }
    }

    pub fn apply(&self, plan: &mut PrintPlan, summary: &mut PrintSummary) -> crate::Result<()> {
        if let Some(reason) = &self.rejection {
            return Err(crate::SlicerError::VerificationFailed(reason.clone()));
        }
        for (layer, time) in plan.layers.iter_mut().zip(self.layer_times.iter().copied()) {
            layer.estimated_time_s = time;
        }
        *summary = self.summary.clone();
        Ok(())
    }
}
