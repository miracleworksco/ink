//! Slice material zones, merge alternating phases, and schedule layer tool changes.

use super::materials::{polymer_family, resolve_slot_profile, zone_slice_config};
use super::tower::{build_purge_volume_matrix, place_tower};
use super::{
    MmLayer, MmPlan, MultiMaterialConfig, SlotMaterialConfig, ToolOrdering, ZonePlan,
    machine_nozzle_count,
};
use crate::error::{Result, SlicerError};
use crate::multimaterial::{InterlockPhase, MultiMaterialPart};
use crate::plan::{LayerPlan, SliceStage1, plan_geometry};
use crate::sdf::SdfField;
use rayon::prelude::*;

pub(super) fn layer_deposits(layer: &LayerPlan) -> bool {
    layer.has_deposition()
}

pub(super) fn slots_on_layer(zones: &[ZonePlan], li: usize) -> Vec<usize> {
    let mut s: Vec<usize> = zones
        .iter()
        .filter(|z| {
            z.stage1
                .plan
                .layers
                .get(li)
                .is_some_and(LayerPlan::has_deposition)
        })
        .map(|z| z.slot)
        .collect();
    s.sort_unstable();
    s.dedup();
    s
}

pub(super) fn order_layers(
    per_layer: &[Vec<usize>],
    ordering: ToolOrdering,
) -> (Vec<Vec<usize>>, Vec<usize>, usize) {
    let mut orders = Vec::with_capacity(per_layer.len());
    let mut changes = Vec::with_capacity(per_layer.len());
    let mut cur: Option<usize> = None;
    let initial = per_layer
        .iter()
        .find_map(|s| s.first().copied())
        .unwrap_or(0);
    for (li, slots) in per_layer.iter().enumerate() {
        let mut order = slots.clone();
        if ordering == ToolOrdering::CarryOver {
            if let Some(c) = cur
                && let Some(pos) = order.iter().position(|&s| s == c)
            {
                let carried = order.remove(pos);
                order.insert(0, carried);
            }
            // Look ahead to the next non-empty layer: when 3+ tools print on this layer, finish
            // on a tool that also appears on the next layer so it carries over cleanly.
            if order.len() >= 3
                && let Some(next_slots) = per_layer[(li + 1)..].iter().find(|s| !s.is_empty())
                && !next_slots.contains(order.last().unwrap())
                && let Some(rel_pos) = order[1..].iter().position(|s| next_slots.contains(s))
            {
                let chosen = order.remove(1 + rel_pos);
                order.push(chosen);
            }
        }
        let mut n = 0;
        for &s in &order {
            if cur.is_some_and(|c| c != s) {
                n += 1;
            }
            cur = Some(s);
        }
        orders.push(order);
        changes.push(n);
    }
    (orders, changes, initial)
}

/// The same CMYKW tool can appear on both sides of a layer boundary. Resolve
/// these choices across the whole stack, without changing any recipe assignments.
/// Palette uses one flow ratio, so with equal purge volumes the old per-layer
/// change counts bound both tower width and every supporting stripe below it.
fn carry_palette(orders: &mut [Vec<usize>], changes: &mut [usize]) {
    // Palette recipes use only 0..5. The extra state represents startup.
    const START: usize = 5;
    let mut ends = vec![[START; START + 1]; orders.len()];
    let mut suffix = [0usize; START + 1];
    for (i, tools) in orders.iter().enumerate().rev() {
        if tools.is_empty() {
            continue;
        }
        let next = suffix;
        suffix.fill(usize::MAX);
        for incoming in 0..=START {
            // All tools are visited exactly once. Only the first and last
            // matter for carries. Prefer the existing last tool on ties.
            for &last in tools.iter().rev() {
                let carry = tools.contains(&incoming) && (incoming != last || tools.len() == 1);
                let count = tools.len() - usize::from(incoming == START || carry);
                let cost = next[last].saturating_add(count);
                if count <= changes[i] && cost < suffix[incoming] {
                    suffix[incoming] = cost;
                    ends[i][incoming] = last;
                }
            }
        }
    }
    if suffix[START] >= changes.iter().sum() {
        return;
    }
    let mut incoming = START;
    for (i, tools) in orders.iter_mut().enumerate() {
        if tools.is_empty() {
            continue;
        }
        let last = ends[i][incoming];
        // Move the incoming tool to the front unless needed at the end.
        tools.sort_by_key(|&slot| (slot == last, slot != incoming));
        changes[i] = tools.len() - usize::from(incoming == START || tools[0] == incoming);
        incoming = last;
    }
}

/// Plan every zone (with optional SDF mechanical interlocks & per-slot materials), interleave
/// tools per layer with carry-over minimization, and place/size the collision-free prime tower.
pub fn plan_multimaterial(part: &MultiMaterialPart, cfg: &MultiMaterialConfig) -> Result<MmPlan> {
    plan_inner(part, cfg, None, false)
}

pub(super) fn plan_inner(
    part: &MultiMaterialPart,
    cfg: &MultiMaterialConfig,
    recipes: Option<&[Vec<(usize, u8)>]>,
    uniform: bool,
) -> Result<MmPlan> {
    let t = &cfg.tower;
    t.validate()?;
    if t.sparse_ribs
        && (recipes.is_none()
            || t.hollow_stabilizing_shell
            || t.corner_radius_mm != 0.
            || t.line_width_factor != 2.)
    {
        return Err(SlicerError::InvalidConfig(
            "sparse ribs require a rectangular Full Spectrum tower with double-width lines".into(),
        ));
    }
    if let Some(spread) = cfg.max_bed_temp_spread_c
        && (!spread.is_finite() || !(0.0..=100.0).contains(&spread))
    {
        return Err(SlicerError::InvalidConfig(format!(
            "max_bed_temp_spread_c must be in [0, 100] C, got {spread}"
        )));
    }
    if let Some(s) = &cfg.scarf {
        s.validate()?;
    }
    cfg.quality.validate()?;
    cfg.interlock.validate()?;
    for (slot, sp) in &cfg.slot_materials {
        if *slot > 15 {
            return Err(SlicerError::InvalidConfig(format!(
                "slot_materials key {slot} out of range (0..=15)"
            )));
        }
        sp.validate()?;
    }
    if part.zones.is_empty() {
        return Err(SlicerError::InvalidGeometry("no material zones".into()));
    }

    // Resolve slot profiles and enforce nozzle count and common filament diameter.
    let max_nozzles = machine_nozzle_count(&cfg.slice.machine, cfg.independent_extruders);
    let slot_profiles: Vec<SlotMaterialConfig> = part
        .zones
        .iter()
        .map(|z| resolve_slot_profile(z.slot, z.material.as_deref(), cfg))
        .collect::<Result<_>>()?;
    let base_fil_diam = slot_profiles[0].material.filament_diameter_mm;
    for (z, sp) in part.zones.iter().zip(&slot_profiles) {
        sp.validate()?;
        let nid = sp.nozzle_id.unwrap_or(0);
        if nid >= max_nozzles {
            return Err(SlicerError::InvalidConfig(format!(
                "zone '{}' (slot T{}) maps to physical nozzle {nid}, but machine '{}' only has {max_nozzles} physical nozzle(s)",
                z.name, z.slot, cfg.slice.machine.name
            )));
        }
        if (sp.material.filament_diameter_mm - base_fil_diam).abs() > 1e-3 {
            return Err(SlicerError::InvalidConfig(format!(
                "zone '{}' (slot T{}) uses filament diameter {:.2} mm, which conflicts with {:.2} mm on slot T{}",
                z.name, z.slot, sp.material.filament_diameter_mm, base_fil_diam, part.zones[0].slot
            )));
        }
    }

    // Validate shared build-plate and chamber thermal compatibility across all slots.
    let max_bed_spread = cfg.max_bed_temp_spread_c.unwrap_or(40.0);
    let mut min_bed_c = f64::INFINITY;
    let mut max_bed_c = f64::NEG_INFINITY;
    let mut max_init_bed_c = f64::NEG_INFINITY;
    let mut max_chamber_c: Option<f64> = None;
    for sp in &slot_profiles {
        let bt = sp.material.bed_temp_c;
        let ibt = sp.material.effective_initial_layer_bed_temp_c();
        min_bed_c = min_bed_c.min(bt);
        max_bed_c = max_bed_c.max(bt);
        max_init_bed_c = max_init_bed_c.max(ibt);
        if let Some(ct) = sp.material.chamber_temp_c {
            max_chamber_c = Some(max_chamber_c.map_or(ct, |cur| cur.max(ct)));
        }
    }
    if max_bed_c - min_bed_c > max_bed_spread + 1e-6 {
        return Err(SlicerError::InvalidConfig(format!(
            "incompatible bed temperatures across multi-material slots: range {:.0}..{:.0} C exceeds {:.0} C max spread",
            min_bed_c, max_bed_c, max_bed_spread
        )));
    }
    if let Some(ch_c) = max_chamber_c
        && ch_c >= 45.0
    {
        for (z, sp) in part.zones.iter().zip(&slot_profiles) {
            if polymer_family(&sp.material.name) == "PLA" && sp.material.chamber_temp_c.is_none() {
                return Err(SlicerError::InvalidConfig(format!(
                    "incompatible chamber temperature: heated chamber {:.0} C softens low-Tg PLA on zone '{}' (slot T{})",
                    ch_c, z.name, z.slot
                )));
            }
        }
    }

    // Build exact SDF mechanical interlock fields if configured.
    let interlock_set = part.build_interlock_fields(&cfg.interlock)?;

    // Plan raw zones (and paired even/odd interlock fields when enabled) in parallel.
    let plan_zone = |idx: usize, field: &SdfField| {
        let zcfg = zone_slice_config(&cfg.slice, &slot_profiles[idx]);
        plan_geometry(field, &zcfg, &cfg.quality)
    };
    let raw_stage1s: Vec<(SliceStage1, bool)> = if let Some(recipes) = recipes {
        super::color::slice_regions(part, cfg, recipes, &slot_profiles, uniform)?
    } else {
        part.zones
            .par_iter()
            .enumerate()
            .map(|(idx, z)| plan_zone(idx, &z.field).map(|s| (s, false)))
            .collect::<Result<Vec<_>>>()?
    };

    let n_layers = raw_stage1s
        .iter()
        .map(|(s, _)| s.plan.layers.len())
        .max()
        .unwrap_or(0);
    let lh = raw_stage1s[0].0.plan.settings.layer_height_mm;
    for (s, _) in &raw_stage1s {
        if (s.plan.settings.layer_height_mm - lh).abs() > 1e-9 {
            return Err(SlicerError::SlicingFailed(
                "zones sliced at different layer heights".into(),
            ));
        }
    }

    let mut zones: Vec<_> = part
        .zones
        .iter()
        .zip(raw_stage1s)
        .zip(&slot_profiles)
        .map(|((z, (stage1, woven)), slot_profile)| ZonePlan {
            woven,
            color_region: None,
            name: z.name.clone(),
            slot: z.slot,
            color_rgb: z.color_rgb,
            material_name: z.material.clone(),
            slot_profile: slot_profile.clone(),
            stage1,
            even_field: None,
            odd_field: None,
        })
        .collect();
    if let Some(recipes) = recipes {
        let sources = recipes
            .iter()
            .enumerate()
            .flat_map(|(i, r)| std::iter::repeat_n(i, r.len()));
        for (zone, source) in zones.iter_mut().zip(sources) {
            zone.color_region = Some(source);
        }
    }
    let mut layer_phases = vec![None; n_layers];
    let mut interlocked_pairs = Vec::new();
    if let Some(iset) = interlock_set {
        let plan_phase = |fields: &[Option<SdfField>]| {
            fields
                .par_iter()
                .enumerate()
                .map(|(idx, field)| field.as_ref().map(|f| plan_zone(idx, f)).transpose())
                .collect::<Result<Vec<_>>>()
        };
        let even_stage1s = plan_phase(&iset.even_fields)?;
        let odd_stage1s = plan_phase(&iset.odd_fields)?;

        // Determine per-layer interlock phase: only interlock layers where at least one touching
        // pair of raw zones are both actively depositing, avoiding any Z-bleed on single-zone layers.
        for (li, phase_slot) in layer_phases.iter_mut().enumerate() {
            let active = |i: usize| {
                zones[i]
                    .stage1
                    .plan
                    .layers
                    .get(li)
                    .is_some_and(LayerPlan::has_deposition)
            };
            if iset
                .touching_pairs
                .iter()
                .any(|&(i, j)| active(i) && active(j))
            {
                let band = li / cfg.interlock.period_layers;
                *phase_slot = Some(if band.is_multiple_of(2) {
                    InterlockPhase::Even
                } else {
                    InterlockPhase::Odd
                });
            }
        }

        for (idx, ((zone, even), odd)) in zones
            .iter_mut()
            .zip(even_stage1s)
            .zip(odd_stage1s)
            .enumerate()
        {
            for (li, phase) in layer_phases.iter().enumerate() {
                if let Some(ph) = phase
                    && let Some(dst) = zone.stage1.plan.layers.get_mut(li)
                {
                    let src = match ph {
                        InterlockPhase::Even => even.as_ref(),
                        InterlockPhase::Odd => odd.as_ref(),
                    };
                    match src.and_then(|s| s.plan.layers.get(li)) {
                        Some(src) => *dst = src.clone(),
                        // An absorbed or empty zone prints nothing in this phase.
                        None => dst.paths.clear(),
                    }
                }
            }
            zone.even_field = iset.even_fields[idx].clone();
            zone.odd_field = iset.odd_fields[idx].clone();
        }
        interlocked_pairs = iset.touching_pairs;
    }

    // Verify per-nozzle reach bounds on EVERY path (both depositing AND travel moves!).
    for zp in &zones {
        if let Some((rlo, rhi)) = zp.slot_profile.reachable_xy_mm {
            for layer in &zp.stage1.plan.layers {
                for p in &layer.paths {
                    for seg in &p.segments {
                        for pt in [seg.start(), seg.end()] {
                            if pt[0] < rlo[0] - 1e-3
                                || pt[0] > rhi[0] + 1e-3
                                || pt[1] < rlo[1] - 1e-3
                                || pt[1] > rhi[1] + 1e-3
                            {
                                return Err(SlicerError::InvalidGeometry(format!(
                                    "zone '{}' (slot T{}) move ({:.2}, {:.2}) exceeds nozzle reachable XY [{:.2},{:.2}]..[{:.2},{:.2}]",
                                    zp.name, zp.slot, pt[0], pt[1], rlo[0], rlo[1], rhi[0], rhi[1]
                                )));
                            }
                        }
                    }
                }
            }
        }
        if let Some(max_z) = zp.slot_profile.max_z_mm
            && let Some(top) = zp
                .stage1
                .plan
                .layers
                .iter()
                .rev()
                .find(|l| l.has_deposition())
            && top.z_gcode_mm > max_z + 1e-3
        {
            return Err(SlicerError::InvalidGeometry(format!(
                "zone '{}' (slot T{}) top Z {:.2} mm exceeds nozzle reachable height {:.2} mm",
                zp.name, zp.slot, top.z_gcode_mm, max_z
            )));
        }
    }

    // The shared SDF bounds may extend above the last printable contour.
    // Discard only the empty suffix. Intermediate stops can still support a
    // tower or coincide with the middle of another region's thicker pass.
    let mut per_layer: Vec<Vec<usize>> = (0..n_layers).map(|i| slots_on_layer(&zones, i)).collect();
    if recipes.is_some() {
        while per_layer.last().is_some_and(Vec::is_empty) {
            per_layer.pop();
        }
    }
    let n_layers = per_layer.len();
    let purge_volumes = build_purge_volume_matrix(&zones, cfg);
    let (mut orders, mut changes, mut initial) = order_layers(&per_layer, cfg.ordering);
    if recipes.is_some_and(|r| r.iter().any(|mix| mix.len() > 1))
        && cfg.ordering == ToolOrdering::CarryOver
        && purge_volumes.values().all(|&v| v == t.purge_volume_mm3)
    {
        carry_palette(&mut orders, &mut changes);
        initial = orders.iter().flatten().next().copied().unwrap_or(initial);
    }
    let (_, fixed_changes, _) = order_layers(&per_layer, ToolOrdering::Fixed);
    let total_changes: usize = changes.iter().sum();
    if total_changes > 0 && t.z_hop_mm < 0.1 {
        return Err(SlicerError::InvalidConfig(format!(
            "prime tower z_hop_mm must be >= 0.1 mm when toolchanges occur (got {})",
            t.z_hop_mm
        )));
    }
    let last_change_layer = changes.iter().rposition(|&c| c > 0);

    // The tower follows every global Z stop, even where the adjacent part
    // prints a thicker bead spanning several stops.
    let references: Vec<_> = (0..n_layers)
        .map(|i| {
            zones
                .iter()
                .filter_map(|z| z.stage1.plan.layers.get(i))
                .min_by(|a, b| a.layer_height_mm.total_cmp(&b.layer_height_mm))
                .map(|l| (l.z_gcode_mm, l.layer_height_mm))
                .expect("longest zone spans all layers")
        })
        .collect();
    let tower = place_tower(
        cfg,
        &mut zones,
        &references,
        &orders,
        initial,
        total_changes,
        &purge_volumes,
    )?;

    let layers: Vec<MmLayer> = (0..n_layers)
        .map(|i| {
            let reference = references[i];
            MmLayer {
                index: i,
                z_gcode_mm: reference.0,
                layer_height_mm: reference.1,
                order: orders[i].clone(),
                tool_changes: changes[i],
                tower: last_change_layer.is_some_and(|l| i <= l),
                interlock_phase: layer_phases[i],
            }
        })
        .collect();

    Ok(MmPlan {
        part_name: part.name.clone(),
        config: cfg.clone(),
        zones,
        layers,
        tower,
        initial_slot: initial,
        tool_changes: total_changes,
        fixed_order_tool_changes: fixed_changes.iter().sum(),
        interlocked_pairs,
        purge_volumes,
        bed_temp_c: max_bed_c,
        initial_layer_bed_temp_c: max_init_bed_c,
        chamber_temp_c: max_chamber_c,
        support_interface_slot: None,
    })
}
