//! Schedule the trimmed substrate and conformal passes together.

use super::NonPlanarSkin;
use crate::error::Result;
use crate::plan::PrintPlan;
use crate::program::MachineProgram;
use crate::seam::{ScarfConfig, ScarfReport};

/// Compile the substrate and conformal skin as one job.
///
/// Every skin move carries X, Y and Z; its E is the stadium bead section times the exact 3D
/// length of the move as written (after rounding), so the text conserves volume exactly.
pub fn compile_nonplanar_gcode(trimmed_plan: &PrintPlan, skin: &NonPlanarSkin) -> Result<String> {
    Ok(compile_with_skin(trimmed_plan, skin, None)?.0)
}

/// [`compile_nonplanar_gcode`] with scarf seams on the planar body: every closed outer and hole
/// wall loop the trim left intact gets a sloped scarf joint (walls the skin clipped open stay
/// plain, since only closed loops scarf), and the skin pass follows the last planar layer
/// exactly as without scarf.
pub fn compile_nonplanar_gcode_with_scarf(
    trimmed_plan: &PrintPlan,
    skin: &NonPlanarSkin,
    scarf: &ScarfConfig,
) -> Result<(String, ScarfReport)> {
    compile_with_skin(trimmed_plan, skin, Some(scarf))
}

fn compile_with_skin(
    trimmed_plan: &PrintPlan,
    skin: &NonPlanarSkin,
    scarf: Option<&ScarfConfig>,
) -> Result<(String, ScarfReport)> {
    let (program, report) = MachineProgram::compile(trimmed_plan, scarf, Some(skin))?;
    Ok((program.gcode(), report))
}
