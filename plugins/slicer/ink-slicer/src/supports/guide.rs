//! The cost-to-bed field branches follow, and the branch grower that consults the SDF.

use super::beads::ClearanceRule;
use super::config::SupportConfig;
use super::slice::{
    MIN_FOOT_ARC_SEGMENTS, MIN_RING_SEGMENTS, MIN_TOP_ARC_SEGMENTS, advance_foot_layer,
};
use super::targets::hyp;
use crate::error::{Result, SlicerError};
use crate::nonplanar::column_crossings;
use crate::sdf::SdfField;
use ink_core::eval::{eval_interval, eval_point, eval_points};
use ink_core::interval::I;
use ink_core::tape::BOTH;
use ink_kernel::query::focus;
use rayon::prelude::*;
use std::f64::consts::TAU;

/// Cost penalty (in equivalent sideways mm) for landing a support root on top of an
/// upward-facing part surface rather than on the build plate. Branches always prefer reaching the
/// build plate when a collision-free bed route exists, and land cleanly on the part only when
/// bed routing is blocked or excessively distant.
pub(super) const PART_LANDING_PENALTY_MM: f32 = 120.0;

/// Verified upward-facing part surface site (flat, sloped, or curved within
/// `SupportConfig::max_part_landing_angle_deg`) able to anchor a bottom support interface.
#[derive(Clone, Copy, Debug)]
pub(super) struct PartDeckSite {
    /// Lowest part surface Z across the foot footprint (mm).
    pub(super) z_min: f32,
    /// Highest part surface Z across the foot footprint (mm).
    pub(super) z_max: f32,
    /// Largest foot radius verified at this site (mm).
    pub(super) max_r: f32,
    /// Extra cost preference penalty for sloped sites (`0` for flat decks, larger for steeper slopes).
    pub(super) slope_penalty: f32,
}

/// Cost-to-bed (and optional part-landing) field over the free space around the part.
pub(super) struct Guide {
    x0: f64,
    y0: f64,
    pub(super) pitch: f64,
    nx: usize,
    ny: usize,
    cost: Vec<Vec<f32>>,
    /// When `!cfg.build_plate_only`, `Some(site)` at cells that sit directly above an
    /// upward-facing part surface (flat, sloped, or curved) able to anchor a bottom interface.
    part_deck: Vec<Vec<Option<PartDeckSite>>>,
}

impl Guide {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build(
        placed: &SdfField,
        designed_obstacles: &[&SdfField],
        contacts: &[[f64; 3]],
        has_own_anchor: &(dyn Fn(usize) -> bool + Sync),
        cfg: &SupportConfig,
        rule: &ClearanceRule,
        lo: [f64; 2],
        hi: [f64; 2],
        top_z: f64,
        dz: f64,
        lh: f64,
        width: f64,
    ) -> Result<Self> {
        let max_move = dz * cfg.max_branch_angle_deg.to_radians().tan();
        // Use `pitch = max_move / sqrt(5)` with a 21-neighbor Euclidean disk (`di^2 + dj^2 <= 5`)
        // so every DP transition stays strictly `<= max_move` while achieving >= 89.4% of the true
        // lean reach in all directions (vs 70.7% on an 8-neighbor grid) and resolving narrow
        // counterbore shelves (~0.68 mm wide) with multiple cells across their width.
        let pitch = max_move / 5.0_f64.sqrt();
        let nx = ((hi[0] - lo[0]) / pitch).ceil().max(1.0) as usize;
        let ny = ((hi[1] - lo[1]) / pitch).ceil().max(1.0) as usize;
        let levels = (top_z / dz).ceil() as usize + 1;
        if nx.saturating_mul(ny).saturating_mul(levels) > 60_000_000 {
            return Err(SlicerError::InvalidGeometry(format!(
                "supports: part is too large to route supports around ({nx} x {ny} x {levels} cells)"
            )));
        }
        // Use the slenderest valid branch radius (`tip_radius_mm`) in the reachability grid so
        // tight bores, tunnels, and gaps between designed fins stay open to slender branches.
        let full_clear = cfg.min_part_clearance_mm + ROUTING_MARGIN_MM;
        let eval_free_level = |z: f64, clear_need: f64| -> Vec<bool> {
            const TILE: usize = 8;
            let r_min = cfg.flared(cfg.tip_radius_mm, z);
            let sphere_need = r_min + clear_need;
            let obs_margin_k = r_min + 0.5 * width + ROUTING_MARGIN_MM;
            let disc_offs: [[f64; 2]; 8] = std::array::from_fn(|i| {
                let a = TAU * i as f64 / 8.0;
                [r_min * a.cos(), r_min * a.sin()]
            });

            let off = placed.bed_offset();
            let ctx = placed.ctx();
            let z_model = z - off[2];
            let pad = (r_min + 1.0).max(2.0);
            let slice_tape = focus(
                placed.tape(),
                ctx,
                placed.to_model([lo[0] - pad, lo[1] - pad, z]),
                placed.to_model([hi[0] + pad, hi[1] + pad, z]),
            );

            let mut ok = vec![false; nx * ny];
            let mut ch = vec![BOTH; slice_tape.len()];
            let mut tile_pts = Vec::with_capacity(TILE * TILE);
            let mut tile_vals = Vec::with_capacity(TILE * TILE);

            for j0 in (0..ny).step_by(TILE) {
                let j1 = (j0 + TILE).min(ny);
                let my0 = lo[1] + (j0 as f64 + 0.5) * pitch - off[1];
                let my1 = lo[1] + ((j1 - 1) as f64 + 0.5) * pitch - off[1];
                for i0 in (0..nx).step_by(TILE) {
                    let i1 = (i0 + TILE).min(nx);
                    let mx0 = lo[0] + (i0 as f64 + 0.5) * pitch - off[0];
                    let mx1 = lo[0] + ((i1 - 1) as f64 + 0.5) * pitch - off[0];
                    let iv = eval_interval(
                        &slice_tape,
                        ctx,
                        [I::new(mx0, mx1), I::new(my0, my1), I::point(z_model)],
                        None,
                    );
                    if iv.hi < clear_need {
                        continue;
                    }
                    if iv.lo >= sphere_need {
                        for j in j0..j1 {
                            let row = j * nx;
                            for i in i0..i1 {
                                ok[row + i] = true;
                            }
                        }
                        continue;
                    }
                    // Mixed tile: narrow the slice tape over the tile expanded by `r_min`
                    // so both cell centers and all 8 horizontal disc probes share the narrowed tape.
                    let exp_box = [
                        I::new(mx0 - r_min, mx1 + r_min),
                        I::new(my0 - r_min, my1 + r_min),
                        I::point(z_model),
                    ];
                    let narrow_tape;
                    let eval_tape: &ink_core::tape::Tape = if slice_tape.len() > 32 {
                        ch.resize(slice_tape.len(), BOTH);
                        ch.fill(BOTH);
                        let _ = eval_interval(&slice_tape, ctx, exp_box, Some(&mut ch));
                        narrow_tape = slice_tape.narrowed(&ch);
                        &narrow_tape
                    } else {
                        &slice_tape
                    };
                    tile_pts.clear();
                    for j in j0..j1 {
                        let my = lo[1] + (j as f64 + 0.5) * pitch - off[1];
                        for i in i0..i1 {
                            let mx = lo[0] + (i as f64 + 0.5) * pitch - off[0];
                            tile_pts.push([mx, my, z_model]);
                        }
                    }
                    tile_vals.clear();
                    eval_points(eval_tape, ctx, &tile_pts, &mut tile_vals);
                    let mut idx = 0usize;
                    for j in j0..j1 {
                        let row = j * nx;
                        for i in i0..i1 {
                            let v = tile_vals[idx];
                            let p = tile_pts[idx];
                            idx += 1;
                            if v >= sphere_need {
                                ok[row + i] = true;
                            } else if v >= clear_need {
                                // Horizontal disc check: near horizontal roofs/floors, a 3D sphere of
                                // radius `r_min` over-counts vertical clearance by `r_min`. Verify all 8
                                // perimeter points of the horizontal disc `(x, y, z)` clear the part by
                                // `clear_need`.
                                ok[row + i] = disc_offs.iter().all(|&d| {
                                    eval_point(eval_tape, ctx, [p[0] + d[0], p[1] + d[1], z_model])
                                        >= clear_need
                                });
                            }
                        }
                    }
                }
            }

            for obs in designed_obstacles {
                let o_off = obs.bed_offset();
                let o_ctx = obs.ctx();
                let oz = z - o_off[2];
                let o_tape = focus(
                    obs.tape(),
                    o_ctx,
                    obs.to_model([lo[0] - 1.0, lo[1] - 1.0, z]),
                    obs.to_model([hi[0] + 1.0, hi[1] + 1.0, z]),
                );
                for j0 in (0..ny).step_by(TILE) {
                    let j1 = (j0 + TILE).min(ny);
                    let my0 = lo[1] + (j0 as f64 + 0.5) * pitch - o_off[1];
                    let my1 = lo[1] + ((j1 - 1) as f64 + 0.5) * pitch - o_off[1];
                    for i0 in (0..nx).step_by(TILE) {
                        let i1 = (i0 + TILE).min(nx);
                        let mut any_ok = false;
                        'check: for j in j0..j1 {
                            let row = j * nx;
                            for i in i0..i1 {
                                if ok[row + i] {
                                    any_ok = true;
                                    break 'check;
                                }
                            }
                        }
                        if !any_ok {
                            continue;
                        }
                        let mx0 = lo[0] + (i0 as f64 + 0.5) * pitch - o_off[0];
                        let mx1 = lo[0] + ((i1 - 1) as f64 + 0.5) * pitch - o_off[0];
                        let iv = eval_interval(
                            &o_tape,
                            o_ctx,
                            [I::new(mx0, mx1), I::new(my0, my1), I::point(oz)],
                            None,
                        );
                        if iv.lo >= obs_margin_k {
                            continue;
                        }
                        if iv.hi < obs_margin_k {
                            for j in j0..j1 {
                                let row = j * nx;
                                for i in i0..i1 {
                                    ok[row + i] = false;
                                }
                            }
                            continue;
                        }
                        for j in j0..j1 {
                            let row = j * nx;
                            let my = lo[1] + (j as f64 + 0.5) * pitch - o_off[1];
                            for i in i0..i1 {
                                if ok[row + i] {
                                    let mx = lo[0] + (i as f64 + 0.5) * pitch - o_off[0];
                                    if eval_point(&o_tape, o_ctx, [mx, my, oz]) < obs_margin_k {
                                        ok[row + i] = false;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ok
        };
        let free: Vec<Vec<bool>> = (0..levels)
            .into_par_iter()
            .map(|k| eval_free_level(k as f64 * dz, full_clear))
            .collect();
        // Half-level free masks at `z = (k - 0.5) * dz` ensure DP transitions cannot jump across
        // horizontal step corners (e.g. a Z = 10.0 deck whose 0.85 mm clearance ceiling sits
        // between `k = 13` at 10.40 and `k = 14` at 11.20) only to fail the midpoint check later.
        // Add extra margin for sub-cell offset between the discrete midpoint cell and continuous xy.
        let mid_clear = cfg.min_part_clearance_mm + ROUTING_MARGIN_MM + 0.04;
        let free_mid: Vec<Vec<bool>> = (0..levels)
            .into_par_iter()
            .map(|k| {
                if k == 0 {
                    Vec::new()
                } else {
                    eval_free_level((k as f64 - 0.5) * dz, mid_clear)
                }
            })
            .collect();

        // Precompute the exact Euclidean disk stencil `di^2 + dj^2 <= 5` (every offset has
        // length <= sqrt(5) * pitch == max_move).
        let mut stencil: Vec<(isize, isize, f32)> = Vec::with_capacity(21);
        for dj in -2..=2isize {
            for di in -2..=2isize {
                let d2 = di * di + dj * dj;
                if d2 <= 5 {
                    stencil.push((di, dj, ((d2 as f64).sqrt() * pitch) as f32));
                }
            }
        }

        // Pass 1: fast bed-only cost-to-bed DP.
        let run_dp =
            |free: &[Vec<bool>], part_deck: &[Vec<Option<PartDeckSite>>]| -> Vec<Vec<f32>> {
                let mut cost: Vec<Vec<f32>> = Vec::with_capacity(levels);
                cost.push(
                    free[0]
                        .iter()
                        .map(|&f| if f { 0.0 } else { f32::INFINITY })
                        .collect(),
                );
                for k in 1..levels {
                    let below = &cost[k - 1];
                    let mid_row = &free_mid[k];
                    let deck_row = part_deck.get(k);
                    let below_deck = part_deck.get(k - 1);
                    let level: Vec<f32> = (0..nx * ny)
                        .into_par_iter()
                        .map(|c| {
                            let mut best = f32::INFINITY;
                            if free[k][c] {
                                let (i, j) = ((c % nx) as isize, (c / nx) as isize);
                                for &(di, dj, step_mm) in &stencil {
                                    let (ii, jj) = (i + di, j + dj);
                                    if ii < 0 || jj < 0 || ii >= nx as isize || jj >= ny as isize {
                                        continue;
                                    }
                                    let below_idx = jj as usize * nx + ii as usize;
                                    let bcost = below[below_idx];
                                    if !bcost.is_finite() {
                                        continue;
                                    }
                                    // Require the half-level midpoint to be clear unless landing
                                    // directly into a part-deck bottom zone at `k - 1`.
                                    let lands_below =
                                        below_deck.is_some_and(|row| row[below_idx].is_some());
                                    if !lands_below {
                                        let mi = ((i + ii) / 2) as usize;
                                        let mj = ((j + jj) / 2) as usize;
                                        if !mid_row[mj * nx + mi] {
                                            continue;
                                        }
                                    }
                                    best = best.min(bcost + step_mm);
                                }
                            }
                            if let Some(row) = deck_row
                                && let Some(site) = row[c]
                            {
                                best = best.min(PART_LANDING_PENALTY_MM + site.slope_penalty);
                            }
                            best
                        })
                        .collect();
                    cost.push(level);
                }
                cost
            };

        let mut cost = run_dp(&free, &[]);

        // Contacts that lack a bed route within their interface reach and have no anchor of their
        // own (`has_own_anchor`: a short drop onto the surface right below). Only these need part
        // decks, and only within the reach of their branches (zero overhead when there are none).
        let needy: Vec<usize> = if cfg.build_plate_only {
            Vec::new()
        } else {
            (0..contacts.len())
                .into_par_iter()
                .filter(|&contact_idx| {
                    let c = contacts[contact_idx];
                    let probe_z = (c[2] - cfg.interface_height_mm - dz).max(0.0);
                    let lvl = ((probe_z / dz).floor() as usize).min(levels.saturating_sub(1));
                    let r_cells = ((cfg.interface_height_mm
                        * cfg.max_branch_angle_deg.to_radians().tan()
                        + 2.0 * pitch)
                        / pitch)
                        .ceil() as isize;
                    let ci = ((c[0] - lo[0]) / pitch).floor() as isize;
                    let cj = ((c[1] - lo[1]) / pitch).floor() as isize;
                    for dj in -r_cells..=r_cells {
                        for di in -r_cells..=r_cells {
                            let (ii, jj) = (ci + di, cj + dj);
                            if ii >= 0
                                && jj >= 0
                                && ii < nx as isize
                                && jj < ny as isize
                                && cost[lvl][jj as usize * nx + ii as usize].is_finite()
                            {
                                return false;
                            }
                        }
                    }
                    !has_own_anchor(contact_idx)
                })
                .collect()
        };
        let needs_part_landing = !needy.is_empty();
        // A branch leans at most `max_branch_angle_deg`, so its root stays within `z * tan` of its
        // contact, plus the tip's settling and steering moves; and no branch lands above the
        // contact it hangs from. Each column is scanned up to the highest such contact over it.
        let mut scan_top = vec![0.0f64; if needs_part_landing { nx * ny } else { 0 }];
        let tan_lean = cfg.max_branch_angle_deg.to_radians().tan();
        for &ci in &needy {
            let c = contacts[ci];
            let r = c[2] * tan_lean + cfg.tip_spacing_mm + cfg.tip_radius_mm + 2.0 * pitch;
            let (i0, i1) = (
                ((c[0] - r - lo[0]) / pitch).floor().max(0.0) as usize,
                (((c[0] + r - lo[0]) / pitch).ceil().max(0.0) as usize).min(nx),
            );
            let (j0, j1) = (
                ((c[1] - r - lo[1]) / pitch).floor().max(0.0) as usize,
                (((c[1] + r - lo[1]) / pitch).ceil().max(0.0) as usize).min(ny),
            );
            for j in j0..j1 {
                let y = lo[1] + (j as f64 + 0.5) * pitch;
                for i in i0..i1 {
                    let x = lo[0] + (i as f64 + 0.5) * pitch;
                    if (x - c[0]).hypot(y - c[1]) <= r {
                        let top = &mut scan_top[j * nx + i];
                        *top = top.max(c[2].min(top_z));
                    }
                }
            }
        }

        let part_deck: Vec<Vec<Option<PartDeckSite>>> = if !needs_part_landing {
            Vec::new()
        } else {
            // Part-resting feet stay unflared so slender trunks fit cleanly on narrow decks,
            // sloped ramps, curved domes, turret rims, counterbore ledges, and inside tunnels.
            // Note a sliced ring of radius `r_try` has its outer bead edge at `r_try.max(width)`
            // (centerline at `r_try - 0.5*w`).
            //
            // Scan each `(x, y)` column ONCE to discover all upward-facing surface hits within
            // `max_part_landing_angle_deg`, verify exact foot clearance + anchoring, and scatter
            // only onto the 1-2 grid levels immediately above each verified surface.
            let planner_min_nz = (cfg.min_part_landing_nz() + 0.02).min(0.99);
            let tan_max_land =
                (1.0 - planner_min_nz * planner_min_nz).max(0.0).sqrt() / planner_min_nz;
            let bottom_zone_max_above = cfg
                .min_part_clearance_mm
                .max(cfg.bottom_z_distance_mm + cfg.interface_layers as f64 * lh)
                + 0.05;
            let try_radii = if (cfg.branch_radius_mm - cfg.tip_radius_mm).abs() > 1e-4 {
                [cfg.branch_radius_mm, cfg.tip_radius_mm]
            } else {
                [cfg.tip_radius_mm, cfg.tip_radius_mm]
            };
            let col_hits: Vec<(usize, Vec<(usize, PartDeckSite)>)> = (0..nx * ny)
                .into_par_iter()
                .filter(|&c| scan_top[c] > 0.1)
                .filter_map(|c| {
                    let col_top = scan_top[c];
                    let x = lo[0] + ((c % nx) as f64 + 0.5) * pitch;
                    let y = lo[1] + ((c / nx) as f64 + 0.5) * pitch;
                    let col_iv = placed.eval_interval_box([x, y, 0.1], [x, y, col_top]);
                    if col_iv.lo > 0.0 || col_iv.hi < 0.0 {
                        return None;
                    }
                    let center_crossings = column_crossings(placed, x, y, 0.1, col_top);
                    let mut hits: Vec<(usize, PartDeckSite)> = Vec::new();
                    for cr in center_crossings {
                        if cr.2 {
                            continue; // downward-facing (entering solid going up), not a landing deck
                        }
                        let z_center = 0.5 * (cr.0 + cr.1);
                        let Some(nz_center) = unit_nz(placed, [x, y, z_center]) else {
                            continue;
                        };
                        if nz_center < planner_min_nz {
                            continue;
                        }
                        'radius_loop: for r_try in try_radii {
                            let foot_r = r_try.max(width);
                            let Some((deck_min, deck_max, min_nz_seen)) = deck_footprint(
                                placed,
                                [x, y],
                                z_center,
                                nz_center,
                                foot_r,
                                planner_min_nz,
                                tan_max_land,
                                top_z,
                            ) else {
                                continue 'radius_loop;
                            };
                            let bot_zone_vert = bottom_zone_max_above / min_nz_seen;
                            let raw_root_z = deck_min + cfg.bottom_z_distance_mm;
                            let k_lo = ((raw_root_z + 0.05) / dz).ceil().max(1.0) as usize;
                            let k_hi = (((deck_max + bot_zone_vert + dz + 0.05) / dz).floor()
                                as usize)
                                .min(levels.saturating_sub(1));
                            if k_lo > k_hi {
                                continue;
                            }
                            // Verify exact vertical foot clearance + anchoring with the same
                            // `ClearanceRule` and `rests_on_part_surface_with_slope` used by
                            // `landing_clears` so no phantom un-landable trap cells enter the DP.
                            let landing_top_z = deck_max
                                + cfg.bottom_z_distance_mm / planner_min_nz
                                + 0.5 * width * tan_max_land
                                + lh;
                            let z_bot_start = ((raw_root_z - 1e-6) / lh).ceil().max(0.0) * lh;
                            let z_first_cand = z_bot_start + lh;
                            let z_sim_end = (k_lo as f64 * dz).max(landing_top_z + lh);
                            let n_sim =
                                (((z_sim_end - z_first_cand) / lh).floor().max(0.0) as usize) + 1;
                            let outer_r = (r_try - 0.5 * width).max(0.5 * width);
                            let obs_need_here = r_try + 0.5 * width + ROUTING_MARGIN_MM;
                            let mut active_seg = [false; MIN_RING_SEGMENTS];
                            let mut seen_foot = false;
                            let mut foot_ok = true;
                            for li in 0..n_sim {
                                let z_top = z_first_cand + li as f64 * lh;
                                let z_bot = z_top - lh;
                                let z_mid = z_top - 0.5 * lh;
                                if designed_obstacles
                                    .iter()
                                    .any(|obs| obs.eval([x, y, z_mid]) < obs_need_here)
                                {
                                    foot_ok = false;
                                    break;
                                }
                                let in_slope_band = z_bot <= landing_top_z + lh + 1e-6;
                                let (next_seg, count) = advance_foot_layer(
                                    placed,
                                    rule,
                                    cfg,
                                    x,
                                    y,
                                    outer_r,
                                    z_top,
                                    lh,
                                    width,
                                    planner_min_nz,
                                    in_slope_band,
                                    Some(([x, y], outer_r)),
                                    active_seg,
                                );
                                if count < MIN_FOOT_ARC_SEGMENTS {
                                    if !seen_foot && in_slope_band {
                                        continue;
                                    }
                                    foot_ok = false;
                                    break;
                                }
                                seen_foot = true;
                                active_seg = next_seg;
                            }
                            if !foot_ok
                                || !seen_foot
                                || active_seg.iter().filter(|&&b| b).count() < MIN_TOP_ARC_SEGMENTS
                            {
                                continue;
                            }

                            let site = PartDeckSite {
                                z_min: deck_min as f32,
                                z_max: deck_max as f32,
                                max_r: r_try as f32,
                                slope_penalty: (15.0 * (1.0 - min_nz_seen)) as f32,
                            };
                            let mut placed_any = false;
                            for k in k_lo..=k_hi {
                                let z = k as f64 * dz;
                                if placed.eval([x, y, z]) <= cfg.z_contact_gap_mm - 1e-3 {
                                    continue;
                                }
                                if designed_obstacles
                                    .iter()
                                    .any(|obs| obs.eval([x, y, z]) < obs_need_here)
                                {
                                    continue;
                                }
                                let z_first = (deck_max + cfg.bottom_z_distance_mm + 0.12).min(z);
                                let mid_z = 0.5 * (z_first + z);
                                let z_above_bot = deck_max + bot_zone_vert + 0.15;
                                let mut col_clear = true;
                                for z_check in [z_first, mid_z, z_above_bot, z] {
                                    if z_check > z + 1e-6 {
                                        continue;
                                    }
                                    if designed_obstacles
                                        .iter()
                                        .any(|obs| obs.eval([x, y, z_check]) < obs_need_here)
                                    {
                                        col_clear = false;
                                        break;
                                    }
                                    let above_bot_zone = z_check - deck_max > bot_zone_vert + 1e-6;
                                    for i in 0..8 {
                                        let a = TAU * i as f64 / 8.0;
                                        if above_bot_zone {
                                            let q = [
                                                x + foot_r * a.cos(),
                                                y + foot_r * a.sin(),
                                                z_check,
                                            ];
                                            if placed.eval(q) < cfg.min_part_clearance_mm + 0.02 {
                                                col_clear = false;
                                                break;
                                            }
                                        } else {
                                            let q = [
                                                x + (foot_r + cfg.interface_xy_clearance_mm + 0.02)
                                                    * a.cos(),
                                                y + (foot_r + cfg.interface_xy_clearance_mm + 0.02)
                                                    * a.sin(),
                                                z_check,
                                            ];
                                            if placed.eval(q) <= 0.0
                                                && (cfg.is_zero_gap_bottom()
                                                    || unit_nz(placed, q)
                                                        .is_none_or(|nz| nz < planner_min_nz))
                                            {
                                                col_clear = false;
                                                break;
                                            }
                                        }
                                    }
                                    if !col_clear {
                                        break;
                                    }
                                }
                                if col_clear {
                                    hits.push((k, site));
                                    placed_any = true;
                                }
                            }
                            if placed_any {
                                break 'radius_loop;
                            }
                        }
                    }
                    (!hits.is_empty()).then_some((c, hits))
                })
                .collect();
            let mut decks: Vec<Vec<Option<PartDeckSite>>> = vec![vec![None; nx * ny]; levels];
            for (c, hits) in col_hits {
                for (k, site) in hits {
                    let slot = &mut decks[k][c];
                    if slot.is_none_or(|prev| site.z_max > prev.z_max) {
                        *slot = Some(site);
                    }
                }
            }
            cost = run_dp(&free, &decks);
            decks
        };

        Ok(Self {
            x0: lo[0],
            y0: lo[1],
            pitch,
            nx,
            ny,
            cost,
            part_deck,
        })
    }

    #[inline]
    fn cell_of(&self, p: [f64; 2]) -> Option<usize> {
        let i = ((p[0] - self.x0) / self.pitch).floor();
        let j = ((p[1] - self.y0) / self.pitch).floor();
        (i >= 0.0 && j >= 0.0 && i < self.nx as f64 && j < self.ny as f64)
            .then(|| j as usize * self.nx + i as usize)
    }

    /// Cost-to-bed (or part deck) at a position on `level`; infinite outside the field or where blocked.
    pub(super) fn at(&self, level: usize, p: [f64; 2]) -> f32 {
        let Some(row) = self.cost.get(level) else {
            return f32::INFINITY;
        };
        self.cell_of(p).map_or(f32::INFINITY, |idx| row[idx])
    }

    /// Upward-facing part surface landing site right below `(level, p)`, if valid.
    pub(super) fn deck_at(&self, level: usize, p: [f64; 2]) -> Option<PartDeckSite> {
        self.part_deck.get(level)?[self.cell_of(p)?]
    }
}

/// Upward-facing part surface under a round foot of radius `foot_r` centred on `xy`, whose
/// centre touches the surface at `z_center` with unit normal Z `nz_center`: the lowest and highest
/// surface Z under the foot rim and the least normal Z seen. `None` when any rim point has no
/// upward-facing surface nearby, slopes past `planner_min_nz`, or the foot straddles a step.
#[allow(clippy::too_many_arguments)]
pub(super) fn deck_footprint(
    placed: &SdfField,
    xy: [f64; 2],
    z_center: f64,
    nz_center: f64,
    foot_r: f64,
    planner_min_nz: f64,
    tan_max_land: f64,
    top_z: f64,
) -> Option<(f64, f64, f64)> {
    let local_span = foot_r * tan_max_land + 0.20;
    let z_br_lo = (z_center - local_span).max(0.1);
    let z_br_hi = (z_center + local_span).min(top_z);
    let mut deck_min = z_center;
    let mut deck_max = z_center;
    let mut min_nz_seen = nz_center;
    for i in 0..8 {
        let a = TAU * i as f64 / 8.0;
        let (qx, qy) = (xy[0] + foot_r * a.cos(), xy[1] + foot_r * a.sin());
        let zs = column_crossings(placed, qx, qy, z_br_lo, z_br_hi)
            .into_iter()
            .filter(|c_ring| !c_ring.2)
            .map(|c_ring| 0.5 * (c_ring.0 + c_ring.1))
            .min_by(|a, b| (a - z_center).abs().total_cmp(&(b - z_center).abs()))?;
        let nz = unit_nz(placed, [qx, qy, zs])?;
        if nz < planner_min_nz {
            return None;
        }
        min_nz_seen = min_nz_seen.min(nz);
        deck_max = deck_max.max(zs);
        deck_min = deck_min.min(zs);
    }
    // Reject sheer steps/cliffs inside the foot while allowing smooth slopes and curved surfaces
    // within `max_part_landing_angle_deg`.
    (deck_max - deck_min <= 2.0 * foot_r * tan_max_land + 0.15).then_some((
        deck_min,
        deck_max,
        min_nz_seen,
    ))
}

#[inline]
pub(super) fn unit_nz(placed: &SdfField, p: [f64; 3]) -> Option<f64> {
    let (_, g) = placed.eval_grad(p);
    let gn = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
    (gn > 1e-9).then(|| g[2] / gn)
}

/// Branches are routed this much further from the part than the configured clearance, so the
/// beads sliced from them between two routing checks still keep that clearance (mm).
const ROUTING_MARGIN_MM: f64 = 0.05;

/// A branch still growing toward the bed (or a part deck).
#[derive(Clone)]
pub(super) struct Branch {
    pub(super) node: usize,
    pub(super) xy: [f64; 2],
    /// Height of its lowest node so far.
    pub(super) z: f64,
    pub(super) tips: usize,
    pub(super) tip_z: f64,
    pub(super) radius: f64,
    /// The contact tip node it grew from, while it carries a single tip.
    pub(super) tip_node: usize,
}

pub(super) struct Grower<'a> {
    pub(super) placed: &'a SdfField,
    pub(super) designed_obstacles: &'a [&'a SdfField],
    pub(super) cfg: &'a SupportConfig,
    pub(super) width: f64,
    pub(super) lo: [f64; 2],
    pub(super) hi: [f64; 2],
}

impl Grower<'_> {
    /// Unflared radius of a branch carrying `tips` contacts at depth `d` below its lowest one.
    pub(super) fn radius(&self, tips: usize, d: f64) -> f64 {
        let c = self.cfg;
        let full =
            (c.branch_radius_mm * (1.0 + 0.25 * (tips as f64).ln())).min(c.max_trunk_radius_mm);
        let t = (d / c.interface_height_mm).clamp(0.0, 1.0);
        c.tip_radius_mm + (full - c.tip_radius_mm) * t * t * (3.0 - 2.0 * t)
    }

    /// Move `xy` at height `z` until a branch of `radius` there keeps its clearance from both the
    /// part and any agent-designed support obstacles, pushing along the horizontal SDF gradient.
    /// `None` when it cannot be cleared within `budget` mm.
    pub(super) fn clear_with_flare(
        &self,
        xy: [f64; 2],
        z: f64,
        radius: f64,
        depth: f64,
        budget: f64,
        use_bed_flare: bool,
    ) -> Option<[f64; 2]> {
        self.clear_with_margin(
            xy,
            z,
            radius,
            depth,
            budget,
            use_bed_flare,
            ROUTING_MARGIN_MM,
        )
    }

    /// Variant of `clear_with_flare` with an explicit clearance margin above `min_part_clearance_mm`
    /// (used for explicit segment midpoints, which do not need the full inter-node chord-sag pad).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn clear_with_margin(
        &self,
        mut xy: [f64; 2],
        z: f64,
        radius: f64,
        depth: f64,
        budget: f64,
        use_bed_flare: bool,
        margin: f64,
    ) -> Option<[f64; 2]> {
        let c = self.cfg;
        let start = xy;
        let r = if use_bed_flare {
            c.flared(radius, z)
        } else {
            radius
        };
        // Hold `z_contact_gap_mm` through the upper half of the top interface zone (matching
        // `verify/clearance.rs`, which allows `z_contact_gap_mm` across the full top interface
        // zone) so branches starting near a curved fillet can lean clear before trunk clearance
        // ramps up.
        let half_if = 0.5 * c.interface_height_mm;
        let ramp = ((depth - half_if) / half_if.max(1e-6)).clamp(0.0, 1.0);
        let full = c.min_part_clearance_mm + margin;
        let wall_need = c.z_contact_gap_mm + (full - c.z_contact_gap_mm) * ramp;
        let obs_need = r + 0.5 * self.width + margin;
        for _ in 0..12 {
            let (v0, g0) = self.placed.eval_grad([xy[0], xy[1], z]);
            let (mut short, mut grad) = if depth >= c.interface_height_mm && v0 >= r + full {
                // Fast path: 3D sphere of radius `r + full` clears the entire part.
                (r + full - v0, g0)
            } else {
                // Horizontal disc check (matches `Guide::build::free` and the actual flat
                // horizontal bead cross-section): checks the center plus 8 perimeter points
                // at radius `r` so horizontal decks/roofs below or above do not falsely block
                // a branch via vertical sphere over-approximation.
                let mut worst = (wall_need - v0, g0);
                for k in 0..8 {
                    let a = TAU * k as f64 / 8.0;
                    let q = [xy[0] + r * a.cos(), xy[1] + r * a.sin(), z];
                    let (v, g) = self.placed.eval_grad(q);
                    let gn = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
                    let need_here = if c.is_zero_gap_top() && gn > 1e-9 && g[2].abs() / gn < 0.5 {
                        wall_need.max(c.interface_xy_clearance_mm + ROUTING_MARGIN_MM)
                    } else {
                        wall_need
                    };
                    if need_here - v > worst.0 {
                        worst = (need_here - v, g);
                    }
                }
                worst
            };
            // Also steer away from agent-designed support obstacles in Hybrid mode.
            for obs in self.designed_obstacles {
                let (ov, og) = obs.eval_grad([xy[0], xy[1], z]);
                if obs_need - ov > short {
                    short = obs_need - ov;
                    grad = og;
                }
            }
            if short <= 1e-6 {
                let inside = xy[0] >= self.lo[0]
                    && xy[0] <= self.hi[0]
                    && xy[1] >= self.lo[1]
                    && xy[1] <= self.hi[1];
                return inside.then_some(xy);
            }
            let gh = grad[0].hypot(grad[1]);
            if gh < 0.05 {
                return None;
            }
            let step = (short / gh + 0.02).min(1.0);
            xy = [xy[0] + step * grad[0] / gh, xy[1] + step * grad[1] / gh];
            if hyp(xy, start) > budget {
                return None;
            }
        }
        None
    }
}
