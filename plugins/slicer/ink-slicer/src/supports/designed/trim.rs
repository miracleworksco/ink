//! Exact SDF breakaway trimming and overhang-interface promotion for designed support polylines.

use super::super::beads::ClearanceRule;
use super::super::config::{SupportConfig, SupportPath, SupportSource};
use super::super::targets::hyp;
use crate::nonplanar::column_crossings;
use crate::sdf::SdfField;

/// True when a designed support bead segment `a..b` satisfies exact SDF breakaway clearance
/// against `part_placed` (never welding into outer walls, honoring `z_contact_gap_mm` under
/// overhangs and `interface_xy_clearance_mm` from vertical walls).
#[allow(clippy::too_many_arguments)]
fn designed_segment_clears(
    part_placed: &SdfField,
    rule: &ClearanceRule,
    cfg: &SupportConfig,
    a: [f64; 2],
    b: [f64; 2],
    z_top: f64,
    lh: f64,
    width: f64,
) -> bool {
    // Check full volume clearance using `interface_xy_clearance_mm` outside overhang interface
    // zones and `z_contact_gap_mm` (with side-wall check) inside interface zones.
    if !rule.bead_clears_with_outer(
        part_placed,
        a,
        b,
        z_top,
        lh,
        width,
        cfg.interface_xy_clearance_mm,
    ) {
        return false;
    }
    // Even inside an interface zone with positive `z_contact_gap_mm` (e.g. 0.20 mm), keep
    // `interface_xy_clearance_mm` horizontally from vertical walls (using true horizontal
    // containment probing, immune to overhang-wall corner blind spots).
    if cfg.interface_xy_clearance_mm > cfg.z_contact_gap_mm + 1e-6
        && !ClearanceRule::horizontal_wall_clears(
            part_placed,
            a,
            b,
            z_top,
            lh,
            width,
            cfg.interface_xy_clearance_mm,
            None,
        )
    {
        return false;
    }
    true
}

/// True when a designed support segment sits within the top (or bottom) interface layers of the
/// part and should be promoted to `PathRole::SupportInterface`.
fn segment_is_part_interface(
    part_placed: &SdfField,
    cfg: &SupportConfig,
    a: [f64; 2],
    b: [f64; 2],
    z_top: f64,
    lh: f64,
) -> bool {
    let mx = 0.5 * (a[0] + b[0]);
    let my = 0.5 * (a[1] + b[1]);
    let top_reach = cfg.z_contact_gap_mm + cfg.interface_layers as f64 * lh + 0.05;
    if let Some((za, zb, _)) =
        column_crossings(part_placed, mx, my, z_top - 0.01, z_top + top_reach)
            .into_iter()
            .find(|cr| cr.2)
    {
        let zs = 0.5 * (za + zb);
        let (_, g) = part_placed.eval_grad([mx, my, zs]);
        let gn = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
        if gn > 1e-9 && -g[2] / gn > 0.5 {
            return true;
        }
    }
    if !cfg.build_plate_only {
        let z_bot = z_top - lh;
        let bot_reach = cfg.bottom_z_distance_mm + cfg.interface_layers as f64 * lh + 0.05;
        if z_bot > 0.05
            && let Some((za, zb, _)) = column_crossings(
                part_placed,
                mx,
                my,
                (z_bot - bot_reach).max(0.0),
                z_bot + 0.01,
            )
            .into_iter()
            .rfind(|cr| !cr.2)
        {
            let zs = 0.5 * (za + zb);
            let (_, g) = part_placed.eval_grad([mx, my, zs]);
            let gn = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
            if gn > 1e-9 && g[2] / gn > 0.5 {
                return true;
            }
        }
    }
    false
}

/// Trim a polyline (open or closed) against `part_placed` with exact SDF bisection at clearance
/// boundaries, splitting into interface vs non-interface `SupportPath`s.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_trimmed_polyline(
    out: &mut Vec<SupportPath>,
    part_placed: &SdfField,
    rule: &ClearanceRule,
    cfg: &SupportConfig,
    pts: &[[f64; 2]],
    closed: bool,
    z_top: f64,
    lh: f64,
    width: f64,
    force_interface: bool,
) {
    if pts.len() < 2 {
        return;
    }
    let mut seq: Vec<[f64; 2]> = pts.to_vec();
    if closed {
        seq.push(pts[0]);
    }
    let mut cur_pts: Vec<[f64; 2]> = Vec::new();
    let mut cur_if: Option<bool> = None;
    let mut any_dropped = false;

    let flush =
        |out: &mut Vec<SupportPath>, cur_pts: &mut Vec<[f64; 2]>, cur_if: &mut Option<bool>| {
            if cur_pts.len() >= 2 {
                let len: f64 = cur_pts.windows(2).map(|w| hyp(w[0], w[1])).sum();
                if len >= 0.15 {
                    out.push(SupportPath {
                        interface: cur_if.unwrap_or(false),
                        closed: false,
                        points: std::mem::take(cur_pts),
                        source: SupportSource::Designed,
                        width_mm: Some(width),
                    });
                } else {
                    cur_pts.clear();
                }
            } else {
                cur_pts.clear();
            }
            *cur_if = None;
        };

    for win in seq.windows(2) {
        let (a, b) = (win[0], win[1]);
        let len = hyp(a, b);
        if len < 1e-5 {
            continue;
        }
        let pieces = trim_segment_exact(part_placed, rule, cfg, a, b, z_top, lh, width);
        if pieces.len() != 1 || hyp(pieces[0].0, a) > 1e-4 || hyp(pieces[0].1, b) > 1e-4 {
            any_dropped = true;
        }
        for (pa, pb) in pieces {
            let is_if =
                force_interface || segment_is_part_interface(part_placed, cfg, pa, pb, z_top, lh);
            let contiguous = cur_pts.last().is_some_and(|&last| hyp(last, pa) < 1e-3);
            if cur_if != Some(is_if) || !contiguous {
                flush(out, &mut cur_pts, &mut cur_if);
                cur_if = Some(is_if);
                cur_pts.push(pa);
            }
            cur_pts.push(pb);
        }
    }

    if !any_dropped && closed && cur_pts.len() >= 3 {
        // Keep closed loops closed when completely intact and uniform role.
        if hyp(*cur_pts.first().unwrap(), *cur_pts.last().unwrap()) < 1e-3 {
            cur_pts.pop();
        }
        if cur_pts.len() >= 3 {
            out.push(SupportPath {
                interface: cur_if.unwrap_or(false),
                closed: true,
                points: cur_pts,
                source: SupportSource::Designed,
                width_mm: Some(width),
            });
            return;
        }
    }
    flush(out, &mut cur_pts, &mut cur_if);
}

/// Trim segment `a..b` against `part_placed`, subdividing and bisecting clearance boundaries to
/// `< 0.002 mm` precision so a designed fin drawn straight into a wall stops cleanly at the exact
/// breakaway clearance.
#[allow(clippy::too_many_arguments)]
fn trim_segment_exact(
    part_placed: &SdfField,
    rule: &ClearanceRule,
    cfg: &SupportConfig,
    a: [f64; 2],
    b: [f64; 2],
    z_top: f64,
    lh: f64,
    width: f64,
) -> Vec<([f64; 2], [f64; 2])> {
    if designed_segment_clears(part_placed, rule, cfg, a, b, z_top, lh, width) {
        return vec![(a, b)];
    }
    let len = hyp(a, b);
    let n = ((len / 0.4).ceil() as usize).clamp(1, 512);
    let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
    let ok = |t0: f64, t1: f64| {
        designed_segment_clears(part_placed, rule, cfg, at(t0), at(t1), z_top, lh, width)
    };
    let mut flags = Vec::with_capacity(n);
    for k in 0..n {
        let t0 = k as f64 / n as f64;
        let t1 = (k + 1) as f64 / n as f64;
        flags.push(ok(t0, t1));
    }
    let mut spans: Vec<(f64, f64)> = Vec::new();
    let mut k = 0;
    while k < n {
        if !flags[k] {
            k += 1;
            continue;
        }
        let start_k = k;
        while k < n && flags[k] {
            k += 1;
        }
        let end_k = k;
        let mut t_lo = start_k as f64 / n as f64;
        let mut t_hi = end_k as f64 / n as f64;
        // Refine lower boundary into the preceding blocked cell.
        if start_k > 0 {
            let mut bad = (start_k - 1) as f64 / n as f64;
            let mut good = t_lo;
            for _ in 0..8 {
                let mid = 0.5 * (bad + good);
                if ok(mid, t_hi.min(good + 0.05 / len.max(1e-6))) {
                    good = mid;
                } else {
                    bad = mid;
                }
            }
            t_lo = good;
        }
        // Refine upper boundary into the following blocked cell.
        if end_k < n {
            let mut good = t_hi;
            let mut bad = (end_k + 1) as f64 / n as f64;
            for _ in 0..8 {
                let mid = 0.5 * (good + bad);
                if ok(t_lo.max(good - 0.05 / len.max(1e-6)), mid) {
                    good = mid;
                } else {
                    bad = mid;
                }
            }
            t_hi = good;
        }
        if (t_hi - t_lo) * len >= 0.12 && ok(t_lo, t_hi) {
            spans.push((t_lo, t_hi));
        }
    }
    spans.into_iter().map(|(u, v)| (at(u), at(v))).collect()
}
