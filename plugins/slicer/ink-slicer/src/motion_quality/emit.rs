//! Per-feature acceleration and jerk controls.

use super::MotionQualityConfig;
use crate::plan::ToolPath;
use crate::profile::{GcodeFlavor, MachineSpec};
use crate::program::{Instruction, MachineProgram};

/// Emit modal controls only when the next path changes their value.
pub(crate) struct MotionEmitter<'a> {
    q: &'a MotionQualityConfig,
    machine: &'a MachineSpec,
    /// Last acceleration in force: the start sequence sets the machine's maximum.
    accel: f64,
    /// Last jerk written; `None` until the first `M205` (the firmware's own until then).
    jerk: Option<f64>,
}

impl<'a> MotionEmitter<'a> {
    pub(crate) fn new(q: &'a MotionQualityConfig, machine: &'a MachineSpec) -> Self {
        Self {
            q,
            machine,
            accel: machine.max_accel_mm_s2,
            jerk: None,
        }
    }

    /// Before the moves of `path`: switch to its feature's acceleration and jerk.
    pub(crate) fn path(&mut self, out: &mut MachineProgram, path: &ToolPath, layer_index: usize) {
        let a = self.q.accel_for(path.role, layer_index, self.machine);
        if (a - self.accel).abs() > 0.5 {
            out.push(Instruction::SetAcceleration(a.round()));
            self.accel = a;
        }
        // Klipper has no per-move jerk: its square-corner velocity is a firmware setting.
        if let Some(j) = self.q.jerk_for(path.role, layer_index)
            && matches!(self.machine.flavor, GcodeFlavor::Bambu | GcodeFlavor::Prusa)
            && self.jerk.is_none_or(|last| (last - j).abs() > 0.05)
        {
            out.push(Instruction::SetJerk((10. * j).round() / 10.));
            self.jerk = Some(j);
        }
    }
}
