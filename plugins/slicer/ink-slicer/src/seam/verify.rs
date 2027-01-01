//! Independent scarf verification parsed back from G-code text.

use super::ScarfConfig;
use crate::contour::hypot2;
use crate::plan::{PathRole, PathSegment, PrintPlan, ToolPath};
use crate::profile::bead_cross_section_area_mm2;
use crate::program::reader::{Control, Event, Program};
use crate::program::round4;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Independent scarf verification parsed back from G-code text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScarfVerification {
    pub scarf_count: usize,
    /// Independently expected eligible scarf seams on the plan (populated when verified with a
    /// [`ScarfConfig`] or when a non-empty plan produces zero seams).
    #[serde(default)]
    pub expected_scarf_count: usize,
    /// Eligible planned paths that had no completed, verified scarf seam in G-code.
    #[serde(default)]
    pub missing_scarf_count: usize,
    /// Open `OuterWall` / `HoleOuterWall` runs verified with dual-end scarf ramps (counted in `scarf_count`).
    #[serde(default)]
    pub open_scarf_count: usize,
    /// Largest `|E_up + E_down - (E/len)_full * L| / ((E/len)_full * L)` over all scarfs,
    /// where `(E/len)_full` is the loop's own full-flow linear extrusion measured from the
    /// same G-code.
    pub max_volume_rel_error: f64,
    pub mean_volume_rel_error: f64,
    /// Every ramp rises monotonically, starts no lower than one layer below, ends at the
    /// layer height, follows strict `UP -> BODY -> DOWN -> END` framing, and covers every
    /// expected eligible path.
    pub z_ramps_ok: bool,
    pub min_ramp_start_drop_mm: f64,
    pub max_ramp_start_drop_mm: f64,
    pub flow_violations: usize,
    pub max_observed_flow_mm3_s: f64,
    pub ramp_moves: usize,
    pub total_e_mm: f64,
}

/// Parse scarf G-code and verify volume conservation, Z ramps, local complementary taper, and
/// flow limits against `plan` without trusting comment metadata alone.
pub fn verify_scarf_gcode(gcode: &str, plan: &PrintPlan) -> ScarfVerification {
    verify_scarf_trace(&crate::program::reader::parse_program(gcode), plan)
}

/// Parse scarf G-code and verify every eligible planned path under `cfg` has a complete,
/// volume-conserving, monotonically ramped scarf seam.
pub fn verify_scarf_gcode_with_config(
    gcode: &str,
    plan: &PrintPlan,
    cfg: &ScarfConfig,
) -> ScarfVerification {
    verify_scarf_trace_with_config(&crate::program::reader::parse_program(gcode), plan, cfg)
}

pub fn verify_scarf_trace(trace: &Program, plan: &PrintPlan) -> ScarfVerification {
    verify_scarf_inner(trace, plan, None)
}

pub fn verify_scarf_trace_with_config(
    trace: &Program,
    plan: &PrintPlan,
    cfg: &ScarfConfig,
) -> ScarfVerification {
    verify_scarf_inner(trace, plan, Some(cfg))
}

/// Independently determine whether `path` on layer `layer_idx` is eligible for a scarf seam
/// under `cfg`, allowing legitimate short-path fallbacks when the clamped ramp length is below
/// `min_scarf_length_mm` or cannot form at least two distinct rounded ramp steps.
fn path_expects_scarf(
    path: &ToolPath,
    layer_idx: usize,
    nonplanar_trimmed: bool,
    lh: f64,
    cfg: &ScarfConfig,
    flow_ratio: f64,
    fil_area: f64,
) -> bool {
    if !cfg.applies_to(path, layer_idx) || (!path.closed && nonplanar_trimmed) {
        return false;
    }
    let mut pieces: Vec<(f64, f64, f64, usize)> = Vec::with_capacity(path.segments.len());
    let mut perim = 0.0;
    for (i, seg) in path.segments.iter().enumerate() {
        let width = match *seg {
            PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => width_mm,
            PathSegment::Travel { .. } => return false,
        };
        let len = seg.length_mm();
        if len <= 1e-9 {
            continue;
        }
        pieces.push((perim, len, bead_cross_section_area_mm2(width, lh), i));
        perim += len;
    }
    if pieces.is_empty() {
        return false;
    }
    let open = !path.closed;
    let scarf_len = cfg
        .scarf_length_mm
        .min(cfg.max_loop_fraction * perim)
        .min(if open { perim / 2.0 } else { perim });
    if scarf_len < cfg.min_scarf_length_mm.max(1e-3) {
        return false;
    }

    let range_has_two_steps = |s_start: f64, s_end: f64| -> bool {
        let rlen = s_end - s_start;
        if rlen <= 1e-6 {
            return false;
        }
        let point_at = |s: f64| -> [f64; 2] {
            for &(s0, len, _, seg_i) in &pieces {
                if s <= s0 + len + 1e-9 {
                    return path.segments[seg_i].point_along((s - s0).clamp(0.0, len));
                }
            }
            let &(_, _, _, seg_i) = pieces.last().unwrap();
            path.segments[seg_i].end()
        };
        let eff_step = cfg.step_mm.min(0.25 * rlen).max(0.02);
        let min_area = pieces
            .iter()
            .filter(|&&(s0, len, _, _)| s0 + len > s_start && s0 < s_end)
            .map(|&(_, _, area, _)| area)
            .fold(f64::INFINITY, f64::min);
        let e_per_mm = (min_area * flow_ratio / fil_area).max(1e-9);
        let min_move_mm = (0.5e-5 / (0.015 * e_per_mm))
            .clamp(0.012, 0.022)
            .min(0.15 * rlen);
        let mut raw: Vec<[f64; 2]> = Vec::new();
        for &(s0, len, _, seg_i) in &pieces {
            let lo = s0.max(s_start);
            let hi = (s0 + len).min(s_end);
            if hi <= lo + 1e-12 {
                continue;
            }
            let seg = &path.segments[seg_i];
            let mut step = eff_step;
            if let PathSegment::Arc { radius_mm, .. } = *seg
                && radius_mm > cfg.arc_chord_tol_mm
            {
                let theta = 2.0
                    * (1.0 - cfg.arc_chord_tol_mm / radius_mm)
                        .clamp(-1.0, 1.0)
                        .acos();
                step = step.min(theta * radius_mm).max(min_move_mm);
            }
            let n = ((hi - lo) / step).ceil().max(1.0) as usize;
            for k in 0..n {
                let s_b = lo + (hi - lo) * ((k + 1) as f64 / n as f64);
                raw.push(seg.point_along(s_b - s0));
            }
        }
        if raw.is_empty() {
            return false;
        }
        let start_pt = point_at(s_start);
        let start_r = [round4(start_pt[0]), round4(start_pt[1])];
        let mut kept: Vec<[f64; 2]> = Vec::with_capacity(raw.len());
        let mut prev_r = start_r;
        let last_idx = raw.len() - 1;
        for (idx, &pt) in raw.iter().enumerate() {
            let rpt = [round4(pt[0]), round4(pt[1])];
            let d = (rpt[0] - prev_r[0]).hypot(rpt[1] - prev_r[1]);
            if idx < last_idx {
                if d < min_move_mm {
                    continue;
                }
                kept.push(rpt);
                prev_r = rpt;
            } else {
                while !kept.is_empty()
                    && (rpt[0] - prev_r[0]).hypot(rpt[1] - prev_r[1]) < min_move_mm
                {
                    kept.pop();
                    prev_r = kept.last().copied().unwrap_or(start_r);
                }
                if (rpt[0] - prev_r[0]).hypot(rpt[1] - prev_r[1]) >= 1e-4 {
                    kept.push(rpt);
                }
            }
        }
        kept.len() >= 2
    };

    range_has_two_steps(0.0, scarf_len)
        && (!open || range_has_two_steps(perim - scarf_len, perim))
}

fn expected_scarf_paths(plan: &PrintPlan, cfg: &ScarfConfig) -> HashSet<(usize, usize)> {
    let fil = plan.material.filament_area_mm2();
    let flow_ratio = plan.motion_quality.filament_flow_ratio;
    let mut out = HashSet::new();
    for layer in &plan.layers {
        for (path_idx, path) in layer.paths.iter().enumerate() {
            if path_expects_scarf(
                path,
                layer.index,
                layer.nonplanar_trimmed,
                layer.layer_height_mm,
                cfg,
                flow_ratio,
                fil,
            ) {
                out.insert((layer.index, path_idx));
            }
        }
    }
    out
}

fn verify_scarf_inner(
    trace: &Program,
    plan: &PrintPlan,
    cfg: Option<&ScarfConfig>,
) -> ScarfVerification {
    #[derive(PartialEq, Clone, Copy)]
    enum Phase {
        None,
        Up,
        Body,
        Down,
    }
    let q_max = plan.machine.max_volumetric_flow_mm3_s;
    let fil = plan.material.filament_area_mm2();
    // Commanded filament is the geometric bead volume times the flow ratio.
    let flow_ratio = plan.motion_quality.filament_flow_ratio;
    let default_lh = plan.settings.layer_height_mm;
    let mut v = ScarfVerification {
        z_ramps_ok: true,
        min_ramp_start_drop_mm: f64::INFINITY,
        ..Default::default()
    };
    let (mut x, mut y, mut z) = (0.0f64, 0.0f64, 0.0f64);
    let mut layer_z = 0.0f64;
    let mut layer_idx: Option<usize> = None;
    let mut layer_lh = default_lh;
    let mut phase = Phase::None;
    let (mut e_up, mut l_up, mut e_down, mut l_down, mut e_body, mut l_body) =
        (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let mut up_moves: Vec<(f64, f64)> = Vec::new();
    let mut body_moves: Vec<(f64, f64)> = Vec::new();
    let mut down_moves: Vec<(f64, f64)> = Vec::new();
    let mut scarf_is_open = false;
    let mut scarf_start_xy: Option<[f64; 2]> = None;
    let mut scarf_body_start_xy: Option<[f64; 2]> = None;
    let mut ramp_prev_z = 0.0f64;
    let mut ramp_start_z: Option<f64> = None;
    let mut ramp_first_dep_z: Option<f64> = None;
    let mut ramp_last_dep_z: Option<f64> = None;
    let mut ramp_dep_dz = 0.0f64;
    let mut err_sum = 0.0;
    let mut completed_paths: HashSet<(usize, usize)> = HashSet::new();

    // Locate the matching unclaimed closed or open OuterWall/HoleOuterWall path on
    // `plan.layers[li]` so every overlap move is checked against its exact planned local bead
    // cross-section and each planned path can only be credited once.
    let match_planned_path = |li: usize,
                              start_xy: [f64; 2],
                              closed: bool,
                              claimed: &HashSet<(usize, usize)>|
     -> Option<(usize, &ToolPath)> {
        let layer = plan.layers.get(li)?;
        let (idx, path) = layer
            .paths
            .iter()
            .enumerate()
            .filter(|&(pi, p)| {
                !claimed.contains(&(li, pi))
                    && p.closed == closed
                    && matches!(p.role, PathRole::OuterWall | PathRole::HoleOuterWall)
                    && !p.segments.is_empty()
            })
            .min_by(|(_, a), (_, b)| {
                let da = hypot2(a.segments[0].start(), start_xy);
                let db = hypot2(b.segments[0].start(), start_xy);
                da.total_cmp(&db)
            })?;
        (hypot2(path.segments[0].start(), start_xy) <= 0.05).then_some((idx, path))
    };
    let planned_e_on_range = |path: &ToolPath, a: f64, b: f64, lh: f64| -> f64 {
        let mut s = 0.0f64;
        let mut total_e = 0.0;
        for seg in &path.segments {
            let len = seg.length_mm();
            let lo = s.max(a);
            let hi = (s + len).min(b);
            if hi > lo + 1e-12 {
                let width = match *seg {
                    PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => {
                        width_mm
                    }
                    PathSegment::Travel { .. } => 0.0,
                };
                total_e += (hi - lo) * bead_cross_section_area_mm2(width, lh) * flow_ratio / fil;
            }
            s += len;
            if s >= b {
                break;
            }
        }
        total_e
    };

    if !trace.rejected.is_empty() {
        v.z_ramps_ok = false;
    }
    for (n, event) in trace.events() {
        if trace.in_skin(n) {
            continue;
        }
        if let Event::Control(Control::Comment(c)) = &event {
            if let Some(rest) = c.strip_prefix("LAYER:") {
                if phase != Phase::None {
                    v.z_ramps_ok = false;
                    phase = Phase::None;
                }
                let mut toks = rest.split_whitespace();
                let parsed_idx = toks.next().and_then(|t| t.parse::<usize>().ok());
                let parsed_z = toks
                    .find_map(|t| t.strip_prefix("Z:"))
                    .and_then(|t| t.parse::<f64>().ok());
                layer_idx = parsed_idx;
                if let Some(li) = parsed_idx
                    && let Some(pl) = plan.layers.get(li)
                {
                    layer_z = pl.z_gcode_mm;
                    layer_lh = pl.layer_height_mm;
                    if let Some(zz) = parsed_z
                        && (zz - pl.z_gcode_mm).abs() > 1e-4
                    {
                        v.z_ramps_ok = false;
                    }
                } else {
                    if let Some(zz) = parsed_z {
                        layer_z = zz;
                    }
                    layer_lh = default_lh;
                    v.z_ramps_ok = false;
                }
            } else if c.starts_with("ROLE:") || c == "END GCODE" {
                if phase != Phase::None {
                    v.z_ramps_ok = false;
                    phase = Phase::None;
                }
            } else if c.starts_with("SCARF_UP") {
                if phase != Phase::None {
                    v.z_ramps_ok = false;
                }
                phase = Phase::Up;
                scarf_is_open = c.split_whitespace().any(|t| t == "OPEN");
                (e_up, l_up, e_down, l_down, e_body, l_body) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                up_moves.clear();
                body_moves.clear();
                down_moves.clear();
                scarf_start_xy = Some([x, y]);
                scarf_body_start_xy = None;
                ramp_prev_z = f64::NEG_INFINITY;
                ramp_start_z = None;
                ramp_first_dep_z = None;
                ramp_last_dep_z = None;
                ramp_dep_dz = 0.0;
            } else if c.starts_with("SCARF_BODY") {
                if phase != Phase::Up {
                    v.z_ramps_ok = false;
                }
                let min_drop = (0.05 * layer_lh).max(1e-3);
                match (ramp_start_z, ramp_first_dep_z, ramp_last_dep_z) {
                    (Some(z0), Some(z_first_dep), Some(z_last_dep)) => {
                        let drop = layer_z - z0;
                        v.min_ramp_start_drop_mm = v.min_ramp_start_drop_mm.min(drop);
                        v.max_ramp_start_drop_mm = v.max_ramp_start_drop_mm.max(drop);
                        if drop < min_drop || drop > layer_lh + 1e-4 {
                            v.z_ramps_ok = false;
                        }
                        // All Z rise from z0 to layer_z must occur during depositing moves (never
                        // via Z-only lifts between flat moves), and the final depositing move must
                        // reach nominal layer Z.
                        if (z_last_dep - layer_z).abs() > 1e-4
                            || z_last_dep - z0 < min_drop
                            || z_last_dep - z_first_dep <= 1e-4
                            || ramp_dep_dz < min_drop
                            || (ramp_dep_dz - drop).abs() > 1e-3
                            || up_moves.len() < 2
                        {
                            v.z_ramps_ok = false;
                        }
                    }
                    _ => {
                        v.z_ramps_ok = false;
                    }
                }
                if (z - layer_z).abs() > 1e-4 {
                    v.z_ramps_ok = false;
                }
                scarf_body_start_xy = Some([x, y]);
                phase = Phase::Body;
            } else if c.starts_with("SCARF_DOWN") {
                if phase != Phase::Body {
                    v.z_ramps_ok = false;
                }
                phase = Phase::Down;
            } else if c.starts_with("SCARF_END") {
                if phase != Phase::Down {
                    v.z_ramps_ok = false;
                    phase = Phase::None;
                    continue;
                }
                if scarf_is_open {
                    let matched_open =
                        layer_idx
                            .zip(scarf_body_start_xy)
                            .and_then(|(li, start_xy)| {
                                match_planned_path(li, start_xy, false, &completed_paths)
                                    .map(|(pi, p)| (li, pi, p))
                            });
                    if up_moves.len() < 2
                        || down_moves.len() < 2
                        || l_up <= 1e-6
                        || l_down <= 1e-6
                        || (l_down - l_up).abs() > 1e-3 * l_up.max(1.0)
                    {
                        v.z_ramps_ok = false;
                    }
                    if let Some((li, pi, path)) = matched_open {
                        completed_paths.insert((li, pi));
                        let perim: f64 = path.segments.iter().map(|s| s.length_mm()).sum();
                        // Verify UP (walking backward `l_up -> 0`, flow rising `0 -> 1`).
                        let mut s_walk = 0.0;
                        let mut prev_frac = -1.0f64;
                        for &(ml, me) in &up_moves {
                            let p_a = (l_up - s_walk - ml).clamp(0.0, perim);
                            let p_b = (l_up - s_walk).clamp(0.0, perim);
                            let e_full = planned_e_on_range(path, p_a, p_b, layer_lh);
                            if e_full > 1e-6 {
                                let frac = me / e_full;
                                let target = (s_walk + 0.5 * ml) / l_up.max(1e-6);
                                if (frac - target).abs() > 0.12 || frac < prev_frac - 0.05 {
                                    v.z_ramps_ok = false;
                                }
                                prev_frac = frac;
                            }
                            s_walk += ml;
                        }
                        // Verify BODY prefix (`0 -> l_up`, flow rising `0 -> 1`) and suffix
                        // (`l_body - l_down -> l_body`, flow falling `1 -> 0`).
                        let mut s_b = 0.0;
                        let mut e_body_in = 0.0;
                        let mut e_body_out = 0.0;
                        let mut prev_in = -1.0f64;
                        let mut prev_out = 2.0f64;
                        let mut s_out = 0.0;
                        let out_start = (l_body - l_down).max(0.0);
                        for &(ml, me) in &body_moves {
                            let s_mid = s_b + 0.5 * ml;
                            if s_mid < l_up - 1e-4 {
                                e_body_in += me;
                                let e_full = planned_e_on_range(
                                    path,
                                    s_b.clamp(0.0, perim),
                                    (s_b + ml).clamp(0.0, perim),
                                    layer_lh,
                                );
                                if e_full > 1e-6 {
                                    let frac = me / e_full;
                                    let target = s_mid / l_up.max(1e-6);
                                    if (frac - target).abs() > 0.12 || frac < prev_in - 0.05 {
                                        v.z_ramps_ok = false;
                                    }
                                    prev_in = frac;
                                }
                            } else if s_mid > out_start + 1e-4 {
                                e_body_out += me;
                                let p_a = (perim - l_down + s_out).clamp(0.0, perim);
                                let p_b = (perim - l_down + s_out + ml).clamp(0.0, perim);
                                let e_full = planned_e_on_range(path, p_a, p_b, layer_lh);
                                if e_full > 1e-6 {
                                    let frac = me / e_full;
                                    let target = 1.0 - (s_out + 0.5 * ml) / l_down.max(1e-6);
                                    if (frac - target).abs() > 0.12 || frac > prev_out + 0.05 {
                                        v.z_ramps_ok = false;
                                    }
                                    prev_out = frac;
                                }
                                s_out += ml;
                            }
                            s_b += ml;
                        }
                        // Verify DOWN (walking backward `perim -> perim - l_down`, flow falling `1 -> 0`).
                        let mut s_walk = 0.0;
                        let mut prev_frac = 2.0f64;
                        for &(ml, me) in &down_moves {
                            let p_a = (perim - s_walk - ml).clamp(0.0, perim);
                            let p_b = (perim - s_walk).clamp(0.0, perim);
                            let e_full = planned_e_on_range(path, p_a, p_b, layer_lh);
                            if e_full > 1e-6 {
                                let frac = me / e_full;
                                let target = 1.0 - (s_walk + 0.5 * ml) / l_down.max(1e-6);
                                if (frac - target).abs() > 0.12 || frac > prev_frac + 0.05 {
                                    v.z_ramps_ok = false;
                                }
                                prev_frac = frac;
                            }
                            s_walk += ml;
                        }
                        let exp_start = planned_e_on_range(path, 0.0, l_up.min(perim), layer_lh);
                        let exp_end =
                            planned_e_on_range(path, (perim - l_down).max(0.0), perim, layer_lh);
                        let exp_total = planned_e_on_range(path, 0.0, perim, layer_lh);
                        if exp_start > 1e-9 && exp_end > 1e-9 && exp_total > 1e-9 {
                            let err_start = ((e_up + e_body_in) - exp_start).abs() / exp_start;
                            let err_end = ((e_body_out + e_down) - exp_end).abs() / exp_end;
                            let err_total =
                                ((e_up + e_body + e_down) - exp_total).abs() / exp_total;
                            let err = err_start.max(err_end).max(err_total);
                            v.max_volume_rel_error = v.max_volume_rel_error.max(err);
                            err_sum += err;
                        } else {
                            v.z_ramps_ok = false;
                        }
                    } else {
                        v.z_ramps_ok = false;
                    }
                    v.scarf_count += 1;
                    v.open_scarf_count += 1;
                    phase = Phase::None;
                } else {
                    let matched_loop = layer_idx.zip(scarf_start_xy).and_then(|(li, start_xy)| {
                        match_planned_path(li, start_xy, true, &completed_paths)
                            .map(|(pi, p)| (li, pi, p))
                    });
                    if let Some((li, pi, _)) = matched_loop {
                        completed_paths.insert((li, pi));
                    } else {
                        v.z_ramps_ok = false;
                    }
                    let body_lin = if l_body > 1e-6 { e_body / l_body } else { 0.0 };
                    let full_e_on = |a: f64, b: f64| -> f64 {
                        match matched_loop {
                            Some((_, _, p)) => planned_e_on_range(p, a, b, layer_lh),
                            None => body_lin * (b - a),
                        }
                    };
                    let expected = full_e_on(0.0, l_up);
                    if expected > 1e-9 {
                        let err = ((e_up + e_down) - expected).abs() / expected;
                        v.max_volume_rel_error = v.max_volume_rel_error.max(err);
                        err_sum += err;
                    } else {
                        v.z_ramps_ok = false;
                    }
                    // Verify local complementary taper directly against planned local bead area:
                    // normalize each UP/DOWN move by its exact planned full-flow E on [s_a, s_b],
                    // so variable-width loops pass while any uneven redistribution fails.
                    if up_moves.len() < 2 || down_moves.len() < 2 || l_up <= 1e-6 {
                        v.z_ramps_ok = false;
                    } else {
                        let mut s = 0.0;
                        let mut prev_frac = -1.0f64;
                        for &(ml, me) in &up_moves {
                            let e_full = full_e_on(s, s + ml);
                            if e_full > 1e-6 {
                                let frac = me / e_full;
                                let target = (s + 0.5 * ml) / l_up;
                                if (frac - target).abs() > 0.12 || frac < prev_frac - 0.05 {
                                    v.z_ramps_ok = false;
                                }
                                prev_frac = frac;
                            }
                            s += ml;
                        }
                        let mut s = 0.0;
                        let mut prev_frac = 2.0f64;
                        for &(ml, me) in &down_moves {
                            let e_full = full_e_on(s, s + ml);
                            if e_full > 1e-6 {
                                let frac = me / e_full;
                                let target = 1.0 - (s + 0.5 * ml) / l_down.max(1e-6);
                                if (frac - target).abs() > 0.12 || frac > prev_frac + 0.05 {
                                    v.z_ramps_ok = false;
                                }
                                prev_frac = frac;
                            }
                            s += ml;
                        }
                    }
                    if (l_down - l_up).abs() > 1e-3 * l_up.max(1.0) {
                        v.z_ramps_ok = false;
                    }
                    v.scarf_count += 1;
                    phase = Phase::None;
                }
            }
            continue;
        }
        let Event::Motion(m) = event else {
            continue;
        };
        let [nx, ny, nz] = m.to;
        let has_xy = m.x_word || m.y_word;
        let de = m.e;
        let feed = m.feed_mm_min;
        let len = if m.arc.is_some() {
            m.length()
        } else {
            (nx - x).hypot(ny - y)
        };
        // Inside a ramp every XY move is part of the scarf zone, including one whose E rounds
        // to zero where the taper's flow is near zero: it is still nozzle travel through the
        // overlap, so it counts toward the zone's length and its zero flow must match the taper.
        // An open run's body starts and ends with its own `0 -> 1` / `1 -> 0` tapers, whose
        // outermost moves round dry the same way: skipping them would shift every later body
        // move along the planned path, which on variable-width (Arachne) beads compares each
        // move against the wrong stretch of bead.
        let in_ramp =
            matches!(phase, Phase::Up | Phase::Down) || (phase == Phase::Body && scarf_is_open);
        if !m.rapid && has_xy && in_ramp && de < 0.0 {
            v.z_ramps_ok = false;
        }
        if !m.rapid && has_xy && (de > 0.0 || (in_ramp && de == 0.0)) {
            v.total_e_mm += de;
            if len > 1e-6 {
                let q = (feed / 60.0) * de * fil / len;
                v.max_observed_flow_mm3_s = v.max_observed_flow_mm3_s.max(q);
                if q > q_max * 1.001 {
                    v.flow_violations += 1;
                }
            }
            match phase {
                Phase::Up => {
                    e_up += de;
                    l_up += len;
                    up_moves.push((len, de));
                    v.ramp_moves += 1;
                    if ramp_first_dep_z.is_none() {
                        ramp_first_dep_z = Some(nz);
                    }
                    ramp_last_dep_z = Some(nz);
                    if nz < z - 1e-9 || nz < ramp_prev_z - 1e-9 {
                        v.z_ramps_ok = false;
                    } else {
                        ramp_dep_dz += (nz - z).max(0.0);
                    }
                    ramp_prev_z = nz;
                }
                Phase::Body => {
                    e_body += de;
                    l_body += len;
                    body_moves.push((len, de));
                }
                Phase::Down => {
                    e_down += de;
                    l_down += len;
                    down_moves.push((len, de));
                    v.ramp_moves += 1;
                    if (nz - layer_z).abs() > 1e-4 {
                        v.z_ramps_ok = false;
                    }
                }
                Phase::None => {}
            }
        } else if !m.rapid
            && m.arc.is_none()
            && !has_xy
            && phase == Phase::Up
            && ramp_start_z.is_none()
        {
            ramp_start_z = Some(nz);
            ramp_prev_z = nz;
        }
        x = nx;
        y = ny;
        z = nz;
    }

    // EOF while inside an unfinished scarf seam (missing BODY/DOWN/END) is a hard failure.
    if phase != Phase::None {
        v.z_ramps_ok = false;
    }

    if let Some(cfg) = cfg {
        let expected = expected_scarf_paths(plan, cfg);
        v.expected_scarf_count = expected.len();
        v.missing_scarf_count = expected
            .iter()
            .filter(|id| !completed_paths.contains(*id))
            .count();
        if v.missing_scarf_count > 0 {
            v.z_ramps_ok = false;
        }
    } else if v.scarf_count == 0 {
        let expected = expected_scarf_paths(plan, &ScarfConfig::default());
        if !expected.is_empty() {
            v.expected_scarf_count = expected.len();
            v.missing_scarf_count = expected.len();
            v.z_ramps_ok = false;
        }
    }

    if v.scarf_count > 0 {
        v.mean_volume_rel_error = err_sum / v.scarf_count as f64;
    } else {
        v.min_ramp_start_drop_mm = 0.0;
    }
    v
}
