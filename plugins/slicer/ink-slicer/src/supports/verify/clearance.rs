//! Clearance of every support bead's whole deposited volume against the exact SDF.

use super::super::beads::{CLEARANCE_TOL_MM, ClearanceRule, bead_solids};
use super::super::config::{SupportConfig, SupportMode, SupportTarget};
use super::Bead;
use crate::sdf::SdfField;
use crate::toolhead::solids_clearance;
use rayon::prelude::*;

/// True when bead `b`'s entire centerline (sampled every `0.25 mm`, not just endpoints/midpoint)
/// lies strictly inside (within `0.06 mm` of) one of the placed agent-designed support SDFs, or
/// within the configured Layer-0 bed anchor brim (`brim_width_mm`) on the build plate (`z <= first_z`).
/// Tight enough that neither an auto tree bead hugging a designed body nor a bead bridging open
/// air between two designed fins on upper layers can be misclassified as designed.
pub(super) fn bead_in_designed_body(
    b: &Bead,
    designed_sdfs: &[SdfField],
    first_z: f64,
    brim_width_mm: f64,
) -> bool {
    if designed_sdfs.is_empty() {
        return false;
    }
    let z_mid = b.z - 0.5 * b.height;
    let len = (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
    let n = ((len / 0.25).ceil() as usize).clamp(2, 256);
    const DESIGNED_CONTAINMENT_TOL_MM: f64 = 0.06;
    let brim_pad = if b.z <= first_z + 1e-6 && brim_width_mm > 1e-6 {
        brim_width_mm
    } else {
        0.0
    };
    let tol = DESIGNED_CONTAINMENT_TOL_MM + brim_pad;
    designed_sdfs.iter().any(|ds| {
        (0..=n).all(|k| {
            let t = k as f64 / n as f64;
            let x = b.a[0] + t * (b.b[0] - b.a[0]);
            let y = b.a[1] + t * (b.b[1] - b.a[1]);
            ds.eval([x, y, z_mid]) <= tol
        })
    })
}

/// Count the beads that penetrate the part or come closer to it than configured, and the
/// smallest clearance outside and inside the interface zone.
///
/// Bottom-landing zones (when `!cfg.build_plate_only`) are derived purely from the exact part SDF
/// (`above_flat_part_deck`, requiring upward normal `g_z / |g| >= 0.85`), never from planner root
/// metadata. Side-wall clearance in zero-gap and bottom-landing zones uses true horizontal
/// containment probing (`horizontal_wall_clears`), immune to overhang-wall corner blind spots.
#[allow(clippy::too_many_arguments)]
pub(super) fn bead_clearance(
    placed: &SdfField,
    targets: &[SupportTarget],
    designed_sdfs: &[SdfField],
    mode: SupportMode,
    cfg: &SupportConfig,
    first_z: f64,
    lh: f64,
    beads: &[Bead],
) -> (usize, usize, f64, f64) {
    let rule = ClearanceRule::new(targets, cfg, lh, 0.0);
    let side_check_gap = (rule.side_xy_gap - CLEARANCE_TOL_MM).max(0.0);
    let min_landing_nz = cfg.min_part_landing_nz();

    let (part_penetrations, clearance_violations, min_trunk, min_interface) = beads
        .par_chunks(256)
        .map(|chunk| {
            let (mut pen, mut short) = (0usize, 0usize);
            let mut least = [f64::INFINITY; 2];
            for b in chunk {
                // Only treat a bead as designed when it is independently proven to lie inside
                // a placed designed support SDF (or its Layer-0 bed anchor brim)!
                let is_designed = mode != SupportMode::Auto
                    && bead_in_designed_body(b, designed_sdfs, first_z, cfg.brim_width_mm);
                let outer_need = if is_designed {
                    rule.side_xy_gap
                } else {
                    rule.clearance
                };
                let (top, bot, outside) =
                    rule.classify_bead_zones(placed, b.a, b.b, b.z, b.height, b.width);

                let mut bead_pen = false;
                let mut bead_short = false;
                for (segs, need, class, check_side_walls, slope_nz) in [
                    (&outside, outer_need, 0usize, false, None),
                    (
                        &top,
                        rule.gap,
                        1usize,
                        rule.gap <= 1e-9 || is_designed,
                        None,
                    ),
                    (
                        &bot,
                        rule.bottom_gap,
                        1usize,
                        true,
                        (rule.bottom_gap > 1e-9).then_some(min_landing_nz),
                    ),
                ] {
                    for &(p, q) in segs {
                        // Verdicts below allow `CLEARANCE_TOL_MM`, so resolving each bead to half
                        // of it, and only until it is certified within half of it of the threshold,
                        // decides every bead exactly as a finer search would. A pad held exactly
                        // the contact gap under a flat underside is a plateau of equally close
                        // points, which a finer search would have to subdivide all the way.
                        let half_tol = 0.5 * CLEARANCE_TOL_MM;
                        let (value, bound, _) = solids_clearance(
                            placed,
                            &bead_solids(p, q, b.z, b.height, b.width),
                            least[class].max(need) - half_tol,
                            half_tol,
                        );
                        if need <= 1e-9 {
                            if value < -CLEARANCE_TOL_MM {
                                bead_pen = true;
                            }
                            if bound < -CLEARANCE_TOL_MM {
                                bead_short = true;
                            }
                        } else {
                            if value <= 0.0 {
                                bead_pen = true;
                            }
                            if bound < need - CLEARANCE_TOL_MM {
                                bead_short = true;
                            }
                        }
                        if check_side_walls
                            && side_check_gap > 0.0
                            && !ClearanceRule::horizontal_wall_clears(
                                placed,
                                p,
                                q,
                                b.z,
                                b.height,
                                b.width,
                                side_check_gap,
                                slope_nz,
                            )
                        {
                            bead_short = true;
                        }
                        least[class] = least[class].min(value);
                    }
                }
                if bead_pen {
                    pen += 1;
                }
                if bead_short {
                    short += 1;
                }
            }
            (pen, short, least[0], least[1])
        })
        .reduce(
            || (0, 0, f64::INFINITY, f64::INFINITY),
            |a, b| (a.0 + b.0, a.1 + b.1, a.2.min(b.2), a.3.min(b.3)),
        );
    (
        part_penetrations,
        clearance_violations,
        min_trunk,
        min_interface,
    )
}
