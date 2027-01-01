//! Resolve certified corridors, wipes and extrusion against the actual nozzle
//! state. Only the resulting quantized moves are eligible for cooling and timing.
use super::*;
use crate::gcode::{emit_end_gcode, emit_start_gcode, seam_wipe_feed_mm_min};
use crate::program::{MachineProgram, ProgramBuilder, round4};
use crate::seam::ScarfReport;

pub(crate) fn schedule(
    job: Job<'_>,
    plan: &PrintPlan,
    startup: &PrintPlan,
) -> crate::Result<(MachineProgram, ScarfReport)> {
    let Job {
        events,
        mut report,
        materials,
        next_pair,
        ..
    } = job;
    let mut w = ProgramBuilder::for_plan(plan);
    let interface_scheduled = startup.settings.requires_distinct_interface && events.iter().any(|event|
        matches!(event, Event::Deposit(op) if op.source.feature == Feature::Planar(crate::PathRole::SupportInterface)
            && op.source.material != 0 && op.source.tool != 0)
    );
    emit_start_gcode(&mut w.out, startup, interface_scheduled);
    let m = &plan.machine;
    let mut pairs = vec![(0., 0.); next_pair];
    let mut layer = 0;
    let mut scarf = None;
    let mut skin: Option<&crate::nonplanar::NonPlanarSkin> = None;
    let mut skin_cap = m.max_z_speed_mm_s;
    let mut leveled = false;
    let mut events = events.into_iter().peekable();
    while let Some(event) = events.next() {
        match event {
            Event::EndSkin(entry) => {
                let s = skin
                    .take()
                    .ok_or_else(|| crate::SlicerError::SlicingFailed("missing finish".into()))?;
                w.leave_skin(s.travel_z_mm);
                // Transfer at clearance to the next island before descending.
                if let Some([x, y, z]) = entry {
                    w.travel([x, y], m.max_travel_speed_mm_s, false);
                    w.explicit_z(z);
                }
                w.out.firmware("; END_SKIN");
                w.out.z_limit = m.max_z_speed_mm_s;
            }
            Event::Insert(id, window) => {
                let [x, y, z] = w.out.position();
                w.out.firmware("; BEGIN_INSERT");
                w.retract();
                let [px, py, pz] = window.park_mm;
                if pz <= z {
                    return Err(crate::SlicerError::InvalidConfig(
                        "park must lift above the layer".into(),
                    ));
                }
                w.explicit_z(pz);
                w.travel([px, py], m.max_travel_speed_mm_s, false);
                w.out.push(Instruction::Park(id));
                w.out.push(Instruction::Pause(window.pause));
                w.out.push(Instruction::ConfirmInsertion(id));
                w.out.push(Instruction::Resume(id));
                w.travel([x, y], m.max_travel_speed_mm_s, false);
                w.move_z(z);
                w.unretract();
                w.out.firmware("; END_INSERT");
            }
            Event::Curve(op) => {
                let Geometry::Polyline3(points) = &op.geometry else {
                    unreachable!()
                };
                let [x, y, z] = w.out.position();
                let hop = points.iter().fold(z, |z, p| z.max(p[2])) + m.nozzle_diameter_mm;
                w.out
                    .firmware(format!("; BEGIN_CURVE {}", op.source.region));
                w.retract();
                w.move_z(hop);
                let [px, py, pz] = points[0];
                w.travel([px, py], m.max_travel_speed_mm_s, false);
                w.explicit_z(pz);
                w.unretract();
                w.out.push(Instruction::Feature(
                    None,
                    format!("; ROLE:{:?} W:{:.4}", op.source.feature, op.section.width()),
                ));
                for &p in &points[1..] {
                    if w.deposit(
                        &op,
                        p,
                        None,
                        materials[w.current_slot].0.filament_area_mm2(),
                        true,
                        false,
                        true,
                    ) <= 0.
                    {
                        return Err(crate::SlicerError::InvalidConfig(
                            "curve collapses after quantization".into(),
                        ));
                    }
                }
                w.retract();
                w.move_z(hop);
                w.travel([x, y], m.max_travel_speed_mm_s, false);
                w.move_z(z);
                w.unretract();
                w.out.firmware("; END_CURVE");
            }
            Event::Layer(l) => {
                layer = l.index;
                w.layer_header(l);
            }
            Event::Path(p) => {
                w.role_comment(p);
                w.begin_path(p, layer);
            }
            Event::Arm(p) => w.arm_seam_wipe(p),
            Event::Route {
                from,
                to,
                speed,
                retract,
            } => w.planned_travel(from, to, speed, retract),
            Event::Scarf(phase) => {
                if let ScarfPhase::Up { .. } = phase {
                    let Some(Event::Deposit(Operation {
                        geometry: Geometry::Line3([x, y, z], _),
                        ..
                    })) = events.peek()
                    else {
                        return Err(crate::SlicerError::SlicingFailed(
                            "missing scarf start".into(),
                        ));
                    };
                    w.ensure_at_exact([*x, *y]);
                    w.out.push(Instruction::Scarf(phase));
                    w.move_z(*z);
                } else {
                    w.out.push(Instruction::Scarf(phase));
                }
                scarf = (!matches!(phase, ScarfPhase::End)).then_some(phase);
            }
            Event::Skin(s) => {
                let retracted = w.prepare_skin();
                let cap = s.max_z_speed_mm_s.min(m.max_z_speed_mm_s);
                w.out.skin(format!("; NONPLANAR_SKIN PATHS:{} PASSES:{} THETA_MAX:{:.3} RASTER:{:.2} AREA:{:.2}mm2",
                    s.paths.len(),s.conformal_passes,s.theta_max_deg,s.raster_angle_deg,s.region_area_mm2),cap);
                if plan.motion_quality.has_custom_accel() {
                    w.out.push(Instruction::SetAcceleration(
                        plan.motion_quality
                            .accel_for(PathRole::TopSkin, plan.layers.len().max(1), m)
                            .round(),
                    ));
                }
                if !retracted && m.retraction_mm > 0. {
                    w.out
                        .retract(-m.retraction_mm, m.retraction_speed_mm_s * 60.);
                }
                skin_cap = skin_cap.min(cap);
                skin = Some(s);
            }
            Event::Cross {
                start: [x, y, z],
                clearance,
            } => {
                w.out
                    .travel(None, Some(clearance), w.out.z_limit * 60., true);
                w.out
                    .travel(Some([x, y]), None, m.max_travel_speed_mm_s * 60., true);
                w.out.travel(None, Some(z), w.out.z_limit * 60., true);
                if m.retraction_mm > 0. {
                    w.out
                        .retract(m.retraction_mm, m.effective_deretraction_speed_mm_s() * 60.);
                }
                [w.x, w.y, w.z] = w.out.position();
            }
            Event::Wipe(points) => {
                if m.retraction_mm > 0. {
                    let at = w.out.position();
                    super::wipe::retract_wiping(
                        &mut w.out,
                        at,
                        points,
                        m.retraction_mm,
                        m.retract_before_wipe_pct,
                        [m.retraction_speed_mm_s * 60., seam_wipe_feed_mm_min(m)],
                    );
                }
            }
            Event::Control(i) => w.out.push(i),
            Event::RestoreFan => w.out.push(Instruction::SetFan(0)),
            Event::Switch { slot, independent } => w.on_tool_switch(slot, independent),
            Event::Retract => w.retract(),
            Event::ParkDelta(delta) => {
                let speed = if delta < 0. {
                    m.retraction_speed_mm_s
                } else {
                    m.effective_deretraction_speed_mm_s()
                };
                w.out.retract(delta, speed * 60.);
            }
            Event::Lift(z) => w.move_z(z),
            Event::CrossTower(p) => w.travel(p, m.max_travel_speed_mm_s, false),
            Event::Deposit(op) => {
                if op.source.material != w.current_slot
                    || (op.source.backing == Backing::Leveling && !leveled)
                {
                    return Err(crate::SlicerError::SlicingFailed(format!(
                        "region {} has no active material or required leveling pass",
                        op.source.region
                    )));
                }
                leveled |= op.source.feature == Feature::Leveling;
                let fil = materials[op.source.material].0.filament_area_mm2();
                let mut run = |from: Point, to: Point, arc: Option<([f64; 2], bool)>| {
                    let start = [from[0], from[1]];
                    if scarf.is_none() && skin.is_none() {
                        w.ensure_at(start);
                    }
                    let xyz = skin.is_some() || matches!(scarf, Some(ScarfPhase::Up { .. }));
                    let len = (round4(to[0]) - w.x).hypot(round4(to[1]) - w.y);
                    let e = w.deposit(
                        &op,
                        to,
                        arc,
                        fil,
                        xyz,
                        scarf.is_some() && arc.is_none(),
                        skin.is_some(),
                    );
                    if let Section::ComplementaryRamp {
                        pair, full_area, ..
                    } = op.section
                    {
                        // Both traversals cover the same rounded XY chord.
                        pairs[pair].0 += 0.5 * len * full_area * op.process.flow_ratio / fil;
                        pairs[pair].1 += e;
                        report.ramp_moves += 1;
                    }
                    if e > 0.
                        && arc.is_none()
                        && matches!(
                            op.source.feature,
                            Feature::Planar(
                                PathRole::BottomSkin | PathRole::TopSkin | PathRole::InternalSolid
                            )
                        )
                    {
                        w.arm_solid_skin_line_wipe(start, [to[0], to[1]]);
                    }
                };
                match &op.geometry {
                    Geometry::Line3(a, b) => run(*a, *b, None),
                    Geometry::ArcXY {
                        from,
                        to,
                        center,
                        ccw,
                    } => run(*from, *to, Some((*center, *ccw))),
                    Geometry::Polyline3(points) => {
                        for p in points.windows(2) {
                            run(p[0], p[1], None)
                        }
                    }
                }
            }
        }
    }
    // Release the consumed operations before simplifying the machine program.
    drop(events);
    for (nominal, actual) in pairs {
        report.nominal_scarf_e_mm += nominal;
        report.emitted_scarf_e_mm += actual;
        report.max_volume_rel_error = report
            .max_volume_rel_error
            .max((actual - nominal).abs() / nominal);
    }
    if let Some(s) = skin {
        w.out
            .travel(None, Some(s.travel_z_mm), w.out.z_limit * 60., true);
    } else {
        w.unretract();
    }

    w.out.z_limit = m.max_z_speed_mm_s;
    emit_end_gcode(&mut w.out, startup);
    w.out.simplify();
    super::cooling::resolve(&mut w.out, plan, &materials, skin_cap);
    if m.is_prusa_mini() {
        crate::gcode::report_progress(&mut w.out);
    }
    Ok((w.out, report))
}
