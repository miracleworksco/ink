//! Certifying the leveling pass against what is really printed when it runs.
//!
//! The leveling pass runs the finishing shell's lines a shell's thickness lower. Under the
//! footprint the print is then the part lowered by that much: the leveling beads' top is the
//! true surface lowered, and the planar layers are cut down below it. Around the footprint the
//! planar print still stands at full height, above the lowered part. So the leveling pass is
//! swept against the lowered part together with every planar bead actually left after the cut.

use super::super::footprint::{PLANNING_SLACK_MM, TIP_PLANNING_MARGIN_MM};
use super::super::scan::surface_normal;
use super::NonPlanarSkin;
use crate::arc_fit::arc_sweep_angle;
use crate::error::Result;
use crate::nonplanar::{NonPlanarConfig, trim::trim_planar_plan};
use crate::plan::{PathRole, PathSegment, PrintPlan};
use crate::sdf::SdfField;
use crate::toolhead::{ClearanceChecker, DepositedBead, Motion};
use rayon::prelude::*;

/// Leveling moves that do not keep the planning clearance, and why.
pub(super) struct Blocked {
    pub(super) reason: String,
    /// Each blocked bead, plunge or lift, from and to, on the leveling surface.
    pub(super) moves: Vec<([f64; 3], [f64; 3])>,
}

/// `None` when every bead, wipe, plunge, lift and leveling-phase travel of the leveling pass
/// keeps the planning clearance from the planar beads (part and supports) left around it and
/// from its own beads; otherwise the moves that do not.
///
/// Any local `entry_hop_z_mm` horizontal travel during the leveling phase that would come too
/// close to a protruding planar bead is promoted to `skin.travel_z_mm` before falling back.
pub(super) fn obstruction(
    sdf: &SdfField,
    placed: &SdfField,
    low_checker: &ClearanceChecker,
    plan: &PrintPlan,
    cfg: &NonPlanarConfig,
    skin: &mut NonPlanarSkin,
) -> Result<Option<Blocked>> {
    let h = skin.level_offset_mm();
    if skin.leveling_paths.is_empty() {
        return Ok(None);
    }
    let (mut trimmed, _) = trim_planar_plan(plan, sdf, skin)?;
    if let Some(i) = cfg.after_layer {
        trimmed.layers.truncate(i + 1);
    }
    let travel_z = skin.travel_z_mm;
    let moves: Vec<([f64; 3], [f64; 3], Motion)> = skin
        .leveling_paths
        .iter()
        .flat_map(|path| {
            let raised = |p: [f64; 3]| surface_normal(placed, [p[0], p[1], p[2] + h]);
            // The plunge onto the first point and the lift off where the wipe ends, each
            // touching only the surface at that fixed point, never plastic standing above it.
            let ends = [path.points.first().copied(), path.exit()]
                .into_iter()
                .flatten()
                .map(move |p| {
                    let touch = Motion::Touch {
                        surface_normal: raised(p),
                        anchor_bed_mm: p,
                    };
                    (p, [p[0], p[1], travel_z], touch)
                });
            // Every bead, then the wipe back along them from the last point.
            let wiped: Vec<[f64; 3]> = path
                .points
                .last()
                .into_iter()
                .chain(&path.wipe)
                .copied()
                .collect();
            let beads = path
                .points
                .windows(2)
                .chain(wiped.windows(2))
                .map(|w| {
                    let mid = std::array::from_fn(|a| 0.5 * (w[0][a] + w[1][a]));
                    let ride = Motion::Extrude {
                        surface_normal: raised(mid),
                    };
                    (w[0], w[1], ride)
                })
                .collect::<Vec<_>>();
            beads.into_iter().chain(ends)
        })
        .collect();
    let checker = low_checker
        .clone()
        .with_deposited_beads(planar_beads(&trimmed));
    let need = cfg.planning_clearance_mm - PLANNING_SLACK_MM;

    // Certify every horizontal travel (initial travel from the actual trimmed last planar move,
    // plus every inter-path hop across both leveling and finishing passes) against the actual
    // trimmed planar + support beads. Promote any local hop that comes too close to `travel_z`.
    let last_trimmed_xy = trimmed.layers.iter().rev().find_map(|layer| {
        layer.paths.iter().rev().find_map(|p| {
            p.segments
                .iter()
                .rev()
                .find_map(|s| (!matches!(s, PathSegment::Travel { .. })).then(|| s.end()))
        })
    });
    if let (Some(from_xy), Some(to)) = (
        last_trimmed_xy,
        skin.leveling_paths.first().and_then(|p| p.points.first()),
    ) && !checker.sweep_clears(
        [from_xy[0], from_xy[1], travel_z],
        [to[0], to[1], travel_z],
        Motion::Travel,
        need,
        0.0,
    )? {
        return Err(crate::error::SlicerError::InvalidConfig(format!(
            "non-planar: the toolhead does not clear the part and supports at the travel height {travel_z:.2} mm; raise travel_hop_mm"
        )));
    }
    let n_lev = skin.leveling_paths.len();
    let total = n_lev + skin.paths.len();
    for idx in 1..total {
        let from = if idx <= n_lev {
            skin.leveling_paths[idx - 1].exit()
        } else {
            skin.paths[idx - 1 - n_lev].exit()
        };
        let Some(from) = from else {
            continue;
        };
        let to = if idx < n_lev {
            skin.leveling_paths[idx].points.first().copied()
        } else {
            skin.paths[idx - n_lev].points.first().copied()
        };
        let Some(to) = to else {
            continue;
        };
        let hop_slot = if idx < n_lev {
            &mut skin.leveling_paths[idx].entry_hop_z_mm
        } else {
            &mut skin.paths[idx - n_lev].entry_hop_z_mm
        };
        let hop_z = hop_slot.unwrap_or(travel_z).min(travel_z);
        if hop_z < travel_z - 1e-6
            && !checker.sweep_clears(
                [from[0], from[1], hop_z],
                [to[0], to[1], hop_z],
                Motion::Travel,
                need,
                0.0,
            )?
        {
            *hop_slot = Some(travel_z);
        }
    }

    let blocked: Vec<([f64; 3], [f64; 3])> = moves
        .par_iter()
        .map(|&(a, b, motion)| -> Result<Option<([f64; 3], [f64; 3])>> {
            let clear = checker.sweep_clears(a, b, motion, need, TIP_PLANNING_MARGIN_MM)?;
            Ok((!clear).then_some((a, b)))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok(blocked.first().copied().map(|(p, _)| Blocked {
        reason: format!(
            "{} of {} leveling moves {h:.2} mm under the surface would bring the toolhead within {need:.3} mm of the planar beads around them (first at X{:.2} Y{:.2} Z{:.3})",
            blocked.len(),
            moves.len(),
            p[0],
            p[1],
            p[2]
        ),
        moves: blocked,
    }))
}

/// Every support bead (`Support` / `SupportInterface`) of a planar plan, as collision geometry.
pub(super) fn support_beads(plan: &PrintPlan) -> Vec<DepositedBead> {
    plan_beads_by_role(plan, |role| {
        matches!(role, PathRole::Support | PathRole::SupportInterface)
    })
}

/// Every bead of a planar plan (part and supports alike), as collision geometry.
fn planar_beads(plan: &PrintPlan) -> Vec<DepositedBead> {
    plan_beads_by_role(plan, |_| true)
}

fn plan_beads_by_role(plan: &PrintPlan, include: impl Fn(PathRole) -> bool) -> Vec<DepositedBead> {
    let mut out = Vec::new();
    for layer in &plan.layers {
        let z = layer.z_gcode_mm;
        let mut push = |a: [f64; 2], b: [f64; 2], width_mm: f64| {
            out.push(DepositedBead {
                from: [a[0], a[1], z],
                to: [b[0], b[1], z],
                half_width_mm: 0.5 * width_mm,
                height_mm: layer.layer_height_mm,
            })
        };
        for seg in layer
            .paths
            .iter()
            .filter(|p| include(p.role))
            .flat_map(|p| &p.segments)
        {
            match *seg {
                PathSegment::Line {
                    start,
                    end,
                    width_mm,
                    ..
                } => push(start, end, width_mm),
                PathSegment::Arc {
                    start,
                    end,
                    center,
                    radius_mm,
                    ccw,
                    width_mm,
                    ..
                } => {
                    let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
                    let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
                    let sweep = arc_sweep_angle(a0, a1, ccw) * if ccw { 1.0 } else { -1.0 };
                    let n = ((radius_mm * sweep.abs() / 0.1).ceil() as usize).max(1);
                    let at = |k: usize| {
                        let th = a0 + sweep * k as f64 / n as f64;
                        [
                            center[0] + radius_mm * th.cos(),
                            center[1] + radius_mm * th.sin(),
                        ]
                    };
                    for k in 0..n {
                        push(at(k), at(k + 1), width_mm);
                    }
                }
                PathSegment::Travel { .. } => {}
            }
        }
    }
    out
}
