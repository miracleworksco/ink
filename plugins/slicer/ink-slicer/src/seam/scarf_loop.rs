//! Scarf-joint geometry for closed loops and open wall runs: ramp up, full-height body, overlap tail.

use super::ScarfConfig;
use crate::ops::{Event, Geometry, Job, ProcessConstraints, Section, xyz};
use crate::plan::{PathSegment, ToolPath};
use crate::profile::bead_cross_section_area_mm2;
use crate::program::{ScarfPhase, round4};

/// One piece of the loop parametrised by arc length.
#[derive(Clone, Copy)]
struct Piece {
    s0: f64,
    len: f64,
    area: f64,
    limits: ProcessConstraints,
    seg: usize,
}

/// One coalesced straight move inside a scarf ramp `[s_start, s_end]`, guaranteed long enough
/// that 5-decimal `E` rounding stays well inside local taper tolerances and ending cleanly on
/// the exact endpoint at `s_end`.
#[derive(Clone, Copy)]
struct RampStep {
    start_pt: [f64; 2],
    end_pt: [f64; 2],
    s_xy_a: f64,
    s_xy_b: f64,
    area: f64,
    limits: ProcessConstraints,
}

/// Point on `path` at cumulative arc length `s`.
fn point_on_pieces(pieces: &[Piece], path: &ToolPath, s: f64) -> [f64; 2] {
    for p in pieces {
        if s <= p.s0 + p.len + 1e-9 {
            return path.segments[p.seg].point_along((s - p.s0).clamp(0.0, p.len));
        }
    }
    let last = pieces.last().expect("non-empty pieces");
    path.segments[last.seg].end()
}

/// Collect non-zero extruding pieces and total arc length of `path`, or `None` if it contains a
/// travel move or has no extruding length.
fn collect_pieces(
    path: &ToolPath,
    lh: f64,
    limits: &[ProcessConstraints],
) -> Option<(Vec<Piece>, f64)> {
    let mut pieces = Vec::with_capacity(path.segments.len());
    let mut perim = 0.0;
    for (i, seg) in path.segments.iter().enumerate() {
        let width = match *seg {
            PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => width_mm,
            PathSegment::Travel { .. } => return None,
        };
        let len = seg.length_mm();
        if len <= 1e-9 {
            continue;
        }
        pieces.push(Piece {
            s0: perim,
            len,
            area: bead_cross_section_area_mm2(width, lh),
            limits: limits[i],
            seg: i,
        });
        perim += len;
    }
    (!pieces.is_empty()).then_some((pieces, perim))
}

/// Exact length-weighted average bead cross-section and minimum feed across arc range `[a, b]`.
fn range_area_and_feed(pieces: &[Piece], a: f64, b: f64) -> (f64, ProcessConstraints) {
    let mut area_sum = 0.0;
    let mut len_sum = 0.0;
    let mut limits = ProcessConstraints {
        speed_mm_s: f64::INFINITY,
        fan_min: 0,
        overhang_band: None,
        ..pieces[0].limits
    };
    for p in pieces {
        let lo = p.s0.max(a);
        let hi = (p.s0 + p.len).min(b);
        if hi > lo + 1e-12 {
            let dl = hi - lo;
            area_sum += dl * p.area;
            len_sum += dl;
            limits.speed_mm_s = limits.speed_mm_s.min(p.limits.speed_mm_s);
            limits.fan_min = limits.fan_min.max(p.limits.fan_min);
            limits.overhang_band = limits.overhang_band.max(p.limits.overhang_band);
        }
        if p.s0 >= b {
            break;
        }
    }
    if len_sum > 1e-12 {
        (area_sum / len_sum, limits)
    } else {
        (pieces[0].area, pieces[0].limits)
    }
}

/// Build the coalesced ramp moves across `[s_start, s_end]`. Returns empty if fewer than 2 valid
/// moves can be formed (in which case the caller falls back to a plain seam).
#[allow(clippy::too_many_arguments)]
fn build_ramp_steps_on_range(
    pieces: &[Piece],
    path: &ToolPath,
    s_start: f64,
    s_end: f64,
    cfg: &ScarfConfig,
    flow_ratio: f64,
    fil_area: f64,
) -> Vec<RampStep> {
    let scarf_len = s_end - s_start;
    if scarf_len <= 1e-6 {
        return Vec::new();
    }
    let start_pt = point_on_pieces(pieces, path, s_start);
    // Ensure at least 4 steps along short ramps (so `up_moves.len() >= 2` even if `step_mm` is large).
    let eff_step = cfg.step_mm.min(0.25 * scarf_len).max(0.02);

    // Minimum XY step so 5-decimal E rounding error (`0.5e-5 / e_full`) stays <= ~1.5%, far below
    // local taper/monotonicity limits, while staying <= 0.022 mm so corners stay within 0.016 mm.
    let min_area = pieces
        .iter()
        .filter(|p| p.s0 + p.len > s_start && p.s0 < s_end)
        .map(|p| p.area)
        .fold(f64::INFINITY, f64::min);
    let e_per_mm = (min_area * flow_ratio / fil_area).max(1e-9);
    let min_move_mm = (0.5e-5 / (0.015 * e_per_mm))
        .clamp(0.012, 0.022)
        .min(0.15 * scarf_len);

    // Collect raw sample waypoints `(s, pt)` over `[s_start, s_end]`.
    let mut raw: Vec<(f64, [f64; 2])> = Vec::new();
    for piece in pieces {
        let lo = piece.s0.max(s_start);
        let hi = (piece.s0 + piece.len).min(s_end);
        if hi <= lo + 1e-12 {
            continue;
        }
        let seg = &path.segments[piece.seg];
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
            let p = seg.point_along(s_b - piece.s0);
            raw.push((s_b, p));
        }
    }
    if raw.is_empty() {
        return Vec::new();
    }

    // Coalesce tiny sliver steps (< `min_move_mm` in rounded 4-decimal XY) so neither G-code
    // zero-length filtering nor 5-decimal E quantization can corrupt the ramp, always preserving
    // the exact terminal endpoint at `s_end`.
    let start_r = [round4(start_pt[0]), round4(start_pt[1])];
    let mut kept: Vec<(f64, [f64; 2])> = Vec::with_capacity(raw.len());
    let mut prev_r = start_r;
    let last_idx = raw.len() - 1;
    for (idx, &(s, pt)) in raw.iter().enumerate() {
        let rpt = [round4(pt[0]), round4(pt[1])];
        let d = (rpt[0] - prev_r[0]).hypot(rpt[1] - prev_r[1]);
        if idx < last_idx {
            if d < min_move_mm {
                continue;
            }
            kept.push((s, pt));
            prev_r = rpt;
        } else {
            // Terminal point at `s_end`: if too close to the penultimate waypoint, merge
            // backward by replacing the penultimate waypoint so the ramp still ends at `pt`.
            while !kept.is_empty() && (rpt[0] - prev_r[0]).hypot(rpt[1] - prev_r[1]) < min_move_mm {
                kept.pop();
                prev_r = kept
                    .last()
                    .map_or(start_r, |&(_, p)| [round4(p[0]), round4(p[1])]);
            }
            if (rpt[0] - prev_r[0]).hypot(rpt[1] - prev_r[1]) >= 1e-4 {
                kept.push((s, pt));
            }
        }
    }
    if kept.len() < 2 {
        return Vec::new();
    }

    // Parameterize steps by exact rounded XY chord length so Z rise and complementary taper
    // track real emitted nozzle motion with zero drift.
    let mut steps: Vec<RampStep> = Vec::with_capacity(kept.len());
    let mut prev_pt = start_pt;
    let mut prev_r = start_r;
    let mut prev_s = s_start;
    let mut s_xy = 0.0f64;
    for &(s, pt) in &kept {
        let rpt = [round4(pt[0]), round4(pt[1])];
        let d = (rpt[0] - prev_r[0]).hypot(rpt[1] - prev_r[1]);
        let (area, limits) = range_area_and_feed(pieces, prev_s, s);
        steps.push(RampStep {
            start_pt: prev_pt,
            end_pt: pt,
            s_xy_a: s_xy,
            s_xy_b: s_xy + d,
            area,
            limits,
        });
        s_xy += d;
        prev_pt = pt;
        prev_r = rpt;
        prev_s = s;
    }
    if s_xy <= 1e-6 {
        return Vec::new();
    }
    steps
}

/// A closed joint revisits its start. An open joint folds back at both ends.
/// Build both complements from the same chords, before any travel is routed.
pub(crate) fn scarf_path(
    job: &mut Job<'_>,
    path: &ToolPath,
    cfg: &ScarfConfig,
    limits: &[ProcessConstraints],
) -> bool {
    let (z, h) = (job.z, job.height);
    let Some((pieces, perim)) = collect_pieces(path, h, limits) else {
        return false;
    };
    let open = !path.closed;
    let len = cfg
        .scarf_length_mm
        .min(cfg.max_loop_fraction * perim)
        .min(if open { perim / 2. } else { perim });
    if len < cfg.min_scarf_length_mm.max(1e-3) {
        return false;
    }
    let steps =
        |a, b| build_ramp_steps_on_range(&pieces, path, a, b, cfg, job.flow_ratio, job.fil_area);
    let head = steps(0., len);
    let tail = open.then(|| steps(perim - len, perim));
    let end = tail.as_ref().unwrap_or(&head);
    if head.len() < 2 || end.len() < 2 {
        return false;
    }
    let pair = job.next_pair;
    job.next_pair += 1 + usize::from(open);
    job.events.push(Event::Scarf(ScarfPhase::Up {
        length: round4(len),
        open,
    }));
    let low = z - h * (1. - cfg.start_height_frac);
    let ramp =
        |job: &mut Job<'_>, steps: &[RampStep], pair, reverse: bool, falling: bool, climb: bool| {
            let total = steps.last().unwrap().s_xy_b;
            for k in 0..steps.len() {
                let s = steps[if reverse { steps.len() - 1 - k } else { k }];
                let a = s.s_xy_a / total;
                let b = s.s_xy_b / total;
                let (from, to, u, v) = if reverse {
                    (s.end_pt, s.start_pt, 1. - b, 1. - a)
                } else {
                    (s.start_pt, s.end_pt, a, b)
                };
                let height = |t| if climb { low + (z - low) * t } else { z };
                let fraction = if falling { [1. - u, 1. - v] } else { [u, v] };
                let width = crate::profile::bead_width_from_area(h, s.area);
                let mut limits = s.limits;
                limits.speed_mm_s = (limits.speed_mm_s * cfg.scarf_speed_frac)
                    .max(10.)
                    .min(limits.speed_mm_s);
                job.deposit(
                    Geometry::Line3(xyz(from, height(u)), xyz(to, height(v))),
                    Section::ComplementaryRamp {
                        pair,
                        full_area: s.area,
                        width,
                        fraction,
                    },
                    limits,
                );
            }
        };
    ramp(job, &head, pair, open, false, true);
    job.events.push(Event::Scarf(ScarfPhase::Body));
    if open {
        ramp(job, &head, pair, false, false, false);
    }
    for piece in &pieces {
        let seg = &path.segments[piece.seg];
        let lo = piece.s0.max(len);
        let hi = (piece.s0 + piece.len).min(if open { perim - len } else { perim });
        if hi <= lo + 1e-9 {
            continue;
        }
        let from = xyz(
            if lo == piece.s0 {
                seg.start()
            } else {
                seg.point_along(lo - piece.s0)
            },
            z,
        );
        let to = xyz(
            if hi == piece.s0 + piece.len {
                seg.end()
            } else {
                seg.point_along(hi - piece.s0)
            },
            z,
        );
        // A near-zero arc sweep can flip into a full circle after rounding.
        let geometry = match *seg {
            PathSegment::Arc { center, ccw, .. } if hi - lo > 0.05 => Geometry::ArcXY {
                from,
                to,
                center,
                ccw,
            },
            _ => Geometry::Line3(from, to),
        };
        job.deposit(
            geometry,
            Section::Fused {
                width: crate::profile::bead_width_from_area(h, piece.area),
                height: h,
            },
            piece.limits,
        );
    }
    if open {
        ramp(job, end, pair + 1, false, true, false);
    }
    job.events.push(Event::Scarf(ScarfPhase::Down));
    ramp(job, end, pair + usize::from(open), open, true, false);
    job.events.push(Event::Scarf(ScarfPhase::End));
    job.report.scarfed_loops += 1;
    job.report.scarfed_open_runs += usize::from(open);
    true
}
