//! Whole-layer bands are applied during slicing. For a region cutting a
//! layer, slice the real part under both policies and splice the affected
//! centerlines. Slicing the mask as a solid would invent walls at every cut.
use super::*;
use crate::{
    MotionQualityConfig, PathRole, PathSegment, SdfField, SliceStage1, ToolPath,
    contour::SliceField2D,
    plan::{
        geometry_for_recipe,
        layer::{should_retract_travel, travel_crosses_air},
    },
};

impl Recipe {
    pub(super) fn regional_geometry(
        &self,
        sdf: &SdfField,
        c: &SliceConfig,
        q: &MotionQualityConfig,
    ) -> Result<SliceStage1> {
        let placed = sdf.placed_on_bed(&c.machine)?;
        let (lo, hi) = placed.bed_bounds();
        let mut shells = vec![];
        let mut fills = vec![];
        for d in &self.directives {
            let (out, id) = match d {
                Directive::Shell { region, .. } => (&mut shells, region),
                Directive::Fill { region, .. } => (&mut fills, region),
                _ => continue,
            };
            if id == "part" {
                continue;
            }
            let mask = self.regions[id].resolve(&self.bodies, placed.bed_offset())?;
            if !mask.is_box()
                || (0..2).any(|i| mask.bounds.min[i] > lo[i] || mask.bounds.max[i] < hi[i])
            {
                out.push((d, mask));
            }
        }
        let with_fill = |base: &SliceConfig| -> Result<_> {
            let mut stage = geometry_for_recipe(sdf, base, q, self)?;
            for (d, mask) in &fills {
                let mut change = base.clone();
                d.apply(&mut change);
                let alt = geometry_for_recipe(sdf, &change, q, self)?;
                splice(&mut stage, alt, mask, true, &placed)?;
            }
            Ok(stage)
        };
        let mut stage = with_fill(c)?;
        for (d, mask) in &shells {
            let mut change = c.clone();
            d.apply(&mut change);
            splice(&mut stage, with_fill(&change)?, mask, false, &placed)?;
        }
        if !shells.is_empty() || !fills.is_empty() {
            let summary = &mut stage.report.summary;
            let v = crate::nonplanar::plan_volume_mm3(&stage.plan);
            summary.filament_volume_mm3 = v;
            summary.filament_mass_g = crate::risk::filament_mass_g(v, &stage.plan.material);
            summary.filament_length_mm = v / stage.plan.material.filament_area_mm2();
            summary.total_line_count = 0;
            summary.total_travel_count = 0;
            summary.retract_count = 0;
            for s in stage
                .plan
                .layers
                .iter()
                .flat_map(|l| &l.paths)
                .flat_map(|p| &p.segments)
            {
                if let PathSegment::Travel { retract, .. } = s {
                    summary.total_travel_count += 1;
                    summary.retract_count += usize::from(*retract);
                } else {
                    summary.total_line_count += 1
                }
            }
        }
        Ok(stage)
    }
}

fn splice(
    stage: &mut SliceStage1,
    alt: SliceStage1,
    mask: &Mask,
    fill: bool,
    field: &SdfField,
) -> Result<()> {
    let plan = &mut stage.plan;
    let machine = &plan.machine;
    let quality = &plan.motion_quality;
    let mut affected = false;
    for (i, other) in alt.plan.layers.into_iter().enumerate() {
        let below = i.checked_sub(1).map(|k| plan.layers[k].z_sample_mm);
        let layer = &mut plan.layers[i];
        let z = layer.z_sample_mm;
        if z < mask.bounds.min[2] || z >= mask.bounds.max[2] {
            continue;
        }
        let mut paths = vec![];
        let mut changed = false;
        for (source, inside) in [(&*layer, false), (&other, true)] {
            for path in &source.paths {
                if path.role == PathRole::Travel {
                    continue;
                }
                let vary = if fill {
                    path.role == PathRole::Infill
                } else {
                    !matches!(
                        path.role,
                        PathRole::OuterWall | PathRole::HoleOuterWall | PathRole::Bridge
                    )
                };
                if !vary {
                    if !inside {
                        paths.push(path.clone())
                    }
                    continue;
                }
                changed |= pieces(path, z, mask, inside, &mut paths)?;
            }
        }
        if !changed {
            continue;
        }
        affected = true;
        let slice = SliceField2D::from_slice(
            field,
            field.focus_slice(z, 1.),
            z,
            plan.settings.contour_grid_step_mm,
        );
        layer.paths.clear();
        for path in paths {
            if let Some(prev) = layer.paths.last() {
                let start = prev.segments.last().unwrap().end();
                let end = path.segments[0].start();
                let len = crate::contour::hypot2(start, end);
                if len > 0.0001 {
                    let air = travel_crosses_air(&slice, start, end);
                    let retract = should_retract_travel(
                        Some(prev.role),
                        path.role,
                        len,
                        air,
                        machine.effective_retraction_minimum_travel_mm(),
                        quality.retract_interior_solids,
                        quality.reduce_infill_retraction,
                    );
                    layer.paths.push(ToolPath {
                        role: PathRole::Travel,
                        closed: false,
                        target_iso_level_mm: None,
                        segments: vec![PathSegment::Travel {
                            start,
                            end,
                            feed_mm_s: machine.max_travel_speed_mm_s,
                            retract,
                            crosses_air: air,
                        }],
                    });
                }
            }
            layer.paths.push(path);
        }
        if let Some(below) = below
            && quality.wants_overhangs()
        {
            layer.overhangs = crate::motion_quality::mark_overhangs(
                field,
                &mut layer.paths,
                below,
                layer.layer_height_mm,
                quality,
            );
        }
    }
    if !affected {
        return Err(invalid("region selects no affected planar paths"));
    }
    Ok(())
}

fn pieces(
    path: &ToolPath,
    z: f64,
    mask: &Mask,
    inside: bool,
    out: &mut Vec<ToolPath>,
) -> Result<bool> {
    let mut run = vec![];
    let mut cut = false;
    let mut hit = false;
    let mut emit = |segments: &mut Vec<PathSegment>, closed| {
        if !segments.is_empty() {
            out.push(ToolPath {
                segments: std::mem::take(segments),
                closed,
                role: path.role,
                target_iso_level_mm: path.target_iso_level_mm,
            })
        }
    };
    for seg in &path.segments {
        let PathSegment::Line {
            start,
            end,
            width_mm,
            feed_mm_s,
        } = *seg
        else {
            return Err(invalid("regional paths require linear geometry"));
        };
        let spans = mask.spans(crate::ops::xyz(start, z), crate::ops::xyz(end, z), 0.)?;
        hit |= !spans.is_empty();
        let mut cursor = 0.;
        let at = |t: f64| seg.point_along(seg.length_mm() * t);
        for [a, b] in spans.into_iter().chain([[1., 1.]]) {
            for (l, h, keep) in [(cursor, a, !inside), (a, b, inside)] {
                if h <= l {
                    continue;
                }
                if keep {
                    run.push(PathSegment::Line {
                        start: at(l),
                        end: at(h),
                        width_mm,
                        feed_mm_s,
                    });
                } else {
                    cut = true;
                    emit(&mut run, false);
                }
            }
            cursor = b;
        }
    }
    emit(&mut run, !cut && path.closed);
    Ok(hit)
}
