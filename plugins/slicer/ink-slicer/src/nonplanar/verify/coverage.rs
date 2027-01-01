//! Coverage of the printable footprint, surface error and the fit of the skin on the planar
//! beads under it, measured tile by tile.

use super::super::config::Substrate;
use super::super::footprint::skin_footprint_with_checker;
use super::super::height_field::{HeightField, PlanarBeadGrid, VERIFY_TILE_SPAN_MM};
use super::super::scan::{UnresolvedScanInterval, bead_width_from_area, top_surface_z};
use super::super::skin::support_beads_of_plan;
use super::super::{Move, MoveRole, bead_height_from_area};
use super::{Reread, is_leveling, is_skin};
use crate::error::Result;
use crate::program::reader::parse_program;
use crate::toolhead::ClearanceChecker;
use rayon::prelude::*;
use std::collections::HashMap;

#[inline]
fn is_support(m: &Move) -> bool {
    matches!(m.role, MoveRole::Support | MoveRole::SupportInterface)
}

/// What [`cover`] measured over the printable footprint.
pub(super) struct Coverage {
    pub(super) footprint_cells: usize,
    pub(super) uncovered_cells: usize,
    pub(super) uncovered_bbox_mm: Option<([f64; 2], [f64; 2])>,
    pub(super) stray_skin_cells: usize,
    pub(super) surface_cells: usize,
    pub(super) max_err: f64,
    pub(super) mean_err: f64,
    pub(super) rms_err: f64,
    /// Max, mean and rms surface error of the planar baseline, when given.
    pub(super) planar: Option<(f64, f64, f64)>,
    pub(super) substrate_mean_misfit_mm: f64,
    pub(super) substrate_max_misfit_mm: f64,
    pub(super) substrate_mismatch_moves: usize,
    pub(super) finish_support_mismatch_moves: usize,
    /// Part-resting support beads whose planar part deck beneath them was trimmed away or missing.
    pub(super) unbacked_part_resting_supports: usize,
    pub(super) unresolved_scan_intervals: Vec<UnresolvedScanInterval>,
}

/// Recompute the printable footprint and measure, tile by tile, how the program covers it, how
/// close its as-printed top comes to the exact surface and how its skin sits on the planar beads.
pub(super) fn cover(
    cx: &Reread,
    (blo, bhi): ([f64; 3], [f64; 3]),
    planar_baseline_gcode: Option<&str>,
    substrate: &Substrate,
    in_bed: &impl Fn([f64; 3]) -> bool,
    layer_height_at: &(impl Fn(f64) -> f64 + Sync),
) -> Result<Coverage> {
    let Reread {
        placed,
        plan,
        toolhead,
        cfg,
        r,
        moves,
        pass_start,
        level_offset,
        fil_area,
        flow_ratio,
        ..
    } = *cx;
    let pass = &moves[pass_start..];
    let two_pass = level_offset > 0.0;

    // What must be covered: the printable footprint, recomputed from the SDF, the toolhead, and
    // the planned support obstacles in `plan` — NEVER from untrusted G-code `; ROLE:Support`
    // moves, so forged support beads in G-code can never shrink the required skin footprint.
    // (Actual G-code support beads are independently swept as collision obstacles in `clearance.rs`.)
    let (planned_support_beads, max_support_z) = support_beads_of_plan(plan, cfg);
    let footprint_checker = ClearanceChecker::new(toolhead, placed, cfg.obstacle_height(plan))?
        .with_deposited_beads(planned_support_beads);
    let footprint = skin_footprint_with_checker(
        placed,
        plan,
        toolhead,
        cfg,
        r,
        &footprint_checker,
        max_support_z,
    )?;
    let wanted: Vec<Vec<[f64; 3]>> = (0..footprint.nv)
        .flat_map(|j| {
            let fp = &footprint;
            fp.runs[j]
                .iter()
                .map(move |&(a, b)| (a..=b).map(|i| fp.point(j, i)).collect())
        })
        .collect();
    let skin_ends = || {
        pass.iter()
            .filter(|m| is_skin(m))
            .flat_map(|m| [m.from, m.to])
    };
    let extent = |a: usize, pick: fn(f64, f64) -> f64, init: f64| {
        wanted
            .iter()
            .flatten()
            .copied()
            .chain(skin_ends())
            .fold(init, |acc, p| pick(acc, p[a]))
    };
    // The skin cannot lie outside the part, whatever the text says.
    let clip_lo = [
        (extent(0, f64::min, f64::INFINITY) - 1.0).max(blo[0] - 2.0),
        (extent(1, f64::min, f64::INFINITY) - 1.0).max(blo[1] - 2.0),
    ];
    let clip_hi = [
        (extent(0, f64::max, f64::NEG_INFINITY) + 1.0).min(bhi[0] + 2.0),
        (extent(1, f64::max, f64::NEG_INFINITY) + 1.0).min(bhi[1] + 2.0),
    ];
    let (clip_lo, clip_hi) = if clip_hi[0] > clip_lo[0] && clip_hi[1] > clip_lo[1] {
        (clip_lo, clip_hi)
    } else {
        ([blo[0], blo[1]], [bhi[0], bhi[1]])
    };
    // Beads more than a millimetre under the lowest skin bead cannot be the top of anything.
    let z_floor = wanted
        .iter()
        .flatten()
        .copied()
        .chain(skin_ends())
        .map(|p| p[2])
        .fold(f64::INFINITY, f64::min)
        - 1.0;
    let z_floor = if z_floor.is_finite() { z_floor } else { 0.0 };
    let planar_baseline_moves: Option<Vec<Move>> = planar_baseline_gcode.map(|text| {
        parse_program(text)
            .moves
            .into_iter()
            .filter(|m| !is_support(m))
            .collect()
    });
    // Exclude support beads from part-surface height fields and planar substrate lookups so
    // support structures near or overhanging a curved roof never corrupt surface error or
    // masquerade as planar part substrate beneath the skin.
    let planar_part_moves: Vec<Move> = moves[..pass_start]
        .iter()
        .filter(|m| !is_support(m))
        .copied()
        .collect();
    let part_moves: Vec<Move> = moves.iter().filter(|m| !is_support(m)).copied().collect();
    let planar_grid = PlanarBeadGrid::from_moves(
        &planar_part_moves,
        z_floor,
        layer_height_at,
        fil_area,
        flow_ratio,
    );
    let undersides: Vec<Move> = pass
        .iter()
        .filter(|m| is_skin(m) && cx.on_planar(m) && in_bed(m.from) && in_bed(m.to))
        .map(|m| {
            let area = (m.e * fil_area / m.length()) / flow_ratio;
            let h = bead_height_from_area(r.width, area);
            // A skin bead without a substrate step fills down to one flat planar layer beneath it.
            let z_sub = 0.5 * (m.from[2] + m.to[2]) - h;
            let mut low = *m;
            low.from[2] = z_sub;
            low.to[2] = z_sub;
            low
        })
        .collect();

    // Tile [clip_lo, clip_hi] so arbitrarily large build volumes are checked at full 0.1 mm
    // pitch without ever truncating cells.
    let tiles_x = (((clip_hi[0] - clip_lo[0]) / VERIFY_TILE_SPAN_MM).ceil() as usize).max(1);
    let tiles_y = (((clip_hi[1] - clip_lo[1]) / VERIFY_TILE_SPAN_MM).ceil() as usize).max(1);
    let step_x = (clip_hi[0] - clip_lo[0]) / tiles_x as f64;
    let step_y = (clip_hi[1] - clip_lo[1]) / tiles_y as f64;

    let mut stray_skin_cells = 0usize;
    let mut footprint_cells = 0usize;
    let mut uncovered_cells = 0usize;
    let mut uncov_lo = [f64::INFINITY; 2];
    let mut uncov_hi = [f64::NEG_INFINITY; 2];
    let mut err_max = 0.0f64;
    let mut err_sum = 0.0f64;
    let mut err_sq = 0.0f64;
    let mut surface_cells = 0usize;
    let mut p_err_max = 0.0f64;
    let mut p_err_sum = 0.0f64;
    let mut p_err_sq = 0.0f64;
    let mut p_surface_cells = 0usize;
    let mut misfit_sum = 0.0f64;
    let mut misfit_count = 0usize;
    let mut substrate_max_misfit_mm = 0.0f64;
    let step_reach = 0.5 * plan.settings.infill_width_mm.max(r.width) + 0.2;
    // In two passes each pass must cover the footprint on its own.
    let passes: Vec<Vec<Move>> = if two_pass {
        vec![
            part_moves
                .iter()
                .filter(|m| !is_leveling(m))
                .copied()
                .collect(),
            part_moves
                .iter()
                .filter(|m| is_leveling(m))
                .copied()
                .collect(),
        ]
    } else {
        Vec::new()
    };
    let z_top = bhi[2] + 0.05;
    let mut bead_mismatch = vec![false; undersides.len()];
    let mut bead_checked = vec![false; undersides.len()];

    for ty in 0..tiles_y {
        let y0 = clip_lo[1] + ty as f64 * step_y;
        let y1 = if ty + 1 == tiles_y {
            clip_hi[1]
        } else {
            clip_lo[1] + (ty + 1) as f64 * step_y
        };
        for tx in 0..tiles_x {
            let x0 = clip_lo[0] + tx as f64 * step_x;
            let x1 = if tx + 1 == tiles_x {
                clip_hi[0]
            } else {
                clip_lo[0] + (tx + 1) as f64 * step_x
            };
            let tlo = [x0, y0];
            let thi = [x1, y1];
            // Rasterise the independent height fields in parallel across Rayon workers.
            let ((field_res, want_res), (near_res, pass_res)) = rayon::join(
                || {
                    rayon::join(
                        || {
                            HeightField::from_moves(
                                &part_moves,
                                tlo,
                                thi,
                                z_floor,
                                layer_height_at,
                                fil_area,
                                flow_ratio,
                                r.width,
                            )
                        },
                        || -> Result<HeightField> {
                            // The footprint is stamped a little narrower than a printed bead, so a
                            // bead that is there always covers its own cells.
                            let mut want = HeightField::new(tlo, thi)?;
                            for run in &wanted {
                                let chain: Vec<([f64; 3], f64)> =
                                    run.iter().map(|&p| (p, 0.5 * r.width)).collect();
                                want.stamp_bead(&chain, true);
                            }
                            Ok(want)
                        },
                    )
                },
                || {
                    rayon::join(
                        || -> Result<HeightField> {
                            // Anything a joining bead may cover lies within its reach of a run.
                            let mut near = HeightField::new(tlo, thi)?;
                            for run in &wanted {
                                let chain: Vec<([f64; 3], f64)> =
                                    run.iter().map(|&p| (p, 3.0 * r.width)).collect();
                                near.stamp_bead(&chain, true);
                            }
                            Ok(near)
                        },
                        || {
                            passes
                                .par_iter()
                                .map(|pm| {
                                    HeightField::from_moves(
                                        pm,
                                        tlo,
                                        thi,
                                        z_floor,
                                        layer_height_at,
                                        fil_area,
                                        flow_ratio,
                                        r.width,
                                    )
                                })
                                .collect::<Result<Vec<_>>>()
                        },
                    )
                },
            );
            let field = field_res?;
            let want = want_res?;
            let near = near_res?;
            let pass_fields = pass_res?;
            stray_skin_cells += (0..field.skin.len())
                .filter(|&k| field.skin[k] && !near.skin[k])
                .count();
            let cells: Vec<usize> = (0..want.skin.len()).filter(|&k| want.skin[k]).collect();
            footprint_cells += cells.len();
            for &k in &cells {
                if !field.skin[k] || pass_fields.iter().any(|f| !f.skin[k]) {
                    uncovered_cells += 1;
                    let (x, y) = field.center(k % field.nx, k / field.nx);
                    uncov_lo = [uncov_lo[0].min(x), uncov_lo[1].min(y)];
                    uncov_hi = [uncov_hi[0].max(x), uncov_hi[1].max(y)];
                }
            }
            let measured: Vec<usize> = if wanted.is_empty() {
                (0..field.skin.len()).filter(|&k| field.skin[k]).collect()
            } else {
                cells
            };
            let (((m_max, m_sum, m_sq, m_n), p_stats_res), (planar_top_res, underside_res)) =
                rayon::join(
                    || {
                        rayon::join(
                            || field.surface_error_stats(placed, &measured),
                            || -> Result<Option<(f64, f64, f64, usize)>> {
                                match &planar_baseline_moves {
                                    Some(p_moves) => {
                                        let p_field = HeightField::from_moves(
                                            p_moves,
                                            tlo,
                                            thi,
                                            z_floor,
                                            layer_height_at,
                                            fil_area,
                                            flow_ratio,
                                            r.width,
                                        )?;
                                        Ok(Some(p_field.surface_error_stats(placed, &measured)))
                                    }
                                    None => Ok(None),
                                }
                            },
                        )
                    },
                    || {
                        rayon::join(
                            || {
                                HeightField::from_moves(
                                    &planar_part_moves,
                                    tlo,
                                    thi,
                                    z_floor,
                                    layer_height_at,
                                    fil_area,
                                    flow_ratio,
                                    r.width,
                                )
                            },
                            || {
                                HeightField::from_moves(
                                    &undersides,
                                    tlo,
                                    thi,
                                    f64::NEG_INFINITY,
                                    layer_height_at,
                                    fil_area,
                                    flow_ratio,
                                    r.width,
                                )
                            },
                        )
                    },
                );
            err_max = err_max.max(m_max);
            err_sum += m_sum;
            err_sq += m_sq;
            surface_cells += m_n;
            if let Some((pm_max, pm_sum, pm_sq, pm_n)) = p_stats_res? {
                p_err_max = p_err_max.max(pm_max);
                p_err_sum += pm_sum;
                p_err_sq += pm_sq;
                p_surface_cells += pm_n;
            }
            let planar_top = planar_top_res?;
            let underside = underside_res?;
            for &k in &measured {
                if underside.top[k].is_finite() && planar_top.top[k].is_finite() {
                    let diff = underside.top[k] - planar_top.top[k];
                    misfit_sum += diff;
                    misfit_count += 1;
                    substrate_max_misfit_mm = substrate_max_misfit_mm.max(diff.abs());
                }
            }
            // Bead by bead along the whole bead: every sample must sit on the planar bead printed
            // under it. A step exception is allowed only within `step_reach` of a real substrate
            // step, and only for the adjacent planar layer level.
            let tile_mismatches: Vec<(usize, bool, bool)> = undersides
                .par_iter()
                .enumerate()
                .filter_map(|(idx, low)| {
                    if low.from[0].max(low.to[0]) < x0
                        || low.from[0].min(low.to[0]) > x1
                        || low.from[1].max(low.to[1]) < y0
                        || low.from[1].min(low.to[1]) > y1
                    {
                        return None;
                    }
                    let mut touched = false;
                    let mut bad = false;
                    for p in low.polyline(planar_top.pitch) {
                        let in_x = p[0] >= x0 && (p[0] < x1 || (tx + 1 == tiles_x && p[0] <= x1));
                        let in_y = p[1] >= y0 && (p[1] < y1 || (ty + 1 == tiles_y && p[1] <= y1));
                        if !in_x || !in_y {
                            continue;
                        }
                        touched = true;
                        let under = planar_grid.top_at([p[0], p[1]]);
                        if (under - p[2]).abs() <= 0.02 {
                            continue;
                        }
                        // A 0.42 mm skin bead straddling a microscopic (<= 0.10 mm) triangular
                        // pinhole between adjacent planar infill/perimeter caps on the same layer
                        // rests solidly on that layer, whereas a bead beside a narrow planar bead
                        // is never straddled on opposite sides. Check at 45-degree increments with
                        // the same 0.05 mm radius so diagonal wall-corner miters are rotationally
                        // invariant.
                        const DIAG: f64 = 0.05 * std::f64::consts::FRAC_1_SQRT_2;
                        let straddled = [
                            ([0.05, 0.0], [-0.05, 0.0]),
                            ([0.0, 0.05], [0.0, -0.05]),
                            ([DIAG, DIAG], [-DIAG, -DIAG]),
                            ([DIAG, -DIAG], [-DIAG, DIAG]),
                        ]
                        .iter()
                        .any(|&(d0, d1)| {
                            (planar_grid.top_at([p[0] + d0[0], p[1] + d0[1]]) - p[2]).abs() <= 0.02
                                && (planar_grid.top_at([p[0] + d1[0], p[1] + d1[1]]) - p[2]).abs()
                                    <= 0.02
                        });
                        if straddled {
                            continue;
                        }
                        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                        let mut sample_step = |xy: [f64; 2]| {
                            if let Some(z) = top_surface_z(placed, xy[0], xy[1], z_top) {
                                (lo, hi) = (lo.min(z), hi.max(z));
                            }
                        };
                        for k in 0..9 {
                            let a = std::f64::consts::TAU * k as f64 / 8.0;
                            let reach = if k == 8 { 0.0 } else { step_reach };
                            sample_step([p[0] + reach * a.cos(), p[1] + reach * a.sin()]);
                        }
                        // Also include the move's own endpoints and midpoint so a short bead that
                        // climbs right up onto a substrate step (with the lower ground inside the
                        // outer ring) still sees both sides of the real step it crossed.
                        let move_len = (low.to[0] - low.from[0]).hypot(low.to[1] - low.from[1]);
                        if move_len <= 2.0 * step_reach {
                            sample_step([low.from[0], low.from[1]]);
                            sample_step([
                                0.5 * (low.from[0] + low.to[0]),
                                0.5 * (low.from[1] + low.to[1]),
                            ]);
                            sample_step([low.to[0], low.to[1]]);
                        }
                        let lv_lo = if lo.is_finite() {
                            substrate.level(lo - level_offset)
                        } else {
                            f64::NAN
                        };
                        let lv_hi = if hi.is_finite() {
                            substrate.level(hi - level_offset)
                        } else {
                            f64::NAN
                        };
                        let at_real_step = lv_lo.is_finite()
                            && lv_hi.is_finite()
                            && (lv_hi - lv_lo).abs() > 1e-6
                            && (under - p[2]).abs() <= r.lh + 0.02
                            && ((under - lv_lo).abs() <= 0.02 || (under - lv_hi).abs() <= 0.02);
                        if !at_real_step {
                            bad = true;
                            break;
                        }
                    }
                    touched.then_some((idx, touched, bad))
                })
                .collect();
            for (idx, touched, bad) in tile_mismatches {
                bead_checked[idx] |= touched;
                bead_mismatch[idx] |= bad;
            }
        }
    }

    let uncovered_bbox_mm = (uncovered_cells > 0).then_some((uncov_lo, uncov_hi));
    let max_err = err_max;
    let mean_err = if surface_cells > 0 {
        err_sum / surface_cells as f64
    } else {
        0.0
    };
    let rms_err = if surface_cells > 0 {
        (err_sq / surface_cells as f64).sqrt()
    } else {
        0.0
    };
    let planar = planar_baseline_moves.map(|_| {
        if p_surface_cells > 0 {
            (
                p_err_max,
                p_err_sum / p_surface_cells as f64,
                (p_err_sq / p_surface_cells as f64).sqrt(),
            )
        } else {
            (0.0, 0.0, 0.0)
        }
    });
    let substrate_mean_misfit_mm = if misfit_count == 0 {
        0.0
    } else {
        misfit_sum / misfit_count as f64
    };
    // Any bead that fell completely outside all tiles is also unsupported.
    let substrate_mismatch_moves = bead_mismatch
        .iter()
        .zip(&bead_checked)
        .filter(|&(&bad, &checked)| bad || !checked)
        .count();
    let finish_support_mismatch_moves = if two_pass {
        finish_support_mismatches(cx, in_bed)
    } else {
        0
    };
    let unbacked_part_resting_supports =
        count_unbacked_part_resting_supports(cx, &planar_part_moves, layer_height_at);
    let unresolved_scan_intervals = footprint.unresolved;
    Ok(Coverage {
        footprint_cells,
        uncovered_cells,
        uncovered_bbox_mm,
        stray_skin_cells,
        surface_cells,
        max_err,
        mean_err,
        rms_err,
        planar,
        substrate_mean_misfit_mm,
        substrate_max_misfit_mm,
        substrate_mismatch_moves,
        finish_support_mismatch_moves,
        unbacked_part_resting_supports,
        unresolved_scan_intervals,
    })
}

/// Count printed support beads above the first layer that do not rest on a support bead of the
/// layer below (i.e., part-resting supports) yet lack an intact printed planar part deck
/// beneath them (catching any case where `trim_planar_plan` shaved away part beads supporting
/// a part-resting tower).
fn count_unbacked_part_resting_supports(
    cx: &Reread,
    planar_part_moves: &[Move],
    layer_height_at: &impl Fn(f64) -> f64,
) -> usize {
    let first_z = cx.plan.layers.first().map_or(cx.r.lh, |l| l.z_gcode_mm);
    let layer_key = |z: f64| (z * 1e3).round() as i64;
    let mut sup_moves: Vec<([f64; 2], [f64; 2], f64, f64, f64)> = Vec::new();
    let mut sup_by_layer: HashMap<i64, Vec<usize>> = HashMap::new();
    for m in &cx.moves[..cx.pass_start] {
        if !is_support(m) || !m.extrudes() || m.length() <= 1e-6 {
            continue;
        }
        let h = layer_height_at(m.to[2]);
        let area = (m.e * cx.fil_area / m.length()) / cx.flow_ratio;
        let w = bead_width_from_area(h, area);
        if !w.is_finite() || w <= 0.0 {
            continue;
        }
        let idx = sup_moves.len();
        sup_moves.push(([m.from[0], m.from[1]], [m.to[0], m.to[1]], m.to[2], h, w));
        sup_by_layer
            .entry(layer_key(m.to[2]))
            .or_default()
            .push(idx);
    }
    if sup_moves.is_empty() {
        return 0;
    }
    let seg_dist = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| -> f64 {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 1e-18 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
    };
    let mut part_resting: Vec<usize> = Vec::new();
    for (idx, &(a, b, z, h, w)) in sup_moves.iter().enumerate() {
        if z <= first_z + 1e-3 {
            continue;
        }
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let on_lower_sup = sup_by_layer.get(&layer_key(z - h)).is_some_and(|below| {
            below.iter().any(|&bi| {
                let (ba, bb, _, _, bw) = sup_moves[bi];
                seg_dist(mid, ba, bb) <= 0.5 * (w + bw) + 0.05
            })
        });
        if !on_lower_sup {
            part_resting.push(idx);
        }
    }
    if part_resting.is_empty() {
        return 0;
    }
    let full_part_grid = PlanarBeadGrid::from_moves(
        planar_part_moves,
        f64::NEG_INFINITY,
        layer_height_at,
        cx.fil_area,
        cx.flow_ratio,
    );
    let inner_inset = 0.5 * cx.plan.settings.outer_wall_width_mm;
    part_resting
        .into_par_iter()
        .filter(|&idx| {
            let (a, b, z, h, w) = sup_moves[idx];
            let z_bot = z - h;
            let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            let top = full_part_grid.top_below_within(mid, 0.5 * w, z_bot + 0.05);
            if !top.is_finite() || z_bot - top > 0.85 {
                return true;
            }
            // If the planar layer immediately above `top` still fits below `z_bot` and sits
            // strictly inside the part SDF, `trim_planar_plan` shaved away the deck beneath
            // this part-resting support bead.
            let next_top = top + h;
            let next_sample = top + 0.5 * h;
            next_top <= z_bot + 0.02
                && cx.placed.eval([mid[0], mid[1], next_sample]) <= -inner_inset
        })
        .count()
}

/// Finishing moves whose underside, as their own E makes it, is not on the top of the leveling
/// bead under them: the leveling bead whose centre line passes nearest, within half a bead, at
/// its own height there. Sampled every 0.1 mm along each move.
fn finish_support_mismatches(cx: &Reread, in_bed: &impl Fn([f64; 3]) -> bool) -> usize {
    let (r, pass) = (cx.r, &cx.moves[cx.pass_start..]);
    let half = 0.5 * r.width;
    let segs: Vec<([f64; 3], [f64; 3])> = pass
        .iter()
        .filter(|m| is_leveling(m))
        .map(|m| (m.from, m.to))
        .collect();
    let mut cells: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (idx, (a, b)) in segs.iter().enumerate() {
        let span = |k: usize| {
            (
                (a[k].min(b[k]) - half).floor() as i64,
                (a[k].max(b[k]) + half).floor() as i64,
            )
        };
        let ((i0, i1), (j0, j1)) = (span(0), span(1));
        for j in j0..=j1 {
            for i in i0..=i1 {
                cells.entry((i, j)).or_default().push(idx);
            }
        }
    }
    // Height of the nearest leveling centre line within half a bead of `p`, at its closest point.
    let top_at = |p: [f64; 3]| -> Option<f64> {
        let key = (p[0].floor() as i64, p[1].floor() as i64);
        let mut best: Option<(f64, f64)> = None;
        for &idx in cells.get(&key)? {
            let (a, b) = segs[idx];
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 1e-18 {
                (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy);
            if d <= half && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, a[2] + t * (b[2] - a[2])));
            }
        }
        best.map(|(_, z)| z)
    };
    let finish: Vec<&Move> = pass
        .iter()
        .filter(|m| is_skin(m) && !is_leveling(m) && in_bed(m.from) && in_bed(m.to))
        .collect();
    finish
        .par_iter()
        .filter(|m| {
            let area = (m.e * cx.fil_area / m.length()) / cx.flow_ratio;
            let h = bead_height_from_area(r.width, area);
            m.polyline(0.1).into_iter().any(|p| {
                top_at(p).is_none_or(|top| (top - (p[2] - h)).abs() > SUPPORT_TOLERANCE_MM)
            })
        })
        .count()
}

/// The underside of a finishing bead may sit this far off the leveling bead under it (mm).
const SUPPORT_TOLERANCE_MM: f64 = 0.02;
