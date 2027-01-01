//! Independent verification of the emitted non-planar G-code against the exact SDF.

mod clearance;
mod coverage;

use super::config::{NonPlanarConfig, Resolved, STEP_SLACK_MM, Substrate};
use super::scan::{UnresolvedScanInterval, bead_height_from_area, surface_slope};
use super::{Move, MoveRole};
use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use crate::profile::bead_cross_section_area_mm2;
use crate::program::reader::parse_program;
use crate::sdf::SdfField;
use crate::toolhead::ToolheadEnvelope;
use clearance::Clearance;
use coverage::Coverage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// What [`verify_nonplanar_gcode`] measured by re-reading the G-code text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NonPlanarVerification {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    /// Lines of the program whose effect on position, units or extrusion is not modelled.
    pub rejected_gcode_lines: usize,
    pub nonplanar_segments: usize,
    pub nonplanar_length_mm: f64,
    /// 2 when the program lays a leveling pass (`; ROLE:NonPlanarLeveling`) under a finishing
    /// shell, 1 when it lays one variable skin.
    pub conformal_passes: usize,
    /// 3D extrusion moves of the leveling pass (included in `nonplanar_segments`).
    pub leveling_segments: usize,
    /// Leveling beads and leveling wipes printed after the first bead of the finishing shell.
    pub leveling_after_finish_moves: usize,
    /// Bead heights of the finishing shell read back from E, smallest and largest.
    pub finish_height_range_mm: Option<[f64; 2]>,
    /// Finishing beads whose underside is not on the top of the leveling beads under them.
    pub finish_support_mismatch_moves: usize,
    /// Largest distance, along the vertical, of a leveling bead's top from the surface the
    /// finishing shell's thickness under the true one.
    pub max_leveling_crest_error_mm: f64,
    pub rapid_moves: usize,
    /// 3D wipes of the skin pass: moves inside `; WIPE_RETRACT` .. `; WIPE_RETRACT_END` that
    /// run back along the surface while the filament retracts.
    #[serde(default)]
    pub wipe_moves: usize,
    /// `; WIPE_RETRACT` blocks anywhere in the program that are cut off before their end, feed
    /// filament forward, or retract more than the machine's retraction.
    #[serde(default)]
    pub wipe_violations: usize,
    /// Moves of the skin pass whose whole swept toolhead envelope was checked: every bead,
    /// wipe, rapid, plunge and lift.
    pub swept_moves_checked: usize,
    /// Moves along which the toolhead touches the printed part somewhere.
    pub toolhead_collisions: usize,
    /// Smallest clearance of the rigid toolhead anywhere along any move, and where on the
    /// toolhead it was measured.
    pub min_toolhead_clearance_mm: f64,
    pub min_clearance_point_bed_mm: Option<[f64; 3]>,
    /// Interval-certified lower bound on the clearance over the whole of every move checked.
    pub certified_clearance_mm: f64,
    /// Interval-certified lower bound on how far the wetted tip stays from plastic that is not
    /// the surface it prints on, over every bead, plunge and lift.
    pub certified_tip_margin_mm: f64,
    /// Height below which the part counts as already printed: the highest extrusion read from
    /// the G-code.
    pub max_printed_z_mm: f64,
    pub theta_max_deg: f64,
    pub max_surface_slope_deg: f64,
    /// `|f|` of the exact SDF at the nozzle tip along the beads: how well the path itself
    /// follows the surface.
    pub max_crest_error_mm: f64,
    pub mean_crest_error_mm: f64,
    /// Cells of the printable footprint, recomputed here from the SDF and the toolhead, and how
    /// many of them no 3D bead of the program covers.
    pub footprint_cells: usize,
    pub uncovered_cells: usize,
    /// Bounding box in bed XY of the uncovered cells.
    pub uncovered_bbox_mm: Option<([f64; 2], [f64; 2])>,
    /// Cells under a 3D bead that lie nowhere near the printable footprint.
    pub stray_skin_cells: usize,
    /// Rapid arcs in the skin pass, which the swept check does not model.
    pub arc_moves_in_pass: usize,
    /// `|f|` at the as-printed top over that footprint, beads taken flat across their width:
    /// the path error plus the scallop a flat nozzle leaves on a cross slope.
    pub surface_cells: usize,
    pub max_surface_error_mm: f64,
    pub mean_surface_error_mm: f64,
    pub rms_surface_error_mm: f64,
    /// The same measure over the same cells for the planar-only G-code of the same part.
    pub planar_max_surface_error_mm: Option<f64>,
    pub planar_mean_surface_error_mm: Option<f64>,
    pub planar_rms_surface_error_mm: Option<f64>,
    #[serde(default)]
    pub z_speed_violations: usize,
    pub flow_violations: usize,
    pub max_observed_flow_mm3_s: f64,
    pub max_allowed_flow_mm3_s: f64,
    /// Skin moves whose E disagrees with the bead that fills the gap down to the planar layer
    /// under them.
    pub extrusion_mismatch_segments: usize,
    /// Skin moves that run across a step in the planar layers under them, so no single bead
    /// thickness fits their whole length.
    pub substrate_step_moves: usize,
    /// Skin moves whose underside, as their own E makes it, is not on the planar bead actually
    /// printed under their middle, with no step in the substrate close enough to explain it.
    pub substrate_mismatch_moves: usize,
    /// Underside of the skin beads against the top of the planar beads actually printed under
    /// them: mean and largest difference over the footprint. Positive is a void under the
    /// skin, negative is plastic laid into plastic.
    pub substrate_mean_misfit_mm: f64,
    pub substrate_max_misfit_mm: f64,
    pub parsed_volume_mm3: f64,
    pub expected_volume_mm3: f64,
    pub volume_rel_error: f64,
    pub inside_bed_bounds: bool,
    pub positive_extrusion_ok: bool,
    /// Terminal Z brackets of the top-surface scan whose endpoints were air yet whose interval
    /// bound could not rule out solid inside.
    pub unresolved_scan_intervals: Vec<UnresolvedScanInterval>,
}

impl NonPlanarVerification {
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

/// The path may sit this far off the exact surface (mm).
pub(super) const CREST_TOLERANCE_MM: f64 = 0.015;
/// Averaged over the footprint, the underside of the skin may sit this share of a layer off
/// the planar beads printed under it. Bead by bead it is off by up to a whole layer wherever a
/// planar bead straddles a step; a layer left in or cut out under the whole skin moves the
/// average by a whole layer.
const SUBSTRATE_MISFIT_LAYERS: f64 = 0.25;

/// A 3D extrusion move of the conformal skin, of either pass.
fn is_skin(m: &Move) -> bool {
    m.extrudes() && m.z_word && m.arc.is_none() && !m.scarf_ramp
}

/// A 3D extrusion move of the leveling pass.
fn is_leveling(m: &Move) -> bool {
    is_skin(m) && m.leveling
}

/// A 3D wipe: a straight move inside a `; WIPE_RETRACT` block carrying Z, which rides back
/// along the surface a skin bead was just laid on while the filament retracts.
fn is_wipe(m: &Move) -> bool {
    m.wipe && m.z_word && !m.rapid && m.arc.is_none() && m.length() > 1e-6
}

/// The part on the bed and the program read back, as the checks of
/// [`verify_nonplanar_gcode`] share them.
struct Reread<'a> {
    placed: &'a SdfField,
    plan: &'a PrintPlan,
    toolhead: &'a ToolheadEnvelope,
    cfg: &'a NonPlanarConfig,
    r: &'a Resolved,
    moves: &'a [Move],
    prior: &'a [crate::toolhead::DepositedBead],
    pass_start: usize,
    /// First move of the finishing shell in two passes; the end of the program in one.
    finish_start: usize,
    /// Depth of the leveling pass under the true surface; zero in one pass.
    level_offset: f64,
    fil_area: f64,
    flow_ratio: f64,
}

impl Reread<'_> {
    /// Depth under the true surface of the surface a skin bead's or wipe's tip rides on.
    fn offset_of(&self, m: &Move) -> f64 {
        if is_leveling(m) || (is_wipe(m) && m.leveling) {
            self.level_offset
        } else {
            0.0
        }
    }

    /// True when the move's bead fills down to the planar layer under it: the leveling pass, or
    /// the one variable pass.
    fn on_planar(&self, m: &Move) -> bool {
        self.level_offset == 0.0 || is_leveling(m)
    }
}

/// Parse the emitted G-code back from text and check the conformal skin against the exact
/// Ink SDF and the machine, without trusting the planner:
///
/// 1. the program holds nothing that moves the coordinate system or changes units behind the
///    reader's back;
/// 2. the whole toolhead envelope, swept along every bead, wipe, rapid, plunge and lift of the
///    skin pass, keeps strictly positive clearance to the printed part; on rapids that includes
///    the nozzle tip, and while extruding or wiping the tip touches only the surface it rides;
///    filament is drawn back on a moving move only in a wipe (`; WIPE_RETRACT` ..
///    `; WIPE_RETRACT_END`), which never feeds filament forward nor retracts more than the
///    machine's retraction, and whose 3D moves ride the exact surface like any bead;
/// 3. the printable footprint, recomputed here from the SDF and the toolhead, is covered by
///    3D beads read from the program;
/// 4. surface error against the SDF, of the path itself and of the as-printed top, compared
///    with `planar_baseline_gcode` (the same part sliced planar only) when given;
/// 5. no move exceeds the volumetric flow cap, no bead runs across a step in the planar layers
///    under it, and every bead's E is the section that fills the gap down to the planar layer
///    the program really printed under it, times its exact 3D length.
///
/// A program that lays a leveling pass (`; ROLE:NonPlanarLeveling`) is read as two passes, each
/// checked on its own terms. The leveling pass comes first, rides the surface the configured
/// finishing thickness under the true one, fills down to the planar layers under it as a single
/// pass would, covers the footprint, and is swept against the planar beads the program really
/// left plus its own beads, not the finished part. The finishing shell rides the true surface,
/// is that one thickness everywhere, sits on the leveling beads and covers the footprint too.
pub fn verify_nonplanar_gcode(
    gcode: &str,
    planar_baseline_gcode: Option<&str>,
    sdf: &SdfField,
    plan: &PrintPlan,
    toolhead: &ToolheadEnvelope,
    cfg: &NonPlanarConfig,
) -> Result<NonPlanarVerification> {
    verify_readback(
        &parse_program(gcode),
        planar_baseline_gcode,
        sdf,
        plan,
        toolhead,
        cfg,
        &[],
    )
}

/// Check the complete job. Only a skin bead read back from the very same program
/// can stand in for an outer wall removed from the trimmed substrate.
pub fn verify_nonplanar_print(
    gcode: &str,
    planar_baseline_gcode: Option<&str>,
    sdf: &SdfField,
    plan: &PrintPlan,
    toolhead: &ToolheadEnvelope,
    cfg: &NonPlanarConfig,
) -> Result<(NonPlanarVerification, crate::VerificationReport)> {
    verify_nonplanar_trace(
        &parse_program(gcode),
        planar_baseline_gcode,
        sdf,
        plan,
        toolhead,
        cfg,
    )
}
pub fn verify_nonplanar_trace(
    program: &crate::program::reader::Program,
    planar_baseline_gcode: Option<&str>,
    sdf: &SdfField,
    plan: &PrintPlan,
    toolhead: &ToolheadEnvelope,
    cfg: &NonPlanarConfig,
) -> Result<(NonPlanarVerification, crate::VerificationReport)> {
    let skin = verify_readback(
        program,
        planar_baseline_gcode,
        sdf,
        plan,
        toolhead,
        cfg,
        &[],
    )?;
    let width = cfg.line_width_mm.unwrap_or(plan.settings.skin_width_mm);
    let area = plan.material.filament_area_mm2() / plan.motion_quality.filament_flow_ratio;
    let beads: Vec<_> = program
        .moves
        .iter()
        .filter(|m| is_skin(m))
        .map(|m| crate::toolhead::DepositedBead {
            from: m.from,
            to: m.to,
            half_width_mm: 0.5 * width,
            height_mm: bead_height_from_area(width, m.e * area / m.length()),
        })
        .collect();
    let projected;
    let mut planar = crate::verify::verify_body(
        if program.skin_end.is_some() {
            projected = program.substrate();
            &projected
        } else {
            program
        },
        sdf,
        plan,
        super::plan_volume_mm3(plan),
        crate::verify::Body::Substrate(&beads),
    )?;
    crate::verify::apply_source_coverage(&mut planar,program,sdf,plan);
    Ok((skin, planar))
}

/// Substrate text for the planar and support verifiers. Preserve vendor delimiters.
pub fn planar_body(gcode: &str) -> std::borrow::Cow<'_, str> {
    let Some((prefix, _)) = gcode.split_once("\n; NONPLANAR_SKIN") else {
        return gcode.into();
    };
    if prefix
        .lines()
        .any(|l| l.trim() == crate::orca_profile::CORE_BODY_START)
    {
        format!("{prefix}\n{}\n", crate::orca_profile::CORE_BODY_END).into()
    } else {
        prefix.into()
    }
}

impl NonPlanarConfig {
    /// Verify a reconciled directed trace one operation at a time. Retain
    /// previous skins as obstacles, never as evidence for a later footprint.
    /// Verify all planar layers once against the union of actual skin beads.
    pub fn verify_schedule(
        trace: &crate::program::reader::Program,
        sdf: &SdfField,
        plan: &PrintPlan,
        head: &ToolheadEnvelope,
        configs: &[Self],
    ) -> Result<(
        Vec<NonPlanarVerification>,
        crate::VerificationReport,
        crate::program::reader::Program,
    )> {
        use crate::program::reader::Control;
        let bad = || SlicerError::VerificationFailed("invalid directed finish sequence".into());
        if configs.is_empty()
            || trace.skin_end.is_none()
                && trace
                    .controls
                    .iter()
                    .any(|(_, c)| matches!(c,Control::Comment(v) if v=="END_SKIN"))
        {
            return Err(bad());
        }
        let mut body = trace.clone();
        let mut reports = vec![];
        let mut beads = vec![];
        let area = plan.material.filament_area_mm2() / plan.motion_quality.filament_flow_ratio;
        for cfg in configs {
            let mut start = None;
            let mut end = None;
            let mut layer = None;
            for (line, c) in &body.controls {
                let Control::Comment(c) = c else { continue };
                if let Some(l) = c.strip_prefix("LAYER:") {
                    layer = l.split_whitespace().next().and_then(|i| i.parse().ok());
                    if start.is_some() {
                        return Err(bad());
                    }
                } else if c.starts_with("NONPLANAR_SKIN") {
                    if start.replace(*line).is_some()
                        || cfg.after_layer.is_some() && layer != cfg.after_layer
                    {
                        return Err(bad());
                    }
                } else if c == "END_SKIN" {
                    end = Some(*line);
                    break;
                }
            }
            let begin = start.ok_or_else(bad)?;
            body.skin_line = start;
            body.skin_end = end;
            reports.push(verify_readback(&body, None, sdf, plan, head, cfg, &beads)?);
            let width = cfg.line_width_mm.unwrap_or(plan.settings.skin_width_mm);
            for m in body
                .moves
                .iter()
                .filter(|m| m.line >= begin && body.in_skin(m.line) && is_skin(m))
            {
                beads.push(crate::toolhead::DepositedBead {
                    from: m.from,
                    to: m.to,
                    half_width_mm: width * 0.5,
                    height_mm: bead_height_from_area(width, m.e * area / m.length()),
                });
            }
            body = body.substrate();
        }
        if body.controls.iter().any(|(_,c)| {
            matches!(c,Control::Comment(v) if v.starts_with("NONPLANAR_SKIN") || v=="END_SKIN")
        }) {return Err(bad())}
        let mut planar = crate::verify::verify_body(
            &body,
            sdf,
            plan,
            super::plan_volume_mm3(plan),
            crate::verify::Body::Substrate(&beads),
        )?;
        crate::verify::apply_source_coverage(&mut planar,trace,sdf,plan);
        Ok((reports, planar, body))
    }
}

fn verify_readback(
    program: &crate::program::reader::Program,
    planar_baseline_gcode: Option<&str>,
    sdf: &SdfField,
    plan: &PrintPlan,
    toolhead: &ToolheadEnvelope,
    cfg: &NonPlanarConfig,
    prior: &[crate::toolhead::DepositedBead],
) -> Result<NonPlanarVerification> {
    let program = &*program.on(&plan.machine);
    let r_cfg = cfg.resolve(plan)?;
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let (blo, bhi) = placed.bed_bounds();
    let bed_origin = plan.machine.bed_origin_mm;
    let bed = plan.machine.bed_size_mm;
    let q_max = plan.machine.max_volumetric_flow_mm3_s;
    let fil_area = plan.material.filament_area_mm2();
    let flow_ratio = plan.motion_quality.filament_flow_ratio;
    let theta_max = toolhead.max_safe_tilt_deg();

    let moves = &program.moves[..program.skin_end.map_or(program.moves.len(), |n| {
        program.moves.partition_point(|m| m.line < n)
    })];
    let in_bed = |p: [f64; 3]| {
        p[0] >= bed_origin[0] - 1e-3
            && p[0] <= bed_origin[0] + bed[0] + 1e-3
            && p[1] >= bed_origin[1] - 1e-3
            && p[1] <= bed_origin[1] + bed[1] + 1e-3
            && p[2] >= -1e-3
            && p[2] <= bed[2] + 1e-3
    };
    // The skin pass is everything after the last planar extrusion (and any immediate pre-retract
    // + flat `; WIPE_RETRACT` closing that last planar bead on the highest planar layer).
    let mut pass_start = moves
        .iter()
        .rposition(|m| m.extrudes() && !is_skin(m))
        .map_or(0, |k| k + 1);
    let last_planar_z = moves[..pass_start]
        .iter()
        .rev()
        .find(|m| m.extrudes())
        .map_or(0.0, |m| m.to[2]);
    let max_planar_z = moves[..pass_start]
        .iter()
        .filter(|m| m.extrudes())
        .map(|m| m.from[2].max(m.to[2]))
        .fold(0.0f64, f64::max);
    let mut end_wipe_in_bed = true;
    if last_planar_z >= max_planar_z - 1e-6 {
        let mut cursor = pass_start;
        let mut end_wipe_len = 0.0;
        let max_end_wipe = plan.machine.wipe_distance_mm.max(0.0) + 0.1;
        let mut saw_wipe_move = false;
        while let Some(m) = moves.get(cursor) {
            let len = m.length();
            if !m.rapid && !m.z_word && len <= 1e-6 && m.e <= 1e-9 {
                // Standing-still pre-retract (e.g. retract_before_wipe_pct = 30%) before the
                // flat `; WIPE_RETRACT` block.
                cursor += 1;
            } else if m.wipe
                && !m.z_word
                && !m.rapid
                && (m.from[2] - last_planar_z).abs() <= 1e-6
                && (m.to[2] - last_planar_z).abs() <= 1e-6
                && end_wipe_len + len <= max_end_wipe
            {
                if !in_bed(m.from) || !in_bed(m.to) {
                    end_wipe_in_bed = false;
                }
                end_wipe_len += len;
                saw_wipe_move = true;
                cursor += 1;
            } else {
                break;
            }
        }
        if saw_wipe_move {
            pass_start = cursor;
        }
    }
    let max_printed_z = moves
        .iter()
        .filter(|m| m.extrudes())
        .map(|m| m.from[2].max(m.to[2]))
        .fold(0.0f64, f64::max);
    let pass = &moves[pass_start..];
    let mut failure_reasons: Vec<String> = program.rejection().into_iter().collect();
    if let Some(k) = moves[..pass_start].iter().position(is_skin) {
        failure_reasons.push(format!(
            "3D extrusion move {k} appears before the last planar layer"
        ));
    }
    // The planar layers wipe in their own layer only, and draw filament back on a moving move
    // only inside a wipe block.
    if let Some(k) = moves[..pass_start].iter().position(is_wipe) {
        failure_reasons.push(format!(
            "3D wipe move {k} appears before the last planar layer"
        ));
    }
    if let Some(k) = moves[..pass_start]
        .iter()
        .position(|m| m.length() > 1e-6 && m.e < -1e-9 && !m.wipe)
    {
        failure_reasons.push(format!(
            "planar move {k} retracts while moving outside a WIPE_RETRACT block"
        ));
    }
    // Two passes when the program lays a leveling pass, read with the configured finishing
    // thickness; one otherwise, as a two-pass plan falls back to on a part too thin for two.
    let two_pass = pass.iter().any(is_leveling);
    let r = if two_pass { r_cfg } else { r_cfg.single_pass() };
    if two_pass && r.finish.is_none() {
        failure_reasons.push(
            "the program lays a leveling pass but the configuration asks for one conformal pass"
                .into(),
        );
    }
    let level_offset = if two_pass { r.level_offset() } else { 0.0 };
    let finish_start = if two_pass {
        (pass_start..moves.len())
            .find(|&k| is_skin(&moves[k]) && !moves[k].leveling)
            .unwrap_or(moves.len())
    } else {
        moves.len()
    };
    let leveling_after_finish_moves = moves[finish_start..]
        .iter()
        .filter(|m| is_leveling(m) || (is_wipe(m) && m.leveling))
        .count();
    // The planar part layers the program really printed, which the skin has to sit on.
    // Support beads are excluded so a support layer can never stand in for part substrate.
    let substrate = Substrate::new(
        moves[..pass_start]
            .iter()
            .filter(|m| {
                m.extrudes()
                    && !is_skin(m)
                    && !m.scarf_ramp
                    && !matches!(m.role, MoveRole::Support | MoveRole::SupportInterface)
            })
            .map(|m| m.to[2])
            .collect(),
        r.t_min,
    );

    // Per-move flow, extrusion and bed checks.
    let mut nonplanar_segments = 0usize;
    let mut leveling_segments = 0usize;
    let mut finish_heights = [f64::INFINITY, f64::NEG_INFINITY];
    let mut nonplanar_length_mm = 0.0;
    let mut rapid_moves = 0usize;
    let mut wipe_moves = 0usize;
    let mut z_speed_violations = 0usize;
    let z_limit = cfg.max_z_speed_mm_s.min(plan.machine.max_z_speed_mm_s);
    let mut flow_violations = 0usize;
    let mut max_observed_flow = 0.0f64;
    let mut extrusion_mismatch_segments = 0usize;
    let mut substrate_step_moves = 0usize;
    let mut parsed_volume = 0.0;
    let mut expected_volume = 0.0;
    let mut inside_bed_bounds = end_wipe_in_bed && program.rejected.is_empty();
    let mut positive_extrusion_ok = true;
    for m in pass {
        let len = m.length();
        if len > 1e-6 && (!in_bed(m.from) || !in_bed(m.to)) {
            inside_bed_bounds = false;
        }
        if m.rapid {
            if len > 1e-6 {
                rapid_moves += 1;
            }
            continue;
        }
        // Filament is drawn back on a moving move only while wiping, and a skin-pass wipe
        // always carries Z so it is crest-checked and swept like the bead it rides back on.
        if len > 1e-6 && m.e < -1e-9 && !is_wipe(m) {
            positive_extrusion_ok = false;
        }
        wipe_moves += usize::from(is_wipe(m));
        if (is_skin(m) || is_wipe(m))
            && (m.to[2] - m.from[2]).abs() * m.feed_mm_min / (60.0 * len) > z_limit + 1e-9
        {
            z_speed_violations += 1;
        }
        if !is_skin(m) {
            continue;
        }
        nonplanar_segments += 1;
        nonplanar_length_mm += len;
        let raw_area = m.e * fil_area / len;
        let q = raw_area * m.feed_mm_min / 60.0;
        max_observed_flow = max_observed_flow.max(q);
        if q > q_max * 1.001 {
            flow_violations += 1;
        }
        // Reconstruct the geometric bead cross-section by dividing out the plan's filament flow
        // ratio, while keeping volumetric flow rate `q` strictly on raw commanded `E`.
        let geom_area = raw_area / flow_ratio;
        let expected = match r.finish {
            // The finishing shell is one thickness everywhere, whatever the staircase under the
            // leveling pass does.
            Some(h) if two_pass && !m.leveling => {
                let height = bead_height_from_area(r.width, geom_area);
                finish_heights = [finish_heights[0].min(height), finish_heights[1].max(height)];
                bead_cross_section_area_mm2(r.width, h)
            }
            _ => {
                leveling_segments += usize::from(m.leveling);
                // One bead thickness fits a move only while one planar layer lies under it.
                if !substrate
                    .steps_between(m.from[2], m.to[2], STEP_SLACK_MM)
                    .is_empty()
                {
                    substrate_step_moves += 1;
                }
                // The bead must fill from the nozzle down to that layer. A move that ends on a
                // step to within rounding may be counted on either side of it.
                let z_mid = 0.5 * (m.from[2] + m.to[2]);
                [z_mid, z_mid - STEP_SLACK_MM, z_mid + STEP_SLACK_MM]
                    .map(|z| bead_cross_section_area_mm2(r.width, z_mid - substrate.level(z)))
                    .into_iter()
                    .min_by(|a, b| (a - geom_area).abs().total_cmp(&(b - geom_area).abs()))
                    .unwrap_or(0.0)
            }
        };
        if (geom_area - expected).abs() > 0.02 * expected {
            extrusion_mismatch_segments += 1;
        }
        parsed_volume += m.e * fil_area;
        expected_volume += expected * flow_ratio * len;
    }
    let volume_rel_error = if expected_volume > 1e-9 {
        (parsed_volume - expected_volume).abs() / expected_volume
    } else {
        0.0
    };

    // Path accuracy and slope against the exact SDF at the nozzle tip, raised by the finishing
    // thickness on the leveling pass: its tip must ride the true surface lowered by exactly that.
    let crest_pts: Vec<([f64; 3], bool)> = pass
        .iter()
        .filter(|m| is_skin(m) || is_wipe(m))
        .flat_map(|m| {
            let (dz, lev) = if m.leveling {
                (level_offset, true)
            } else {
                (0.0, false)
            };
            m.polyline(0.25)
                .into_iter()
                .map(move |p| ([p[0], p[1], p[2] + dz], lev))
        })
        .collect();
    let crest: Vec<(f64, f64, bool)> = crest_pts
        .par_iter()
        .map(|&(p, lev)| (placed.eval(p).abs(), surface_slope(&placed, p).0, lev))
        .collect();
    let max_crest_error_mm = crest.iter().fold(0.0f64, |m, c| m.max(c.0));
    let max_leveling_crest_error_mm = crest.iter().filter(|c| c.2).fold(0.0f64, |m, c| m.max(c.0));
    let mean_crest_error_mm = if crest.is_empty() {
        0.0
    } else {
        crest.iter().map(|c| c.0).sum::<f64>() / crest.len() as f64
    };
    let max_surface_slope_deg = crest.iter().fold(0.0f64, |m, c| m.max(c.1));

    let layer_height_at = |z: f64| {
        plan.layers
            .iter()
            .find(|l| (l.z_gcode_mm - z).abs() < 1e-3)
            .map_or(r.lh, |l| l.layer_height_mm)
    };
    let cx = Reread {
        placed: &placed,
        plan,
        toolhead,
        cfg,
        r: &r,
        prior,
        moves,
        pass_start,
        finish_start,
        level_offset,
        fil_area,
        flow_ratio,
    };
    let Clearance {
        swept_moves_checked,
        arc_moves_in_pass,
        min_clear,
        min_point,
        certified_clear,
        certified_tip,
        toolhead_collisions,
    } = clearance::sweep_clearance(&cx, last_planar_z, max_printed_z, &in_bed, &layer_height_at)?;

    let Coverage {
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
    } = coverage::cover(
        &cx,
        (blo, bhi),
        planar_baseline_gcode,
        &substrate,
        &in_bed,
        &layer_height_at,
    )?;

    if nonplanar_segments == 0 {
        failure_reasons.push("no 3D (X Y Z E) extrusion moves found".into());
    }
    let max_retract_mm = plan.machine.retraction_mm;
    let bad_wipes: Vec<String> = program
        .wipe_blocks
        .iter()
        .filter_map(|b| {
            let why = if !b.closed {
                "is cut off before its WIPE_RETRACT_END"
            } else if b.fed_mm > 1e-9 {
                "feeds filament forward"
            } else if b.retracted_mm > max_retract_mm + 1e-3 {
                "retracts more than the machine's retraction"
            } else {
                return None;
            };
            Some(format!("line {}: {why}", b.line))
        })
        .collect();
    let wipe_violations = bad_wipes.len();
    if wipe_violations > 0 {
        failure_reasons.push(format!(
            "{wipe_violations} WIPE_RETRACT blocks are not plain wipes retracting at most {max_retract_mm} mm: {}",
            bad_wipes.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    if toolhead_collisions > 0
        || !(min_clear > 0.0)
        || !(certified_clear > 0.0)
        || !(certified_tip > 0.0)
    {
        failure_reasons.push(format!(
            "{toolhead_collisions} moves collide with the printed part (min clearance {min_clear:.4} mm at {min_point:?}, certified >= {certified_clear:.4} mm, tip margin >= {certified_tip:.4} mm)"
        ));
    }
    if max_crest_error_mm > CREST_TOLERANCE_MM {
        failure_reasons.push(format!(
            "path strays {max_crest_error_mm:.5} mm from the exact surface (> {CREST_TOLERANCE_MM} mm)"
        ));
    }
    if max_surface_slope_deg > theta_max + 0.25 {
        failure_reasons.push(format!(
            "surface slope {max_surface_slope_deg:.2} deg under the path exceeds the toolhead limit {theta_max:.2} deg"
        ));
    }
    if z_speed_violations > 0 {
        failure_reasons.push(format!(
            "{z_speed_violations} conformal moves exceeded Z speed limit {z_limit} mm/s"
        ));
    }
    if flow_violations > 0 {
        failure_reasons.push(format!(
            "{flow_violations} volumetric flow violations (max {max_observed_flow:.3} > {q_max:.3} mm3/s)"
        ));
    }
    if substrate_step_moves > 0 {
        failure_reasons.push(format!(
            "{substrate_step_moves} skin moves run across a step in the planar layers under them"
        ));
    }
    if extrusion_mismatch_segments > 0 || volume_rel_error > 1e-3 {
        failure_reasons.push(format!(
            "3D extrusion not conserved: {extrusion_mismatch_segments} mismatched moves, volume {parsed_volume:.3} vs {expected_volume:.3} mm3"
        ));
    }
    if leveling_after_finish_moves > 0 {
        failure_reasons.push(format!(
            "{leveling_after_finish_moves} leveling moves come after the finishing shell has started"
        ));
    }
    if finish_support_mismatch_moves > 0 {
        failure_reasons.push(format!(
            "{finish_support_mismatch_moves} finishing moves do not sit on the leveling beads under them"
        ));
    }
    if unbacked_part_resting_supports > 0 {
        failure_reasons.push(format!(
            "{unbacked_part_resting_supports} part-resting support beads lack intact printed planar part beads beneath them"
        ));
    }
    if substrate_mismatch_moves > 0 {
        failure_reasons.push(format!(
            "{substrate_mismatch_moves} skin moves do not sit on the planar bead printed under them"
        ));
    }
    if substrate_mean_misfit_mm.abs() > SUBSTRATE_MISFIT_LAYERS * r.lh {
        failure_reasons.push(format!(
            "skin beads sit {substrate_mean_misfit_mm:+.3} mm off the planar beads printed under them on average"
        ));
    }
    if !inside_bed_bounds {
        failure_reasons.push("skin pass leaves the machine's build volume".into());
    }
    if !positive_extrusion_ok {
        failure_reasons.push("negative extrusion on a moving print move".into());
    }
    if stray_skin_cells > 0 {
        failure_reasons.push(format!(
            "{stray_skin_cells} cells are under a 3D bead where no skin is printable"
        ));
    }
    if arc_moves_in_pass > 0 {
        failure_reasons.push(format!(
            "{arc_moves_in_pass} arc moves in the skin pass, where only straight moves are certified"
        ));
    }
    if let Some((lo, hi)) = uncovered_bbox_mm {
        failure_reasons.push(format!(
            "{uncovered_cells} of {footprint_cells} printable skin cells have no 3D bead over them, within X {:.2}..{:.2} Y {:.2}..{:.2}",
            lo[0],
            hi[0],
            lo[1],
            hi[1]
        ));
    }
    if !unresolved_scan_intervals.is_empty() {
        let first = unresolved_scan_intervals[0];
        failure_reasons.push(format!(
            "{} unresolved top-surface scan brackets (first at X {:.2} Y {:.2} Z {:.4}..{:.4})",
            unresolved_scan_intervals.len(),
            first.xy_mm[0],
            first.xy_mm[1],
            first.z_range_mm[0],
            first.z_range_mm[1]
        ));
    }
    if let Some(p) = planar
        && !(rms_err < p.2 && max_err < p.0)
    {
        failure_reasons.push(format!(
            "no surface improvement over planar: max {max_err:.4} vs {:.4} mm, rms {rms_err:.4} vs {:.4} mm",
            p.0, p.2
        ));
    }

    Ok(NonPlanarVerification {
        passed: failure_reasons.is_empty(),
        failure_reasons,
        rejected_gcode_lines: program.rejected.len(),
        nonplanar_segments,
        nonplanar_length_mm,
        conformal_passes: if two_pass { 2 } else { 1 },
        leveling_segments,
        leveling_after_finish_moves,
        finish_height_range_mm: finish_heights[0].is_finite().then_some(finish_heights),
        finish_support_mismatch_moves,
        max_leveling_crest_error_mm,
        rapid_moves,
        wipe_moves,
        wipe_violations,
        swept_moves_checked,
        toolhead_collisions,
        min_toolhead_clearance_mm: min_clear,
        min_clearance_point_bed_mm: min_point,
        certified_clearance_mm: certified_clear,
        certified_tip_margin_mm: certified_tip,
        max_printed_z_mm: max_printed_z,
        theta_max_deg: theta_max,
        max_surface_slope_deg,
        max_crest_error_mm,
        mean_crest_error_mm,
        footprint_cells,
        uncovered_cells,
        uncovered_bbox_mm,
        stray_skin_cells,
        arc_moves_in_pass,
        surface_cells,
        max_surface_error_mm: max_err,
        mean_surface_error_mm: mean_err,
        rms_surface_error_mm: rms_err,
        planar_max_surface_error_mm: planar.map(|p| p.0),
        planar_mean_surface_error_mm: planar.map(|p| p.1),
        planar_rms_surface_error_mm: planar.map(|p| p.2),
        z_speed_violations,
        flow_violations,
        max_observed_flow_mm3_s: max_observed_flow,
        max_allowed_flow_mm3_s: q_max,
        extrusion_mismatch_segments,
        substrate_step_moves,
        substrate_mismatch_moves,
        substrate_mean_misfit_mm,
        substrate_max_misfit_mm,
        parsed_volume_mm3: parsed_volume,
        expected_volume_mm3: expected_volume,
        volume_rel_error,
        inside_bed_bounds,
        positive_extrusion_ok,
        unresolved_scan_intervals,
    })
}
