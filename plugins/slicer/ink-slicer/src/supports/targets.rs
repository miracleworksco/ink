//! Finding the down-facing surface that needs support, grouped into connected regions.

use super::config::{SupportTarget, TargetKind};
use crate::bridge::{BridgeConfig, BridgePath, detect_bridges};
use crate::contour::{point_to_segment_distance, union_join, union_root};
use crate::nonplanar::{
    UnresolvedScanInterval, Z_RESOLVE_MM, column_crossings, column_crossings_checked,
};
use crate::plan::PrintPlan;
use crate::risk::{RiskReport, UnsupportedLedge, overhang_deg, solid_near};
use crate::sdf::SdfField;
use rayon::prelude::*;
use std::collections::HashMap;

/// Fine subdivision floor for terminal brackets whose interval value suffers `smooth-union`
/// dependency over-approximation near a horizontal tangent or blend seam (mm).
const Z_FINE_RESOLVE_MM: f64 = 1e-4;

/// Sound interval mean-value / monotonicity certificate on `[a, b]` of width `w = b - a > 0`,
/// using the sound Clarke-gradient enclosure `gz = [g_lo, g_hi]` from `eval_interval_grad_box`.
///
/// Returns `true` ONLY when `f(z)` is mathematically guaranteed to never change sign inside
/// `[a, b]` (either strictly `> 0` everywhere for `fa, fb > 0`, or `<= 0` everywhere for
/// `fa, fb <= 0`). Never returns `true` if `gz` has any non-finite bound.
#[inline]
fn same_sign_certified(fa: f64, fb: f64, w: f64, gz: ink_core::interval::I) -> bool {
    if !gz.lo.is_finite() || !gz.hi.is_finite() || !(w > 0.0) {
        return false;
    }
    if fa > 0.0 && fb > 0.0 {
        if gz.lo >= 0.0 || gz.hi <= 0.0 {
            return true;
        }
        let span = gz.hi - gz.lo;
        if span > 0.0 {
            let f_lo = (gz.hi * fa - gz.lo * fb + gz.lo * gz.hi * w) / span;
            let eps = 1e-12 * (fa.abs() + fb.abs() + span * w).max(1.0);
            return f_lo > eps;
        }
        false
    } else if fa <= 0.0 && fb <= 0.0 {
        if gz.lo >= 0.0 || gz.hi <= 0.0 {
            return true;
        }
        let span = gz.hi - gz.lo;
        if span > 0.0 {
            let f_hi = (gz.hi * fb - gz.lo * fa - gz.lo * gz.hi * w) / span;
            let eps = 1e-12 * (fa.abs() + fb.abs() + span * w).max(1.0);
            return f_hi < -eps;
        }
        false
    } else {
        false
    }
}

/// Sound post-refinement of an unresolved terminal bracket `[a, b]` returned by
/// [`column_crossings_checked`]. Resolves `smooth-union` dependency over-approximation and
/// zero-thickness coincident CSG seams (`|z - c|`) via first-order interval monotonicity /
/// Lipschitz mean-value certificates and Lipschitz-cone apex splitting, emitting any newly
/// revealed crossings into `crossings` and keeping genuinely uncertified brackets in `unresolved`.
fn refine_unresolved_bracket(
    sdf: &SdfField,
    x: f64,
    y: f64,
    z0: f64,
    z1: f64,
    crossings: &mut Vec<(f64, f64, bool)>,
    unresolved: &mut Vec<[f64; 2]>,
) {
    const MAX_DEPTH: u8 = 24;
    const MAX_ITERS: usize = 512;
    let mut stack = vec![(
        z0,
        sdf.eval([x, y, z0]),
        z1,
        sdf.eval([x, y, z1]),
        0u8,
        false,
    )];
    let mut iters = 0usize;
    while let Some((a, fa, b, fb, depth, trimmed)) = stack.pop() {
        if iters >= MAX_ITERS {
            unresolved.push([a, b]);
            if (fa <= 0.0) != (fb <= 0.0) {
                crossings.push((a, b, fb <= 0.0));
            }
            continue;
        }
        iters += 1;
        let iv = sdf.eval_interval_box([x, y, a], [x, y, b]);
        if iv.lo > 0.0 || iv.hi <= 0.0 {
            continue;
        }
        let w = b - a;
        let gz = sdf.eval_interval_grad_box([x, y, a], [x, y, b])[2];
        if (fa <= 0.0) != (fb <= 0.0) {
            let unique = gz.lo.is_finite()
                && gz.hi.is_finite()
                && ((fa <= 0.0 && gz.lo >= 0.0) || (fa > 0.0 && gz.hi <= 0.0));
            if unique {
                crossings.push((a, b, fb <= 0.0));
                continue;
            }
            // Coincident face-to-face CSG seams (e.g. a boss starting on the exact top plane of a
            // block where a subtracted pocket also opens: `max(min(z - c, c - z), z - c)`) create
            // a Clarke-gradient kink `gz = [-1, +1]` right at the single root `z = c` even though
            // the field stays strictly solid below `c` and strictly air above `c`. Bisect the
            // crossing to adjacent floats `[za, zb]` and certify sign separation on `[a, za]` and
            // `[zb, b]` via sound interval arithmetic: if both halves keep their endpoint signs
            // everywhere, `[a, b]` has mathematically proven unique crossing at `[za, zb]`.
            let (mut za, mut zb) = (a, b);
            let mut fza = fa;
            for _ in 0..48 {
                let m = 0.5 * (za + zb);
                if m <= za || m >= zb {
                    break;
                }
                let fm = sdf.eval([x, y, m]);
                if fm == 0.0 {
                    za = m;
                    zb = m;
                    break;
                }
                if (fm <= 0.0) == (fza <= 0.0) {
                    za = m;
                    fza = fm;
                } else {
                    zb = m;
                }
            }
            if zb <= za.next_up() {
                let iv_l = sdf.eval_interval_box([x, y, a], [x, y, za]);
                let iv_r = sdf.eval_interval_box([x, y, zb], [x, y, b]);
                let certified = if fa <= 0.0 {
                    iv_l.hi <= 0.0 && iv_r.lo >= 0.0
                } else {
                    iv_l.lo >= 0.0 && iv_r.hi <= 0.0
                };
                if certified {
                    crossings.push((a, b, fb <= 0.0));
                    continue;
                }
            }
            // Before giving up, trim once: a CSG kink sitting exactly on an endpoint (as the
            // Lipschitz-cone split below lands on a V apex) stays on the boundary of every
            // bisection half, so `gz` never separates the branches. The sign is certain within
            // `|f| / L` of each endpoint, so trimming half that margin off both ends keeps every
            // crossing and drops the kink.
            let lip = gz.lo.abs().max(gz.hi.abs());
            let lip_sound = gz.lo.is_finite() && gz.hi.is_finite() && lip > 0.0;
            if (w <= Z_FINE_RESOLVE_MM || depth >= MAX_DEPTH) && !trimmed && lip_sound {
                let a2 = a + 0.5 * fa.abs() / lip;
                let b2 = b - 0.5 * fb.abs() / lip;
                if a2 < b2 && (a2 > a || b2 < b) {
                    let (fa2, fb2) = (sdf.eval([x, y, a2]), sdf.eval([x, y, b2]));
                    if (fa2 <= 0.0) == (fa <= 0.0) && (fb2 <= 0.0) == (fb <= 0.0) {
                        stack.push((a2, fa2, b2, fb2, depth, true));
                        continue;
                    }
                }
            }
            if w <= Z_FINE_RESOLVE_MM || depth >= MAX_DEPTH {
                unresolved.push([a, b]);
                crossings.push((a, b, fb <= 0.0));
                continue;
            }
        } else {
            if same_sign_certified(fa, fb, w, gz) {
                continue;
            }
            // Solid at both ends: by the slope bounds, `f` can be positive only between
            // `a + |fa| / gz.hi` and `b - |fb| / -gz.lo`. Compare those heights in the
            // field's coordinate precision and check the contact itself. Extruding from
            // 12 to 12.6 via midpoint and half-height can shift the lower face by half
            // an ulp. A fixed width allowance would hide representable gaps elsewhere.
            if fa <= 0.0
                && fb <= 0.0
                && gz.lo.is_finite()
                && gz.hi.is_finite()
                && gz.lo < 0.0
                && gz.hi > 0.0
                && a + fa.abs() / gz.hi >= b - fb.abs() / -gz.lo
                && sdf.eval([x, y, a + fa.abs() / gz.hi]) <= 0.0
            {
                continue;
            }
            // Lipschitz-cone apex test for V-shaped zero-thickness coincident CSG seams
            // (e.g. `subtract(solid, min(tunnel(z<=c), bore(z>=c)))` => `|z - c| >= 0`):
            // splitting at the exact intersection `z*` of the two endpoint Lipschitz lines either
            // certifies `f(z) >= 0` (or `<= 0`) on both sides with monotonic gradients, or lands
            // directly inside any real thin wafer (`f(z*) < 0`).
            if gz.lo.is_finite() && gz.hi.is_finite() && gz.lo < 0.0 && gz.hi > 0.0 {
                let span = gz.hi - gz.lo;
                if fa > 0.0 && fb > 0.0 {
                    let z_star = a + (fa - fb + gz.hi * w) / span;
                    if z_star > a && z_star < b {
                        let f_star = sdf.eval([x, y, z_star]);
                        if f_star >= 0.0 {
                            let iv_l = sdf.eval_interval_box([x, y, a], [x, y, z_star]);
                            let iv_r = sdf.eval_interval_box([x, y, z_star], [x, y, b]);
                            if iv_l.lo >= 0.0 && iv_r.lo >= 0.0 {
                                // Certified `f(z) >= 0` everywhere on `[a, b]`: zero solid interior.
                                continue;
                            }
                            let gz_l = sdf.eval_interval_grad_box([x, y, a], [x, y, z_star])[2];
                            let gz_r = sdf.eval_interval_grad_box([x, y, z_star], [x, y, b])[2];
                            if gz_l.hi.is_finite()
                                && gz_r.lo.is_finite()
                                && gz_l.hi <= 0.0
                                && gz_r.lo >= 0.0
                            {
                                // Certified `f(z) >= f(z*) >= 0` everywhere on `[a, b]`: zero solid.
                                continue;
                            }
                        }
                        if depth < MAX_DEPTH {
                            stack.push((z_star, f_star, b, fb, depth + 1, false));
                            stack.push((a, fa, z_star, f_star, depth + 1, false));
                            continue;
                        }
                    }
                } else if fa <= 0.0 && fb <= 0.0 {
                    let z_star = a + (fb - fa - gz.lo * w) / span;
                    if z_star > a && z_star < b {
                        let f_star = sdf.eval([x, y, z_star]);
                        if f_star <= 0.0 {
                            let iv_l = sdf.eval_interval_box([x, y, a], [x, y, z_star]);
                            let iv_r = sdf.eval_interval_box([x, y, z_star], [x, y, b]);
                            if iv_l.hi <= 0.0 && iv_r.hi <= 0.0 {
                                // Certified `f(z) <= 0` everywhere on `[a, b]`: all solid.
                                continue;
                            }
                            let gz_l = sdf.eval_interval_grad_box([x, y, a], [x, y, z_star])[2];
                            let gz_r = sdf.eval_interval_grad_box([x, y, z_star], [x, y, b])[2];
                            if gz_l.lo.is_finite()
                                && gz_r.hi.is_finite()
                                && gz_l.lo >= 0.0
                                && gz_r.hi <= 0.0
                            {
                                // Certified `f(z) <= f(z*) <= 0` everywhere on `[a, b]`: all solid.
                                continue;
                            }
                        }
                        if depth < MAX_DEPTH {
                            stack.push((z_star, f_star, b, fb, depth + 1, false));
                            stack.push((a, fa, z_star, f_star, depth + 1, false));
                            continue;
                        }
                    }
                }
            }
            if w <= Z_FINE_RESOLVE_MM || depth >= MAX_DEPTH {
                unresolved.push([a, b]);
                continue;
            }
        }
        let m = 0.5 * (a + b);
        if m <= a || m >= b {
            unresolved.push([a, b]);
            continue;
        }
        let fm = sdf.eval([x, y, m]);
        stack.push((m, fm, b, fb, depth + 1, false));
        stack.push((a, fa, m, fm, depth + 1, false));
    }
}

/// Sound vertical crossing scan along `(x, y, z)` for `z in [z0, z1]`: runs
/// [`column_crossings_checked`] and post-certifies/refines any unresolved brackets (such as
/// `smooth-union` tangent fillets where plain interval arithmetic over-approximates).
fn support_column_crossings_checked(
    sdf: &SdfField,
    x: f64,
    y: f64,
    z0: f64,
    z1: f64,
) -> (Vec<(f64, f64, bool)>, Vec<[f64; 2]>) {
    let (mut crossings, raw_unres) = column_crossings_checked(sdf, x, y, z0, z1);
    if raw_unres.is_empty() {
        return (crossings, raw_unres);
    }
    let mut unresolved = Vec::new();
    for [a, b] in raw_unres {
        // Avoid duplicating a sign-changing crossing that `column_crossings_checked` already pushed.
        let had_crossing = crossings
            .iter()
            .position(|&(ca, cb, _)| (ca - a).abs() < 1e-12 && (cb - b).abs() < 1e-12);
        if let Some(idx) = had_crossing {
            crossings.swap_remove(idx);
        }
        refine_unresolved_bracket(sdf, x, y, a, b, &mut crossings, &mut unresolved);
    }
    crossings.sort_by(|x, y| x.0.total_cmp(&y.0));
    (crossings, unresolved)
}

pub(super) use crate::contour::hypot2 as hyp;

/// True when the part's underside runs unbroken through solid from one target to another: the
/// straight segment between them, lifted [`JOIN_LIFT_MM`] into the part, stays inside solid (`sdf <= 0`)
/// along its whole length as certified by interval subdivision down to [`Z_RESOLVE_MM`].
pub(super) fn underside_joins(placed: &SdfField, a: [f64; 3], b: [f64; 3]) -> bool {
    let p0 = [a[0], a[1], a[2] + JOIN_LIFT_MM];
    let p1 = [b[0], b[1], b[2] + JOIN_LIFT_MM];
    solid_segment(placed, p0, p1)
}

fn solid_segment(placed: &SdfField, p0: [f64; 3], p1: [f64; 3]) -> bool {
    let d = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let at = |t: f64| [p0[0] + t * d[0], p0[1] + t * d[1], p0[2] + t * d[2]];
    let mut stack = vec![(0.0f64, 1.0f64)];
    while let Some((t0, t1)) = stack.pop() {
        let q0 = at(t0);
        let q1 = at(t1);
        let lo = [q0[0].min(q1[0]), q0[1].min(q1[1]), q0[2].min(q1[2])];
        let hi = [q0[0].max(q1[0]), q0[1].max(q1[1]), q0[2].max(q1[2])];
        let iv = placed.eval_interval_box(lo, hi);
        if iv.hi <= 0.0 {
            continue;
        }
        if iv.lo > 0.0 {
            return false;
        }
        let tm = 0.5 * (t0 + t1);
        if placed.eval(at(tm)) > 1e-6 {
            return false;
        }
        if (t1 - t0) * len <= Z_RESOLVE_MM {
            // Require interval certification (iv.hi <= 0.0) across the whole bridge; an
            // uncertified terminal interval may hide a tiny gap between probes.
            return false;
        }
        stack.push((tm, t1));
        stack.push((t0, tm));
    }
    true
}

/// How far [`underside_joins`] lifts both ends into the part (mm).
const JOIN_LIFT_MM: f64 = 0.02;

/// A column grazing an acute edge (a tilted face meeting a leaning wall) clips a sliver of solid
/// thinner than [`JOIN_LIFT_MM`], so the underside point sampled there could never join its own
/// face, nor be claimed by any pad. Walk the sample sideways (at most `max_shift`) until the
/// lifted point sits [`JOIN_LIFT_MM`] inside solid, and take the underside of that column instead.
/// A wafer thinner than the lift everywhere has no such column nearby and keeps its sample.
fn onto_face(placed: &SdfField, p: [f64; 3], max_shift: f64) -> [f64; 3] {
    let lift = p[2] + JOIN_LIFT_MM;
    if placed.eval([p[0], p[1], lift]) <= 0.0 {
        return p;
    }
    let mut q = [p[0], p[1]];
    for _ in 0..12 {
        let (v, g) = placed.eval_grad([q[0], q[1], lift]);
        if v <= -JOIN_LIFT_MM {
            break;
        }
        let gh2 = g[0] * g[0] + g[1] * g[1];
        if gh2 < 1e-6 {
            return p;
        }
        let s = (v + JOIN_LIFT_MM + 1e-6) / gh2;
        q = [q[0] - s * g[0], q[1] - s * g[1]];
        if hyp(q, [p[0], p[1]]) > max_shift {
            return p;
        }
    }
    let Some((mut a, mut b, _)) = column_crossings(placed, q[0], q[1], p[2] - max_shift, lift)
        .into_iter()
        .rfind(|c| c.2)
    else {
        return p;
    };
    for _ in 0..24 {
        let m = 0.5 * (a + b);
        if placed.eval([q[0], q[1], m]) > 0.0 {
            a = m;
        } else {
            b = m;
        }
    }
    let z = b;
    if placed.eval([q[0], q[1], z + JOIN_LIFT_MM]) <= 0.0 {
        [q[0], q[1], z]
    } else {
        p
    }
}

/// True when the underside point `p` only steps out sideways past the layer below by less than
/// `max_stepout` (`layer_height * tan(threshold)`, the overhang threshold at layer scale): its own
/// column is open for a full layer, yet one layer down, within `max_stepout`, stands solid that
/// holds it up: solid all the way from there straight up past `p` and across into the part just
/// above `p`, with the whole path certified solid. Such a ledge rests on its wall, and nothing can
/// stand under it without touching that wall. Solid across a gap (a rib in a slot) never counts,
/// and a column still solid one layer down (a sub-layer gap or wafer) is never exempted here.
fn steps_out_within(placed: &SdfField, p: [f64; 3], lh: f64, max_stepout: f64) -> bool {
    let z = p[2] - lh;
    let top = p[2] + JOIN_LIFT_MM;
    placed.eval([p[0], p[1], z]) > 0.0
        && solid_along(placed, p, [p[0], p[1], top])
        && solid_near(placed, [p[0], p[1]], z, max_stepout, JOIN_LIFT_MM, |w| {
            solid_along(placed, [w[0], w[1], z], [w[0], w[1], top])
                && solid_along(placed, [w[0], w[1], top], [p[0], p[1], top])
        })
}

/// Vertical joins can cross an exact face-to-face seam. Require solid endpoints
/// and a checked scan with neither crossings nor uncertified intervals.
fn solid_along(placed: &SdfField, a: [f64; 3], b: [f64; 3]) -> bool {
    if a[0] != b[0] || a[1] != b[1] {
        return solid_segment(placed, a, b);
    }
    if !(placed.eval(a) <= 0.0 && placed.eval(b) <= 0.0) {
        return false;
    }
    let (hits, unknown) =
        support_column_crossings_checked(placed, a[0], a[1], a[2].min(b[2]), a[2].max(b[2]));
    hits.is_empty() && unknown.is_empty()
}

/// Farthest a face rising off the part is followed down to where it meets it (mm).
const RISE_RUN_MM: f64 = 2.0;

/// True when the underside point `p`, less than a layer and a half over solid whose top is at
/// `floor`, lies on a face that runs down into that solid: followed downhill (against the
/// horizontal part of its gradient `g`) past where it reaches `floor`, the part is solid from
/// below `floor` up past `p` and across to `p`. Such a face rises off the part as a face rising
/// off the bed rises off the bed: no pad and gap fit under its first rows, and they rest on the
/// solid below. A level underside (a wafer hovering over the part) has no downhill and stays a
/// target, as does a face whose foot is more than [`RISE_RUN_MM`] away.
fn rises_off(placed: &SdfField, p: [f64; 3], floor: f64, g: [f64; 3]) -> bool {
    let gh = g[0].hypot(g[1]);
    if !(gh > 1e-6 * (-g[2]).max(1e-12)) || !(g[2] < 0.0) {
        return false;
    }
    // Horizontal run for the face to drop to the floor, and a little past it.
    let run = (p[2] - floor) * -g[2] / gh + JOIN_LIFT_MM;
    if !(run <= RISE_RUN_MM) {
        return false;
    }
    let q = [p[0] - run * g[0] / gh, p[1] - run * g[1] / gh];
    let top = p[2] + JOIN_LIFT_MM;
    // Follow an unbroken path from the floor in the original column, through
    // the foot and back to the underside. Neither lift may jump a thin slit.
    let low = floor - JOIN_LIFT_MM;
    let path = [
        [p[0], p[1], floor],
        [p[0], p[1], low],
        [q[0], q[1], low],
        [q[0], q[1], top],
        [p[0], p[1], top],
        p,
    ];
    path.windows(2)
        .all(|pair| solid_along(placed, pair[0], pair[1]))
}

/// The solid endpoint of a crossing bracket after 24 halvings, so a join starts in solid.
fn refine_crossing(placed: &SdfField, x: f64, y: f64, mut a: f64, mut b: f64) -> f64 {
    let air_below = placed.eval([x, y, a]) > 0.0;
    for _ in 0..24 {
        let m = 0.5 * (a + b);
        if (placed.eval([x, y, m]) > 0.0) == air_below {
            a = m;
        } else {
            b = m;
        }
    }
    if air_below { b } else { a }
}

/// Find every point of the part's underside steeper than `threshold_deg` from vertical, group
/// them into connected regions, and return any terminal Z scan brackets that stayed unresolved.
pub fn find_support_targets_checked(
    placed: &SdfField,
    report: &RiskReport,
    threshold_deg: f64,
    sample_mm: f64,
    layer_height_mm: f64,
) -> (Vec<SupportTarget>, Vec<UnresolvedScanInterval>) {
    let (blo, bhi) = placed.bed_bounds();
    let nx = ((bhi[0] - blo[0]) / sample_mm).ceil().max(1.0) as usize;
    let ny = ((bhi[1] - blo[1]) / sample_mm).ceil().max(1.0) as usize;
    let min_z = 1.5 * layer_height_mm;
    let max_stepout = layer_height_mm * threshold_deg.to_radians().tan();
    let limit_deg = placed.overhang_limit_deg(threshold_deg, layer_height_mm);
    let island_of = |p: [f64; 3]| {
        report.floating_islands.iter().any(|isl| {
            in_bbox(p, isl.bbox_xy_mm)
                && (p[2] - (isl.z_mm - layer_height_mm)).abs() <= 2.0 * layer_height_mm
        })
    };
    let scanned: Vec<(Vec<(usize, SupportTarget)>, Vec<UnresolvedScanInterval>)> = (0..nx * ny)
        .into_par_iter()
        .map(|k| {
            let x = blo[0] + ((k % nx) as f64 + 0.5) * sample_mm;
            let y = blo[1] + ((k / nx) as f64 + 0.5) * sample_mm;
            let mut found = Vec::new();
            let (crossings, unres) =
                support_column_crossings_checked(placed, x, y, 0.0, bhi[2] + 0.05);
            let unresolved: Vec<UnresolvedScanInterval> = unres
                .into_iter()
                .map(|z_range_mm| UnresolvedScanInterval {
                    xy_mm: [x, y],
                    z_range_mm,
                })
                .collect();
            // The top of whatever the column stands on: the bed, then each solid it leaves.
            let mut floor = 0.0f64;
            for (a, b, enters_solid) in crossings {
                let crossing = refine_crossing(placed, x, y, a, b);
                if !enters_solid {
                    floor = crossing;
                    continue;
                }
                let face = onto_face(placed, [x, y, crossing], 0.25 * sample_mm);
                let same_column = face[0] == x && face[1] == y;
                let [x, y, z] = face;
                // Less than a layer and a half over the bed: no pad and gap fit under it, and its
                // first layer rests on the bed.
                if z < min_z {
                    continue;
                }
                let (_, g) = placed.eval_grad([x, y, z]);
                let norm = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
                if !(norm > 1e-9) || g[2] >= 0.0 {
                    continue;
                }
                let angle_deg = overhang_deg(g);
                if angle_deg > limit_deg
                    && !steps_out_within(placed, [x, y, z], layer_height_mm, max_stepout)
                    && !(same_column && z - floor < min_z && rises_off(placed, [x, y, z], floor, g))
                {
                    let point_mm = [x, y, z];
                    found.push((
                        k,
                        SupportTarget {
                            point_mm,
                            angle_deg,
                            kind: if island_of(point_mm) {
                                TargetKind::FloatingIsland
                            } else {
                                TargetKind::Overhang
                            },
                            region: 0,
                        },
                    ));
                }
            }
            (found, unresolved)
        })
        .collect();
    let mut found: Vec<(usize, SupportTarget)> = Vec::new();
    let mut unresolved: Vec<UnresolvedScanInterval> = Vec::new();
    for (f, u) in scanned {
        found.extend(f);
        unresolved.extend(u);
    }

    // Regions: targets in neighbouring columns whose underside runs unbroken between them.
    let mut first_of = vec![found.len(); nx * ny + 1];
    for (i, (k, _)) in found.iter().enumerate().rev() {
        first_of[*k] = i;
    }
    for k in (0..nx * ny).rev() {
        first_of[k] = first_of[k].min(first_of[k + 1]);
    }
    let pairs: Vec<(usize, usize)> = (0..found.len())
        .flat_map(|i| {
            let k = found[i].0;
            let (cx, cy) = ((k % nx) as isize, (k / nx) as isize);
            let first_of = &first_of;
            [(1, 0), (0, 1), (1, 1), (1, -1)]
                .into_iter()
                .filter_map(move |(dx, dy)| {
                    let (ox, oy) = (cx + dx, cy + dy);
                    (ox >= 0 && oy >= 0 && ox < nx as isize && oy < ny as isize)
                        .then(|| oy as usize * nx + ox as usize)
                })
                .flat_map(move |o| (first_of[o]..first_of[o + 1]).map(move |j| (i, j)))
        })
        .collect();
    let joined: Vec<bool> = pairs
        .par_iter()
        .map(|&(i, j)| underside_joins(placed, found[i].1.point_mm, found[j].1.point_mm))
        .collect();
    let mut group: Vec<usize> = (0..found.len()).collect();
    for (&(i, j), _) in pairs.iter().zip(&joined).filter(|(_, joined)| **joined) {
        union_join(&mut group, i, j);
    }
    let mut region_of_root: HashMap<usize, usize> = HashMap::new();
    let mut targets: Vec<SupportTarget> = Vec::with_capacity(found.len());
    for i in 0..found.len() {
        let root = union_root(&mut group, i);
        let next = region_of_root.len();
        let region = *region_of_root.entry(root).or_insert(next);
        targets.push(SupportTarget {
            region,
            ..found[i].1.clone()
        });
    }

    // Cross-check against the report: an island it names must not be left without a target.
    for isl in &report.floating_islands {
        if targets.iter().any(|t| {
            t.kind == TargetKind::FloatingIsland
                && island_of(t.point_mm)
                && in_bbox(t.point_mm, isl.bbox_xy_mm)
        }) {
            continue;
        }
        let c = isl.centroid_xy_mm;
        let under = column_crossings(
            placed,
            c[0],
            c[1],
            (isl.z_mm - 3.0 * layer_height_mm).max(0.0),
            isl.z_mm,
        )
        .into_iter()
        .rfind(|c| c.2);
        if let Some((a, b, _)) = under {
            let region = targets.iter().map(|t| t.region + 1).max().unwrap_or(0);
            targets.push(SupportTarget {
                point_mm: [c[0], c[1], 0.5 * (a + b)],
                angle_deg: 90.0,
                kind: TargetKind::FloatingIsland,
                region,
            });
        }
    }
    // Likewise a ledge it names: where it most needs support must have a target.
    for ledge in &report.unsupported_ledges {
        if targets
            .iter()
            .any(|t| on_ledge(t.point_mm, ledge, layer_height_mm, sample_mm))
        {
            continue;
        }
        let [x, y] = ledge.xy_mm;
        let under = column_crossings(
            placed,
            x,
            y,
            (ledge.z_mm - 3.0 * layer_height_mm).max(0.0),
            ledge.z_mm,
        )
        .into_iter()
        .rfind(|c| c.2);
        if let Some((a, b, _)) = under {
            let region = targets.iter().map(|t| t.region + 1).max().unwrap_or(0);
            targets.push(SupportTarget {
                point_mm: [x, y, 0.5 * (a + b)],
                angle_deg: 90.0,
                kind: TargetKind::Overhang,
                region,
            });
        }
    }
    (targets, unresolved)
}

/// True when underside point `p` is where `ledge` most needs support: within two target
/// samples of its point, on the underside of its layer.
pub(super) fn on_ledge(
    p: [f64; 3],
    ledge: &UnsupportedLedge,
    layer_height_mm: f64,
    sample_mm: f64,
) -> bool {
    hyp([p[0], p[1]], ledge.xy_mm) <= 2.0 * sample_mm
        && p[2] >= ledge.z_mm - 3.0 * layer_height_mm
        && p[2] <= ledge.z_mm
}

/// Find every point of the part's underside steeper than `threshold_deg` from vertical, and
/// group them into connected regions.
pub fn find_support_targets(
    placed: &SdfField,
    report: &RiskReport,
    threshold_deg: f64,
    sample_mm: f64,
    layer_height_mm: f64,
) -> Vec<SupportTarget> {
    find_support_targets_checked(placed, report, threshold_deg, sample_mm, layer_height_mm).0
}

/// True when overhang target `t` lies on the unsupported span (excluding anchor overlaps) of a
/// printable bridge detected by `detect_bridges`.
pub(super) fn is_printable_bridge_target(
    t: &SupportTarget,
    bridge_paths: &[BridgePath],
    layer_height_mm: f64,
) -> bool {
    if t.kind != TargetKind::Overhang || t.angle_deg < 70.0 {
        return false;
    }
    let xy = [t.point_mm[0], t.point_mm[1]];
    let z = t.point_mm[2];
    bridge_paths.iter().any(|bp| {
        z >= bp.z_below_mm - 0.6 * layer_height_mm
            && z <= bp.z_sample_mm + 0.6 * layer_height_mm
            && {
                let reach = 0.55 * bp.line_width_mm;
                bp.strands.iter().any(|s| {
                    let len = hyp(s.start, s.end);
                    if len <= 1e-6 || s.span_mm <= 1e-6 {
                        return false;
                    }
                    // Trim both ends inward by the anchor overlap so only the true unsupported
                    // bridge gap is excluded (never cantilever tabs beside the bridge).
                    let trim = (0.5 * (len - s.span_mm)).max(0.0).min(0.49 * len);
                    let u0 = trim / len;
                    let u1 = 1.0 - u0;
                    let a = [
                        s.start[0] + u0 * (s.end[0] - s.start[0]),
                        s.start[1] + u0 * (s.end[1] - s.start[1]),
                    ];
                    let b = [
                        s.start[0] + u1 * (s.end[0] - s.start[0]),
                        s.start[1] + u1 * (s.end[1] - s.start[1]),
                    ];
                    point_to_segment_distance(xy, a, b) <= reach
                })
            }
    })
}

/// Find overhang/island targets with optional printable-bridge exclusion (only when
/// `exclude_bridges && plan.motion_quality.enable_bridge_paths`, so bridges are excluded only
/// when span-aligned bridge strands are actually being printed).
/// Returns `(targets, unresolved_scan_intervals, excluded_bridge_points)`.
pub(super) fn find_support_targets_with_bridges(
    placed: &SdfField,
    plan: &PrintPlan,
    report: &RiskReport,
    threshold_deg: f64,
    sample_mm: f64,
    layer_height_mm: f64,
    exclude_bridges: bool,
) -> (
    Vec<SupportTarget>,
    Vec<UnresolvedScanInterval>,
    Vec<[f64; 3]>,
) {
    let (targets, unresolved) =
        find_support_targets_checked(placed, report, threshold_deg, sample_mm, layer_height_mm);
    if !exclude_bridges || !plan.motion_quality.enable_bridge_paths || targets.is_empty() {
        return (targets, unresolved, Vec::new());
    }
    let bridge_cfg = BridgeConfig::for_machine(&plan.machine);
    let Ok(analysis) = detect_bridges(placed, plan, &bridge_cfg) else {
        return (targets, unresolved, Vec::new());
    };
    if analysis.paths.is_empty() {
        return (targets, unresolved, Vec::new());
    }
    let mut kept: Vec<SupportTarget> = Vec::with_capacity(targets.len());
    let mut excluded: Vec<[f64; 3]> = Vec::new();
    for t in targets {
        if is_printable_bridge_target(&t, &analysis.paths, layer_height_mm) {
            excluded.push(t.point_mm);
        } else {
            kept.push(t);
        }
    }
    if !excluded.is_empty() {
        let mut remap: HashMap<usize, usize> = HashMap::new();
        for t in &mut kept {
            let next = remap.len();
            t.region = *remap.entry(t.region).or_insert(next);
        }
    }
    (kept, unresolved, excluded)
}

pub(super) fn in_bbox(p: [f64; 3], bbox: ([f64; 2], [f64; 2])) -> bool {
    p[0] >= bbox.0[0] - 0.5
        && p[0] <= bbox.1[0] + 0.5
        && p[1] >= bbox.0[1] - 0.5
        && p[1] <= bbox.1[1] + 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A column grazing the edge where a face leaning 42 degrees meets a flat top clips a real
    /// 11 um sliver of solid (a post stands beside it so the part is printable) (`z` in `[23 - 1e-5 / 0.911, 23]`). The cone split lands on the
    /// kink, so only the endpoint trim lets the scan certify the entering crossing.
    #[test]
    fn crossing_with_kink_on_bracket_endpoint_resolves() {
        let src = "(import \"std\")\n\
                   (def sliver (max (- (* 0.911 (- 23 z)) 0.00001) (- z 23) (- (abs x) 5) (- (abs y) 5)))\n\
                   (body lip (shape (min sliver (move (box 4 4 23) 20 0 11.5))))\n";
        let sdf = SdfField::from_ink_str(src, "lip.ink", Path::new("."), None).unwrap();
        let (crossings, unresolved) = support_column_crossings_checked(&sdf, 0.0, 0.0, 0.0, 23.05);
        assert!(unresolved.is_empty(), "unresolved {unresolved:?}");
        let enter = crossings.iter().find(|c| c.2).expect("entering crossing");
        let z_enter = 23.0 - 1e-5 / 0.911;
        assert!(enter.0 <= z_enter && enter.1 >= z_enter, "{crossings:?}");
    }

    /// A post standing exactly on a block's top (`f = -|z - 12|` up the column): interval
    /// arithmetic never proves the seam solid, but the slope bounds prove any air there has no
    /// thickness. A real gap half a micron tall in the same place is still found.
    #[test]
    fn face_to_face_seam_is_solid_and_a_real_gap_is_not() {
        let column = |top: &str| {
            let src = format!(
                "(import \"std\")\n\
                 (def block (extrude-z (rect-2d 10 10) 0 12))\n\
                 (def post (extrude-z (rect-2d 4 4) {top} 16))\n\
                 (body p (shape (min block post)))\n"
            );
            let sdf = SdfField::from_ink_str(&src, "seam.ink", Path::new("."), None).unwrap();
            support_column_crossings_checked(&sdf, 0.0, 0.0, 0.0, 16.05)
        };
        let (crossings, unresolved) = column("12");
        assert!(unresolved.is_empty(), "unresolved {unresolved:?}");
        assert!(
            !crossings.iter().any(|c| (c.0 - 12.0).abs() < 1e-3),
            "a crossing at the seam: {crossings:?}"
        );

        let (crossings, _) = column("12.0000005");
        let leaves = crossings
            .iter()
            .any(|c| !c.2 && c.0 <= 12.0 + 1e-6 && c.1 >= 12.0 - 1e-6);
        assert!(leaves, "the gap over the block is missed: {crossings:?}");
    }

    #[test]
    fn tilted_underside_must_connect_to_the_plate() {
        // The underside is 0.715 layers above the plate. Cut the path at the
        // foot, across the slope, or between the underside and its lifted sample.
        for (cut, connected) in [
            ("-1", true),
            ("(- 2.0005 z)", false),
            ("(min (- x 0.101) (- 0.1015 x))", false),
            ("(min (- z 2.149) (- 2.1495 z))", false),
        ] {
            let src = format!(
                r#"(import "std")
(def plate (extrude-z (rect-2d 30 20) 0 2))
(def wedge (max {cut} (- 2 z) (- z 8) (- -2 x) (- (abs y) 5) (- (+ 2 (* 0.5 x)) z)))
(body p (shape (min plate wedge)))"#
            );
            let sdf = SdfField::from_ink_str(&src, "root.ink", Path::new("."), None).unwrap();
            assert_eq!(
                rises_off(&sdf, [0.286, 0., 2.143], 2., [0.5, 0., -1.]),
                connected,
                "{cut}"
            );
        }
    }

    #[test]
    fn scaled_field_preserves_positive_gaps() {
        for gap in ["0.0001", "0.0005", "0.0000000005"] {
            let src = format!(
                r#"(import "std")
(body p (shape (max (extrude-z (rect-2d 10 10) 0 16) (* 0.03125 (min (- z 12) (- (+ 12 {gap}) z))))))"#
            );
            let sdf = SdfField::from_ink_str(&src, "gap.ink", Path::new("."), None).unwrap();
            let (hits, unresolved) = support_column_crossings_checked(&sdf, 0., 0., 11.999, 12.002);
            assert_eq!(hits.len(), 2, "{gap}: {hits:?} {unresolved:?}");
            assert!(!hits[0].2 && hits[1].2);
        }
    }
}
