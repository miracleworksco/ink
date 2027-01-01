use super::*;
use crate::{
    PathSegment,
    motion_quality::fan_pwm,
    nonplanar::{LEVELING_ROLE, NONPLANAR_ROLE, NonPlanarSkin},
    seam::{ScarfConfig, ScarfReport},
};

impl Operation {
    // ToolPath stores the compact planar group. Both allocation and scheduling
    // read its operations here, so width, geometry and section cannot drift.
    pub(crate) fn planar(
        source: Source,
        path: &ToolPath,
        seg: &PathSegment,
        z: f64,
        height: f64,
        process: ProcessConstraints,
    ) -> Self {
        let from = xyz(seg.start(), z);
        let to = xyz(seg.end(), z);
        let (geometry, width) = match *seg {
            PathSegment::Line { width_mm, .. } => (Geometry::Line3(from, to), width_mm),
            PathSegment::Arc {
                center,
                ccw,
                width_mm,
                ..
            } => (
                Geometry::ArcXY {
                    from,
                    to,
                    center,
                    ccw,
                },
                width_mm,
            ),
            PathSegment::Travel { .. } => unreachable!("travel has no deposition section"),
        };
        let section = if path.target_iso_level_mm.is_none()
            && matches!(
                path.role,
                PathRole::OuterWall
                    | PathRole::InnerWall
                    | PathRole::HoleOuterWall
                    | PathRole::HoleInnerWall
            ) {
            Section::Variable { width, height }
        } else {
            Section::planar(path.role, width, height)
        };
        Self {
            source,
            geometry,
            section,
            process,
        }
    }
}

/// Ordered path groups. The order supplied by the geometry solvers is a
/// topological order (substrate, leveling, finish). No machine state lives here.
pub(crate) struct Job<'a> {
    pub events: Vec<Event<'a>>,
    pub report: ScarfReport,
    pub source: Source,
    pub flow_ratio: f64,
    pub fil_area: f64,
    pub z: f64,
    pub height: f64,
    pub tower_width: f64,
    pub materials: Vec<(&'a crate::MaterialSpec, f64)>,
    pub next_pair: usize,
}

impl<'a> Job<'a> {
    pub fn new(plan: &'a PrintPlan) -> Self {
        Self {
            events: Vec::new(),
            report: ScarfReport::default(),
            source: Source {
                region: 0,
                tool: 0,
                material: 0,
                feature: Feature::Tower,
                backing: Backing::Bed,
            },
            flow_ratio: plan.motion_quality.filament_flow_ratio,
            fil_area: plan.material.filament_area_mm2(),
            z: 0.,
            height: 0.,
            tower_width: 0.,
            materials: vec![(&plan.material, plan.machine.max_volumetric_flow_mm3_s)],
            next_pair: 0,
        }
    }

    pub fn layer(&mut self, l: &'a LayerPlan) {
        self.z = l.z_gcode_mm;
        self.height = l.layer_height_mm;
        self.source.backing = if l.index == 0 {
            Backing::Bed
        } else {
            Backing::Layer(l.index - 1)
        };
        self.events.push(Event::Layer(l));
    }

    pub fn control(&mut self, i: Instruction) {
        self.events.push(Event::Control(i))
    }
    pub fn firmware(&mut self, line: impl Into<String>) {
        self.control(Instruction::Firmware(line.into()))
    }
    pub fn on_tool_switch(&mut self, slot: usize, independent: bool) {
        self.events.push(Event::Switch { slot, independent });
        self.source.material = slot;
        self.fil_area = self.materials[slot].0.filament_area_mm2();
    }
    pub fn deposit(&mut self, geometry: Geometry, section: Section, process: ProcessConstraints) {
        self.events.push(Event::Deposit(Operation {
            source: self.source,
            geometry,
            section,
            process,
        }));
    }

    pub fn paths(&mut self, plan: &'a PrintPlan, l: &'a LayerPlan, scarf: Option<&ScarfConfig>) {
        self.path_range(plan, l, scarf, 0..l.paths.len());
    }

    pub(crate) fn path_range(
        &mut self,
        plan: &'a PrintPlan,
        l: &'a LayerPlan,
        scarf: Option<&ScarfConfig>,
        range: std::ops::Range<usize>,
    ) {
        let q = &plan.motion_quality;
        // A local layer can span several global Z stops. Its substrate is
        // the stop at the bottom of the bead, even if another tool laid it.
        let bottom = l.z_gcode_mm - l.layer_height_mm;
        let backing = plan
            .layers
            .partition_point(|p| p.z_gcode_mm < bottom - 1e-6);
        let mut spans = l
            .overhangs
            .iter()
            .skip_while(|s| s.path_index < range.start)
            .peekable();
        for i in range.clone() {
            let path = &l.paths[i];
            self.source.feature = Feature::Planar(path.role);
            self.source.backing = match (path.role, l.index) {
                (PathRole::Bridge, _) => Backing::Anchors,
                (_, 0) => Backing::Bed,
                _ => Backing::Layer(backing),
            };
            self.events.push(Event::Path(path));
            let mut limits = Vec::with_capacity(path.segments.len());
            for (j, seg) in path.segments.iter().enumerate() {
                let span = spans.next_if(|s| s.path_index == i && s.segment_index == j);
                let fan = if l.index < q.close_fan_first_layers.unwrap_or(1) {
                    0.
                } else {
                    match path.role {
                        PathRole::Bridge => q.bridge_fan_pct,
                        PathRole::SupportInterface => q.support_interface_fan_pct.unwrap_or(0.),
                        _ if span
                            .is_some_and(|s| s.overhang_deg >= q.overhang_fan_threshold_deg) =>
                        {
                            q.overhang_fan_pct
                        }
                        _ => 0.,
                    }
                };
                let mut speed = l.nominal_feed(i, j, seg.feed_mm_s());
                if l.index == 0 {
                    speed = speed.min(crate::plan::timing::first_layer_cap_mm_s(
                        path.role,
                        plan.settings.first_layer_speed_mm_s,
                        plan.settings.layer0_infill_speed_mm_s(),
                    ));
                }
                limits.push(ProcessConstraints {
                    speed_mm_s: speed,
                    overhang_band: span.map(|s| s.band),
                    fan_min: fan_pwm(fan),
                    flow_ratio: self.flow_ratio
                        * if path.role == PathRole::Bridge {
                            q.bridge_flow_ratio
                        } else {
                            1.
                        },
                });
            }
            if let Some(cfg) = scarf.filter(|c| c.applies_to(path, l.index)) {
                if (path.closed || !l.nonplanar_trimmed)
                    && crate::seam::scarf_path(self, path, cfg, &limits)
                {
                    continue;
                }
                self.report.plain_loops += usize::from(path.closed);
            }
            for (seg, process) in path.segments.iter().zip(limits) {
                if let PathSegment::Travel {
                    start,
                    end,
                    feed_mm_s,
                    retract,
                    ..
                } = *seg
                {
                    self.events.push(Event::Route {
                        from: start,
                        to: end,
                        speed: feed_mm_s,
                        retract,
                    });
                } else {
                    self.events.push(Event::Deposit(Operation::planar(
                        self.source,
                        path,
                        seg,
                        self.z,
                        l.layer_height_mm,
                        process,
                    )));
                }
            }
            self.events.push(Event::Arm(path));
        }
    }

    pub fn skin(&mut self, skin: &'a NonPlanarSkin, plan: &PrintPlan) -> crate::Result<()> {
        if skin.conformal_passes != 1 + usize::from(!skin.leveling_paths.is_empty()) {
            return Err(crate::SlicerError::InvalidConfig(
                "conformal pass count does not match the leveling substrate".into(),
            ));
        }
        self.events.push(Event::Skin(skin));
        for (n, p) in skin.print_order().enumerate() {
            if p.points.len() < 2 {
                return Err(crate::SlicerError::InvalidConfig(
                    "conformal path needs at least one segment".into(),
                ));
            }
            let start = p.points[0];
            let leveling = n < skin.leveling_paths.len();
            let role = if leveling {
                LEVELING_ROLE
            } else {
                NONPLANAR_ROLE
            };
            let count = p.points.len() - 1;
            if [p.widths_mm.len(), p.heights_mm.len(), p.feeds_mm_s.len()] != [count; 3] {
                return Err(crate::SlicerError::InvalidConfig(
                    "non-planar: a path needs one width, height and feed per segment".into(),
                ));
            }
            self.source.feature = if leveling {
                Feature::Leveling
            } else {
                Feature::Finish
            };
            self.source.backing = if !leveling && !skin.leveling_paths.is_empty() {
                Backing::Leveling
            } else {
                Backing::Layer(
                    plan.layers
                        .iter()
                        .rfind(|l| l.has_deposition())
                        .map_or(0, |l| l.index),
                )
            };
            let label = format!("; ROLE:{role} W:{:.4}", skin.line_width_mm);
            self.control(if n > 0 && n == skin.leveling_paths.len() {
                Instruction::FinishPass(label)
            } else {
                Instruction::Feature(None, label)
            });
            let clearance = if n == 0 {
                skin.travel_z_mm
            } else {
                p.entry_hop_z_mm
                    .unwrap_or(skin.travel_z_mm)
                    .min(skin.travel_z_mm)
            };
            self.events.push(Event::Cross { start, clearance });
            for (k, w) in p.points.windows(2).enumerate() {
                self.deposit(
                    Geometry::Line3(w[0], w[1]),
                    Section::Variable {
                        width: p.widths_mm[k],
                        height: p.heights_mm[k],
                    },
                    ProcessConstraints {
                        speed_mm_s: p.feeds_mm_s[k],
                        fan_min: fan_pwm(self.materials[self.source.material].0.fan_max_percent),
                        overhang_band: None,
                        flow_ratio: self.flow_ratio,
                    },
                );
            }
            self.events.push(Event::Wipe(&p.wipe));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nonplanar::{NonPlanarConfig, plan_nonplanar_skin, trim_planar_plan};
    use crate::program::Kind;
    use crate::toolhead::ToolheadEnvelope;

    #[test]
    fn scarf_pairs_and_two_pass_skin_share_the_job_with_a_material_change() {
        let sdf = crate::SdfField::from_ink_str(
            r#"(import "std")
            (def cap (max (move (sphere 60) 0 0 -56.09) (slab-z 1 10)))
            (body dome (shape (min (move (box 36 36 2) 0 0 1) cap)))"#,
            "cap.ink",
            std::path::Path::new("."),
            None,
        )
        .unwrap();
        let stage =
            crate::plan::plan_geometry(&sdf, &Default::default(), &Default::default()).unwrap();
        let skin = plan_nonplanar_skin(
            &sdf,
            &stage.plan,
            &ToolheadEnvelope::bambu_x1(),
            &NonPlanarConfig {
                conformal_passes: 2,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(skin.conformal_passes, 2);
        let (mut plan, _) = trim_planar_plan(&stage.plan, &sdf, &skin).unwrap();
        let first = &mut plan.layers[0];
        first.paths.push(ToolPath {
            role: PathRole::Support,
            closed: false,
            target_iso_level_mm: None,
            segments: vec![PathSegment::Line {
                start: [80., 80.],
                end: [82., 80.],
                width_mm: 0.4,
                feed_mm_s: 20.,
            }],
        });
        let mut job = Job::new(&plan);
        job.materials.push((&plan.material, 2.));
        for layer in plan.layers.iter().filter(|l| l.has_deposition()) {
            job.layer(layer);
            job.paths(&plan, layer, Some(&ScarfConfig::default()));
        }
        job.control(Instruction::ToolChangeStart {
            slot: 1,
            estimated_s: 8.,
        });
        job.control(Instruction::ChangeTool(1));
        job.on_tool_switch(1, true);
        job.source.tool = 1;
        job.skin(&skin, &plan).unwrap();
        let mut ramps = vec![];
        for event in &job.events {
            if let Event::Deposit(op) = event
                && let Section::ComplementaryRamp { pair: 0, .. } = op.section
            {
                ramps.push(op);
            }
        }
        assert!(ramps.len() >= 4);
        let (up, down) = ramps.split_at(ramps.len() / 2);
        assert_eq!(up.len(), down.len());
        for (a, b) in up.iter().zip(down) {
            let (Geometry::Line3(u, v), Geometry::Line3(x, y)) = (&a.geometry, &b.geometry) else {
                panic!()
            };
            assert_eq!(u[..2], x[..2]);
            assert_eq!(v[..2], y[..2]);
            assert!(u[2] < v[2] && x[2] == y[2]);
            let Section::ComplementaryRamp { full_area, .. } = a.section else {
                panic!()
            };
            assert!((a.section.area() + b.section.area() - full_area).abs() < 1e-12);
            assert_eq!(a.process, b.process);
        }
        let (program, _) = super::super::schedule(job, &plan, &plan).unwrap();
        let mut features = [false; 3];
        for i in program.instructions() {
            if let Instruction::Motion(m) = i
                && m.kind == Kind::Deposit
            {
                match m.feature.unwrap() {
                    Feature::Planar(PathRole::Support) => features[0] = true,
                    f @ (Feature::Leveling | Feature::Finish) => {
                        assert_eq!(m.material, 1);
                        assert!(m.duration_s > 0. && m.section_mm2 * m.feed_mm_min / 60. <= 2.);
                        features[if f == Feature::Leveling { 1 } else { 2 }] = true;
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(features, [true; 3]);
    }
}
