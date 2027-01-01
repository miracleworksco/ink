//! Tool access along a build sequence, each step against what is in place by then.

use super::{ToolAccessRequest, ToolAccessResult, check_tool_access};
use crate::scene::AssemblyScene;
use rayon::prelude::*;

/// Validate the entire order before a failing sweep can stop a later step.
pub(crate) fn validate_tool_order<'a>(scene: &AssemblyScene, placed_by: &[Option<usize>], steps: impl Iterator<Item = &'a [ToolAccessRequest]>) -> Result<(), String> {
    for (k, checks) in steps.enumerate() {
        for check in checks {
            let target = scene.find_part(&check.target_part).map_err(|e| format!("step {k}: {e}"))?;
            if placed_by[target].is_some_and(|by| by > k) {
                return Err(format!("step {k}: '{}' is not placed until a later step", check.target_part));
            }
        }
    }
    Ok(())
}

/// Step `k`'s tools, on the assembly as it stands once the step's parts are placed.
pub(crate) fn check_step_tools(scene: &AssemblyScene, placed_by: &[Option<usize>], k: usize, checks: &[ToolAccessRequest]) -> Result<Vec<ToolAccessResult>, String> {
    if checks.is_empty() {
        return Ok(Vec::new());
    }
    let installed: Vec<String> = (0..scene.parts.len()).filter(|&i| placed_by[i].is_none_or(|by| by <= k)).map(|i| scene.parts[i].name.clone()).collect();
    checks.par_iter().map(|check| check_tool_access(scene, &ToolAccessRequest { installed_parts: Some(installed.clone()), ..check.clone() })).collect()
}
