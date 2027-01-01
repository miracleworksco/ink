//! Cut the planar plan down to the substrate under the conformal skin.

mod compile;
mod rim;
mod substrate;

pub use compile::{compile_nonplanar_gcode, compile_nonplanar_gcode_with_scarf};

use super::config::Substrate;
use super::scan::top_surface_z;
use super::skin::NonPlanarSkin;
use crate::arc_fit::arc_sweep_angle;
use crate::contour::SliceField2D;
use crate::error::Result;
use crate::plan::layer::{should_retract_travel, travel_crosses_air};
use crate::plan::{PathRole, PathSegment, PrintPlan, ToolPath};
use crate::sdf::SdfField;
use rayon::prelude::*;
use substrate::UndersideGrid;

/// Precomputed unit vectors for the 8 ring directions (`k * TAU / 8`).
const RING_DIRS_8: [[f64; 2]; 8] = [
    [1.0, 0.0],
    [
        std::f64::consts::FRAC_1_SQRT_2,
        std::f64::consts::FRAC_1_SQRT_2,
    ],
    [0.0, 1.0],
    [
        -std::f64::consts::FRAC_1_SQRT_2,
        std::f64::consts::FRAC_1_SQRT_2,
    ],
    [-1.0, 0.0],
    [
        -std::f64::consts::FRAC_1_SQRT_2,
        -std::f64::consts::FRAC_1_SQRT_2,
    ],
    [0.0, -1.0],
    [
        std::f64::consts::FRAC_1_SQRT_2,
        -std::f64::consts::FRAC_1_SQRT_2,
    ],
];

/// Cut the planar plan down under the skin: every planar bead inside the skin's footprint whose
/// top would rise above the underside of its lowest pass is removed, leaving the substrate that
/// pass's variable-height bead fills down to. Returns the trimmed plan and its deposited volume.
pub fn trim_planar_plan(
    plan: &PrintPlan,
    sdf: &SdfField,
    skin: &NonPlanarSkin,
) -> Result<(PrintPlan, f64)> {
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let z_top = placed.bed_bounds().1[2] + 0.05;
    let substrate = Substrate::of_plan(plan, skin.min_skin_thickness_mm);
    // The lowest pass sits this far under the true surface: the leveling pass in two passes.
    let off = skin.level_offset_mm();
    let lowest_skin_z = skin
        .paths
        .iter()
        .flat_map(|p| &p.points)
        .map(|p| p[2])
        .fold(f64::INFINITY, f64::min);
    let untouched_below = substrate.level(lowest_skin_z - off) - 1e-6;
    let skin_bbox = skin.region.bed_xy_bounds();
    let under_grid = UndersideGrid::from_skin(skin, plan.settings.skin_width_mm);
    let [tip, flank, margin] = skin.nozzle_clearance;
    // Index actual tip sweeps. The pad is only a broad-phase bound; a wall outside
    // the bead footprint is cut only if the tool would cross it at this height.
    let mut sweeps = std::collections::HashMap::<_, Vec<_>>::new();
    let cell = |x: f64| (x / 2.).floor() as i32;
    for path in skin.print_order() {
        for pair in path.points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            for x in cell(a[0].min(b[0]))..=cell(a[0].max(b[0])) {
                for y in cell(a[1].min(b[1]))..=cell(a[1].max(b[1])) {
                    sweeps.entry((x, y)).or_default().push((a, b));
                }
            }
        }
    }
    let contour_feed = plan.settings.skin_speed_mm_s;

    let travel_speed = plan.machine.max_travel_speed_mm_s;
    let retract_interior_solids = plan.motion_quality.retract_interior_solids;
    let reduce_infill_retraction = plan.motion_quality.reduce_infill_retraction;
    let retract_min_travel = if retract_interior_solids {
        plan.machine.effective_retraction_minimum_travel_mm()
    } else {
        RETRACT_MIN_TRAVEL_MM
    };
    // Index every support bead by `(a, b, half_width, z_bot)` so `trim_planar_plan` never
    // removes planar part beads standing directly beneath a part-resting support foot.
    let support_feet: Vec<([f64; 2], [f64; 2], f64, f64)> = plan
        .layers
        .iter()
        .flat_map(|layer| {
            let z_bot = layer.z_gcode_mm - layer.layer_height_mm;
            layer
                .paths
                .iter()
                .filter(|p| matches!(p.role, PathRole::Support | PathRole::SupportInterface))
                .flat_map(move |p| {
                    p.segments.iter().filter_map(move |seg| match *seg {
                        PathSegment::Line {
                            start,
                            end,
                            width_mm,
                            ..
                        } => Some((start, end, 0.5 * width_mm, z_bot)),
                        _ => None,
                    })
                })
        })
        .collect();
    let mut out = plan.clone();
    out.layers.par_iter_mut().for_each(|layer| {
        layer.restore_feeds();
        let z_l = layer.z_gcode_mm;
        if skin.paths.is_empty() || z_l <= untouched_below {
            return;
        }
        let Some((bbox_lo, bbox_hi)) = skin_bbox else {
            return;
        };
        // Support beads whose bottom sits within `[z_l - 0.01, z_l + 0.65]` above this layer
        // (covering bottom support gap + 1 layer height) rely on planar part beads at `z_l`.
        let above_supports: Vec<([f64; 2], [f64; 2], f64)> = support_feet
            .iter()
            .filter(|&&(_, _, _, z_bot)| z_bot >= z_l - 0.01 && z_bot <= z_l + 0.65)
            .map(|&(a, b, hw, _)| (a, b, hw))
            .collect();
        let under_support_foot = |p: [f64; 2], half_width: f64| -> bool {
            above_supports.iter().any(|&(a, b, sup_hw)| {
                let reach = half_width + sup_hw + 0.25;
                if p[0] < a[0].min(b[0]) - reach
                    || p[0] > a[0].max(b[0]) + reach
                    || p[1] < a[1].min(b[1]) - reach
                    || p[1] > a[1].max(b[1]) + reach
                {
                    return false;
                }
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 1e-18 {
                    (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy)) <= reach
            })
        };
        let z_safe_hi = z_l + skin.min_skin_thickness_mm + off + 1e-4;
        let z_safe_lo = z_l + skin.min_skin_thickness_mm + off - 1e-4;
        let hi_fits = !(z_l > substrate.level(z_safe_hi - off) + 1e-6);
        let lo_exceeds = z_l > substrate.level(z_safe_lo - off) + 1e-6;

        // Interval-certified fast check for `top_surface_z(x, y).is_some_and(|zs| z_l > substrate.level(zs - off) + 1e-6)`
        // without running a full vertical root bisection when a single point or interval air
        // certificate already settles which side of `z_l + t_min + off` the top surface lies on.
        let top_below_threshold = |x: f64, y: f64| -> bool {
            if hi_fits
                && z_safe_hi < z_top
                && placed.eval([x, y, z_safe_hi]) <= 0.0
                && placed.eval([x, y, z_top]) > 0.0
            {
                return false;
            }
            if lo_exceeds
                && z_safe_lo > 0.0
                && z_safe_lo < z_top
                && placed
                    .eval_interval_box([x, y, z_safe_lo], [x, y, z_top])
                    .lo
                    > 0.0
            {
                if placed.eval([x, y, z_l.min(z_safe_lo)]) <= 0.0 {
                    return true;
                }
                return top_surface_z(&placed, x, y, z_safe_lo).is_some();
            }
            top_surface_z(&placed, x, y, z_top)
                .is_some_and(|zs| z_l > substrate.level(zs - off) + 1e-6)
        };

        // Exact per-layer Euclidean distance field to lower-ground skin cells (`underside < z_l`).
        let layer_cut = under_grid.as_ref().and_then(|g| g.for_layer(z_l));

        // Clip beads that reach lower ground or whose staircase top would obstruct the nozzle.
        let in_skin = |p: [f64; 2], half_width: f64| -> bool {
            let max_reach = half_width + 1.25;
            if p[0] < bbox_lo[0] - max_reach
                || p[0] > bbox_hi[0] + max_reach
                || p[1] < bbox_lo[1] - max_reach
                || p[1] > bbox_hi[1] + max_reach
            {
                return false;
            }
            if let Some(ref cut) = layer_cut
                && cut.clips_bead(p, half_width)
            {
                return !under_support_foot(p, half_width);
            }
            let touches_at = |reach: f64| {
                skin.region.contains(p)
                    || RING_DIRS_8.iter().any(|&[ca, sa]| {
                        skin.region.contains([p[0] + reach * ca, p[1] + reach * sa])
                    })
            };
            if layer_cut.as_ref().is_none_or(|c| !c.covered_by_skin(p))
                && touches_at(half_width + 0.05)
                && top_below_threshold(p[0], p[1])
            {
                return !under_support_foot(p, half_width);
            }
            if !skin.region.contains(p) && touches_at(half_width + 1.2) {
                if under_support_foot(p, half_width) {
                    return false;
                }
                let protrudes = placed.eval([p[0], p[1], z_l]) > 1e-3
                    || RING_DIRS_8.iter().any(|&[ca, sa]| {
                        placed.eval([p[0] + half_width * ca, p[1] + half_width * sa, z_l]) > 1e-3
                    });
                if protrudes {
                    return true;
                }
            }
            false
        };
        let mut layer_changed = false;
        for path in &mut layer.paths {
            // Support beads stand under overhangs outside the part SDF; never clip or delete them,
            // so support anchoring, coverage, and clearances stay 100% intact.
            if matches!(path.role, PathRole::Support | PathRole::SupportInterface) {
                continue;
            }
            let obstructs_tip = |p: [f64; 2], half: f64| {
                let reach =
                    half + tip + margin + (z_l - lowest_skin_z + off + margin).max(0.) * flank;
                (cell(p[0] - reach)..=cell(p[0] + reach)).any(|i| {
                    (cell(p[1] - reach)..=cell(p[1] + reach)).any(|j| {
                        sweeps.get(&(i, j)).is_some_and(|list| {
                            list.iter().any(|&(a, b)| {
                                tip_intersects_wall(
                                    p,
                                    half + tip + margin,
                                    z_l + margin,
                                    flank,
                                    a,
                                    b,
                                )
                            })
                        })
                    })
                })
            };
            // A curved wall is located on the layer's sample plane. At its top
            // the SDF is normally positive. Clip only for a lower replacement
            // bead or a real intersection with the swept nozzle tip.
            let wall = matches!(
                path.role,
                PathRole::OuterWall
                    | PathRole::HoleOuterWall
                    | PathRole::InnerWall
                    | PathRole::HoleInnerWall
            );
            let clip = |p, half_width| {
                if wall {
                    (layer_cut
                        .as_ref()
                        .is_some_and(|c| c.clips_bead(p, half_width))
                        || obstructs_tip(p, half_width))
                        && !under_support_foot(p, half_width)
                } else {
                    in_skin(p, half_width)
                }
            };
            let mut kept: Vec<PathSegment> = Vec::with_capacity(path.segments.len());
            let mut changed = false;
            for seg in &path.segments {
                match *seg {
                    PathSegment::Travel { .. } => kept.push(seg.clone()),
                    PathSegment::Line {
                        start,
                        end,
                        width_mm,
                        feed_mm_s,
                    } => {
                        let pad = 0.5 * width_mm + 1.25;
                        if start[0].max(end[0]) < bbox_lo[0] - pad
                            || start[0].min(end[0]) > bbox_hi[0] + pad
                            || start[1].max(end[1]) < bbox_lo[1] - pad
                            || start[1].min(end[1]) > bbox_hi[1] + pad
                        {
                            kept.push(seg.clone());
                            continue;
                        }
                        let inside = |p: [f64; 2]| clip(p, 0.5 * width_mm);
                        changed |= clip_line(start, end, width_mm, feed_mm_s, &inside, &mut kept);
                    }
                    PathSegment::Arc {
                        start,
                        end,
                        center,
                        radius_mm,
                        ccw,
                        width_mm,
                        feed_mm_s,
                    } => {
                        let (steps, at) = sample_arc(start, end, center, radius_mm, ccw, 0.2);
                        let inside = |p: [f64; 2]| clip(p, 0.5 * width_mm);
                        if (0..=steps).any(|s| inside(at(s))) {
                            changed = true;
                            for s in 0..steps {
                                clip_line(
                                    at(s),
                                    at(s + 1),
                                    width_mm,
                                    feed_mm_s,
                                    &inside,
                                    &mut kept,
                                );
                            }
                        } else {
                            kept.push(seg.clone());
                        }
                    }
                }
            }
            if changed {
                layer_changed = true;
                path.closed = false;
                path.segments = kept;
            }
        }
        // Emit clean substrate-step boundary contours along `dist_to_lower == 0.5 * w_skin` so
        // clipped 45-degree rectilinear beads never leave sawtooth gaps beneath the skin step.
        if let Some(ref cut) = layer_cut {
            let contour_w = under_grid
                .as_ref()
                .map_or(plan.settings.skin_width_mm, |g| g.skin_width_mm);
            let mut surviving_outer_walls: Vec<([f64; 2], [f64; 2])> = Vec::new();
            for p in &layer.paths {
                if !matches!(p.role, PathRole::OuterWall | PathRole::HoleOuterWall) {
                    continue;
                }
                for seg in &p.segments {
                    match *seg {
                        PathSegment::Line { start, end, .. } => {
                            surviving_outer_walls.push((start, end));
                        }
                        PathSegment::Arc {
                            start,
                            end,
                            center,
                            radius_mm,
                            ccw,
                            ..
                        } => {
                            let (steps, at) = sample_arc(start, end, center, radius_mm, ccw, 0.3);
                            let mut prev = start;
                            for s in 1..=steps {
                                let cur = at(s);
                                surviving_outer_walls.push((prev, cur));
                                prev = cur;
                            }
                        }
                        PathSegment::Travel { .. } => {}
                    }
                }
            }
            let step_contours = cut.step_contour_paths(
                &placed,
                layer.z_sample_mm,
                contour_w,
                contour_feed,
                &surviving_outer_walls,
            );
            if !step_contours.is_empty() {
                // Interior fill never lays a second bead over the contour's: beads crossing it
                // stop at its edge, beads running alongside narrow to the strip it leaves free.
                let rim = rim::Rim::new(
                    step_contours
                        .iter()
                        .flat_map(|p| {
                            p.segments.iter().filter_map(|s| match *s {
                                PathSegment::Line { start, end, .. } => Some((start, end)),
                                _ => None,
                            })
                        })
                        .collect(),
                    contour_w,
                    layer.layer_height_mm,
                );
                if let Some(rim) = &rim {
                    for path in &mut layer.paths {
                        if !matches!(
                            path.role,
                            PathRole::InternalSolid
                                | PathRole::TopSkin
                                | PathRole::BottomSkin
                                | PathRole::Infill
                        ) {
                            continue;
                        }
                        let mut kept: Vec<PathSegment> = Vec::with_capacity(path.segments.len());
                        let mut trimmed = false;
                        for seg in &path.segments {
                            match *seg {
                                PathSegment::Line {
                                    start,
                                    end,
                                    width_mm,
                                    feed_mm_s,
                                } => {
                                    trimmed |=
                                        rim.trim_line(start, end, width_mm, feed_mm_s, &mut kept);
                                }
                                _ => kept.push(seg.clone()),
                            }
                        }
                        if trimmed {
                            path.closed = false;
                            path.segments = kept;
                        }
                    }
                }
                layer.paths.extend(step_contours);
                layer_changed = true;
            }
        }
        // Rebuild travels between surviving pieces, including retractions over the shaved cavity.
        if layer_changed {
            layer.nonplanar_trimmed = true;
            let pieces = order_trimmed_pieces(
                std::mem::take(&mut layer.paths)
                    .into_iter()
                    .filter(|p| p.role != PathRole::Travel)
                    .flat_map(split_at_gaps)
                    .filter(|p| !is_scrap(p))
                    .collect(),
            );
            let z_s = layer.z_sample_mm;
            let field2d = SliceField2D::from_slice(
                &placed,
                placed.focus_slice(z_s, 1.0),
                z_s,
                plan.settings.contour_grid_step_mm,
            );
            layer.paths = link_with_travels(
                pieces,
                travel_speed,
                retract_min_travel,
                retract_interior_solids,
                reduce_infill_retraction,
                |a, b| {
                    travel_crosses_air(&field2d, a, b)
                        || travel_crosses_cavity(a, b, &|p| in_skin(p, 0.0))
                },
            );
        }
        layer.paths.retain(|p: &ToolPath| !p.segments.is_empty());
        if layer_changed && layer.index > 0 && plan.motion_quality.wants_overhangs() {
            let below = plan.layers[layer.index - 1].z_sample_mm;
            layer.overhangs = crate::motion_quality::mark_overhangs(
                &placed,
                &mut layer.paths,
                below,
                layer.layer_height_mm,
                &plan.motion_quality,
            );
        }
    });
    let volume = plan_volume_mm3(&out);
    Ok((out, volume))
}

/// Below this a gap between two beads is not a travel (mm), as for the planar planner.
const MIN_TRAVEL_MM: f64 = 0.05;
/// Travels longer than this that cross air retract (mm), as for the planar planner.
const RETRACT_MIN_TRAVEL_MM: f64 = 1.5;

/// A path whose beads were cut apart, as one path per run of touching beads; an untouched path
/// as it is.
fn split_at_gaps(path: ToolPath) -> Vec<ToolPath> {
    let mut out: Vec<ToolPath> = Vec::new();
    let mut prev_end: Option<[f64; 2]> = None;
    let whole = path.segments.windows(2).all(|w| {
        let (a, b) = (w[0].end(), w[1].start());
        (a[0] - b[0]).hypot(a[1] - b[1]) <= 0.02
    });
    if whole {
        return vec![path];
    }
    for seg in path.segments {
        let start = seg.start();
        let joins = prev_end.is_some_and(|e| (e[0] - start[0]).hypot(e[1] - start[1]) <= 0.02);
        prev_end = Some(seg.end());
        match out.last_mut() {
            Some(piece) if joins => piece.segments.push(seg),
            _ => out.push(ToolPath {
                role: path.role,
                closed: false,
                target_iso_level_mm: path.target_iso_level_mm,
                segments: vec![seg],
            }),
        }
    }
    out
}

/// An open piece of wall shorter than half its width: a blob left on the rim between two cuts,
/// not a bead. Fill pieces stay, however short: the skin may rest on them.
fn is_scrap(path: &ToolPath) -> bool {
    if path.closed
        || !matches!(
            path.role,
            PathRole::OuterWall
                | PathRole::InnerWall
                | PathRole::HoleOuterWall
                | PathRole::HoleInnerWall
        )
    {
        return false;
    }
    let (len, width) = path
        .segments
        .iter()
        .fold((0.0, 0.0f64), |(l, w), seg| match *seg {
            PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => {
                (l + seg.length_mm(), w.max(width_mm))
            }
            PathSegment::Travel { .. } => (l, w),
        });
    len < 0.5 * width
}

/// Reorder contiguous same-role runs of split paths nearest-first (reversing open line-only
/// pieces when their far end is closer) so trimming a layer into disconnected pieces across a
/// wave never ping-pongs across the entire part. Preserves monotonic ordering on exposed
/// `PathRole::TopSkin` so visible top surfaces keep uniform directional sheen.
fn order_trimmed_pieces(mut paths: Vec<ToolPath>) -> Vec<ToolPath> {
    let mut out = Vec::with_capacity(paths.len());
    let mut cursor: Option<[f64; 2]> = None;
    let mut drained = paths.drain(..).peekable();
    while let Some(first_path) = drained.next() {
        let role = first_path.role;
        let mut group: Vec<Option<ToolPath>> = vec![Some(first_path)];
        while drained.peek().is_some_and(|p| p.role == role) {
            group.push(drained.next());
        }
        // Keep exposed `TopSkin` in monotonic order and preserve support path order intact.
        if matches!(
            role,
            PathRole::TopSkin | PathRole::Support | PathRole::SupportInterface
        ) {
            for p in group.into_iter().flatten() {
                cursor = p.segments.last().map(PathSegment::end);
                out.push(p);
            }
            continue;
        }
        let can_reverse = matches!(
            role,
            PathRole::Infill | PathRole::InternalSolid | PathRole::BottomSkin
        );
        for _ in 0..group.len() {
            let mut best: Option<(f64, usize, bool)> = None;
            for (k, slot) in group.iter().enumerate() {
                let Some(p) = slot else { continue };
                let (Some(first), Some(last)) = (p.segments.first(), p.segments.last()) else {
                    continue;
                };
                let (s, e) = (first.start(), last.end());
                let (d, rev) = match cursor {
                    None => (0.0, false),
                    Some(c) => {
                        let ds = (s[0] - c[0]).hypot(s[1] - c[1]);
                        let de = (e[0] - c[0]).hypot(e[1] - c[1]);
                        if can_reverse
                            && !p.closed
                            && p.segments
                                .iter()
                                .all(|seg| matches!(seg, PathSegment::Line { .. }))
                            && de < ds
                        {
                            (de, true)
                        } else {
                            (ds, false)
                        }
                    }
                };
                if best.is_none_or(|(bd, ..)| d < bd) {
                    best = Some((d, k, rev));
                    if cursor.is_none() {
                        break;
                    }
                }
            }
            let Some((_, k, rev)) = best else { break };
            let mut p = group[k].take().unwrap();
            if rev {
                p.segments.reverse();
                for seg in &mut p.segments {
                    if let PathSegment::Line { start, end, .. } = seg {
                        std::mem::swap(start, end);
                    }
                }
            }
            cursor = p.segments.last().map(PathSegment::end);
            out.push(p);
        }
    }
    out
}

/// Join consecutive paths with travels using the shared planar travel-retraction policy.
fn link_with_travels(
    paths: Vec<ToolPath>,
    feed_mm_s: f64,
    retraction_min_travel_mm: f64,
    retract_interior_solids: bool,
    reduce_infill_retraction: bool,
    crosses_air: impl Fn([f64; 2], [f64; 2]) -> bool,
) -> Vec<ToolPath> {
    let mut out = Vec::with_capacity(2 * paths.len());
    let mut cursor: Option<[f64; 2]> = None;
    let mut prev_role: Option<PathRole> = None;
    for path in paths {
        let (Some(first), Some(last)) = (path.segments.first(), path.segments.last()) else {
            continue;
        };
        let (start, end) = (first.start(), last.end());
        if let Some(prev) = cursor {
            let dist = (start[0] - prev[0]).hypot(start[1] - prev[1]);
            if dist > MIN_TRAVEL_MM {
                let air = crosses_air(prev, start);
                let retract = should_retract_travel(
                    prev_role,
                    path.role,
                    dist,
                    air,
                    retraction_min_travel_mm,
                    retract_interior_solids,
                    reduce_infill_retraction,
                );
                out.push(ToolPath {
                    role: PathRole::Travel,
                    closed: false,
                    target_iso_level_mm: None,
                    segments: vec![PathSegment::Travel {
                        start: prev,
                        end: start,
                        feed_mm_s,
                        retract,
                        crosses_air: air,
                    }],
                });
            }
        }
        cursor = Some(end);
        prev_role = Some(path.role);
        out.push(path);
    }
    out
}

/// True when a straight travel crosses the cavity shaved out under the non-planar skin
/// (`trimmed(p)`), sampled at the same 0.2 mm the beads were clipped at.
fn travel_crosses_cavity(a: [f64; 2], b: [f64; 2], trimmed: &impl Fn([f64; 2]) -> bool) -> bool {
    let dist = (b[0] - a[0]).hypot(b[1] - a[1]);
    let samples = ((dist / 0.2).ceil() as usize).max(2);
    (1..samples).any(|i| {
        let t = i as f64 / samples as f64;
        trimmed([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])])
    })
}

// Sample interior chords while using the commanded endpoints verbatim.
fn sample_arc(
    start: [f64; 2],
    end: [f64; 2],
    center: [f64; 2],
    radius: f64,
    ccw: bool,
    spacing: f64,
) -> (usize, impl Fn(usize) -> [f64; 2]) {
    let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
    let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
    let sweep = arc_sweep_angle(a0, a1, ccw);
    let steps = ((radius * sweep / spacing).ceil() as usize).max(2);
    (steps, move |s| match s {
        0 => start,
        s if s == steps => end,
        s => {
            let th = a0 + if ccw { 1.0 } else { -1.0 } * sweep * s as f64 / steps as f64;
            [center[0] + radius * th.cos(), center[1] + radius * th.sin()]
        }
    })
}

/// Append the parts of a line outside the skin to `out`; true when anything was cut away.
fn clip_line(
    a: [f64; 2],
    b: [f64; 2],
    width_mm: f64,
    feed_mm_s: f64,
    in_skin: &impl Fn([f64; 2]) -> bool,
    out: &mut Vec<PathSegment>,
) -> bool {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    let steps = ((len / 0.2).ceil() as usize).max(1);
    let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
    let flags: Vec<bool> = (0..=steps)
        .map(|s| in_skin(at(s as f64 / steps as f64)))
        .collect();
    if flags.iter().all(|&f| !f) {
        out.push(PathSegment::Line {
            start: a,
            end: b,
            width_mm,
            feed_mm_s,
        });
        return false;
    }
    // Bisect each inside/outside transition, then keep the outside spans.
    let cut = |s: usize| -> f64 {
        let (mut t0, mut t1) = (s as f64 / steps as f64, (s + 1) as f64 / steps as f64);
        let f0 = flags[s];
        for _ in 0..8 {
            let m = 0.5 * (t0 + t1);
            if in_skin(at(m)) == f0 {
                t0 = m;
            } else {
                t1 = m;
            }
        }
        0.5 * (t0 + t1)
    };
    let mut span_start = (!flags[0]).then_some(0.0);
    for s in 0..steps {
        if flags[s] == flags[s + 1] {
            continue;
        }
        let t = cut(s);
        match span_start.take() {
            Some(t0) => {
                if (t - t0) * len > 0.1 {
                    out.push(PathSegment::Line {
                        start: at(t0),
                        end: at(t),
                        width_mm,
                        feed_mm_s,
                    });
                }
            }
            None => span_start = Some(t),
        }
    }
    if let Some(t0) = span_start
        && (1.0 - t0) * len > 0.1
    {
        out.push(PathSegment::Line {
            start: at(t0),
            end: b,
            width_mm,
            feed_mm_s,
        });
    }
    true
}

/// Deposited volume of a planar plan from its stadium beads.
pub fn plan_volume_mm3(plan: &PrintPlan) -> f64 {
    plan.layers
        .iter()
        .map(|layer| {
            layer
                .paths
                .iter()
                .flat_map(|p| p.segments.iter().map(move |s| (p.role, s)))
                .map(|(role, seg)| match *seg {
                    PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => {
                        seg.length_mm()
                            * crate::ops::planar_area(
                                role,
                                width_mm,
                                layer.layer_height_mm,
                                plan.motion_quality.bridge_flow_ratio,
                            )
                    }
                    PathSegment::Travel { .. } => 0.0,
                })
                .sum::<f64>()
        })
        .sum()
}

/// At the wall top a straight tip move sweeps a linearly varying disk. Clip
/// the parameter interval where the tip is above the wall, then minimize
/// squared distance minus squared radius on the remaining interval.
fn tip_intersects_wall(
    p: [f64; 2],
    radius: f64,
    z: f64,
    flank: f64,
    a: [f64; 3],
    b: [f64; 3],
) -> bool {
    if a[2].min(b[2]) > z {
        return false;
    }
    let dz = b[2] - a[2];
    let lo = if a[2] > z { (z - a[2]) / dz } else { 0. };
    let hi = if b[2] > z { (z - a[2]) / dz } else { 1. };
    let (x, y) = (a[0] - p[0], a[1] - p[1]);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let r = radius + flank * (z - a[2]);
    let dr = -flank * dz;
    let aa = dx * dx + dy * dy - dr * dr;
    let bb = x * dx + y * dy - r * dr;
    let cc = x * x + y * y - r * r;
    let f = |t: f64| (aa * t + 2. * bb) * t + cc;
    f(lo) <= 0. || f(hi) <= 0. || (aa > 0. && f((-bb / aa).clamp(lo, hi)) <= 0.)
}
