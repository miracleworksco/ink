//! Quantized, executable print stream. Modal layer and feature changes carry provenance
//! without duplicating strings on every bead. Only the serializer chooses G-code spelling.
mod accounting;
mod builder;
pub(crate) use builder::ProgramBuilder;
pub mod reader;
mod serialize;
mod simplify;

use crate::arc_fit::arc_sweep_angle;
use crate::{GcodeFlavor, MachineSpec, PathRole, PrintPlan};
pub use accounting::ProgramAccounting;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Rapid,
    Move,
    Deposit,
    Retract,
    Unretract,
    Wipe,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axes {
    Xy,
    Z,
    Xyz,
    Extruder,
}

#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub kind: Kind,
    pub axes: Axes,
    pub to: [f64; 3],
    pub arc: Option<((f64, f64), bool)>,
    pub e: f64,
    pub feed_mm_min: f64,
    pub section_mm2: f64,
    pub width_mm: f64,
    // Retain the requested feed, even if two different speeds hit the same flow cap.
    pub(crate) requested: f64,
    pub(crate) fan_min: u8,
    pub(crate) band: Option<u8>,
    pub(crate) material: usize,
    pub(crate) feature: Option<crate::ops::Feature>,
    pub duration_s: f64,
}

#[derive(Debug, Clone, Copy)]
pub enum ScarfPhase {
    Up { length: f64, open: bool },
    Body,
    Down,
    End,
}
#[derive(Debug)]
pub enum Instruction {
    Motion(Motion),
    LayerChange(usize, String),
    Feature(Option<PathRole>, String),
    Skin(String),
    FinishPass(String),
    Scarf(ScarfPhase),
    SetAcceleration(f64),
    SetJerk(f64),
    SetFan(u8),
    SetTemperature {
        command: &'static str,
        degrees: f64,
        suffix: &'static str,
    },
    /// Budget for the vendor swap macro, separate from the actual tool command.
    ToolChangeStart {
        slot: usize,
        estimated_s: f64,
    },
    ChangeTool(usize),
    Park(usize),
    Pause(crate::intent::Pause),
    ConfirmInsertion(usize),
    Resume(usize),
    End,
    /// Metadata, firmware initialization and opaque vendor tool-change templates.
    Firmware(String),
}

#[derive(Debug)]
pub struct MachineProgram {
    pub(crate) ops: Vec<Instruction>,
    pub(crate) cooling: Vec<crate::ops::Cooling>,
    at: [f64; 3],
    machine: MachineSpec,
    filament_area: f64,
    pub(crate) z_limit: f64,
}

pub(crate) fn round4(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}
fn round5(v: f64) -> f64 {
    (v * 1e5).round() / 1e5
}

impl Motion {
    pub(crate) fn length(&self, p: [f64; 3]) -> f64 {
        let [x, y, z] = self.to;
        if let Some(((i, j), ccw)) = self.arc {
            let a = (-j).atan2(-i);
            let b = (y - (p[1] + j)).atan2(x - (p[0] + i));
            i.hypot(j) * arc_sweep_angle(a, b, ccw)
        } else {
            (x - p[0]).hypot(y - p[1]).hypot(z - p[2])
        }
    }
}

/// Keep package metadata and progress bound to the exact serialization that produced them.
pub struct CompiledCore<'a> {
    text: std::borrow::Cow<'a, str>,
    accounting: ProgramAccounting,
}

impl<'a> CompiledCore<'a> {
    pub(crate) fn read(plan: &PrintPlan, summary: &crate::PrintSummary, text: &'a str) -> Self {
        Self {
            text: text.into(),
            accounting: ProgramAccounting::from_core(plan, summary, text),
        }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn accounting(&self) -> &ProgramAccounting {
        &self.accounting
    }
}

impl MachineProgram {
    pub fn serialize(
        &self,
        plan: &PrintPlan,
        summary: &crate::PrintSummary,
    ) -> CompiledCore<'static> {
        CompiledCore {
            text: self.gcode().into(),
            accounting: self.accounting(plan, summary),
        }
    }
    /// Library paths without a vendor wrapper verify this exact serialization.
    pub(crate) fn compile_checked(
        stage: &mut crate::SliceStage1,
        skin: Option<&crate::nonplanar::NonPlanarSkin>,
    ) -> crate::Result<(String, reader::Program, ProgramAccounting)> {
        let (program, _) = Self::compile(&stage.plan, None, skin)?;
        let text = program.gcode();
        let trace = reader::parse_program(&text);
        program.reconcile(&trace)?;
        program.project(stage);
        Ok((
            text,
            trace,
            program.accounting(&stage.plan, &stage.report.summary),
        ))
    }

    pub fn compile(
        plan: &PrintPlan,
        scarf: Option<&crate::seam::ScarfConfig>,
        skin: Option<&crate::nonplanar::NonPlanarSkin>,
    ) -> crate::Result<(Self, crate::seam::ScarfReport)> {
        crate::gcode::validate_plan(plan)?;
        if let Some(cfg) = scarf {
            cfg.validate()?
        }
        let mut job = crate::ops::Job::new(plan);
        for l in plan.layers.iter().filter(|l| l.has_deposition()) {
            job.layer(l);
            job.paths(plan, l, scarf);
        }
        if let Some(skin) = skin.filter(|s| !s.paths.is_empty()) {
            job.skin(skin, plan)?;
        }
        crate::ops::schedule(job, plan, plan)
    }
    pub fn instructions(&self) -> &[Instruction] {
        &self.ops
    }
    pub(crate) fn new(m: &MachineSpec, filament_area: f64) -> Self {
        Self {
            ops: Vec::new(),
            cooling: Vec::new(),
            at: [0.; 3],
            machine: m.clone(),
            filament_area,
            z_limit: m.max_z_speed_mm_s,
        }
    }
    pub(crate) fn push(&mut self, op: Instruction) {
        self.ops.push(op);
    }
    pub(crate) fn firmware(&mut self, line: impl Into<String>) {
        self.push(Instruction::Firmware(line.into()));
    }
    pub(crate) fn temperature(
        &mut self,
        command: &'static str,
        degrees: f64,
        suffix: &'static str,
    ) {
        self.push(Instruction::SetTemperature {
            command,
            degrees: degrees.round(),
            suffix,
        });
    }
    pub(crate) fn skin(&mut self, header: String, z_limit: f64) {
        self.z_limit = self.z_limit.min(z_limit);
        self.push(Instruction::Skin(header));
    }
    pub(crate) fn position(&self) -> [f64; 3] {
        self.at
    }
    pub(crate) fn travel(&mut self, xy: Option<[f64; 2]>, z: Option<f64>, feed: f64, rapid: bool) {
        self.motion(
            if rapid { Kind::Rapid } else { Kind::Move },
            xy,
            z,
            None,
            0.,
            feed,
        );
    }
    pub(crate) fn retract(&mut self, e: f64, feed: f64) {
        self.motion(
            if e < 0. {
                Kind::Retract
            } else {
                Kind::Unretract
            },
            None,
            None,
            None,
            round4(e),
            feed,
        );
    }
    pub(crate) fn wipe(
        &mut self,
        xy: [f64; 2],
        z: Option<f64>,
        arc: Option<((f64, f64), bool)>,
        e: f64,
        feed: f64,
    ) {
        self.motion(Kind::Wipe, Some(xy), z, arc, round4(e), feed);
    }
    /// Scarf heights describe a vertical section swept in XY. Conformal sections are
    /// normal to the 3D tangent. Both use the last *executed* endpoint.
    pub(crate) fn deposit(
        &mut self,
        xy: [f64; 2],
        z: Option<f64>,
        arc: Option<((f64, f64), bool)>,
        op: &crate::ops::Operation,
        filament_area: f64,
        write_dry: bool,
        conformal: bool,
    ) -> f64 {
        let area = op.section.area();
        let width = op.section.width();
        let [x, y] = xy.map(round4);
        let to = [x, y, z.map_or(self.at[2], round4)];
        let mut m = Motion {
            kind: Kind::Deposit,
            axes: if z.is_some() { Axes::Xyz } else { Axes::Xy },
            to,
            arc,
            e: 0.,
            feed_mm_min: 0.,
            requested: op.process.speed_mm_s * 60.,
            fan_min: op.process.fan_min,
            band: op.process.overhang_band,
            material: op.source.material,
            feature: Some(op.source.feature),
            duration_s: 0.,
            section_mm2: area,
            width_mm: width,
        };
        let len = if !conformal && z.is_some() {
            (x - self.at[0]).hypot(y - self.at[1])
        } else {
            m.length(self.at)
        };
        if len < 1e-5 {
            return 0.;
        }
        m.e = round5(len * area.max(0.) * op.process.flow_ratio / filament_area);
        if m.e <= 0. && !write_dry {
            return 0.;
        }
        self.at = m.to;
        self.push(Instruction::Motion(m));
        m.e
    }
    fn motion(
        &mut self,
        kind: Kind,
        xy: Option<[f64; 2]>,
        z: Option<f64>,
        arc: Option<((f64, f64), bool)>,
        e: f64,
        feed: f64,
    ) {
        let axes = match (xy, z) {
            (Some(_), Some(_)) => Axes::Xyz,
            (None, Some(_)) => Axes::Z,
            (Some(_), None) => Axes::Xy,
            _ => Axes::Extruder,
        };
        let [x, y] = xy.unwrap_or([self.at[0], self.at[1]]);
        let to = [x, y, z.unwrap_or(self.at[2])].map(round4);
        let mut m = Motion {
            kind,
            axes,
            to,
            arc,
            e,
            feed_mm_min: 0.,
            requested: feed,
            fan_min: 0,
            band: None,
            material: 0,
            feature: None,
            duration_s: 0.,
            section_mm2: 0.,
            width_mm: 0.,
        };
        self.limit(
            &mut m,
            self.at,
            self.filament_area,
            self.machine.max_volumetric_flow_mm3_s,
            self.z_limit,
        );
        self.at = to;
        self.push(Instruction::Motion(m));
    }
    pub(crate) fn limit(
        &self,
        m: &mut Motion,
        from: [f64; 3],
        filament_area: f64,
        max_flow: f64,
        z_limit: f64,
    ) {
        let len = m.length(from);
        let mut f = m.requested;
        let dz = (m.to[2] - from[2]).abs();
        if dz > 0. {
            f = f.min(z_limit * 60. * len / dz);
        }
        if m.kind == Kind::Deposit {
            let section = m.section_mm2.max(m.e * filament_area / len);
            f = f
                .min(self.machine.max_print_speed_mm_s * 60.)
                .min(0.998 * max_flow * 60. / section);
        } else if len > 0. {
            f = f.min(self.machine.max_travel_speed_mm_s * 60.);
            if m.e < 0. {
                f = f.min(self.machine.retraction_speed_mm_s * 60. * len / (-m.e));
            }
        }
        m.feed_mm_min = (f * 10.).floor().max(1.) / 10.;
    }
}
