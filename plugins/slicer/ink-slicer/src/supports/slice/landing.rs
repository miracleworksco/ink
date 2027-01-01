//! Interface ring stepping, uncovered-span math, and SDF part-surface landing predicates.

use super::super::beads::{ANCHOR_PLAN_MARGIN_MM, ClearanceRule};
use super::super::config::SupportConfig;
use super::super::targets::hyp;
use crate::nonplanar::column_crossings;
use crate::sdf::SdfField;
use std::f64::consts::TAU;

/// Radial step-in per layer for stepped-in dense support interface pads: small enough that each
/// new inner ring overlaps the ring on the layer below by more than `ANCHOR_PLAN_MARGIN_MM`,
/// yet wide enough to avoid bead-on-bead over-extrusion.
pub(in crate::supports) fn interface_ring_step(width: f64) -> f64 {
    (width - ANCHOR_PLAN_MARGIN_MM - 0.05)
        .max(0.55 * width)
        .min(width)
}

/// Concentric ring centreline radii for an interface disc of outer centreline radius `outer`,
/// stepping inward by `interface_ring_step(width)` up to `max_steps` times and adding a single
/// center-closing ring at `0.35 * width` whenever the innermost ring still leaves a hollow center
/// (`last_rho > 0.5 * width`) and the center ring stays within both anchor overlap and
/// bead-on-bead clearance of `last_rho`.
pub(in crate::supports) fn interface_ring_radii(
    outer: f64,
    width: f64,
    max_steps: usize,
) -> Vec<f64> {
    let step_in = interface_ring_step(width);
    let min_rho = 0.35 * width;
    let overlap_reach = width - ANCHOR_PLAN_MARGIN_MM - 0.04;
    let mut out = Vec::new();
    for k in 0..=max_steps {
        let rho = outer - k as f64 * step_in;
        if k == 0 || rho >= min_rho {
            out.push(rho);
        } else {
            break;
        }
    }
    if out.len() <= max_steps
        && let Some(&last) = out.last()
        && last > 0.5 * width + 1e-6
    {
        let gap = last - min_rho;
        if gap >= 0.55 * width && gap <= overlap_reach {
            out.push(min_rho);
        }
    }
    out
}

/// Complementary uncovered parameter intervals `(u0, u1)` in `[0.0, 1.0]` given merged covered
/// intervals.
pub(in crate::supports) fn uncovered_intervals(covered: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut gaps = Vec::new();
    let mut cur = 0.0f64;
    for &(u0, u1) in covered {
        if u0 > cur + 1e-7 {
            gaps.push((cur, u0));
        }
        cur = cur.max(u1);
    }
    if cur < 1.0 - 1e-7 {
        gaps.push((cur, 1.0));
    }
    gaps
}

/// Shared SDF sampling loop checking that every sample along `a..b` at `z_bot` sits above an
/// upward-facing part surface (`nz >= min_nz`) satisfying `bottom_gap - 0.02 <= gap` and
/// `gap_upper_ok(gap, nz)`.
#[allow(clippy::too_many_arguments)]
fn check_part_surface_below(
    placed: &SdfField,
    a: [f64; 2],
    b: [f64; 2],
    z_bot: f64,
    bottom_gap: f64,
    min_nz: f64,
    step_mm: f64,
    z_lo: f64,
    gap_upper_bad: impl Fn(f64, f64) -> bool,
) -> bool {
    let len = hyp(a, b);
    let n = ((len / step_mm).ceil() as usize).clamp(2, 64);
    let z_hi = (z_bot - bottom_gap + 0.03).max(z_lo + 0.01);
    for k in 0..=n {
        let t = k as f64 / n as f64;
        let x = a[0] + t * (b[0] - a[0]);
        let y = a[1] + t * (b[1] - a[1]);
        let Some((za, zb, _)) = column_crossings(placed, x, y, z_lo, z_hi)
            .into_iter()
            .rfind(|cr| !cr.2)
        else {
            return false;
        };
        let zs = 0.5 * (za + zb);
        let (_, g) = placed.eval_grad([x, y, zs]);
        let gn = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
        if !(gn > 1e-9) {
            return false;
        }
        let nz = g[2] / gn;
        if nz < min_nz {
            return false;
        }
        let gap = z_bot - zs;
        if gap < bottom_gap - 0.02 || gap_upper_bad(gap, nz) {
            return false;
        }
    }
    true
}

/// True when every point of segment `a..b` at layer bottom `z_bot` rests directly above a
/// flat upward-facing part surface (`g_z / |g| >= 0.85`) within `bottom_gap..=bottom_gap + 0.25`.
pub(in crate::supports) fn rests_on_part_surface(
    placed: &SdfField,
    a: [f64; 2],
    b: [f64; 2],
    z_bot: f64,
    bottom_gap: f64,
) -> bool {
    above_part_landing_surface(
        placed,
        a,
        b,
        z_bot,
        bottom_gap + 0.25,
        bottom_gap,
        0.0,
        0.85,
        0.0,
    )
}

/// True when every point of segment `a..b` at layer bottom `z_bot` rests directly above an
/// upward-facing part surface (flat, sloped, or curved with `g_z / |g| >= min_nz`) within the
/// slope-aware bottom-interface landing gap.
///
/// On flat decks (`n_z = 1.0, tan = 0.0`, `lh = 0.20`) the vertical ceiling is `bottom_gap + 0.25`,
/// matching flat-deck landings bit-for-bit; on sloped/curved surfaces it accounts for the normal
/// gap `bottom_gap / n_z`, the uphill bead half-width `0.5 * width * tan(alpha)`, and one layer
/// height step `lh`.
#[allow(clippy::too_many_arguments)]
pub(in crate::supports) fn rests_on_part_surface_with_slope(
    placed: &SdfField,
    a: [f64; 2],
    b: [f64; 2],
    z_bot: f64,
    bottom_gap: f64,
    width: f64,
    lh: f64,
    min_nz: f64,
) -> bool {
    if z_bot <= 0.05 {
        return false;
    }
    let min_nz = min_nz.clamp(0.5, 0.99);
    let max_tan = (1.0 - min_nz * min_nz).max(0.0).sqrt() / min_nz;
    let max_look_down = (bottom_gap / min_nz) + 0.5 * width * max_tan + (lh + 0.05).max(0.25) + 0.1;
    let z_lo = (z_bot - max_look_down).max(0.0);
    check_part_surface_below(
        placed,
        a,
        b,
        z_bot,
        bottom_gap,
        min_nz,
        0.35,
        z_lo,
        |gap, nz| {
            let tan_a = (1.0 - nz * nz).max(0.0).sqrt() / nz;
            let rest_max = (bottom_gap / nz) + 0.5 * width * tan_a + (lh + 0.05).max(0.25);
            gap > rest_max + 1e-6
        },
    )
}

/// True when every uncovered sub-span `(u0, u1)` along `a..b` rests directly on an upward-facing
/// part surface meeting the contact-angle guard `min_nz`.
#[allow(clippy::too_many_arguments)]
pub(in crate::supports) fn subspans_rest_on_part(
    placed: &SdfField,
    a: [f64; 2],
    b: [f64; 2],
    gaps: &[(f64, f64)],
    z_bot: f64,
    bottom_gap: f64,
    width: f64,
    lh: f64,
    min_nz: f64,
) -> bool {
    gaps.iter().all(|&(u0, u1)| {
        let ga = [a[0] + u0 * (b[0] - a[0]), a[1] + u0 * (b[1] - a[1])];
        let gb = [a[0] + u1 * (b[0] - a[0]), a[1] + u1 * (b[1] - a[1])];
        rests_on_part_surface_with_slope(placed, ga, gb, z_bot, bottom_gap, width, lh, min_nz)
    })
}

/// True when every point of segment `a..b` at `z_bot` stands directly above an upward-facing
/// part surface (`g_z / |g| >= min_nz`) whose bottom-edge perpendicular distance
/// (`(z_bot - z_surf) * n_z - 0.5 * width * sin(alpha)`) is at most `max_above_perp` (and at least
/// `bottom_gap - 0.02` vertically above the surface). Derived purely from the exact SDF, never
/// from planner metadata.
#[allow(clippy::too_many_arguments)]
pub(in crate::supports) fn above_part_landing_surface(
    placed: &SdfField,
    a: [f64; 2],
    b: [f64; 2],
    z_bot: f64,
    max_above_perp: f64,
    bottom_gap: f64,
    width: f64,
    min_nz: f64,
    planner_margin: f64,
) -> bool {
    if z_bot <= 0.05 {
        return false;
    }
    let min_nz = min_nz.clamp(0.5, 0.99);
    let max_sin = (1.0 - min_nz * min_nz).max(0.0).sqrt();
    let z_lo = (z_bot - (max_above_perp + 0.5 * width * max_sin) / min_nz - 0.1).max(0.0);
    // Keep the same scan endpoints as readback. Moving them shifts the
    // crossing bracket and can turn a wall normal into a deck normal at a
    // sharp lip. Only tighten the tests applied to the measured surface.
    let (min_nz, max_above_perp) = if planner_margin > 0.0 {
        ((min_nz + 0.015).min(0.99), (max_above_perp - 0.03).max(0.0))
    } else {
        (min_nz, max_above_perp)
    };
    check_part_surface_below(
        placed,
        a,
        b,
        z_bot,
        bottom_gap,
        min_nz,
        0.4,
        z_lo,
        |gap, nz| {
            let sin_a = (1.0 - nz * nz).max(0.0).sqrt();
            let edge_perp = gap * nz - 0.5 * width * sin_a;
            gap < bottom_gap + planner_margin - 0.02 || edge_perp > max_above_perp + 1e-6
        },
    )
}

/// Advance the ring foot-anchoring mask for one sliced layer `(z_top, lh)` at
/// center `(px, py)` and ring centerline radius `outer_r`, returning `(next_active, count)`.
#[allow(clippy::too_many_arguments)]
pub(in crate::supports) fn advance_foot_layer<const N: usize>(
    placed: &SdfField,
    rule: &ClearanceRule,
    cfg: &SupportConfig,
    px: f64,
    py: f64,
    outer_r: f64,
    z_top: f64,
    lh: f64,
    width: f64,
    planner_min_nz: f64,
    in_slope_band: bool,
    previous_ring: Option<([f64; 2], f64)>,
    active: [bool; N],
) -> ([bool; N], usize) {
    let z_bot = z_top - lh;
    let mut next_active = [false; N];
    let mut count = 0usize;
    for k in 0..N {
        let a0 = TAU * k as f64 / N as f64;
        let a1 = TAU * ((k + 1) % N) as f64 / N as f64;
        let p0 = [px + outer_r * a0.cos(), py + outer_r * a0.sin()];
        let p1 = [px + outer_r * a1.cos(), py + outer_r * a1.sin()];
        // A segment carries on only if it is anchored and its bead clears. Anchoring is the
        // cheap test (and free above the slope band), so the clearance search runs only for the
        // segments it can still decide: most of a foot's planning time was clearing beads that
        // nothing anchored.
        // A partial foot can grow sideways on the next layer. The whole
        // chord is backed if both endpoints fit in the overlap disk at
        // one end of a neighbouring lower bead (the disk is convex).
        let backed_by_neighbour = || {
            let Some(([x, y], r)) = previous_ring else {
                return false;
            };
            let reach = width - ANCHOR_PLAN_MARGIN_MM;
            let backed = |angle: f64| {
                let q = [x + r * angle.cos(), y + r * angle.sin()];
                hyp(p0, q) <= reach && hyp(p1, q) <= reach
            };
            (active[(k + N - 1) % N] && backed(a0)) || (active[(k + 1) % N] && backed(a1))
        };
        let anchored = active[k]
            || (in_slope_band && backed_by_neighbour())
            || (in_slope_band
                && rests_on_part_surface_with_slope(
                    placed,
                    p0,
                    p1,
                    z_bot,
                    cfg.bottom_z_distance_mm,
                    width,
                    lh,
                    planner_min_nz,
                ));
        if anchored && rule.bead_clears(placed, p0, p1, z_top, lh, width) {
            next_active[k] = true;
            count += 1;
        }
    }
    (next_active, count)
}
