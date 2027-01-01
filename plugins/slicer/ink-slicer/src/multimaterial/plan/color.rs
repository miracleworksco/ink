//! Palette recipes are local material assignments on real SDF slices. All
//! regions and the purge tower advance along one monotone sequence of Z stops.

use super::{
    MmPlan, MultiMaterialConfig, SlotMaterialConfig, build::plan_inner,
    materials::zone_slice_config,
};
use crate::multimaterial::MultiMaterialPart;
use crate::plan::{
    LayerPlan, PlannedLayer, SliceStage1, assemble_stage1_with_quality, slice_schedule,
};
use crate::{Result, SlicerError};
use rayon::prelude::*;

/// Slice one recipe per source region, in part order. Each recipe contains
/// 1–5 distinct logical CMYKW spool slots with positive percentages summing to
/// 100. Recipe order breaks ties. Source zone IDs are never hardware IDs.
pub fn plan_color_sublayers(
    part: &MultiMaterialPart,
    cfg: &MultiMaterialConfig,
    recipes: &[Vec<(usize, u8)>],
) -> Result<MmPlan> {
    plan_color(part, cfg, recipes, false)
}

/// Use solid backing and shared planes throughout the part. Vertical decals
/// can cross from pure to mixed regions and back within the same column.
pub fn plan_uniform_color_sublayers(
    part: &MultiMaterialPart,
    cfg: &MultiMaterialConfig,
    recipes: &[Vec<(usize, u8)>],
) -> Result<MmPlan> {
    let mut solid = cfg.clone();
    solid.slice.infill_density_override = Some(1.);
    plan_color(part, &solid, recipes, true)
}

fn plan_color(
    part: &MultiMaterialPart,
    cfg: &MultiMaterialConfig,
    recipes: &[Vec<(usize, u8)>],
    uniform: bool,
) -> Result<MmPlan> {
    let settings = cfg.slice.derive()?;
    let machine = &cfg.slice.machine;
    if !machine.name.to_ascii_lowercase().contains("h3c")
        || (machine.nozzle_diameter_mm - 0.4).abs() > 1e-9
        || settings.layer_height_mm != 0.2
        || settings.layer0_height_mm() != 0.2
        || cfg.interlock.is_enabled()
        || cfg.scarf.is_some()
    {
        return Err(SlicerError::InvalidConfig(
            "Palette requires H3C 0.4 mm, 0.20 mm first and nominal layers, no scarf or interlock"
                .into(),
        ));
    }
    if cfg.optical_raster_y && (!cfg.spectrum_weave || cfg.optical_stacks.is_empty()) {
        return Err(SlicerError::InvalidConfig(
            "Y raster requires programmed optical passes".into(),
        ));
    }
    if recipes.len() != part.zones.len() {
        return Err(SlicerError::InvalidConfig(
            "expected one Palette recipe per region".into(),
        ));
    }
    // Keep profiles, reach checks, purge accounting and packaging on the
    // existing (logical slot, geometry) interface, including shared spools.
    let mut physical = MultiMaterialPart {
        name: part.name.clone(),
        zones: Vec::new(),
        interlock_source: None,
    };
    for (source, recipe) in part.zones.iter().zip(recipes) {
        if !(1..=5).contains(&recipe.len())
            || recipe.iter().map(|&(_, p)| u16::from(p)).sum::<u16>() != 100
            || recipe.iter().enumerate().any(|(i, &(s, p))| {
                s >= 5 || p == 0 || recipe[..i].iter().any(|&(other, _)| other == s)
            })
        {
            return Err(SlicerError::InvalidConfig(format!(
                "invalid Palette recipe for {}",
                source.name
            )));
        }
        for &(slot, _) in recipe {
            let mut zone = source.clone();
            zone.slot = slot;
            // A target swatch is not the color of any constituent spool.
            zone.color_rgb = None;
            zone.material = None;
            physical.zones.push(zone);
        }
    }
    plan_inner(&physical, cfg, Some(recipes), uniform)
}

pub(super) type Plane = (f64, f64, f64);

/// Fit the backing between the required first layer and an optical stack.
/// Work in 0.0001 mm Z ticks. The two slope envelopes give the exact min
/// and max thickness at every index. Clipping a common level to them keeps
/// the grid as even as possible and preserves the step bound on both sides.
fn optical_grid(end: i64, pass_mm: f64, count: usize) -> Result<Vec<Plane>> {
    let invalid = || {
        SlicerError::InvalidGeometry(
            "cannot fit programmed optical passes and a printable backing".into(),
        )
    };
    let (min, max) = crate::adaptive_z::layer_height_bounds_mm(0.4)?;
    let ticks = |x: f64| (x * 10000.).round() as i64;
    let step = ticks(crate::adaptive_z::MAX_LAYER_HEIGHT_STEP_MM);
    let first = ticks(0.2);
    let pass = ticks(pass_mm);
    if count == 0
        || !(ticks(min)..=ticks(max)).contains(&pass)
        || (pass_mm * 10000. - pass as f64).abs() > 1e-7
    {
        return Err(invalid());
    }
    let depth = end - count as i64 * pass;
    if depth < first {
        return Err(invalid());
    }
    let (min, max) = (ticks(min), ticks(max));
    let mut counts: Vec<_> =
        (1 + (depth - first + max - 1) / max..=1 + (depth - first) / min).collect();
    counts.sort_unstable_by_key(|&n| (n * first - depth).abs());
    for n in counts {
        let bounds: Vec<_> = (0..n)
            .map(|i| {
                let lo = min.max(first - i * step).max(pass - (n - i) * step);
                let hi = max.min(first + i * step).min(pass + (n - i) * step);
                (lo, hi)
            })
            .collect();
        if bounds.iter().any(|&(lo, hi)| lo > hi) {
            continue;
        }
        let sum = |v: i64| bounds.iter().map(|&(a, b)| v.clamp(a, b)).sum::<i64>();
        if sum(min) > depth || sum(max) < depth {
            continue;
        }
        let (mut left, mut right) = (min, max);
        while left < right {
            let level = (left + right + 1) / 2;
            if sum(level) <= depth {
                left = level;
            } else {
                right = level - 1;
            }
        }
        let mut extra = depth - sum(left);
        let backing = bounds.iter().map(|&(lo, hi)| {
            let tick = i64::from(extra > 0 && lo <= left && left < hi);
            extra -= tick;
            left.clamp(lo, hi) + tick
        });
        let mut z = 0;
        let mut prev = first;
        let mut planes = Vec::new();
        for height in backing.chain(std::iter::repeat_n(pass, count)) {
            if (prev - height).abs() > step {
                return Err(invalid());
            }
            let top = z + height;
            planes.push((
                (z + top) as f64 / 20000.,
                top as f64 / 10000.,
                height as f64 / 10000.,
            ));
            z = top;
            prev = height;
        }
        if z != end {
            return Err(invalid());
        }
        return Ok(planes);
    }
    Err(invalid())
}

/// Retain whole nominal layers under a raised swatch. Interval bounds are
/// conservative: an uncertain band is sliced at full color resolution.
fn planes(
    part: &MultiMaterialPart,
    cfg: &MultiMaterialConfig,
    groups: &[(usize, &[(usize, u8)])],
) -> Result<(Vec<Plane>, Vec<Plane>)> {
    let height = part.zones[0].field.size_mm()[2];
    // Units of the serialized Z word. Snap only SDF bound refinement noise.
    let mut end = (height * 10000.).round() as i64;
    // The SDF bounds enclose each face to within 0.0005 mm. Recover
    // hundredth-mm layer boundaries only within that combined uncertainty.
    let nominal = ((end + 50) / 100) * 100;
    if (end - nominal).abs() <= 10 {
        end = nominal;
    }
    if let Some(pass) = cfg.optical_pass_mm {
        let count = cfg.optical_stacks.values().map(Vec::len).max().unwrap_or(0);
        let grid = optical_grid(end, pass, count)?;
        return Ok((grid.clone(), grid));
    }
    let mixed = |base: i64| {
        groups.iter().enumerate().any(|(region, &(i, r))| {
            if r.len() == 1 && !cfg.optical_stacks.contains_key(&region) {
                return false;
            }
            let field = &part.zones[i].field;
            let (mut lo, mut hi) = field.bed_bounds();
            lo[2] = base as f64 / 10000. + 0.04;
            hi[2] = (base + 2000) as f64 / 10000. - 0.04;
            field.eval_interval_box(lo, hi).lo <= 0.
        })
    };
    let mut fine = Vec::new();
    let mut coarse = Vec::new();
    let mut top = 0;
    let mut append = |steps: &[i64]| {
        let plane = |a: i64, b: i64| {
            (
                (a + b) as f64 / 20000.,
                b as f64 / 10000.,
                (b - a) as f64 / 10000.,
            )
        };
        let bottom = top;
        for &h in steps {
            fine.push(plane(top, top + h));
            top += h;
        }
        coarse.push(plane(bottom, top));
    };
    append(&[2000]);
    let mut base = 2000;
    while end - base >= 3400 && !mixed(base) {
        append(&[2000]);
        base += 2000;
    }
    // Both the tower and adjoining coarse region must stay within the 0.06 step bound.
    // Fit the final span to the real part top instead of rounding each grid.
    let mut left = end - base;
    // Balanced ramp: 0.24, 0.20, 0.16 coarse layers. Each alternating
    // strand totals 0.30 mm. Swapping one 0.08 pass between strands
    // also permits 40:60 on a 0.80 mm patch with the same global stops.
    if left == 6000 || left >= 7600 {
        append(&[1400, 1000]);
        append(&[800, 1200]);
        let tail = left - 6000;
        left -= 4400;
        // A nominal 0.20 pass followed by 0.26..0.30 would exceed
        // the 0.06 step limit. Share that remainder across the remaining
        // pairs, including the third, starting from the 0.20 second pass.
        let excess = tail % 2000;
        if tail >= 4000 && excess > 600 && excess < 1000 {
            let count = (left + 1000) / 2000;
            for n in (1..=count).rev() {
                let h = left / n;
                append(&[h / 2, h - h / 2]);
                left -= h;
            }
        } else {
            // After 0.16, a tail over 0.22 needs at least two pairs.
            // If those would be too thin, share the span with this pair.
            let third = if tail > 2200 && tail < 3200 {
                (1600 + tail) / 2
            } else {
                1600
            };
            append(&[third / 2, third - third / 2]);
            left -= third;
        }
    } else if left >= 3800 {
        append(&[1400, 800]);
        left -= 2200;
        if left == 1800 || left >= 3400 {
            append(&[900, 900]);
            left -= 1800;
        }
    } else if left >= 3000 {
        append(&[1400]);
        left -= 1400;
    }
    while left > 0 {
        let count = ((left + 1000) / 2000).max(1);
        let h = if left >= 4000 { 2000 } else { left / count };
        if end - base >= 3000 && h >= 1600 {
            append(&[h / 2, h - h / 2]);
        } else {
            append(&[h]);
        }
        left -= h;
    }
    let (min, max) = crate::adaptive_z::layer_height_bounds_mm(0.4)?;
    for grid in [&fine, &coarse] {
        let mut prev = 0.2;
        for &(_, _, h) in grid {
            if h < min - 1e-8
                || h > max + 1e-8
                || (prev - h).abs() > crate::adaptive_z::MAX_LAYER_HEIGHT_STEP_MM + 1e-8
            {
                return Err(SlicerError::InvalidGeometry(format!(
                    "no printable Palette ramp for {height:.4} mm part"
                )));
            }
            prev = h;
        }
    }
    if top != end {
        return Err(SlicerError::InvalidGeometry(
            "part shorter than Palette bed layer".into(),
        ));
    }
    Ok((fine, coarse))
}

/// Keep the mix even through the depth and minimize final volume error.
/// Evaluate all schedules through eight passes. For thicker relief, keep
/// the 256 best prefixes so a thick early pass can still be corrected.
fn pair_schedule(volumes: &[f64], percent: u8) -> Vec<usize> {
    let target = f64::from(percent) / 100.;
    let n = volumes.len();
    let mean = volumes.iter().sum::<f64>() / n as f64;
    let mut beam = vec![(0u32, 0.0, 0.0)];
    let mut next = Vec::with_capacity(512);
    for (i, &v) in volumes.iter().enumerate() {
        next.clear();
        for &(mask, deficit, cost) in &beam {
            for tool in [0u32, 1] {
                let bits = mask | (tool << i);
                let delta = deficit + v * (target - f64::from(tool == 0));
                let mut score = cost + delta * delta;
                // Charge one typical pass per face reversed from recipe order.
                if i == 0 && tool == 1 {
                    score += mean * mean;
                }
                if i + 1 == n {
                    if bits == 0 || bits == u32::MAX >> (32 - n) {
                        continue;
                    }
                    score += (n as f64 * delta).powi(2);
                    if tool == 0 {
                        score += mean * mean;
                    }
                }
                next.push((bits, delta, score));
            }
        }
        next.sort_unstable_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
        next.truncate(256);
        std::mem::swap(&mut beam, &mut next);
    }
    (0..n).map(|i| ((beam[0].0 >> i) & 1) as usize).collect()
}

pub(super) fn slice_regions(
    part: &MultiMaterialPart,
    cfg: &MultiMaterialConfig,
    recipes: &[Vec<(usize, u8)>],
    profiles: &[SlotMaterialConfig],
    uniform: bool,
) -> Result<Vec<(SliceStage1, bool)>> {
    if profiles.iter().any(|p| {
        !p.material.name.to_ascii_uppercase().contains("PLA")
            || p.flow_ratio.unwrap_or(cfg.quality.filament_flow_ratio)
                != profiles[0]
                    .flow_ratio
                    .unwrap_or(cfg.quality.filament_flow_ratio)
            || p.material.hole_xy_compensation_mm != profiles[0].material.hole_xy_compensation_mm
    }) {
        return Err(SlicerError::InvalidConfig(
            "Palette needs PLA slots with common flow ratio and hole compensation".into(),
        ));
    }
    let mut start = 0;
    let groups: Vec<_> = recipes
        .iter()
        .map(|r| {
            let i = start;
            start += r.len();
            (i, r.as_slice())
        })
        .collect();
    part.zones[0].field.placed_on_bed(&cfg.slice.machine)?;
    let (fine, coarse) = planes(part, cfg, &groups)?;
    let mut rows = if cfg.spectrum_weave {
        super::weave::plan(part, cfg, &groups, &fine)?
    } else {
        vec![None; groups.len()]
    };
    for (&region, stack) in &cfg.optical_stacks {
        let Some(Some(paths)) = rows.get_mut(region) else {
            return Err(SlicerError::InvalidConfig(format!(
                "optical stack {region} requires a raster region and --spectrum-weave"
            )));
        };
        super::weave::stack(paths, stack, recipes[region].len(), cfg.optical_raster_y)?;
    }
    let stages = groups
        .par_iter()
        .zip(rows)
        .map(|(&(i, recipe), rows)| {
            let field = &part.zones[i].field;
            let config = zone_slice_config(&cfg.slice, &profiles[i]);
            let placed = field.placed_on_bed(&config.machine)?;

            let local = if uniform || recipe.len() > 1 {
                &fine
            } else {
                &coarse
            };
            let empty: Vec<PlannedLayer> = fine
                .iter()
                .enumerate()
                .map(|(index, &(z_sample_mm, z_gcode_mm, layer_height_mm))| {
                    let layer = LayerPlan {
                        index,
                        z_sample_mm,
                        z_gcode_mm,
                        layer_height_mm,
                        speed_scale: 1.,
                        ..Default::default()
                    };
                    (layer, Default::default(), 0, 0)
                })
                .collect();
            let mut outputs = vec![empty; recipe.len()];
            let woven = rows.is_some();
            if let Some(rows) = rows {
                for (li, pair) in rows.into_iter().enumerate() {
                    for (spool, paths) in outputs.iter_mut().zip(pair) {
                        let (layer, risk, ..) = &mut spool[li];
                        layer.paths = paths;
                        risk.z_gcode_mm = layer.z_gcode_mm;
                    }
                }
                if outputs
                    .iter()
                    .any(|spool| !spool.iter().any(|(l, ..)| l.has_deposition()))
                {
                    return Err(SlicerError::InvalidGeometry(format!(
                        "{} has too few rows for its Palette recipe",
                        part.zones[i].name
                    )));
                }
            } else {
                let layers = slice_schedule(
                    field,
                    &placed,
                    &config,
                    &config.derive()?,
                    &cfg.quality,
                    local,
                    0.,
                    &[],
                )?;
                let mut remaining = layers.iter().filter(|(l, ..)| l.has_deposition()).count();
                if remaining < recipe.len() {
                    return Err(SlicerError::InvalidGeometry(format!(
                        "{} has too few printable layers for its Palette recipe",
                        part.zones[i].name
                    )));
                }
                // Error diffusion by actual bead volume accounts for the bed layer,
                // changing cross sections, skin and sparse infill. Reserve one pass
                // per missing color when a short region runs out of printable layers.
                let mut schedule = if recipe.len() == 2 && remaining <= u32::BITS as usize {
                    let volumes: Vec<_> = layers
                        .iter()
                        .filter(|(l, ..)| l.has_deposition())
                        .map(|(l, ..)| l.volume_mm3(cfg.quality.bridge_flow_ratio))
                        .collect();
                    pair_schedule(&volumes, recipe[0].1)
                } else {
                    Vec::new()
                }
                .into_iter();
                let mut deficit = [0.; 5];
                let mut used = [false; 5];
                for (mut layer, mut risk, graded, thin) in layers {
                    if !layer.has_deposition() {
                        continue;
                    }
                    let volume = layer.volume_mm3(cfg.quality.bridge_flow_ratio);
                    let missing = used[..recipe.len()].iter().filter(|&&u| !u).count();
                    let mut winner = None;
                    for (k, &(_, pct)) in recipe.iter().enumerate() {
                        deficit[k] += volume * f64::from(pct) / 100.;
                        if remaining == missing && used[k] {
                            continue;
                        }
                        if winner.is_none_or(|best| deficit[k] > deficit[best]) {
                            winner = Some(k);
                        }
                    }
                    let k = schedule.next().unwrap_or_else(|| winner.unwrap());
                    used[k] = true;
                    deficit[k] -= volume;
                    remaining -= 1;
                    let index = fine.partition_point(|&(_, top, _)| top < layer.z_gcode_mm);
                    layer.index = index;
                    for island in &mut risk.floating_islands {
                        island.layer_index = index;
                    }
                    outputs[k][index] = (layer, risk, graded, thin);
                }
            }
            outputs
                .into_iter()
                .enumerate()
                .map(|(k, layers)| {
                    let slot = zone_slice_config(&cfg.slice, &profiles[i + k]);
                    assemble_stage1_with_quality(
                        &placed,
                        &slot,
                        slot.derive()?,
                        layers,
                        &cfg.quality,
                    )
                    .map(|s| (s, woven))
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(stages.into_iter().flatten().collect())
}

#[test]
fn optical_grid_obeys_both_interfaces() {
    let grid = optical_grid(14400, 0.08, 8).unwrap();
    let expected = [
        0.2, 0.46, 0.66, 0.8, 0.88, 0.96, 1.04, 1.12, 1.2, 1.28, 1.36, 1.44,
    ];
    assert!(grid.iter().map(|p| p.1).eq(expected));
    for i in 8..=28 {
        let h = f64::from(i) / 100.;
        for depth in [5000, 7600, 8000, 9001, 10000, 12753, 22000] {
            let result = optical_grid(depth + i64::from(i) * 800, h, 8);
            if depth == 5000 && i > 22 {
                // A 0.50 backing can't be 0.20+0.30. Splitting the last
                // 0.30 needs >=0.14 in the middle, leaving <=0.16 at the top.
                assert!(result.is_err(), "impossible backing for {h}");
                continue;
            }
            let grid = result.unwrap_or_else(|e| panic!("pass {h}, backing {depth}: {e}"));
            let stops = grid.len() - 8;
            assert_eq!(grid[0].2, 0.2);
            assert_eq!(grid[stops - 1].1, depth as f64 / 10000.);
            assert!(grid[stops..].iter().all(|p| p.2 == h));
            assert!(
                grid.windows(2)
                    .all(|pair| (pair[0].2 - pair[1].2).abs() <= 0.06 + 1e-9)
            );
        }
    }
    for h in [0., 0.0799, 0.08123, 0.2801, f64::NAN] {
        assert!(optical_grid(14400, h, 8).is_err());
    }
    for top in [6400, 8400, 9400] {
        assert!(optical_grid(top, 0.08, 8).is_err());
    }
}
