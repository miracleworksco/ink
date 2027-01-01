//! Transition-specific purge volumes and placement of a tower sized to the busiest layer.

use super::materials::polymer_family;
use super::{MultiMaterialConfig, PrimeTowerSide, TowerGeometry, ZonePlan, intersect_xy};
use crate::error::{Result, SlicerError};
use crate::multimaterial::emit::Serpentine;
use crate::multimaterial::tower::{MAX_RIB_SPACING, layer_purge_length};
use crate::profile::bead_cross_section_area_mm2;
use std::collections::BTreeMap;

pub(super) fn purge_volume_mm3(
    cfg: &MultiMaterialConfig,
    volumes: &BTreeMap<(usize, usize), f64>,
    from: usize,
    to: usize,
) -> f64 {
    if from == to {
        return 0.0;
    }
    volumes
        .get(&(from, to))
        .copied()
        .unwrap_or(cfg.tower.purge_volume_mm3)
}

fn parse_hex_rgb(hex: &str) -> Option<[f64; 3]> {
    let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()? as f64 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).ok()? as f64 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).ok()? as f64 / 255.0;
    Some([r, g, b])
}

/// Relative Rec. 709 linear luminance in `[0, 1]` from sRGB `[r, g, b]`.
fn srgb_luminance(rgb: [f64; 3]) -> f64 {
    let lin = |c: f64| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

/// Compute the resolved `(from_slot, to_slot) -> purge_volume_mm3` table for all slots in the plan.
pub(super) fn build_purge_volume_matrix(
    zones: &[ZonePlan],
    cfg: &MultiMaterialConfig,
) -> BTreeMap<(usize, usize), f64> {
    let mut slot_info: BTreeMap<usize, (usize, Option<[f64; 3]>, &'static str)> = BTreeMap::new();
    for z in zones {
        slot_info.entry(z.slot).or_insert_with(|| {
            let nid = z
                .slot_profile
                .nozzle_id
                .unwrap_or(if cfg.independent_extruders { z.slot } else { 0 });
            let rgb = z
                .slot_profile
                .color_hex
                .as_deref()
                .and_then(parse_hex_rgb)
                .or(z.color_rgb);
            let mat = polymer_family(&z.slot_profile.material.name);
            (nid, rgb, mat)
        });
    }
    let pm = &cfg.tower.purge_matrix;
    let base = cfg.tower.purge_volume_mm3;
    let floor_v = pm.min_volume_mm3.min(base);
    let ceil_v = pm.max_volume_mm3.max(base);
    let mut table = BTreeMap::new();
    for (&from, &(from_nid, from_rgb, from_mat)) in &slot_info {
        for (&to, &(to_nid, to_rgb, to_mat)) in &slot_info {
            if from == to {
                continue;
            }
            let vol = if let Some(&ov) = pm.overrides.get(&(from, to)) {
                ov
            } else if !pm.auto_color_material || from_nid != to_nid {
                // Flat purge mode or distinct physical nozzles (no shared-hotend pigment mixing).
                base
            } else {
                let color_mult = match (from_rgb, to_rgb) {
                    (Some(a), Some(b)) => {
                        let la = srgb_luminance(a);
                        let lb = srgb_luminance(b);
                        let dl = lb - la; // > 0 means dark -> light
                        let d_rgb =
                            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2))
                                .sqrt()
                                / 3.0_f64.sqrt();
                        if dl >= 0.0 {
                            // Dark -> light stains incoming light filament strongly.
                            1.0 + 1.10 * dl + 0.25 * d_rgb
                        } else {
                            // Light -> dark masks old light pigment quickly.
                            (1.0 + 0.55 * dl + 0.20 * d_rgb).clamp(0.55, 1.20)
                        }
                    }
                    _ => 1.0,
                };
                let mat_mult = if from_mat != to_mat {
                    pm.material_change_multiplier
                } else {
                    1.0
                };
                // Round to 0.5 mm^3 for crisp, readable G-code & Bambu flush matrix metadata.
                let raw = (base * color_mult * mat_mult * pm.multiplier).clamp(floor_v, ceil_v);
                (raw * 2.0).round() * 0.5
            };
            table.insert((from, to), vol);
        }
    }
    table
}

pub(super) fn place_tower(
    cfg: &MultiMaterialConfig,
    zones: &mut [ZonePlan],
    references: &[(f64, f64)],
    orders: &[Vec<usize>],
    initial: usize,
    total_changes: usize,
    purge_volumes: &BTreeMap<(usize, usize), f64>,
) -> Result<TowerGeometry> {
    let t = &cfg.tower;
    let slot_flow = |slot: usize| -> f64 {
        zones
            .iter()
            .find(|z| z.slot == slot)
            .and_then(|z| z.slot_profile.flow_ratio)
            .unwrap_or(cfg.quality.filament_flow_ratio)
    };
    // Tower size: simulate the exact busiest layer's pair-specific purge lengths at each incoming
    // slot's real flow ratio inside the perimeter shell(s).
    let m = &cfg.slice.machine;
    let w = t.line_width_factor * m.nozzle_diameter_mm;

    let mut sim_slot = initial;
    let mut max_layer_need = 0.0f64;
    for (order, &(_, h)) in orders.iter().zip(references) {
        let area = bead_cross_section_area_mm2(w, h);
        let (layer_need, _) = layer_purge_length(
            order,
            &mut sim_slot,
            area,
            |from, to| purge_volume_mm3(cfg, purge_volumes, from, to),
            slot_flow,
            |s| {
                if t.sparse_ribs {
                    s + MAX_RIB_SPACING
                } else {
                    s
                }
            },
        );
        max_layer_need = max_layer_need.max(layer_need);
    }
    let area = bead_cross_section_area_mm2(w, references[0].1);
    let fallback_need = t.purge_volume_mm3 / (area * cfg.quality.filament_flow_ratio);
    let need = 1.05
        * max_layer_need.max(if total_changes > 0 {
            0.0
        } else {
            fallback_need
        });
    let mut side = t.min_width_mm;
    while Serpentine::new(&TowerGeometry {
        lo: [0.0, 0.0],
        hi: [side, side],
        line_width_mm: w,
        corner_radius_mm: t.corner_radius_mm,
        hollow_shell: t.hollow_stabilizing_shell,
    })
    .capacity()
        < need
    {
        side += 0.5;
        if side > 120.0 {
            return Err(SlicerError::InvalidConfig(
                "prime tower would exceed 120 mm to hold one layer's purges".into(),
            ));
        }
    }

    // Compute the common reachable XY intersection across the machine bed and every slot's nozzle
    // reach so EVERY active extruder (including X2D right Bowden X >= 20.5) can safely prime.
    let (reach_lo, reach_hi) = zones
        .iter()
        .filter_map(|z| z.slot_profile.reachable_xy_mm)
        .fold(m.bed_xy_bounds(), intersect_xy);
    if !(reach_hi[0] > reach_lo[0] && reach_hi[1] > reach_lo[1]) {
        return Err(SlicerError::InvalidConfig(
            "no common reachable XY bed region shared across configured extruders".into(),
        ));
    }

    // Compute union part footprint across all zones.
    let mut plo = [f64::INFINITY; 3];
    let mut phi = [f64::NEG_INFINITY; 3];
    for zp in zones.iter() {
        let (zlo, zhi) = zp.stage1.plan.bed_bounds_mm;
        for a in 0..3 {
            plo[a] = plo[a].min(zlo[a]);
            phi[a] = phi[a].max(zhi[a]);
        }
    }
    let half = 0.5 * side;
    let edge = 2.0;
    let center = match t.center_xy_mm {
        Some(c) => c,
        None => {
            let cy = (0.5 * (plo[1] + phi[1]))
                .min(reach_hi[1] - edge - half)
                .max(reach_lo[1] + edge + half);
            let cx = (0.5 * (plo[0] + phi[0]))
                .min(reach_hi[0] - edge - half)
                .max(reach_lo[0] + edge + half);
            let right_c = [phi[0] + t.margin_mm + half, cy];
            let left_c = [plo[0] - t.margin_mm - half, cy];
            let back_c = [cx, phi[1] + t.margin_mm + half];
            let front_c = [cx, plo[1] - t.margin_mm - half];
            let corners = [
                [reach_hi[0] - edge - half, reach_hi[1] - edge - half],
                [reach_lo[0] + edge + half, reach_hi[1] - edge - half],
                [reach_hi[0] - edge - half, reach_lo[1] + edge + half],
                [reach_lo[0] + edge + half, reach_lo[1] + edge + half],
            ];
            let fits = |c: [f64; 2]| {
                let lo = [c[0] - half, c[1] - half];
                let hi = [c[0] + half, c[1] + half];
                let in_reach = lo[0] >= reach_lo[0] + edge - 1e-9
                    && hi[0] <= reach_hi[0] - edge + 1e-9
                    && lo[1] >= reach_lo[1] + edge - 1e-9
                    && hi[1] <= reach_hi[1] - edge + 1e-9
                    && m.contains_bed_xy(lo)
                    && m.contains_bed_xy(hi);
                let overlaps = lo[0] < phi[0] + t.margin_mm - 1e-9
                    && hi[0] > plo[0] - t.margin_mm + 1e-9
                    && lo[1] < phi[1] + t.margin_mm - 1e-9
                    && hi[1] > plo[1] - t.margin_mm + 1e-9;
                in_reach && !overlaps
            };
            // Measure remaining clearance from the tower box to the nearest reachable bed wall.
            let bed_clearance = |c: [f64; 2]| -> f64 {
                let lo = [c[0] - half, c[1] - half];
                let hi = [c[0] + half, c[1] + half];
                (lo[0] - reach_lo[0])
                    .min(reach_hi[0] - hi[0])
                    .min(lo[1] - reach_lo[1])
                    .min(reach_hi[1] - hi[1])
            };
            let chosen = match t.preferred_side {
                PrimeTowerSide::Auto => {
                    // Pick the cardinal side with the greatest clear bed room (breaking near-ties
                    // deterministically in +X, -X, +Y, -Y order), falling back to corners.
                    let cardinals = [right_c, left_c, back_c, front_c];
                    let best_cardinal = cardinals
                        .into_iter()
                        .enumerate()
                        .filter(|&(_, c)| fits(c))
                        .max_by(|(ia, a), (ib, b)| {
                            let ca = bed_clearance(*a);
                            let cb = bed_clearance(*b);
                            if (ca - cb).abs() > 1.0 {
                                ca.total_cmp(&cb)
                            } else {
                                ib.cmp(ia)
                            }
                        })
                        .map(|(_, c)| c);
                    best_cardinal.or_else(|| corners.into_iter().find(|&c| fits(c)))
                }
                side_pref => {
                    let ordered = match side_pref {
                        PrimeTowerSide::Right => [right_c, left_c, back_c, front_c],
                        PrimeTowerSide::Left => [left_c, right_c, back_c, front_c],
                        PrimeTowerSide::Back => [back_c, front_c, right_c, left_c],
                        PrimeTowerSide::Front => [front_c, back_c, right_c, left_c],
                        PrimeTowerSide::Auto => unreachable!(),
                    };
                    ordered.into_iter().chain(corners).find(|&c| fits(c))
                }
            };
            chosen.ok_or_else(|| SlicerError::ExceedsBuildVolume {
                part: Some("part beside its prime tower".into()),
                part_mm: [
                    phi[0] - plo[0] + 2.0 * (side + t.margin_mm),
                    phi[1] - plo[1],
                    phi[2],
                ],
                bed_mm: m.bed_size_mm,
            })?
        }
    };
    let corner_radius_mm = t.corner_radius_mm.min(0.25 * side);
    let tower = TowerGeometry {
        lo: [center[0] - half, center[1] - half],
        hi: [center[0] + half, center[1] + half],
        line_width_mm: w,
        corner_radius_mm,
        hollow_shell: t.hollow_stabilizing_shell,
    };
    let in_common_reach = tower.lo[0] >= reach_lo[0] - 1e-6
        && tower.hi[0] <= reach_hi[0] + 1e-6
        && tower.lo[1] >= reach_lo[1] - 1e-6
        && tower.hi[1] <= reach_hi[1] + 1e-6;
    if !m.contains_bed_xy(tower.lo) || !m.contains_bed_xy(tower.hi) || !in_common_reach {
        return Err(SlicerError::InvalidConfig(
            "prime tower does not fit inside all active extruders' reachable bed bounds".into(),
        ));
    }
    let overlaps_part = tower.lo[0] < phi[0] + t.margin_mm - 1e-9
        && tower.hi[0] > plo[0] - t.margin_mm + 1e-9
        && tower.lo[1] < phi[1] + t.margin_mm - 1e-9
        && tower.hi[1] > plo[1] - t.margin_mm + 1e-9;
    if overlaps_part {
        return Err(SlicerError::InvalidConfig(
            "prime tower overlaps the part footprint (plus margin)".into(),
        ));
    }

    // Keep unified part bed bounds on zone[0] for downstream packagers.
    if let Some(first) = zones.first_mut() {
        first.stage1.plan.bed_bounds_mm = (plo, phi);
    }

    Ok(tower)
}
