//! Layer-by-layer slicing of designed support bodies (thin fins, thick cradles + stepped-out
//! roofs, Layer-0 anchor brims, and bottom-up anchoring).

use super::super::beads::{ANCHOR_PLAN_MARGIN_MM, BeadGrid, ClearanceRule};
use super::super::config::{SupportConfig, SupportLayer, SupportPath, SupportSource};
use super::super::slice::{order_support_paths, rests_on_part_surface};
use super::super::targets::hyp;
use super::scene::DesignedSupportRole;
use super::trim::emit_trimmed_polyline;
use crate::contour::{ContourLoop, SliceField2D, point_in_loop};
use crate::nonplanar::column_crossings;
use crate::plan::PrintPlan;
use crate::sdf::SdfField;
use crate::thin_wall::detect_thin_walls;
use rayon::prelude::*;

/// Slice all agent-designed support bodies with support-grade physics (crisp thin single-wall fins
/// via medial centerline, hollow 1-wall + aligned sparse ribs for thick cradles, dense solid
/// roofs on interface bodies and auto-detected overhang contact layers) and exact SDF trimming
/// against `part_placed` so they NEVER weld into the part's outer walls.
pub(super) fn slice_designed_supports(
    part_placed: &SdfField,
    bodies: &[(String, DesignedSupportRole, SdfField)],
    plan: &PrintPlan,
    cfg: &SupportConfig,
    width: f64,
    rule: &ClearanceRule,
) -> (Vec<SupportLayer>, Vec<BeadGrid>) {
    let nozzle = plan.machine.nozzle_diameter_mm;
    let lh_nom = plan.settings.layer_height_mm;
    let h = (0.5 * width).clamp(0.14, 0.25);
    // Keep sparse-to-dense rib step-out strictly within `max_branch_angle_deg` so every stepped
    // capital layer passes direct layer-to-layer lean verification.
    let lean_step = (lh_nom * cfg.max_branch_angle_deg.to_radians().tan() * 0.90)
        .min((width - ANCHOR_PLAN_MARGIN_MM - 0.05).max(0.10))
        .max(0.08);
    let dense_spacing = cfg
        .interface_line_spacing_mm
        .unwrap_or_else(|| (width - ANCHOR_PLAN_MARGIN_MM - 0.04).max(0.75 * width));
    let sparse_spacing = cfg.designed_infill_spacing_mm.max(dense_spacing);
    let if_layers = cfg.interface_layers.max(1);
    // Number of step-out layers needed for sparse ribs to widen completely into a gap-free solid roof.
    let ramp_layers = (((0.5 * sparse_spacing) / lean_step).ceil() as usize).max(if_layers);
    let interface_fields: Vec<&SdfField> = bodies
        .iter()
        .filter(|(_, role, _)| *role == DesignedSupportRole::SupportInterface)
        .map(|(_, _, f)| f)
        .collect();

    // Raw paths per layer (before bottom-up anchoring check, already SDF-trimmed against `part`).
    let raw_per_layer: Vec<Vec<SupportPath>> = plan
        .layers
        .par_iter()
        .map(|layer| {
            let z_mid = layer.z_sample_mm;
            let z_top = layer.z_gcode_mm;
            let lh = layer.layer_height_mm;
            let mut layer_paths: Vec<SupportPath> = Vec::new();

            for (_, role, body) in bodies {
                let (blo, bhi) = body.bed_bounds();
                if z_mid < blo[2] - 0.01 || z_mid > bhi[2] + 0.01 {
                    continue;
                }
                let iv = body.eval_interval_box(
                    [blo[0], blo[1], z_mid - 0.01],
                    [bhi[0], bhi[1], z_mid + 0.01],
                );
                if iv.lo > 0.0 {
                    continue;
                }
                let slice_tape = body.focus_slice(z_mid, 1.0);
                let field2d = SliceField2D::from_slice(body, slice_tape, z_mid, h);
                if field2d.is_empty() {
                    continue;
                }

                let force_interface = *role == DesignedSupportRole::SupportInterface;
                let raw_wall_loops = field2d.extract_iso_contours(-0.5 * width, h);
                // Keep perimeter loops only where the cross-section is thick enough (>= ~1.5*width)
                // to avoid hairpin double-extrusion on thin breakaway fins.
                let thick_loops: Vec<ContourLoop> = raw_wall_loops
                    .into_iter()
                    .filter(|lp| {
                        !lp.is_hole()
                            && lp.perimeter > 2.5 * width
                            && lp.signed_area.abs() > 0.42 * lp.perimeter * width
                    })
                    .collect();

                // 1. Thin-wall medial centerlines (Slant-3D breakaway fins, snap-off tabs, thin shells).
                let thin = detect_thin_walls(&field2d, &thick_loops, width, nozzle);
                for tp in thin.centerline_paths {
                    if tp.pts.len() < 2 {
                        continue;
                    }
                    let avg_w = if tp.widths.is_empty() {
                        width
                    } else {
                        tp.widths.iter().sum::<f64>() / tp.widths.len() as f64
                    }
                    .clamp(0.75 * nozzle, 1.5 * nozzle);
                    emit_trimmed_polyline(
                        &mut layer_paths,
                        part_placed,
                        rule,
                        cfg,
                        &tp.pts,
                        false,
                        z_top,
                        lh,
                        avg_w,
                        force_interface,
                    );
                }

                // 2. Thick designed bodies: single support perimeter wall + interior ribs/roof.
                if !thick_loops.is_empty() {
                    for lp in &thick_loops {
                        emit_trimmed_polyline(
                            &mut layer_paths,
                            part_placed,
                            rule,
                            cfg,
                            &lp.pts,
                            true,
                            z_top,
                            lh,
                            width,
                            force_interface,
                        );
                    }
                    let (lo2, hi2) = (field2d.blo, field2d.bhi);
                    // Determine whether this thick body sits directly below an overhang (top
                    // interface zone) so we step out its sparse ribs into a dense roof.
                    let roof_step_depth = if force_interface {
                        usize::MAX
                    } else {
                        designed_roof_step_depth(
                            part_placed,
                            &interface_fields,
                            &field2d,
                            &thick_loops,
                            z_top,
                            lh,
                            cfg,
                            ramp_layers,
                        )
                    };
                    let fill_segs = generate_designed_interior_lines(
                        &field2d,
                        &thick_loops,
                        lo2,
                        hi2,
                        width,
                        sparse_spacing,
                        dense_spacing,
                        lean_step,
                        roof_step_depth,
                        force_interface,
                        layer.index,
                    );
                    for (a, b, seg_is_if) in fill_segs {
                        emit_trimmed_polyline(
                            &mut layer_paths,
                            part_placed,
                            rule,
                            cfg,
                            &[a, b],
                            false,
                            z_top,
                            lh,
                            width,
                            force_interface || seg_is_if,
                        );
                    }
                }

                // 3. Automatic Layer-0 anchor brim around bed-touching designed support bodies so
                //    slender single-wall breakaway fins grip textured PEI sheets instead of popping
                //    free mid-print. Trimmed against the part and bed bounds like every other bead.
                if layer.index == 0 && !force_interface && cfg.brim_width_mm > 1e-6 {
                    emit_designed_layer0_brim(
                        &mut layer_paths,
                        part_placed,
                        body,
                        &field2d,
                        plan,
                        rule,
                        cfg,
                        z_mid,
                        z_top,
                        lh,
                        width,
                        h,
                    );
                }
            }
            layer_paths
        })
        .collect();

    // Bottom-up anchoring: keep every designed bead anchored on layer 0, on a support bead of
    // layer i-1, or resting on an upward-facing part deck (when `!cfg.build_plate_only`).
    let mut out_layers: Vec<SupportLayer> = Vec::new();
    let mut grids: Vec<BeadGrid> = Vec::with_capacity(plan.layers.len());
    let mut below = BeadGrid::default();

    for (layer, paths) in plan.layers.iter().zip(raw_per_layer) {
        let z_bot = layer.z_gcode_mm - layer.layer_height_mm;
        // Clamp layer-to-layer expansion of designed supports (e.g. a breakaway fin hugging a
        // receding curved smooth-union fillet) strictly within `max_branch_angle_deg`.
        let max_lean_reach =
            (layer.layer_height_mm * cfg.max_branch_angle_deg.to_radians().tan() - 0.008).max(0.02);
        let mut kept: Vec<SupportPath> = Vec::new();
        for p in paths {
            let w = p.width_mm.unwrap_or(width);
            if layer.index == 0 {
                kept.push(p);
                continue;
            }
            let flush_run = |kept: &mut Vec<SupportPath>, run: &mut Vec<[f64; 2]>| {
                if run.len() >= 2 {
                    kept.push(SupportPath {
                        interface: p.interface,
                        closed: false,
                        points: std::mem::take(run),
                        source: SupportSource::Designed,
                        width_mm: p.width_mm,
                    });
                } else {
                    run.clear();
                }
            };
            // Check each segment against layer below (or part deck if allowed), clipping any
            // overhangs past `max_lean_reach` cleanly instead of dropping or over-leaning.
            let mut pts = p.points.clone();
            if p.closed
                && let Some(&first) = pts.first()
            {
                pts.push(first);
            }
            let mut run: Vec<[f64; 2]> = Vec::new();
            let mut all_kept = true;
            for win in pts.windows(2) {
                let (a, b) = (win[0], win[1]);
                let len = hyp(a, b);
                let on_part = !cfg.build_plate_only
                    && rests_on_part_surface(part_placed, a, b, z_bot, cfg.bottom_z_distance_mm);
                let ivs = if on_part {
                    vec![(0.0, 1.0)]
                } else {
                    below.covered_intervals(a, b, w, ANCHOR_PLAN_MARGIN_MM, Some(max_lean_reach))
                };
                let full_ok = ivs.len() == 1 && ivs[0].0 <= 1e-6 && ivs[0].1 >= 1.0 - 1e-6;
                if full_ok {
                    if run.is_empty() {
                        run.push(a);
                    }
                    run.push(b);
                } else {
                    all_kept = false;
                    let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                    for (t0, t1) in ivs {
                        if (t1 - t0) * len < 0.08 {
                            continue;
                        }
                        let pa = at(t0);
                        let pb = at(t1);
                        if run.last().is_some_and(|&last| hyp(last, pa) < 1e-3) {
                            run.push(pb);
                        } else {
                            flush_run(&mut kept, &mut run);
                            run.push(pa);
                            run.push(pb);
                        }
                    }
                    if run.last().is_some_and(|&last| hyp(last, b) > 1e-3) {
                        flush_run(&mut kept, &mut run);
                    }
                }
            }
            if all_kept && p.closed {
                kept.push(p);
            } else {
                flush_run(&mut kept, &mut run);
            }
        }
        below = BeadGrid::from_paths(&kept, width);
        if !kept.is_empty() {
            out_layers.push(SupportLayer {
                layer_index: layer.index,
                z_mm: layer.z_gcode_mm,
                paths: order_support_paths(kept),
            });
        }
        grids.push(below.clone());
    }

    (out_layers, grids)
}

#[allow(clippy::too_many_arguments)]
fn emit_designed_layer0_brim(
    layer_paths: &mut Vec<SupportPath>,
    part_placed: &SdfField,
    body: &SdfField,
    field2d: &SliceField2D,
    plan: &PrintPlan,
    rule: &ClearanceRule,
    cfg: &SupportConfig,
    z_mid: f64,
    z_top: f64,
    lh: f64,
    width: f64,
    h: f64,
) {
    let brim_rings = (cfg.brim_width_mm / width).round().max(1.0) as usize;
    let bed_lo = [
        plan.machine.bed_origin_mm[0] + 0.5 * width,
        plan.machine.bed_origin_mm[1] + 0.5 * width,
    ];
    let bed_hi = [
        plan.machine.bed_origin_mm[0] + plan.machine.bed_size_mm[0] - 0.5 * width,
        plan.machine.bed_origin_mm[1] + plan.machine.bed_size_mm[1] - 0.5 * width,
    ];
    let max_brim_sdf = cfg.brim_width_mm + 0.02;
    let mut emit = |pts: &[[f64; 2]], closed: bool| {
        emit_trimmed_polyline(
            layer_paths,
            part_placed,
            rule,
            cfg,
            pts,
            closed,
            z_top,
            lh,
            width,
            false,
        );
    };
    for k in (1..=brim_rings).rev() {
        let level = (k as f64 - 0.5) * width;
        if level > cfg.brim_width_mm + 1e-6 {
            continue;
        }
        for lp in field2d.extract_iso_contours(level, h) {
            if lp.is_hole() || lp.pts.len() < 3 {
                continue;
            }
            // Split ring at any point that steps outside bed bounds or beyond
            // `cfg.brim_width_mm` of the designed body SDF (guarding non-Euclidean SDFs).
            let mut ring = lp.pts;
            ring.push(ring[0]);
            let mut run: Vec<[f64; 2]> = Vec::new();
            let mut all_ok = true;
            for win in ring.windows(2) {
                let (a, b) = (win[0], win[1]);
                let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                let in_bounds = [a, m, b].iter().all(|p| {
                    p[0] >= bed_lo[0]
                        && p[0] <= bed_hi[0]
                        && p[1] >= bed_lo[1]
                        && p[1] <= bed_hi[1]
                        && body.eval([p[0], p[1], z_mid]) <= max_brim_sdf
                });
                if in_bounds {
                    if run.is_empty() {
                        run.push(a);
                    }
                    run.push(b);
                } else {
                    all_ok = false;
                    if run.len() >= 2 {
                        emit(&run, false);
                    }
                    run.clear();
                }
            }
            if all_ok {
                ring.pop();
                emit(&ring, true);
            } else if run.len() >= 2 {
                emit(&run, false);
            }
        }
    }
}

/// How many step-out interface levels (`0..=ramp_layers`) a thick designed support layer needs
/// when approaching either a part overhang OR a `SupportInterface` body directly above it, so
/// sparse ribs smoothly fan out at `<= max_branch_angle_deg` into a 100% solid anchored deck.
/// Samples multiple interior points across each loop (not just centroid) so U-shaped cradles and
/// large bodies always detect overhangs above them.
#[allow(clippy::too_many_arguments)]
fn designed_roof_step_depth(
    part_placed: &SdfField,
    interface_fields: &[&SdfField],
    field2d: &SliceField2D,
    loops: &[ContourLoop],
    z_top: f64,
    lh: f64,
    cfg: &SupportConfig,
    ramp_layers: usize,
) -> usize {
    let mut min_dist = f64::INFINITY;
    let max_look_part = cfg.z_contact_gap_mm + (ramp_layers as f64 + 0.5) * lh;
    let max_look_if = (ramp_layers as f64 + 0.5) * lh;
    let mut probes: Vec<[f64; 2]> = Vec::new();
    for lp in loops {
        let c = lp.centroid();
        if field2d.is_inside(c) {
            probes.push(c);
        }
        let (lo, hi) = lp.bbox();
        let nx = (((hi[0] - lo[0]) / 2.5).ceil() as usize).clamp(2, 8);
        let ny = (((hi[1] - lo[1]) / 2.5).ceil() as usize).clamp(2, 8);
        for iy in 0..ny {
            let y = lo[1] + (iy as f64 + 0.5) * (hi[1] - lo[1]) / ny as f64;
            for ix in 0..nx {
                let x = lo[0] + (ix as f64 + 0.5) * (hi[0] - lo[0]) / nx as f64;
                if field2d.is_inside([x, y]) {
                    probes.push([x, y]);
                }
            }
        }
    }
    for p in probes {
        if let Some((a, b, _)) =
            column_crossings(part_placed, p[0], p[1], z_top - 0.02, z_top + max_look_part)
                .into_iter()
                .find(|cr| cr.2)
        {
            let surf_z = 0.5 * (a + b);
            min_dist = min_dist.min((surf_z - cfg.z_contact_gap_mm - z_top).max(0.0));
        }
        for if_sdf in interface_fields {
            if let Some((a, b, _)) =
                column_crossings(if_sdf, p[0], p[1], z_top - 0.02, z_top + max_look_if)
                    .into_iter()
                    .find(|cr| cr.2)
            {
                let surf_z = 0.5 * (a + b);
                min_dist = min_dist.min((surf_z - z_top).max(0.0));
            }
        }
    }
    if !min_dist.is_finite() {
        return 0;
    }
    let rem = (min_dist / lh).round().max(0.0) as usize;
    if rem < ramp_layers {
        ramp_layers.saturating_sub(rem).max(1)
    } else {
        0
    }
}

/// Generate aligned support ribs (for bulk layers) or dense solid / stepped-out interface lines
/// inside `thick_loops` of a designed support body.
#[allow(clippy::too_many_arguments)]
fn generate_designed_interior_lines(
    field2d: &SliceField2D,
    loops: &[ContourLoop],
    lo: [f64; 2],
    hi: [f64; 2],
    width: f64,
    sparse_spacing: f64,
    dense_spacing: f64,
    step_in: f64,
    roof_step_depth: usize,
    force_interface: bool,
    layer_index: usize,
) -> Vec<([f64; 2], [f64; 2], bool)> {
    let inset = -0.95 * width;
    let mut lines: Vec<([f64; 2], [f64; 2], bool)> = Vec::new();
    let solid_dense = force_interface;
    // Solid interface bodies alternate 0/90 deg on layers > 0 (100% covered by dense layer below
    // or bed), while sparse ribs stay aligned along Y-constant lines so every rib stands squarely
    // on the rib below!
    let vertical = solid_dense && (layer_index % 2 == 1);

    let mut coords: Vec<(f64, bool)> = Vec::new();
    if solid_dense {
        let (a0, a1) = if vertical {
            (lo[0], hi[0])
        } else {
            (lo[1], hi[1])
        };
        let n = ((a1 - a0) / dense_spacing).ceil().max(1.0) as usize;
        for k in 0..=n {
            let v = a0 + (k as f64 + 0.5) * dense_spacing;
            if v <= a1 {
                coords.push((v, true));
            }
        }
    } else {
        // Aligned sparse ribs anchored at deterministic global multiples of `sparse_spacing` so
        // layer `i` and layer `i - 1` ALWAYS align regardless of small contour shifts!
        let k0 = (lo[1] / sparse_spacing).floor() as i64;
        let k1 = (hi[1] / sparse_spacing).ceil() as i64;
        for k in k0..=k1 {
            let y_base = k as f64 * sparse_spacing;
            coords.push((y_base, roof_step_depth > 0));
            if roof_step_depth > 0 {
                let half_span = 0.5 * sparse_spacing;
                for s in 1..=roof_step_depth {
                    let off = (s as f64 * step_in).min(half_span);
                    coords.push((y_base - off, true));
                    coords.push((y_base + off, true));
                    if off >= half_span - 1e-6 {
                        break;
                    }
                }
            }
        }
        coords.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Deduplicate lines closer than `0.5 * step_in` (so dense stepped-out roof closes 100%).
        let min_sep = (0.55 * width).min(0.95 * step_in).max(0.08);
        let mut dedup: Vec<(f64, bool)> = Vec::new();
        for (c, is_if) in coords {
            if dedup
                .last()
                .is_none_or(|&(prev, _)| (c - prev).abs() >= min_sep)
            {
                dedup.push((c, is_if));
            }
        }
        coords = dedup;
    }

    let step = (0.35 * width).clamp(0.12, 0.25);
    for (coord, is_if) in coords {
        let (t0, t1) = if vertical {
            (lo[1], hi[1])
        } else {
            (lo[0], hi[0])
        };
        let steps = ((t1 - t0) / step).ceil().max(1.0) as usize;
        let pt = |t: f64| {
            if vertical { [coord, t] } else { [t, coord] }
        };
        let inside = |t: f64| {
            let p = pt(t);
            field2d.eval(p) <= inset && loops.iter().any(|lp| point_in_loop(p, &lp.pts))
        };
        let mut run_start: Option<f64> = None;
        for s in 0..=steps {
            let t = t0 + (t1 - t0) * (s as f64 / steps as f64);
            let in_now = s < steps && inside(t);
            if in_now {
                if run_start.is_none() {
                    run_start = Some(t);
                }
            } else if let Some(rs) = run_start.take() {
                let re = (t - step).max(rs);
                if re - rs >= 0.25 {
                    lines.push((pt(rs), pt(re), is_if));
                }
            }
        }
    }
    lines
}
