//! What stands in a screw's recess, below the mouth where a cross or Torx driver's blade starts.

use super::ToolAccessRequest;
use super::motion::tool_pose;
use crate::scene::{AssemblyScene, FastenerDrive, LocalShape};
use crate::tool_access::tools::{DEFAULT_ENGAGEMENT, ToolSpec, has_recess_tip, stacked_rounds};
use ink_core::V3;

/// The tip is narrower than the head around it: a recess has a wall.
const WITHIN_HEAD: f64 = 0.9;
const LEVELS: usize = 8;
const DIRECTIONS: usize = 24;
const STEPS: usize = 64;

/// The tip in the recess, in the tool's frame, and how deep it goes; `None` for a tool whose own envelope
/// reaches the floor. At each level it is as wide as the blade, or as the head is there if that is narrower,
/// so it meets a plug or a ring in the recess and never the countersink around the head.
pub(super) fn recess_tip(scene: &AssemblyScene, target: usize, req: &ToolAccessRequest, axis: V3) -> Result<Option<(LocalShape, f64)>, String> {
    let ToolSpec::Screwdriver(driver) = &req.tool else { return Ok(None) };
    let part = &scene.parts[target];
    let floor = match part.drive {
        Some(FastenerDrive::Phillips { floor, .. } | FastenerDrive::Pozidriv { floor, .. } | FastenerDrive::Torx { floor, .. }) => floor,
        None | Some(FastenerDrive::Unsupported) if has_recess_tip(&driver.tip) => None,
        _ => return Ok(None),
    };
    let pose = tool_pose(req.engagement_point, axis, 0.0, 0.0);
    let under = floor.map(|f| pose.inv_apply_point(part.pose.apply_point(f))).filter(|f| f[0].hypot(f[1]) <= 0.5 * driver.shaft_dia_mm);
    let depth = under.map_or(DEFAULT_ENGAGEMENT * driver.shaft_dia_mm, |f| -f[2]);
    if driver.cavity_dia_mm > 0.0 || depth <= driver.engagement_depth_mm {
        return Ok(None);
    }

    let shape = &scene.shapes[part.shape_id];
    let in_part = part.pose.inverse().compose(&pose);
    let bounds = in_part.inverse().apply_aabb(&shape.local_aabb);
    let farthest = |k: usize| bounds.lo[k].abs().max(bounds.hi[k].abs());
    let reach = farthest(0).hypot(farthest(1));
    let mut radius = 0.5 * driver.shaft_dia_mm;
    let mut rounds = Vec::with_capacity(LEVELS);
    for level in 1..=LEVELS {
        let z = -depth * level as f64 / LEVELS as f64;
        // The head's outline: the outermost solid each way, where a slot leaves any.
        let outline = (0..DIRECTIONS).filter_map(|k| {
            let (s, c) = (std::f64::consts::TAU * (k as f64 + 0.5) / DIRECTIONS as f64).sin_cos();
            let solid = |r: f64| shape.is_solid_local(in_part.apply_point([r * c, r * s, z]), &scene.ctx);
            (1..=STEPS).rev().map(|i| reach * i as f64 / STEPS as f64).find(|&r| solid(r)).map(|mut lo| {
                let mut hi = lo + reach / STEPS as f64;
                for _ in 0..20 {
                    let mid = 0.5 * (lo + hi);
                    if solid(mid) { lo = mid } else { hi = mid }
                }
                lo
            })
        });
        let Some(outline) = outline.reduce(f64::min) else {
            if rounds.is_empty() {
                continue; // The point asked about is over the head.
            }
            break;
        };
        // Never wider than above, for the tip leaves the way it came.
        radius = radius.min(WITHIN_HEAD * outline);
        rounds.push((-z, radius));
    }
    if rounds.is_empty() {
        return Ok(None);
    }
    Ok(Some((stacked_rounds(&rounds, &req.tool.label())?, depth)))
}
