//! Non-planar conformal top-surface finishing straight from the exact Ink SDF.
//!
//! Bisect the topmost root of the SDF to plan a conformal perimeter and raster. Certify beads,
//! joins and travels against the swept toolhead envelope, then trim the planar substrate to
//! fit. Two passes use a variable-thickness leveling layer under a constant finishing shell.
//! Independently verify the emitted G-code against the SDF and the planar baseline.

mod config;
pub(crate) mod footprint;
mod height_field;
mod scan;
mod skin;
#[cfg(test)]
mod surface;
mod trim;
mod verify;

use crate::error::Result;
use crate::gcode::compile_gcode;
use crate::plan::PrintPlan;
use crate::program::reader::{Move, MoveRole};
use crate::sdf::SdfField;
use crate::toolhead::ToolheadEnvelope;
pub use config::{LEVELING_ROLE, NONPLANAR_ROLE, NonPlanarConfig};
pub use scan::{UnresolvedScanInterval, top_surface_z, top_surface_z_checked};
pub(crate) use scan::{
    Z_RESOLVE_MM, bead_height_from_area, bead_width_from_area, column_crossings,
    column_crossings_checked,
};
pub use skin::{NonPlanarPath, NonPlanarSkin, SkinRegion, plan_nonplanar_skin};
pub use trim::{compile_nonplanar_gcode, compile_nonplanar_gcode_with_scarf, plan_volume_mm3};
pub use verify::{
    NonPlanarVerification, planar_body, verify_nonplanar_gcode, verify_nonplanar_print,
    verify_nonplanar_trace,
};

/// Trim the substrate and record the wall intervals the conformal operation owns.
/// Retaining these witnesses lets the standalone substrate check distinguish an
/// intentional cut from a wall that disappeared during planning or compilation.
pub fn trim_planar_plan(
    plan: &PrintPlan,
    sdf: &SdfField,
    skin: &NonPlanarSkin,
) -> Result<(PrintPlan, f64)> {
    use crate::plan::{LayerPlan, PathRole};
    let (mut trimmed, volume) = trim::trim_planar_plan(plan, sdf, skin)?;
    let step = plan.settings.outer_wall_width_mm / 4.;
    let samples = |layer: &LayerPlan| {
        layer
            .paths
            .iter()
            .filter(|p| matches!(p.role, PathRole::OuterWall | PathRole::HoleOuterWall))
            .flat_map(|p| &p.segments)
            .flat_map(|s| {
                let len = s.length_mm();
                let n = (len / step).ceil().max(1.) as usize;
                (0..=n).map(move |i| s.point_along(len * i as f64 / n as f64))
            })
            .collect::<Vec<_>>()
    };
    for (old, new) in plan.layers.iter().zip(&mut trimmed.layers) {
        if !new.nonplanar_trimmed || !new.has_deposition() {
            continue;
        }
        // Compare only nearby samples, including those just across a cell edge.
        let cell = |p: [f64; 2]| ((p[0] / step).floor() as i32, (p[1] / step).floor() as i32);
        let mut kept = std::collections::HashMap::<_, Vec<_>>::new();
        for p in samples(new) {
            kept.entry(cell(p)).or_default().push(p);
        }
        new.trimmed_wall_samples = samples(old)
            .into_iter()
            .filter(|p| {
                let (x, y) = cell(*p);
                !(x - 1..=x + 1).any(|i| {
                    (y - 1..=y + 1).any(|j| {
                        kept.get(&(i, j)).is_some_and(|points| {
                            points
                                .iter()
                                .any(|q| crate::contour::hypot2(*p, *q) <= step)
                        })
                    })
                })
            })
            .collect();
    }
    Ok((trimmed, volume))
}

/// A part sliced planar, finished with a conformal skin, and verified.
#[derive(Clone, Debug)]
pub struct NonPlanarOutput {
    /// The planar plan, cut down under the skin.
    pub plan: PrintPlan,
    pub skin: NonPlanarSkin,
    /// Trimmed planar layers followed by the skin pass.
    pub gcode: String,
    /// The same part sliced planar only: the baseline the surface error is compared against.
    pub planar_gcode: String,
    /// Planned volume of the trimmed planar layers plus the skin.
    pub planned_volume_mm3: f64,
    /// Executed motion and material totals for the complete job.
    pub summary: crate::PrintSummary,
    /// Conformal passes only. Use [`Self::passed`] for the complete job.
    pub verification: NonPlanarVerification,
    /// Planar geometry and physical checks with replacement by emitted skin only.
    pub planar_verification: crate::VerificationReport,
}

impl NonPlanarOutput {
    /// Both the substrate and the conformal passes must verify before printing.
    pub fn passed(&self) -> bool {
        self.verification.passed && self.planar_verification.passed
    }
}

/// Slice planar, plan the conformal skin, cut the planar layers to fit under it, compile, and
/// verify the result against the exact SDF and the planar-only baseline.
pub fn slice_nonplanar_and_verify(
    sdf: &SdfField,
    config: &crate::profile::SliceConfig,
    toolhead: &ToolheadEnvelope,
    cfg: &NonPlanarConfig,
) -> Result<NonPlanarOutput> {
    let mut stage1 = crate::plan::plan_geometry(sdf, config, &Default::default())?;
    let planar_gcode = compile_gcode(&stage1.plan)?;
    let skin = plan_nonplanar_skin(sdf, &stage1.plan, toolhead, cfg)?;
    let (trimmed, planar_volume) = trim_planar_plan(&stage1.plan, sdf, &skin)?;
    stage1.plan = trimmed;
    let (gcode, trace, totals) =
        crate::program::MachineProgram::compile_checked(&mut stage1, Some(&skin))?;
    let mut plan = stage1.plan;
    let mut summary = stage1.report.summary;
    let (verification, planar_verification) =
        verify_nonplanar_trace(&trace, Some(&planar_gcode), sdf, &plan, toolhead, cfg)?;
    totals.apply(&mut plan, &mut summary)?;
    Ok(NonPlanarOutput {
        summary,
        planned_volume_mm3: planar_volume + skin.volume_mm3,
        plan,
        skin,
        gcode,
        planar_gcode,
        verification,
        planar_verification,
    })
}
