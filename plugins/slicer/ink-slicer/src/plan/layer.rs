//! Per-layer slicing: walls, thin walls, skins/infill, risk sampling and travel insertion.

mod order;
mod seam;
mod travel;

pub(crate) use travel::{should_retract_travel, travel_crosses_air};

use self::seam::align_seam;
use self::travel::insert_smart_travels;
use super::{LayerPlan, PathRole, PathSegment, ToolPath};
use crate::arachne::{Allocation, BeadParams, Insets};
use crate::arc_fit::{ContourPrimitive, fit_loop_primitives_2d};
use crate::contour::MedialGraph;
use crate::contour::{ContourLoop, SliceField2D, hypot2, point_in_loop};
use crate::infill::{FillPolyline, fill_interior};
use crate::motion_quality::{
    LayerBridges, MotionQualityConfig, SeamPosition, WallOrder, mark_overhangs,
    splice_layer_bridges,
};
use crate::profile::{DerivedSettings, SliceConfig};
use crate::risk::{LayerRiskSample, analyze_layer_risks};
use crate::sdf::SdfField;

/// Maximum contour fitting error on either side of a wall.
pub(crate) const WALL_TOL_MM: f64 = 0.008;

/// Layer 2 settings for one layer: the motion quality config and this layer's bridges.
pub(crate) struct LayerQuality<'a> {
    pub variable: Option<BeadParams>,
    pub q: &'a MotionQualityConfig,
    pub bridges: LayerBridges<'a>,
}

/// Slice one layer of height `settings.layer_height_mm` whose mid-plane is `z_sample`, whose
/// top (nozzle Z) is `z_gcode` and whose layer below is sliced at `z_below`, so the uniform and
/// adaptive planners place layers at any heights through this one path.
#[allow(clippy::too_many_arguments)]
pub(super) fn slice_layer_with<'a>(
    sdf: &'a SdfField,
    config: &'a SliceConfig,
    settings: &DerivedSettings,
    layer_idx: usize,
    z_sample: f64,
    z_gcode: f64,
    z_below: f64,
    use_arcs: bool,
    bed_cx: f64,
    lq: &LayerQuality<'a>,
) -> (
    seam::Footprint,
    order::LayerFeatures,
    impl FnOnce(Vec<ToolPath>, Option<seam::Footprint>) -> (LayerPlan, LayerRiskSample, usize, usize)
    + use<'a>,
) {
    let lh = settings.layer_height_mm;
    // Elephant-foot compensation: layer 0's walls (and so its fill) sit this much deeper.
    let efc = if layer_idx == 0 {
        lq.q.elephant_foot_compensation_mm
    } else {
        0.0
    };

    let xy_c = settings.xy_contour_compensation_mm.unwrap_or(0.0);
    let max_wall_depth = efc
        + xy_c.abs()
        + settings.outer_wall_width_mm
        + (settings.wall_count as f64) * settings.inner_wall_width_mm
        + config.material.hole_xy_compensation_mm.abs()
        + 2.0 * settings.contour_grid_step_mm;
    let slice_tape = sdf.focus_slice(z_sample, max_wall_depth);
    let field2d =
        SliceField2D::from_slice(sdf, slice_tape, z_sample, settings.contour_grid_step_mm);

    // 1. Extract concentric walls k = 0..wall_count directly from the exact 2D slice distance field,
    // applying `hole_xy_compensation_mm` strictly to internal hole loops without distorting outer walls!
    let hole_comp = config.material.hole_xy_compensation_mm;
    let only_one_wall_top = settings.only_one_wall_top.unwrap_or(lq.q.only_one_wall_top);
    let mut outer_wall_0: Vec<ContourLoop> = Vec::new();
    let mut hole_wall_0: Vec<ContourLoop> = Vec::new();
    // Per inner-wall ring `k = 1..wall_count`: `(width, speed, outers_k, holes_k)`.
    let mut inner_rings_by_k: Vec<(f64, f64, Vec<ContourLoop>, Vec<ContourLoop>)> = Vec::new();
    let mut all_wall_loops: Vec<ContourLoop> = Vec::new();
    let mut inner_wall_loops: Vec<ContourLoop> = Vec::new();

    for k in 0..settings.wall_count {
        // Wall 0 sits exactly half a bead inside the surface; inner walls pack at the fused
        // stadium pitch (`DerivedSettings::wall_iso_level_mm`).
        let level = settings.wall_iso_level_mm(k);
        let (width, speed) = if k == 0 {
            (settings.outer_wall_width_mm, settings.outer_wall_speed_mm_s)
        } else {
            (settings.inner_wall_width_mm, settings.inner_wall_speed_mm_s)
        };

        let outer_level = level + xy_c - efc;
        let raw_loops = field2d.extract_iso_contours(outer_level, settings.contour_grid_step_mm);
        let mut outers: Vec<ContourLoop> =
            raw_loops.iter().filter(|l| !l.is_hole()).cloned().collect();
        // Holes open by the compensation instead: extracted at the plain level and compensated
        // by `hole_comp + efc`, under the same clamps as hole compensation (outer XY contour
        // compensation applies only to exterior contours, never to holes).
        let raw_holes: Vec<ContourLoop> = if (xy_c - efc).abs() > 1e-9 {
            field2d
                .extract_iso_contours(level, settings.contour_grid_step_mm)
                .into_iter()
                .filter(|l| l.is_hole())
                .collect()
        } else {
            raw_loops.into_iter().filter(|l| l.is_hole()).collect()
        };
        let comp = hole_comp + efc;
        let mut holes: Vec<ContourLoop> = if comp.abs() > 1e-6 && !raw_holes.is_empty() {
            field2d.extract_compensated_hole_contours(
                &raw_holes,
                level,
                width,
                comp,
                settings.contour_grid_step_mm,
            )
        } else {
            raw_holes
        };

        let overhang_probe = (layer_idx > 0 && k == 0).then_some((sdf, z_sample, z_below));
        for lp in outers.iter_mut().chain(holes.iter_mut()) {
            align_seam(lp, bed_cx, lq.q.seam_position, overhang_probe);
        }

        if k == 0 {
            if lq.variable.is_none() {
                all_wall_loops.extend(outers.iter().cloned());
                all_wall_loops.extend(holes.iter().cloned());
            }
            outer_wall_0 = outers;
            hole_wall_0 = holes;
        } else {
            inner_rings_by_k.push((width, speed, outers, holes));
        }
    }

    // A thin rib can have no second offset even in the middle of a print.
    // Only reduce its lane budget when the top policy actually removed a ring.
    let had_inner = inner_rings_by_k
        .iter()
        .any(|(_, _, outer, holes)| !outer.is_empty() || !holes.is_empty());
    if only_one_wall_top && had_inner {
        let z_above = z_sample + lh;
        let sample_step = (0.5 * settings.inner_wall_width_mm).max(0.2);
        // A second ring smaller than one bead already fills the island's
        // center. Dropping it makes coverage depend on the skin grid phase.
        let fills_center = |lp: &ContourLoop| {
            let (lo, hi) = lp.bbox();
            (0..2).all(|i| hi[i] - lo[i] <= settings.inner_wall_width_mm)
        };
        if z_above > sdf.bed_bounds().1[2] + 1e-6 {
            for (i, (_, _, outers, holes)) in inner_rings_by_k.iter_mut().enumerate() {
                outers.retain(|lp| i == 0 && fills_center(lp));
                holes.clear();
            }
        } else {
            // Walk innermost -> outermost: drop any inner-wall loop that lies strictly in air one
            // layer above (`sdf(x, y, z_sample + lh) > 0`), except keep it if a deeper kept ring
            // sits inside it (outer) or encloses it (hole) so shallow domes never develop a
            // missing-ring moat.
            let mut kept_deeper_outers: Vec<ContourLoop> = Vec::new();
            let mut kept_deeper_holes: Vec<ContourLoop> = Vec::new();
            for (i, (_, _, outers, holes)) in inner_rings_by_k.iter_mut().enumerate().rev() {
                outers.retain(|lp| {
                    (i == 0 && fills_center(lp))
                        || !loop_is_exposed_top(sdf, lp, z_above, sample_step)
                        || kept_deeper_outers.iter().any(|inner| {
                            inner
                                .pts
                                .first()
                                .is_some_and(|&p| point_in_loop(p, &lp.pts))
                        })
                });
                holes.retain(|lp| {
                    !loop_is_exposed_top(sdf, lp, z_above, sample_step)
                        || kept_deeper_holes.iter().any(|inner| {
                            lp.pts
                                .first()
                                .is_some_and(|&p| point_in_loop(p, &inner.pts))
                        })
                });
                kept_deeper_outers = outers.clone();
                kept_deeper_holes = holes.clone();
            }
        }
    }

    for (_, _, outers, holes) in &inner_rings_by_k {
        if lq.variable.is_none() {
            all_wall_loops.extend(outers.iter().cloned());
            all_wall_loops.extend(holes.iter().cloned());
        }
        inner_wall_loops.extend(holes.iter().cloned());
        inner_wall_loops.extend(outers.iter().cloned());
    }

    let hole_centers: Vec<[f64; 2]> = hole_wall_0.iter().map(|h| h.centroid()).collect();
    let single_wall_settings =
        (only_one_wall_top && inner_wall_loops.is_empty() && settings.wall_count > 1).then(|| {
            let mut s = settings.clone();
            s.wall_count = 1;
            s
        });
    let fill_settings = single_wall_settings.as_ref().unwrap_or(settings);

    // One local graph serves the shell, vanished offsets and the final
    // one-bead cavity beyond the innermost wall.
    let nozzle = config.machine.nozzle_diameter_mm;
    let bp = lq
        .variable
        .map(|b| b.with_walls(if had_inner { fill_settings } else { settings }));
    let cap = efc
        + fill_settings.total_wall_depth_mm()
        + 0.9 * settings.skin_width_mm
        + hole_comp.abs()
        + if bp.is_some() { xy_c.abs() } else { 0. };
    let graph = MedialGraph::build(
        &field2d,
        cap,
        bp.map_or(0.35 * nozzle, |b| b.step_mm),
        bp.map_or(0.75, |b| b.central_cos),
    );
    let solver = bp.as_ref().map(|b| {
        // Hole and outer contour compensation move wall 0 by different amounts on different
        // surfaces. Where the graph has lanes to rebuild, read what each surface got rather
        // than assuming elephant foot alone.
        let moved = (hole_comp.abs() > 1e-9 && !hole_wall_0.is_empty()) || xy_c.abs() > 1e-9;
        let insets = if moved && !graph.nodes.is_empty() {
            Insets::measured(
                &field2d,
                outer_wall_0.iter().chain(&hole_wall_0),
                -settings.wall_iso_level_mm(0),
                efc,
                b.step_mm,
            )
        } else {
            Insets::uniform(efc)
        };
        Allocation::new(b, &graph, insets)
    });
    let thin_res = if let Some(a) = &solver {
        a.centerlines(nozzle)
    } else {
        crate::thin_wall::fixed_centerlines(
            &graph,
            &all_wall_loops,
            settings.outer_wall_width_mm,
            nozzle,
        )
    };
    let (w0, v0) = (settings.outer_wall_width_mm, settings.outer_wall_speed_mm_s);
    let mut walls: Vec<WallLoop<'_>> = Vec::new();
    match lq.q.wall_order {
        WallOrder::InnerFirst => {
            // Keep concentric outer-shell inner rings (k=wall_count-1..1) together and hole inner
            // rings (k=wall_count-1..1) together so the nozzle steps 0.42 mm across concentric
            // rings instead of ping-ponging across the part between exterior and holes on every k.
            for (width, speed, outers, _) in inner_rings_by_k.iter().rev() {
                push_loops(&mut walls, PathRole::InnerWall, *width, *speed, outers);
            }
            for (width, speed, _, holes) in inner_rings_by_k.iter().rev() {
                push_loops(&mut walls, PathRole::HoleInnerWall, *width, *speed, holes);
            }
            push_outer_ring(&mut walls, w0, v0, &outer_wall_0, &hole_wall_0, false);
        }
        WallOrder::OuterFirst => {
            push_outer_ring(&mut walls, w0, v0, &outer_wall_0, &hole_wall_0, true);
            for (width, speed, outers, holes) in &inner_rings_by_k {
                push_inner_ring(&mut walls, *width, *speed, outers, holes);
            }
        }
        WallOrder::InnerOuterInner => {
            if let Some((width, speed, outers, holes)) = inner_rings_by_k.first() {
                push_inner_ring(&mut walls, *width, *speed, outers, holes);
            }
            push_outer_ring(&mut walls, w0, v0, &outer_wall_0, &hole_wall_0, false);
            for (width, speed, outers, holes) in inner_rings_by_k.iter().skip(1) {
                push_inner_ring(&mut walls, *width, *speed, outers, holes);
            }
        }
    }

    let mut thin_paths: Vec<ToolPath> = Vec::new();
    let min_thin_w = 0.55 * config.machine.nozzle_diameter_mm;
    for tw in &thin_res.centerline_paths {
        let mut segs = Vec::with_capacity(tw.widths.len());
        let flush_thin = |segs: &mut Vec<PathSegment>, out: &mut Vec<ToolPath>| {
            if !segs.is_empty() {
                out.push(ToolPath {
                    role: PathRole::ThinWall,
                    closed: hypot2(segs[0].start(), segs.last().unwrap().end()) < 1e-6,
                    target_iso_level_mm: None,
                    segments: std::mem::take(segs),
                });
            }
        };
        for i in 0..tw.widths.len() {
            let a = tw.pts[i];
            let b = tw.pts[i + 1];
            let width_mm = if efc > 0.0 && solver.is_none() {
                let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                let d_min = (-field2d.eval(a))
                    .min(-field2d.eval(b))
                    .min(-field2d.eval(mid));
                let avail = 2.0 * (d_min - efc);
                if avail < min_thin_w {
                    flush_thin(&mut segs, &mut thin_paths);
                    continue;
                }
                tw.widths[i].min(avail)
            } else {
                tw.widths[i]
            };
            // Medial samples on a straight rib differ by roundoff. Keep
            // width transitions, bends, reversals and clipped gaps intact.
            if let Some(PathSegment::Line {
                start,
                end,
                width_mm: prev,
                ..
            }) = segs.last_mut()
                && (*prev - width_mm).abs() < 1e-8
                && *end == a
                && crate::contour::point_to_segment_distance(a, *start, b) < 1e-8
            {
                *end = b;
                continue;
            }
            segs.push(PathSegment::Line {
                start: a,
                end: b,
                width_mm,
                feed_mm_s: settings.outer_wall_speed_mm_s * 0.85,
            });
        }
        flush_thin(&mut segs, &mut thin_paths);
    }

    let thin_seg_cnt = thin_paths.iter().map(|p| p.segments.len()).sum();
    let mut allocated = Vec::new();
    let mut wall_tapers = Vec::new();
    let mut fixed_outer = Vec::new();
    let mut fixed_inner = Vec::new();
    for (role, width, speed, lp) in walls {
        let prims = fit_loop_primitives_2d(lp, &field2d, use_arcs, WALL_TOL_MM);
        let Some(path) =
            primitives_to_toolpath(role, true, Some(lp.iso_level), &prims, width, speed)
        else {
            continue;
        };
        let outer = matches!(role, PathRole::OuterWall | PathRole::HoleOuterWall);
        let paths = if let (Some(a), Some(b)) = (&solver, bp) {
            let k = if outer {
                0
            } else {
                // The loop's depth before compensation moved it.
                let moved = if lp.is_hole() {
                    hole_comp + efc
                } else {
                    efc - xy_c
                };
                b.nearest_wall(-lp.iso_level - moved).max(1)
            };
            a.ring(&field2d, path, k, &mut wall_tapers)
        } else {
            vec![path]
        };
        if paths
            .first()
            .is_some_and(|p| p.target_iso_level_mm.is_some())
        {
            if outer {
                fixed_outer.push(lp)
            } else {
                fixed_inner.push(lp)
            }
        }
        allocated.extend(paths.into_iter().map(|p| (lp, p)));
    }

    // Stream the solved variable operations into the remaining-region index.
    // The scheduler adds overhangs, tool assignments and scarf pairs later.
    use crate::ops::{Backing, Feature, Operation, ProcessConstraints, Source};
    let variable_ops = allocated
        .iter()
        .map(|(_, p)| p)
        .filter(|p| p.target_iso_level_mm.is_none())
        .chain(&thin_paths)
        .flat_map(|path| {
            let source = Source {
                region: 0,
                tool: 0,
                material: 0,
                feature: Feature::Planar(path.role),
                backing: layer_idx
                    .checked_sub(1)
                    .map_or(Backing::Bed, Backing::Layer),
            };
            path.segments.iter().map(move |seg| {
                Operation::planar(
                    source,
                    path,
                    seg,
                    z_gcode,
                    lh,
                    ProcessConstraints {
                        speed_mm_s: seg.feed_mm_s(),
                        overhang_band: None,
                        fan_min: 0,
                        flow_ratio: lq.q.filament_flow_ratio,
                    },
                )
            })
        });
    let mut fill = fill_interior(
        sdf,
        &field2d,
        fixed_outer.into_iter(),
        fixed_inner.into_iter(),
        variable_ops,
        &graph,
        layer_idx,
        z_sample,
        fill_settings,
        config.infill_pattern,
        &config.density_zones,
        &hole_centers,
        efc,
    );

    // 4. Risk analysis directly against the 3D SDF (overhangs, floating islands, thin walls).
    let mut risk_sample = analyze_layer_risks(
        sdf,
        &field2d,
        layer_idx,
        z_sample,
        z_below,
        z_gcode,
        &outer_wall_0,
        &hole_wall_0,
        &thin_res,
        settings,
        config.overhang_threshold_deg,
    );

    // Bridges: span-aligned strands replace the skin and infill under them, extending cleanly into
    // supporting inner walls while staying strictly clear of the outer wall exterior.
    let bridge_paths = if !lq.bridges.paths.is_empty() {
        let fill_depth = efc + fill_settings.total_wall_depth_mm() + hole_comp.max(0.0);
        let outer_wall_depth = efc + fill_settings.outer_wall_width_mm - xy_c.min(0.0);
        splice_layer_bridges(
            &lq.bridges,
            sdf,
            z_below,
            &field2d,
            outer_wall_depth,
            fill_settings.outer_wall_width_mm,
            fill_depth,
            lq.q.bridge_speed_mm_s,
            &mut [
                &mut fill.bottom_skins,
                &mut fill.top_skins,
                &mut fill.infill_paths,
            ],
        )
    } else {
        Vec::new()
    };

    let internal_solid_speed = settings
        .internal_solid_speed_mm_s
        .unwrap_or(settings.skin_speed_mm_s);
    let mut bottom_skin_paths = Vec::new();
    append_fill_paths(
        &mut bottom_skin_paths,
        &fill.bottom_skins,
        PathRole::BottomSkin,
        internal_solid_speed,
    );
    let mut top_skin_paths = Vec::new();
    let exposed_top_speed =
        lq.q.top_surface_speed_mm_s
            .unwrap_or(settings.skin_speed_mm_s);
    for poly in &fill.top_skins {
        let (role, speed) = if poly.exposed_top {
            (PathRole::TopSkin, exposed_top_speed)
        } else {
            (PathRole::InternalSolid, internal_solid_speed)
        };
        append_fill_paths(&mut top_skin_paths, std::slice::from_ref(poly), role, speed);
    }
    let mut infill_paths = Vec::new();
    append_fill_paths(
        &mut infill_paths,
        &fill.infill_paths,
        PathRole::Infill,
        settings.infill_speed_mm_s,
    );

    let layer_features = group_features_by_island(
        &outer_wall_0,
        allocated,
        thin_paths,
        bridge_paths,
        bottom_skin_paths,
        top_skin_paths,
        infill_paths,
    );

    let footprint = seam::Footprint::from_paths(layer_features.iter_paths(), efc);
    let q = lq.q;
    let width = settings.outer_wall_width_mm;
    (footprint, layer_features, move |extrude_paths, below| {
        // Insert smart travel moves between extruding toolpaths, combing inside solid when enabled
        // and retracting on air crossings and (when enabled) interior solid/wall travels.
        let mut paths = insert_smart_travels(
            extrude_paths,
            &field2d,
            &inner_wall_loops,
            config.machine.max_travel_speed_mm_s,
            config.machine.effective_retraction_minimum_travel_mm(),
            width,
            q.seam_position == SeamPosition::Nearest,
            below.as_ref(),
            nozzle,
            |[x, y]| sdf.eval([x, y, z_below]) >= 0.,
            &mut risk_sample.unanchored_walls,
            q.retract_interior_solids,
            q.reduce_infill_retraction,
            q.avoid_crossing_walls,
        );

        // Overhangs: measured against the layer below on the exact SDF, slowed and marked for fan.
        let overhangs = if layer_idx > 0 && q.wants_overhangs() {
            mark_overhangs(sdf, &mut paths, z_below, lh, q)
        } else {
            Vec::new()
        };

        let layer = LayerPlan {
            index: layer_idx,
            z_gcode_mm: z_gcode,
            z_sample_mm: z_sample,
            layer_height_mm: lh,
            paths,
            estimated_time_s: 0.0,
            speed_scale: 1.0,
            preview_feeds: Vec::new(),
            fan_percent: 0.0,
            overhangs,
            nonplanar_trimmed: false,
            trimmed_wall_samples: Vec::new(),
            wall_tapers,
        };

        (layer, risk_sample, fill.graded_segment_count, thin_seg_cnt)
    })
}

/// A wall loop to print: role, bead width, feed and contour.
type WallLoop<'a> = (PathRole, f64, f64, &'a ContourLoop);

fn push_loops<'a>(
    walls: &mut Vec<WallLoop<'a>>,
    role: PathRole,
    width: f64,
    speed: f64,
    loops: &'a [ContourLoop],
) {
    walls.extend(loops.iter().map(|lp| (role, width, speed, lp)));
}

fn push_inner_ring<'a>(
    walls: &mut Vec<WallLoop<'a>>,
    width: f64,
    speed: f64,
    outers: &'a [ContourLoop],
    holes: &'a [ContourLoop],
) {
    push_loops(walls, PathRole::InnerWall, width, speed, outers);
    push_loops(walls, PathRole::HoleInnerWall, width, speed, holes);
}

fn push_outer_ring<'a>(
    walls: &mut Vec<WallLoop<'a>>,
    width: f64,
    speed: f64,
    outers: &'a [ContourLoop],
    holes: &'a [ContourLoop],
    outer_before_holes: bool,
) {
    if outer_before_holes {
        push_loops(walls, PathRole::OuterWall, width, speed, outers);
        push_loops(walls, PathRole::HoleOuterWall, width, speed, holes);
    } else {
        push_loops(walls, PathRole::HoleOuterWall, width, speed, holes);
        push_loops(walls, PathRole::OuterWall, width, speed, outers);
    }
}

/// True iff every point along `lp` (all vertices plus edge samples every `step_mm`) lies
/// strictly in air (`sdf > 0`) one layer above at `z_above`.
fn loop_is_exposed_top(sdf: &SdfField, lp: &ContourLoop, z_above: f64, step_mm: f64) -> bool {
    let n = lp.pts.len();
    if n == 0 {
        return false;
    }
    for &p in &lp.pts {
        if sdf.eval([p[0], p[1], z_above]) <= 0.0 {
            return false;
        }
    }
    let step = step_mm.max(0.2);
    for i in 0..n {
        let a = lp.pts[i];
        let b = lp.pts[(i + 1) % n];
        let len = hypot2(a, b);
        let segs = (len / step).ceil() as usize;
        for s in 1..segs {
            let t = s as f64 / segs as f64;
            let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            if sdf.eval([p[0], p[1], z_above]) <= 0.0 {
                return false;
            }
        }
    }
    true
}

/// Partition ALL layer features (walls, thin walls, bridges, bottom skins, top skins, infill)
/// into per-island buckets using smallest-enclosing `outer_wall_0` containment. Ordering across
/// islands and within each island is finalized sequentially across layers by
/// [`order::LayerFeatures::order`] so each layer continues smoothly from the prior layer's exit.
#[allow(clippy::too_many_arguments)]
fn group_features_by_island(
    outers: &[ContourLoop],
    walls: Vec<(&ContourLoop, ToolPath)>,
    thin_paths: Vec<ToolPath>,
    bridge_paths: Vec<ToolPath>,
    bottom_skin_paths: Vec<ToolPath>,
    top_skin_paths: Vec<ToolPath>,
    infill_paths: Vec<ToolPath>,
) -> order::LayerFeatures {
    let boxes: Vec<_> = outers.iter().map(ContourLoop::bbox).collect();
    let owner_pt = |p: [f64; 2]| -> Option<usize> {
        if outers.len() <= 1 {
            return Some(0);
        }
        (0..outers.len())
            .filter(|&i| {
                let (lo, hi) = boxes[i];
                p[0] >= lo[0] && p[0] <= hi[0] && p[1] >= lo[1] && p[1] <= hi[1]
            })
            .filter(|&i| point_in_loop(p, &outers[i].pts))
            .min_by(|&a, &b| {
                outers[a]
                    .signed_area
                    .abs()
                    .total_cmp(&outers[b].signed_area.abs())
            })
    };
    let owner_loop = |lp: &ContourLoop| -> Option<usize> {
        if let Some(i) = outers.iter().position(|o| std::ptr::eq(o, lp)) {
            return Some(i);
        }
        owner_pt(*lp.pts.first()?)
    };
    let owner_tp = |tp: &ToolPath| -> Option<usize> {
        let first = tp.segments.first()?;
        let mid = first.point_along(0.5 * first.length_mm());
        owner_pt(mid)
            .or_else(|| owner_pt(first.start()))
            .or_else(|| tp.segments.last().and_then(|s| owner_pt(s.end())))
    };

    // The last bucket holds features outside every nominal outer offset.
    let orphan = outers.len();
    let mut islands: Vec<order::IslandFeatures> = (0..=orphan)
        .map(|_| order::IslandFeatures::default())
        .collect();
    for (lp, tp) in walls {
        let idx = owner_loop(lp).unwrap_or(orphan);
        islands[idx].walls.push((Some(lp.iso_level.to_bits()), tp));
    }
    for tp in thin_paths {
        let idx = owner_tp(&tp).unwrap_or(orphan);
        islands[idx].thin_walls.push(tp);
    }
    for tp in bridge_paths {
        let idx = owner_tp(&tp).unwrap_or(orphan);
        islands[idx].bridges.push(tp);
    }
    for tp in bottom_skin_paths {
        let idx = owner_tp(&tp).unwrap_or(orphan);
        islands[idx].bottom_skins.push(tp);
    }
    for tp in top_skin_paths {
        let idx = owner_tp(&tp).unwrap_or(orphan);
        islands[idx].top_skins.push(tp);
    }
    for tp in infill_paths {
        let idx = owner_tp(&tp).unwrap_or(orphan);
        islands[idx].infill.push(tp);
    }
    let orphans = islands.pop().unwrap();
    order::LayerFeatures { islands, orphans }
}

fn primitives_to_toolpath(
    role: PathRole,
    closed: bool,
    iso_level: Option<f64>,
    prims: &[ContourPrimitive],
    width_mm: f64,
    feed_mm_s: f64,
) -> Option<ToolPath> {
    if prims.is_empty() {
        return None;
    }
    let mut segs = Vec::with_capacity(prims.len());
    for p in prims {
        match *p {
            ContourPrimitive::Line { start, end } => {
                if hypot2(start, end) > 1e-6 {
                    segs.push(PathSegment::Line {
                        start,
                        end,
                        width_mm,
                        feed_mm_s,
                    });
                }
            }
            ContourPrimitive::Arc {
                start,
                end,
                center,
                radius,
                ccw,
            } => {
                segs.push(PathSegment::Arc {
                    start,
                    end,
                    center,
                    radius_mm: radius,
                    ccw,
                    width_mm,
                    feed_mm_s,
                });
            }
        }
    }
    if segs.is_empty() {
        None
    } else {
        Some(ToolPath {
            role,
            closed,
            target_iso_level_mm: iso_level,
            segments: segs,
        })
    }
}

fn append_fill_paths(
    out: &mut Vec<ToolPath>,
    polys: &[FillPolyline],
    role: PathRole,
    feed_mm_s: f64,
) {
    for poly in polys {
        let mut segs = Vec::with_capacity(poly.widths.len());
        for i in 0..poly.widths.len() {
            let a = poly.pts[i];
            let b = poly.pts[i + 1];
            if hypot2(a, b) > 1e-5 {
                segs.push(PathSegment::Line {
                    start: a,
                    end: b,
                    width_mm: poly.widths[i],
                    feed_mm_s,
                });
            }
        }
        if !segs.is_empty() {
            out.push(ToolPath {
                role,
                closed: false,
                target_iso_level_mm: None,
                segments: segs,
            });
        }
    }
}
