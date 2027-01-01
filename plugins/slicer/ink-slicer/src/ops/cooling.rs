//! Resolve speed and fan against final quantized geometry, including every hop,
//! wipe, prime, and tool-change delay. A conformal pass has its own cooling budget.
use super::kinematics::Queue;
use crate::plan::timing::{is_cosmetic_surface_role, throttled_feed_mm_s};
use crate::{
    MaterialSpec, PrintPlan,
    motion_quality::fan_pwm,
    program::{Instruction, Kind, MachineProgram},
};

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Cooling {
    pub index: usize,
    pub raw: f64,
    pub time: f64,
    pub fan: f64,
    pub outer: f64,
    pub internal: f64,
}
impl Cooling {
    pub fn scale(self, role: crate::PathRole) -> f64 {
        if is_cosmetic_surface_role(role) {
            self.outer
        } else {
            self.internal
        }
    }
}
fn fan(
    quality: &crate::MotionQualityConfig,
    settings: &crate::DerivedSettings,
    mat: &MaterialSpec,
    i: usize,
    raw: f64,
    min_scale: f64,
) -> f64 {
    let closed = quality.close_fan_first_layers.unwrap_or(1);
    if i < closed {
        return 0.;
    }
    let full = settings.full_fan_speed_layer.unwrap_or(0);
    let ramp = if full > closed {
        ((i + 1 - closed) as f64 / (full - closed) as f64).min(1.)
    } else {
        1.
    };
    let min = mat.min_layer_time_s;
    let boost = if i == 0 {
        0.
    } else if let Some(cool) = mat.fan_cooling_layer_time_s.filter(|v| *v > min) {
        ((cool - raw) / (cool - min)).clamp(0., 1.)
    } else if raw < min {
        ((1. - raw / min) / (1. - min_scale)).min(1.)
    } else {
        0.
    };
    ramp * (mat.fan_min_percent + boost * (mat.fan_max_percent - mat.fan_min_percent))
}

pub(super) fn resolve(
    program: &mut MachineProgram,
    plan: &PrintPlan,
    materials: &[(&MaterialSpec, f64)],
    skin_cap: f64,
) {
    use Instruction::*;
    let mut at = [0.; 3];
    let mut accel = plan.machine.max_accel_mm_s2;
    let mut jerk = 5.;
    let mut active = None;
    let mut ops = std::mem::take(&mut program.ops);
    program.ops.reserve(ops.len());
    // A bead cools from the moment it is laid until the next pass reaches
    // it. Charge the transfer to the departing layer, independent of where
    // the serializer places the next header. Keep conformal plunges with
    // their own pass and its certified Z cap.
    let mut windows = Vec::new();
    let mut end = ops.len();
    for (n, op) in ops.iter().enumerate() {
        match op {
            LayerChange(index, _) => {
                let entry = if windows.is_empty() {
                    n
                } else {
                    n + ops[n..]
                        .iter()
                        .take_while(|op| {
                            !matches!(op,Motion(m) if m.kind==Kind::Deposit)
                                && !matches!(op, ToolChangeStart { .. } | Skin(_) | End)
                        })
                        .count()
                };
                windows.push((n, entry, *index, false));
            }
            Skin(_) | FinishPass(_) => windows.push((n, n, plan.layers.len(), true)),
            End => {
                end = n;
                break;
            }
            _ => {}
        }
    }
    // Start code may leave the nozzle above the bed.
    for op in &ops[..windows.first().map_or(0, |w| w.1)] {
        if let Motion(m) = op {
            at = m.to;
        }
    }
    for (idx, &(header, start, i, skin)) in windows.iter().enumerate() {
        let until = windows.get(idx + 1).map_or(end, |w| w.1);
        let limit = if skin {
            skin_cap
        } else {
            plan.machine.max_z_speed_mm_s
        };
        let group = &mut ops[start..until];
        let mut queue = Queue::default();
        let mut feeds = Vec::new();
        let mut slots = Vec::new();
        let mut overhead = 0.;
        for op in group.iter_mut() {
            match op {
                Pause(_) | ChangeTool(_) => queue.stop(),
                SetAcceleration(a) => accel = *a,
                SetJerk(j) => jerk = *j,
                ToolChangeStart { estimated_s, .. } => {
                    queue.stop();
                    overhead += *estimated_s;
                }
                Motion(m) => {
                    let len = m.length(at);
                    if m.kind == Kind::Deposit {
                        let (mat, flow) = materials[m.material];
                        if !slots.contains(&m.material) {
                            slots.push(m.material);
                        }
                        program.limit(m, at, mat.filament_area_mm2(), flow, limit);
                    }
                    let arc = m.arc.map(|((x, y), ccw)| ([at[0] + x, at[1] + y], ccw));
                    queue.push(at, m.to, arc, len, m.e, m.feed_mm_min / 60., accel, jerk);
                    at = m.to;
                    let cosmetic = matches!(m.feature,Some(super::Feature::Planar(r)) if is_cosmetic_surface_role(r))
                        || skin;
                    feeds.push((
                        m.requested / 60.,
                        m.feed_mm_min,
                        m.kind == Kind::Deposit,
                        cosmetic,
                    ));
                }
                _ => {}
            }
        }
        let q = &plan.motion_quality;
        let floor = q.slow_down_min_speed_mm_s;
        let min_scale = if floor.is_some() { 0.0001 } else { 0.15 };
        let target = if i == 0 && !skin {
            0.
        } else {
            slots
                .iter()
                .map(|&s| materials[s].0.min_layer_time_s)
                .fold(0., f64::max)
        };
        let mut times = Vec::new();
        let mut scaled = Vec::with_capacity(feeds.len());
        let mut evaluate = |outer: f64, internal: f64| {
            scaled.clear();
            scaled.extend(feeds.iter().map(|&(speed, cap, deposit, cosmetic)| {
                let scale = if cosmetic { outer } else { internal };
                if !deposit || scale == 1. {
                    cap
                } else {
                    let f = throttled_feed_mm_s(speed, cap / 60., scale, floor);
                    ((f * 600.).floor() / 10.).max(0.1).min(cap)
                }
            }));
            queue.solve(scaled.iter().map(|f| f / 60.), &mut times);
            overhead + times.iter().sum::<f64>()
        };
        let raw = evaluate(1., 1.);
        let (mut outer, mut internal) = (1., 1.);
        let mut time = raw;
        if raw > 0. && raw < target {
            let preserve = q.preserve_outer_wall_speed && !skin;
            let keep = preserve && evaluate(1., min_scale) >= target;
            let scales = |v| {
                if keep {
                    (1., v)
                } else if preserve {
                    (v, min_scale)
                } else {
                    (v, v)
                }
            };
            let (mut lo, mut hi) = (min_scale, 1.);
            (outer, internal) = scales(lo);
            if evaluate(outer, internal) > target {
                for _ in 0..16 {
                    let mid = (lo + hi) / 2.;
                    let (a, b) = scales(mid);
                    if evaluate(a, b) >= target {
                        lo = mid
                    } else {
                        hi = mid
                    }
                }
                (outer, internal) = scales(lo);
            }
            time = evaluate(outer, internal);
        }
        let duty = |s: usize| {
            if skin {
                materials[s].0.fan_max_percent
            } else {
                fan(
                    &plan.motion_quality,
                    &plan.settings,
                    materials[s].0,
                    i,
                    raw,
                    min_scale,
                )
            }
        };
        let pct = slots.first().map_or(0., |&s| duty(s));
        let base = fan_pwm(pct);
        if !skin {
            program.cooling.push(Cooling {
                index: i,
                raw,
                time,
                outer,
                internal,
                fan: pct,
            });
        }
        let mut solved = scaled.into_iter().zip(times);
        for op in group {
            if let Motion(m) = op {
                (m.feed_mm_min, m.duration_s) = solved.next().unwrap();
            }
        }
        let next = windows.get(idx + 1).map_or(end, |w| w.0);
        for op in &mut ops[header..next] {
            match op {
                LayerChange(_, s) => s.push_str(&format!(" SCALE:{internal:.3} FAN:{pct:.1}")),
                SetFan(p) => *p = base,
                Motion(m) if m.kind == Kind::Deposit => {
                    let material_fan = if slots.len() == 1 {
                        base
                    } else {
                        fan_pwm(duty(m.material))
                    };
                    m.fan_min = m.fan_min.max(material_fan);
                }
                _ => {}
            }
        }
    }
    let mut layers = program.cooling.iter();
    for op in ops.drain(..) {
        match &op {
            LayerChange(..) => {
                let pwm = fan_pwm(layers.next().unwrap().fan);
                program.ops.push(op);
                if active != Some(pwm) {
                    program.ops.push(SetFan(pwm));
                    active = Some(pwm);
                }
                continue;
            }
            SetFan(p) => active = Some(*p),
            Motion(m) if m.kind == Kind::Deposit && active != Some(m.fan_min) => {
                active = Some(m.fan_min);
                program.ops.push(SetFan(m.fan_min));
            }
            _ => {}
        }
        program.ops.push(op);
    }
}

impl MachineProgram {
    pub fn project(&self, stage: &mut crate::SliceStage1) {
        self.project_layers(&mut stage.plan);
        let report = &mut stage.report;
        report.thermal_hotspots = self
            .cooling
            .iter()
            .filter(|c| c.internal < 1. || c.outer < 1.)
            .map(|c| crate::risk::ThermalHotspot {
                layer_index: c.index,
                z_mm: stage.plan.layers[c.index].z_gcode_mm,
                raw_time_s: c.raw,
                throttled_time_s: c.time,
                speed_scale: c.internal,
                fan_percent: c.fan,
            })
            .collect();
    }
    pub(crate) fn project_layers(&self, plan: &mut PrintPlan) {
        use crate::PathSegment;
        let m = &plan.machine;
        let q = &plan.motion_quality;
        for c in &self.cooling {
            let layer = &mut plan.layers[c.index];
            layer.restore_feeds();
            layer.estimated_time_s = c.time;
            layer.speed_scale = c.internal;
            layer.fan_percent = c.fan;
            let h = layer.layer_height_mm;
            for p in &mut layer.paths {
                let mut feeds = vec![];
                let mut changed = false;
                for s in &mut p.segments {
                    let original = s.feed_mm_s();
                    if let PathSegment::Line {
                        width_mm,
                        feed_mm_s,
                        ..
                    }
                    | PathSegment::Arc {
                        width_mm,
                        feed_mm_s,
                        ..
                    } = s
                    {
                        let area = super::planar_area(p.role, *width_mm, h, q.bridge_flow_ratio);
                        let mut cap = m
                            .max_print_speed_mm_s
                            .min(0.999 * m.max_volumetric_flow_mm3_s / area);
                        if c.index == 0 {
                            cap = cap.min(crate::plan::timing::first_layer_cap_mm_s(
                                p.role,
                                plan.settings.first_layer_speed_mm_s,
                                plan.settings.layer0_infill_speed_mm_s(),
                            ));
                        }
                        *feed_mm_s = throttled_feed_mm_s(
                            original,
                            cap,
                            c.scale(p.role),
                            q.slow_down_min_speed_mm_s,
                        );
                    }
                    changed |= original != s.feed_mm_s();
                    feeds.push((original, s.feed_mm_s()));
                }
                layer
                    .preview_feeds
                    .push(if changed { feeds } else { vec![] });
            }
        }
    }
}
