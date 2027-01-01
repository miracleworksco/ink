mod bed;
mod deposition;
mod fill;
mod gate;
mod offset;
mod scan;
mod slice;
pub(crate) mod source;
mod topology;

use crate::error::{Result, SlicerError};
use crate::plan::{PathRole, PrintPlan};
use crate::sdf::SdfField;
pub use fill::FillMismatch;
use gate::reason;
pub use gate::{
    ADAPTIVE_FIXED_WIDTH_GATE_SCOPE, ADAPTIVE_VARIABLE_WIDTH_GATE_SCOPE, Advisory, Beside,
    FIXED_WIDTH_GATE_SCOPE, FIXED_WIDTH_GEOMETRY_SCOPE, Gate, VARIABLE_WIDTH_GATE_SCOPE,
    adaptive_fixed_width_gate, adaptive_variable_width_gate, fixed_width_gate, gated_json,
    labelled, paired_json, part_gate, variable_width_gate,
};
use scan::GcodeScan;
use serde::{Deserialize, Serialize};

/// Independent verification results obtained by parsing emitted G-code back from text
/// and checking every move against the exact Ink SDF and physical machine constraints.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    /// Two G-code lines separated even in projection of the nominal part beads.
    /// None means no witness, including unsupported nonplanar and scarf moves.
    #[serde(default)]
    pub separate_part_lines: Option<[usize; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_regions: Vec<String>,
    /// One deficit and one excess at most, on the first affected layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fill_mismatches: Vec<FillMismatch>,
    /// First sub-bead edge outside the projection with a certified solid
    /// connection to a nearby model stroke. This is not a fill guarantee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_edge_mm: Option<[f64; 3]>,
    /// Source boxes where the bounded search could establish neither air nor solid.
    #[serde(default)]
    pub undecided_source_boxes: usize,
    pub gcode_line_count: usize,
    pub parsed_layer_count: usize,
    pub parsed_arc_count: usize,
    pub parsed_line_count: usize,
    pub parsed_travel_count: usize,
    pub monotonic_z: bool,
    pub inside_bed_bounds: bool,
    pub positive_extrusion_ok: bool,
    pub flow_violations: usize,
    pub max_observed_flow_mm3_s: f64,
    pub max_allowed_flow_mm3_s: f64,
    pub parsed_volume_mm3: f64,
    pub planned_volume_mm3: f64,
    pub volume_rel_error: f64,
    pub outer_wall_samples: usize,
    pub outer_wall_max_error_mm: f64,
    pub outer_wall_mean_error_mm: f64,
    pub outer_wall_worst_xy_z: Option<[f64; 3]>,
    pub sharp_corner_count: usize,
    pub sharp_corner_max_error_mm: f64,
    pub hole_samples: usize,
    pub hole_arc_count: usize,
    /// Worst deviation across both the requested contour and the clearance constraint.
    pub hole_max_error_mm: f64,
    /// Only the clearance-constrained contour decides fixed-width acceptance.
    #[serde(default)]
    pub constrained_hole_max_error_mm: f64,
    pub hole_mean_error_mm: f64,
    #[serde(default)]
    pub hole_worst_xy_z: Option<[f64; 3]>,
    /// Scarf ramps parsed (`; SCARF_UP` markers), booked at their layer's Z.
    #[serde(default)]
    pub scarf_ramps: usize,
    /// Scarf ramp violations (ramp left its band above the layer below, descended, or was never
    /// closed at layer Z).
    #[serde(default)]
    pub scarf_violations: usize,
    /// Travel Z-hops parsed: lifts made while retracted.
    #[serde(default)]
    pub z_hop_moves: usize,
    /// Highest lift above the layer (mm).
    #[serde(default)]
    pub max_z_hop_mm: f64,
    /// Lifts higher than the plan's `z_hop_mm`, moves below the layer outside a scarf ramp,
    /// landings below the layer, and extrusions made while lifted.
    #[serde(default)]
    pub z_hop_violations: usize,
    /// Bridge strand samples that protrude outside the part or violate outer-wall clearance.
    #[serde(default)]
    pub bridge_clearance_violations: usize,
    /// `InnerWall` samples deep inside the part (not trimmed under a top skin) that have no
    /// corresponding `OuterWall` / `HoleOuterWall` printed beside them (catches dropped wall loops).
    #[serde(default)]
    pub missing_outer_wall_violations: usize,
    /// Interior solid/skin/infill bead samples that protrude outside the part exterior surface.
    #[serde(default)]
    pub interior_protrusion_violations: usize,
}

impl VerificationReport {
    pub fn into_result(self) -> Result<Self> {
        if self.passed {
            Ok(self)
        } else {
            Err(SlicerError::VerificationFailed(
                self.failure_reasons.join("; "),
            ))
        }
    }
}

/// Shared physical machine-safety check for variable-width Arachne toolpaths (where fixed-width
/// nominal perimeter offsets do not apply, but flow, Z monotonicity, bed bounds, positive
/// extrusion, valid G2/G3 arcs, and volume conservation must still hold).
pub fn arachne_physical_ok(v: &VerificationReport) -> bool {
    v.missing_regions.is_empty()
        && v.fill_mismatches.is_empty()
        && v.flow_violations == 0
        && v.monotonic_z
        && v.inside_bed_bounds
        && v.positive_extrusion_ok
        && v.z_hop_violations == 0
        && v.scarf_violations == 0
        && v.parsed_volume_mm3 > 1e-6
        && v.volume_rel_error <= 0.01
        && !v
            .failure_reasons
            .iter()
            .any(|r| r.contains(reason::INVALID_ARCS))
}

/// Parse emitted G-code independently from text and verify geometric SDF accuracy
/// (outer walls, sharp 90-degree corners, compensated holes, G2/G3 arcs) and physical
/// machine constraints (volumetric flow cap, bed bounds, monotonic Z, volume conservation).
pub fn verify_gcode(
    gcode: &str,
    sdf: &SdfField,
    plan: &PrintPlan,
    planned_volume_mm3: f64,
) -> Result<VerificationReport> {
    verify_trace(
        &crate::program::reader::parse_program(gcode),
        sdf,
        plan,
        planned_volume_mm3,
    )
}

pub fn verify_trace(
    trace: &crate::program::reader::Program,
    sdf: &SdfField,
    plan: &PrintPlan,
    volume: f64,
) -> Result<VerificationReport> {
    let mut report = verify_body(trace, sdf, plan, volume, Body::Whole)?;
    apply_source_coverage(&mut report, trace, sdf, plan);
    Ok(report)
}

pub(crate) fn apply_source_coverage(
    report: &mut VerificationReport,
    trace: &crate::program::reader::Program,
    sdf: &SdfField,
    plan: &PrintPlan,
) {
    let coverage = source::check(trace, sdf, plan);
    report.undecided_source_boxes = coverage.undecided;
    report.missing_regions = coverage.missing;
    report.attached_edge_mm = coverage.attached_edge_mm;
    if !report.missing_regions.is_empty() {
        report.passed = false;
        report.failure_reasons.extend(
            report
                .missing_regions
                .iter()
                .map(|name| source::diagnosis(name)),
        );
    }
}

pub(crate) enum Body<'a> {
    Whole,
    Layer,
    Substrate(&'a [crate::toolhead::DepositedBead]),
}

impl GcodeScan<'_> {
    fn can_project(&self) -> bool {
        self.monotonic_z && self.inside_bed_bounds
    }
}

/// Layer scans omit travel before the first layer and reset Z history. For a
/// candidate split, check the same whole-program motion as verify_trace.
pub(crate) fn adaptive_part_lines(
    trace: &crate::program::reader::Program,
    placed: &SdfField,
    plan: &PrintPlan,
) -> Option<[usize; 2]> {
    let lines = deposition::separate_lines(trace, plan, placed)?;
    let mut scan = GcodeScan::new(placed, plan);
    scan.consume(trace, false);
    scan.can_project().then_some(lines)
}

pub(crate) fn verify_body(
    trace: &crate::program::reader::Program,
    sdf: &SdfField,
    plan: &PrintPlan,
    planned_volume_mm3: f64,
    body: Body<'_>,
) -> Result<VerificationReport> {
    let skin = match body {
        Body::Substrate(beads) => Some(beads),
        _ => None,
    };
    // One layer on its own never has the start sequence.
    let trace = &*match body {
        Body::Layer => std::borrow::Cow::Borrowed(trace),
        _ => trace.on(&plan.machine),
    };
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let planned = PlannedMoves::from_plan(plan);
    let mut scan = GcodeScan::new(&placed, plan);
    scan.consume(trace, skin.is_some());
    let project = matches!(body, Body::Whole) && scan.can_project();
    // A first layer plans nothing where the part's section there is narrower than a bead (a
    // cone on its tip): the G-code then starts where the plan does, which the layer heights
    // below hold it to, and that is no failure. The print is off the bed where the part is:
    // its lowest solid above the whole first layer, under a bounding box deeper than the part.
    let off_bed = match (&body, plan.layers.first()) {
        (Body::Whole, Some(first)) if !first.has_deposition() => {
            let z = placed.lowest_solid_bed_z();
            (z > first.z_gcode_mm).then(|| format!("the part's lowest solid is at Z {z:.3} mm, above the first layer (Z {:.3} mm): nothing rests on the bed", first.z_gcode_mm))
        }
        _ => None,
    };
    // A chord can verify many planned segments. When counts alone cannot
    // establish coverage, check those original segments against emitted geometry.
    if scan.verified_outer_wall_segs * 20 < planned.planned_outer_wall_segs * 19 {
        scan.verified_outer_wall_segs = covered_segments(trace, plan, PathRole::OuterWall);
    }
    if scan.verified_hole_wall_segs * 20 < planned.planned_hole_wall_segs * 19 {
        scan.verified_hole_wall_segs = covered_segments(trace, plan, PathRole::HoleOuterWall);
    }
    scan.measure(plan, skin);
    let mut report = build_report(scan, planned, planned_volume_mm3);
    if project {
        report.separate_part_lines = deposition::separate_lines(trace, plan, &placed);
    }
    if report.monotonic_z && report.inside_bed_bounds {
        report.fill_mismatches = fill::check(trace, plan);
        report
            .failure_reasons
            .extend(report.fill_mismatches.iter().map(FillMismatch::diagnosis));
        report.passed = report.failure_reasons.is_empty();
    }
    for reason in trace.rejection().into_iter().chain(off_bed) {
        report.passed = false;
        report.failure_reasons.push(reason);
    }
    Ok(report)
}

/// Planned wall-move counts and depositing layer Zs that the parsed G-code must cover.
struct PlannedMoves {
    planned_outer_wall_segs: usize,
    planned_hole_wall_segs: usize,
    planned_layer_zs: Vec<f64>,
    /// Commanded filament per planned bead volume.
    flow_ratio: f64,
}

impl PlannedMoves {
    fn from_plan(plan: &PrintPlan) -> Self {
        let mut planned_outer_wall_segs = 0usize;
        let mut planned_hole_wall_segs = 0usize;
        let mut planned_layer_zs: Vec<f64> = Vec::new();
        for layer in &plan.layers {
            let mut layer_deposits = false;
            for path in &layer.paths {
                match path.role {
                    PathRole::OuterWall => planned_outer_wall_segs += path.segments.len(),
                    PathRole::HoleOuterWall => planned_hole_wall_segs += path.segments.len(),
                    _ => {}
                }
                if path
                    .segments
                    .iter()
                    .any(|s| !matches!(s, crate::plan::PathSegment::Travel { .. }))
                {
                    layer_deposits = true;
                }
            }
            if layer_deposits {
                planned_layer_zs.push(layer.z_gcode_mm);
            }
        }
        Self {
            planned_outer_wall_segs,
            planned_hole_wall_segs,
            planned_layer_zs,
            flow_ratio: plan.motion_quality.filament_flow_ratio,
        }
    }
}

/// Turn the accumulated scan state into the final report and its failure reasons.
fn build_report(
    scan: GcodeScan<'_>,
    planned: PlannedMoves,
    planned_volume_mm3: f64,
) -> VerificationReport {
    let PlannedMoves {
        planned_outer_wall_segs,
        planned_hole_wall_segs,
        planned_layer_zs,
        flow_ratio,
    } = planned;
    let GcodeScan {
        placed,
        q_max,
        fil_area,
        parsed_layer_zs,
        parsed_layer_count,
        gcode_line_count,
        parsed_arc_count,
        invalid_arc_count,
        max_arc_radius_mismatch,
        parsed_line_count,
        parsed_travel_count,
        monotonic_z,
        inside_bed_bounds,
        positive_extrusion_ok,
        flow_violations,
        max_observed_flow,
        net_extruded_mm,
        outer_samples,
        verified_outer_wall_segs,
        outer_err_sum,
        outer_err_max,
        outer_worst_pt,
        hole_samples,
        verified_hole_wall_segs,
        hole_arc_count,
        hole_err_sum,
        hole_err_max,
        constrained_hole_max,
        constrained_hole_worst,
        hole_worst_pt,
        sharp_corner_count,
        sharp_corner_max_err,
        sharp_corner_worst_pt,
        mut scarf,
        z_hop_moves,
        max_z_hop,
        z_hop_violations,
        bridge_clearance_violations,
        missing_outer_wall_violations,
        interior_protrusion_violations,
        ..
    } = scan;
    scarf.finish();

    let parsed_volume_mm3 = net_extruded_mm * fil_area;
    // The G-code must command exactly the planned bead volume times the filament flow ratio.
    let expected_volume_mm3 = planned_volume_mm3 * flow_ratio;
    let volume_rel_error = if expected_volume_mm3 > 1e-6 {
        (parsed_volume_mm3 - expected_volume_mm3).abs() / expected_volume_mm3
    } else {
        0.0
    };
    let outer_mean = if outer_samples > 0 {
        outer_err_sum / outer_samples as f64
    } else {
        0.0
    };
    let hole_mean = if hole_samples > 0 {
        hole_err_sum / hole_samples as f64
    } else {
        0.0
    };

    let mut failure_reasons = Vec::new();
    if parsed_layer_count == 0 || parsed_line_count + parsed_arc_count == 0 {
        failure_reasons.push(format!("{} from G-code", reason::NO_MOVES));
    }
    if parsed_layer_zs.len() != planned_layer_zs.len()
        || parsed_layer_zs
            .iter()
            .zip(planned_layer_zs.iter())
            .any(|(a, b)| (a - b).abs() > 0.002)
    {
        failure_reasons.push(format!("parsed deposition Z heights ({} layers) do not match planned layer heights ({} layers)", parsed_layer_zs.len(), planned_layer_zs.len()));
    }
    if planned_outer_wall_segs > 0
        && (outer_samples == 0 || verified_outer_wall_segs * 20 < planned_outer_wall_segs * 19)
    {
        failure_reasons.push(format!("insufficient outer wall verification coverage: verified {verified_outer_wall_segs}/{planned_outer_wall_segs} planned outer wall moves"));
    }
    if planned_hole_wall_segs > 0
        && (hole_samples == 0 || verified_hole_wall_segs * 20 < planned_hole_wall_segs * 19)
    {
        failure_reasons.push(format!("insufficient hole wall verification coverage: verified {verified_hole_wall_segs}/{planned_hole_wall_segs} planned hole wall moves"));
    }
    if invalid_arc_count > 0 {
        failure_reasons.push(format!("{invalid_arc_count} {} arcs (max start/end radius mismatch {max_arc_radius_mismatch:.5} mm > 0.002 mm)", reason::INVALID_ARCS));
    }
    if !monotonic_z {
        failure_reasons.push(reason::Z_ORDER.into());
    }
    if z_hop_violations > 0 {
        failure_reasons
            .push(format!("{z_hop_violations} {} (lift above the configured hop, move below the layer, or extrusion while lifted; max lift {max_z_hop:.4} mm)", reason::Z_HOP));
    }
    if bridge_clearance_violations > 0 {
        failure_reasons.push(format!(
            "{bridge_clearance_violations} {} outside the part or violated outer-wall clearance",
            reason::BRIDGE_OUTSIDE
        ));
    }
    if missing_outer_wall_violations > 0 {
        failure_reasons.push(format!(
            "{missing_outer_wall_violations} inner-wall sample(s) {} (dropped outer wall loop)",
            reason::DROPPED_OUTER
        ));
    }
    if interior_protrusion_violations > 0 {
        failure_reasons.push(format!(
            "{interior_protrusion_violations} interior solid/skin/infill sample(s) {}",
            reason::PROTRUSION
        ));
    }
    if scarf.violations > 0 {
        failure_reasons.push(format!("{} {} (ramp left its band above the layer below, descended, or was never closed at layer Z)", scarf.violations, reason::SCARF));
    }
    if !inside_bed_bounds {
        failure_reasons.push(format!("toolpath move {}", reason::BED));
    }
    if !positive_extrusion_ok {
        failure_reasons.push(format!("{} detected on printing move", reason::EXTRUSION));
    }
    if flow_violations > 0 {
        failure_reasons.push(format!(
            "{flow_violations} {} (max {:.3} > {:.3} mm3/s)",
            reason::FLOW,
            max_observed_flow,
            q_max
        ));
    }
    if volume_rel_error > 0.01 {
        failure_reasons.push(format!(
            "{}: parsed {:.2} vs planned {:.2} mm3 x flow ratio {:.3} ({:.2}%)",
            reason::VOLUME,
            parsed_volume_mm3,
            planned_volume_mm3,
            flow_ratio,
            volume_rel_error * 100.0
        ));
    }
    if outer_samples > 0 && outer_err_max > 0.02 {
        let diag = if let Some(wp) = outer_worst_pt {
            let (vp, gp) = placed.eval_grad(wp);
            let pm = placed.to_model(wp);
            format!(" worst_bed={wp:?} model={pm:?} f_3d={vp:.5} grad={gp:?}")
        } else {
            String::new()
        };
        failure_reasons.push(format!(
            "outer wall max SDF error {:.5} mm exceeds 0.02 mm tolerance (mean {:.5} mm){diag}",
            outer_err_max, outer_mean
        ));
    }
    if sharp_corner_count > 0 && sharp_corner_max_err > 0.03 {
        let diag = sharp_corner_worst_pt.map_or(String::new(), |wp| {
            format!(" worst_bed={wp:?} model={:?}", placed.to_model(wp))
        });
        failure_reasons.push(format!(
            "sharp 90-deg corner max SDF error {:.5} mm exceeds 0.03 mm tolerance{diag}",
            sharp_corner_max_err
        ));
    }
    if hole_samples > 0 && constrained_hole_max > 0.02 {
        let diag = if let Some(wp) = constrained_hole_worst {
            let (vp, gp) = placed.eval_grad(wp);
            let pm = placed.to_model(wp);
            format!(" worst_bed={wp:?} model={pm:?} f_3d={vp:.5} grad={gp:?}")
        } else {
            String::new()
        };
        failure_reasons.push(format!(
            "hole perimeter max SDF error {:.5} mm exceeds 0.02 mm tolerance{diag}",
            constrained_hole_max
        ));
    }

    VerificationReport {
        passed: failure_reasons.is_empty(),
        separate_part_lines: None,
        missing_regions: Vec::new(),
        fill_mismatches: Vec::new(),
        undecided_source_boxes: 0,
        attached_edge_mm: None,
        failure_reasons,
        gcode_line_count,
        parsed_layer_count,
        parsed_arc_count,
        parsed_line_count,
        parsed_travel_count,
        monotonic_z,
        inside_bed_bounds,
        positive_extrusion_ok,
        flow_violations,
        max_observed_flow_mm3_s: max_observed_flow,
        max_allowed_flow_mm3_s: q_max,
        parsed_volume_mm3,
        planned_volume_mm3,
        volume_rel_error,
        outer_wall_samples: outer_samples,
        outer_wall_max_error_mm: outer_err_max,
        outer_wall_mean_error_mm: outer_mean,
        outer_wall_worst_xy_z: outer_worst_pt,
        sharp_corner_count,
        sharp_corner_max_error_mm: sharp_corner_max_err,
        hole_samples,
        hole_arc_count,
        hole_max_error_mm: hole_err_max,
        constrained_hole_max_error_mm: constrained_hole_max,
        hole_mean_error_mm: hole_mean,
        hole_worst_xy_z: hole_worst_pt,
        scarf_ramps: scarf.ramps,
        scarf_violations: scarf.violations,
        z_hop_moves,
        max_z_hop_mm: max_z_hop,
        z_hop_violations,
        bridge_clearance_violations,
        missing_outer_wall_violations,
        interior_protrusion_violations,
    }
}

/// Match each original wall segment to printed plastic at its own Z and role.
/// Index samples along the emitted lines, then measure to the lines themselves.
fn covered_segments(
    trace: &crate::program::reader::Program,
    plan: &PrintPlan,
    role: PathRole,
) -> usize {
    use crate::contour::point_to_segment_distance;
    let cell = |x: f64| x.floor() as i64;
    let mut grid = std::collections::HashMap::<_, Vec<_>>::new();
    let mut insert = |a: [f64; 2], b: [f64; 2], z: f64| {
        let n = (crate::contour::hypot2(a, b) * 2.).ceil().clamp(1., 20000.) as usize;
        let mut last = None;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let key = (
                (z * 10000.).round() as i64,
                cell(a[0] + t * (b[0] - a[0])),
                cell(a[1] + t * (b[1] - a[1])),
            );
            if last != Some(key) {
                grid.entry(key).or_default().push((a, b));
                last = Some(key);
            }
        }
    };
    for m in trace
        .planar_moves()
        .iter()
        .filter(|m| m.feature == Some(role) && m.extrudes())
    {
        if m.arc.is_some() {
            for pair in m.polyline(0.1).windows(2) {
                insert([pair[0][0], pair[0][1]], [pair[1][0], pair[1][1]], m.to[2]);
            }
        } else {
            insert([m.from[0], m.from[1]], [m.to[0], m.to[1]], m.to[2]);
        }
    }
    plan.layers
        .iter()
        .map(|layer| {
            let z = (layer.z_gcode_mm * 10000.).round() as i64;
            layer
                .paths
                .iter()
                .filter(|p| p.role == role)
                .flat_map(|p| &p.segments)
                .filter(|seg| {
                    let len = seg.length_mm();
                    let n = (len / 0.2).ceil().clamp(1., 20000.) as usize;
                    (0..=n).all(|i| {
                        let p = seg.point_along(len * i as f64 / n as f64);
                        let (x, y) = (cell(p[0]), cell(p[1]));
                        (x - 1..=x + 1).any(|i| {
                            (y - 1..=y + 1).any(|j| {
                                grid.get(&(z, i, j)).is_some_and(|lines| {
                                    lines
                                        .iter()
                                        .any(|&(a, b)| point_to_segment_distance(p, a, b) <= 0.02)
                                })
                            })
                        })
                    })
                })
                .count()
        })
        .sum()
}
