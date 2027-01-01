//! Independent verification of the emitted support G-code against the exact SDF.

mod anchoring;
mod clearance;
mod contact;

use super::beads::CLEARANCE_TOL_MM;
use super::config::{SupportConfig, SupportMode, SupportPlan, TargetKind};
use super::designed::SupportScene;
use super::targets::hyp;
use crate::error::{Result, SlicerError};
use crate::nonplanar::{UnresolvedScanInterval, bead_width_from_area};
use crate::plan::PrintPlan;
use crate::program::reader::{MoveRole, parse_program};
use crate::risk::RiskReport;
use crate::sdf::SdfField;
use anchoring::Anchoring;
use contact::Contact;
use serde::{Deserialize, Serialize};

/// A connected patch of the part's underside that the printed supports leave partly or wholly
/// unsupported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UncoveredRegion {
    pub region: usize,
    pub kind: TargetKind,
    pub targets: usize,
    pub uncovered_targets: usize,
    /// Bounding box in bed coordinates of the targets left without a pad.
    pub bbox_mm: ([f64; 3], [f64; 3]),
}

/// What [`verify_supports`] / [`verify_supports_with_scene`] measured by re-reading the G-code text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportVerification {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    #[serde(default)]
    pub mode: SupportMode,
    /// Lines of the program whose effect on position, units or extrusion is not modelled.
    pub rejected_gcode_lines: usize,
    /// Overhang and island targets found on the exact SDF, and how many have a printed pad
    /// within contact tolerance below them that touches their own region of the underside.
    pub target_count: usize,
    /// Overhang targets excluded because they lie on a real printable bridge.
    #[serde(default)]
    pub excluded_bridge_targets: usize,
    /// Excluded printable-bridge targets with no printed `; ROLE:Bridge` strand covering them.
    #[serde(default)]
    pub uncovered_bridge_targets: usize,
    pub covered_targets: usize,
    pub overhang_coverage_pct: f64,
    pub island_targets: usize,
    pub covered_island_targets: usize,
    /// Connected regions of underside that need support, and which of them lack it, by place.
    pub region_count: usize,
    pub uncovered_regions: Vec<UncoveredRegion>,
    /// Overhang zones and floating islands named by the `RiskReport`, and how many of them
    /// have every target within them covered.
    pub report_regions: usize,
    pub supported_report_regions: usize,
    /// Ledges the `RiskReport` names (flat undersides reaching too far over air), and how many
    /// have targets where they most need support, every one covered.
    #[serde(default)]
    pub ledges: usize,
    #[serde(default)]
    pub supported_ledges: usize,
    pub tip_count: usize,
    pub unsupported_tips: usize,
    /// Vertical gap between each printed tip (or interface pad) and the surface above it.
    pub min_contact_gap_mm: f64,
    pub max_contact_gap_mm: f64,
    pub branch_count: usize,
    /// Trunks standing on the build plate or part deck: root anchors of the skeleton, and separate
    /// printed footprints found on the first layer.
    pub trunk_count: usize,
    pub printed_feet: usize,
    /// Smallest printed first-layer footprint diameter (mm) for stability tracking.
    #[serde(default)]
    pub min_foot_diameter_mm: f64,
    /// Support beads resting directly on an upward-facing part surface (bottom support interface).
    #[serde(default)]
    pub part_resting_beads: usize,
    pub support_segments: usize,
    #[serde(default)]
    pub designed_segments: usize,
    #[serde(default)]
    pub auto_segments: usize,
    /// Support moves whose E lays a bead narrower or wider than the nozzle can print. They are
    /// not counted as support.
    pub unprintable_beads: usize,
    /// Unsupported motion commands (such as arcs or negative-E print moves) under a support role.
    pub unsupported_support_moves: usize,
    /// Printed auto support beads that deviate from the angle-checked skeleton's rings at their layer.
    pub skeleton_mismatch_beads: usize,
    /// In `Designed` mode, printed support beads lying outside every designed support body SDF.
    #[serde(default)]
    pub designed_outside_body_beads: usize,
    /// In `Hybrid` mode, auto support beads overlapping a designed support bead on the same layer.
    #[serde(default)]
    pub same_layer_overlaps: usize,
    /// Terminal Z brackets of the underside scan whose endpoints had the same sign while the
    /// interval bound could not rule out a thin crossing inside.
    pub unresolved_scan_intervals: Vec<UnresolvedScanInterval>,
    /// Support beads whose deposited volume reaches into the part.
    pub part_penetrations: usize,
    /// Support beads whose deposited volume comes closer to the part than configured:
    /// `min_part_clearance_mm` (auto trunk) / `interface_xy_clearance_mm` (designed or side wall),
    /// or `z_contact_gap_mm` / `bottom_z_distance_mm` inside an interface zone.
    pub clearance_violations: usize,
    /// Smallest distance from the volume of any bead outside the interface zone to the part.
    pub min_trunk_part_clearance_mm: f64,
    /// Smallest distance from the volume of any bead inside the interface zone to the part.
    pub min_interface_part_clearance_mm: f64,
    /// Samples along printed support beads that overlap no bead of the layer below (and do not
    /// rest on an upward-facing part deck when allowed).
    pub unanchored_samples: usize,
    /// Steepest lean of any segment of the skeleton, tip segments included.
    pub max_branch_angle_deg: f64,
    pub monotonic_z: bool,
    pub inside_bed_bounds: bool,
    pub support_volume_mm3: f64,
}

impl SupportVerification {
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

/// A printed support bead read back from G-code.
struct Bead {
    a: [f64; 2],
    b: [f64; 2],
    z: f64,
    interface: bool,
    e: f64,
    /// Height of the layer it is printed in and the width its own E gives it.
    height: f64,
    width: f64,
}

/// Samples along a bead at its top, at most `step` apart.
fn along(b: &Bead, step: f64) -> impl Iterator<Item = [f64; 3]> + use<> {
    let n = ((hyp(b.a, b.b) / step).ceil() as usize).clamp(1, 20_000);
    let (a, d, z) = (b.a, [b.b[0] - b.a[0], b.b[1] - b.a[1]], b.z);
    (0..=n).map(move |k| {
        let t = k as f64 / n as f64;
        [a[0] + t * d[0], a[1] + t * d[1], z]
    })
}

/// Parse the emitted G-code back from text and check the supports against the exact Ink SDF,
/// without trusting the planner.
pub fn verify_supports(
    gcode: &str,
    sdf: &SdfField,
    plan: &PrintPlan,
    report: &RiskReport,
    supports: &SupportPlan,
    cfg: &SupportConfig,
) -> Result<SupportVerification> {
    verify_supports_inner(&parse_program(gcode), sdf, &[], plan, report, supports, cfg)
}

/// Parse the emitted G-code back from text and verify both auto and agent-designed supports
/// against the exact `SupportScene` (main part SDF + designed support body SDFs).
pub fn verify_supports_with_scene(
    gcode: &str,
    scene: &SupportScene,
    plan: &PrintPlan,
    report: &RiskReport,
    supports: &SupportPlan,
    cfg: &SupportConfig,
) -> Result<SupportVerification> {
    verify_supports_trace(&parse_program(gcode), scene, plan, report, supports, cfg)
}
pub fn verify_supports_trace(
    program: &crate::program::reader::Program,
    scene: &SupportScene,
    plan: &PrintPlan,
    report: &RiskReport,
    supports: &SupportPlan,
    cfg: &SupportConfig,
) -> Result<SupportVerification> {
    scene.validate_alignment(&plan.machine)?;
    let placed_designed: Vec<SdfField> = scene
        .supports
        .iter()
        .map(|b| b.field.placed_on_bed(&plan.machine))
        .collect::<Result<Vec<_>>>()?;
    verify_supports_inner(
        program,
        &scene.part,
        &placed_designed,
        plan,
        report,
        supports,
        cfg,
    )
}

pub(super) fn verify_supports_inner(
    program: &crate::program::reader::Program,
    sdf: &SdfField,
    designed_sdfs: &[SdfField],
    plan: &PrintPlan,
    report: &RiskReport,
    supports: &SupportPlan,
    cfg: &SupportConfig,
) -> Result<SupportVerification> {
    cfg.validate()?;
    let program = &*program.on(&plan.machine);
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let lh = plan.settings.layer_height_mm;
    let width = supports.line_width_mm;
    let bed_origin = plan.machine.bed_origin_mm;
    let bed = plan.machine.bed_size_mm;
    let nozzle = plan.machine.nozzle_diameter_mm;
    let fil_area = plan.material.filament_area_mm2();
    let flow_ratio = plan.motion_quality.filament_flow_ratio;

    let mut failure_reasons: Vec<String> = program.rejection().into_iter().collect();

    let layer_height_at = |z: f64| {
        plan.layers
            .iter()
            .find(|l| (l.z_gcode_mm - z).abs() < 1e-3)
            .map_or(lh, |l| l.layer_height_mm)
    };
    let mut unprintable_beads = 0usize;
    let mut unsupported_support_moves = 0usize;
    let mut inside_bed_bounds = program.rejected.is_empty();
    let mut beads: Vec<Bead> = Vec::new();
    for m in &program.moves {
        if m.role == MoveRole::Other {
            continue;
        }
        let (a, b) = ([m.from[0], m.from[1]], [m.to[0], m.to[1]]);
        let len = hyp(a, b);
        if m.arc.is_some() {
            unsupported_support_moves += 1;
            continue;
        }
        if m.rapid {
            continue;
        }
        if m.length() > 1e-6 && m.e < -1e-9 {
            unsupported_support_moves += 1;
            continue;
        }
        if m.e <= 1e-9 || len <= 1e-6 {
            continue;
        }
        if ![m.from, m.to].iter().all(|p| {
            p[0] >= bed_origin[0] + 0.5 * width
                && p[0] <= bed_origin[0] + bed[0] - 0.5 * width
                && p[1] >= bed_origin[1] + 0.5 * width
                && p[1] <= bed_origin[1] + bed[1] - 0.5 * width
                && p[2] > 0.0
                && p[2] <= bed[2]
        }) {
            inside_bed_bounds = false;
            continue;
        }
        let height = layer_height_at(m.to[2]);
        let section = (m.e * fil_area / len) / flow_ratio;
        let bead_width = bead_width_from_area(height, section);
        if !bead_width.is_finite()
            || bead_width < 0.6 * nozzle
            || bead_width > 2.5 * nozzle
            || (m.to[2] - m.from[2]).abs() > 1e-6
        {
            unprintable_beads += 1;
            continue;
        }
        beads.push(Bead {
            a,
            b,
            z: m.to[2],
            interface: m.role == MoveRole::SupportInterface,
            e: m.e,
            height,
            width: bead_width,
        });
    }
    let monotonic_z = beads.windows(2).all(|w| w[1].z >= w[0].z - 1e-6);

    let samples: Vec<([f64; 3], bool)> = beads
        .iter()
        .flat_map(|b| along(b, 0.4).map(|p| (p, b.interface)))
        .collect();

    let Contact {
        targets,
        excluded_bridge_targets,
        uncovered_bridge_targets,
        unresolved_scan_intervals,
        covered_targets,
        island_targets,
        covered_island_targets,
        overhang_coverage_pct,
        region_count,
        uncovered_regions,
        report_regions,
        supported_report_regions,
        supported_ledges,
        min_contact_gap_mm,
        max_contact_gap_mm,
        tips_without_pad,
    } = contact::check_contact(program, &placed, plan, report, supports, cfg, lh, &samples);

    let first_z = plan.layers.first().map_or(lh, |l| l.z_gcode_mm);
    let (part_penetrations, clearance_violations, min_trunk, min_interface) =
        clearance::bead_clearance(
            &placed,
            &targets,
            designed_sdfs,
            supports.mode,
            cfg,
            first_z,
            lh,
            &beads,
        );

    let Anchoring {
        unanchored_samples,
        printed_feet,
        roots_anchored,
        part_resting_beads,
        min_foot_diameter_mm,
        max_branch_angle_deg,
        skeleton_mismatch_beads,
        designed_outside_body_beads,
        same_layer_overlaps,
        designed_segments,
        auto_segments,
    } = anchoring::check_anchoring(
        &placed,
        designed_sdfs,
        plan,
        supports,
        cfg,
        lh,
        width,
        &beads,
        &samples,
    );

    if supports.mode == SupportMode::Designed && designed_sdfs.is_empty() && !beads.is_empty() {
        failure_reasons.push(
            "Designed support mode requires verifying against the SupportScene (designed support SDFs) via verify_supports_with_scene"
                .into(),
        );
    }
    if designed_outside_body_beads > 0 {
        failure_reasons.push(format!(
            "{designed_outside_body_beads} printed support beads lie outside every designed support body SDF"
        ));
    }
    if same_layer_overlaps > 0 {
        failure_reasons.push(format!(
            "{same_layer_overlaps} auto support beads overlap designed support beads on the same layer"
        ));
    }
    if uncovered_bridge_targets > 0 {
        failure_reasons.push(format!(
            "{uncovered_bridge_targets} excluded bridge overhang targets have no printed `; ROLE:Bridge` strand covering them"
        ));
    }

    if !targets.is_empty() && beads.is_empty() {
        failure_reasons.push("part needs support but the G-code prints none".into());
    }
    if unsupported_support_moves > 0 {
        failure_reasons.push(format!(
            "{unsupported_support_moves} unsupported support motion moves (arcs or negative extrusion)"
        ));
    }
    if unprintable_beads > 0 {
        failure_reasons.push(format!(
            "{unprintable_beads} support moves lay a bead the nozzle cannot print (width outside {:.2}..{:.2} mm, or not level)",
            0.6 * nozzle,
            2.5 * nozzle
        ));
    }
    if !unresolved_scan_intervals.is_empty() {
        let first = unresolved_scan_intervals[0];
        failure_reasons.push(format!(
            "{} unresolved underside scan brackets (first at X {:.2} Y {:.2} Z {:.4}..{:.4}): solid and air cannot be told apart there; where two shapes meet face to face at that height, overlap them",
            unresolved_scan_intervals.len(),
            first.xy_mm[0],
            first.xy_mm[1],
            first.z_range_mm[0],
            first.z_range_mm[1]
        ));
    }
    if skeleton_mismatch_beads > 0 {
        failure_reasons.push(format!(
            "{skeleton_mismatch_beads} printed support beads diverge from the angle-checked skeleton"
        ));
    }
    if covered_targets != targets.len() {
        let places: Vec<String> = uncovered_regions
            .iter()
            .take(4)
            .map(|u| {
                let (lo, hi) = u.bbox_mm;
                format!(
                    "{:?} region {} ({} of {} targets) at X {:.2}..{:.2} Y {:.2}..{:.2} Z {:.2}..{:.2}",
                    u.kind,
                    u.region,
                    u.uncovered_targets,
                    u.targets,
                    lo[0],
                    hi[0],
                    lo[1],
                    hi[1],
                    lo[2],
                    hi[2]
                )
            })
            .collect();
        failure_reasons.push(format!(
            "{} of {} overhang targets in {} of {region_count} regions have no pad of their own within contact tolerance: {}",
            targets.len() - covered_targets,
            targets.len(),
            uncovered_regions.len(),
            places.join("; ")
        ));
    }
    if supported_report_regions != report_regions {
        failure_reasons.push(format!(
            "{} of {report_regions} RiskReport overhang zones and islands are not fully supported",
            report_regions - supported_report_regions
        ));
    }
    let ledges = report.unsupported_ledges.len();
    if supported_ledges != ledges {
        failure_reasons.push(format!(
            "{} of {ledges} RiskReport ledges have no covered support target where they hang farthest",
            ledges - supported_ledges
        ));
    }
    if !supports.unsupported_tips_mm.is_empty() {
        failure_reasons.push(format!(
            "{} tips found no collision-free route to the build plate",
            supports.unsupported_tips_mm.len()
        ));
    }
    if tips_without_pad > 0 {
        failure_reasons.push(format!(
            "{tips_without_pad} tips have no printed pad under the surface"
        ));
    }
    if !supports.tips_mm.is_empty()
        && !cfg.is_zero_gap_top()
        && min_contact_gap_mm < cfg.z_contact_gap_mm - CLEARANCE_TOL_MM
    {
        failure_reasons.push(format!(
            "a tip sits {min_contact_gap_mm:.3} mm under the part, closer than the {} mm contact gap",
            cfg.z_contact_gap_mm
        ));
    }
    if part_penetrations > 0 {
        failure_reasons.push(format!(
            "{part_penetrations} support beads penetrate the part"
        ));
    }
    if clearance_violations > 0 {
        failure_reasons.push(format!(
            "{clearance_violations} support beads come closer to the part than configured ({} mm trunk, {} mm xy/designed, {} mm interface): closest {:.3} mm and {:.3} mm",
            cfg.min_part_clearance_mm,
            cfg.interface_xy_clearance_mm,
            cfg.z_contact_gap_mm,
            min_trunk,
            min_interface
        ));
    }
    if unanchored_samples > 0 {
        failure_reasons.push(format!(
            "{unanchored_samples} support bead samples overlap no bead of the layer below"
        ));
    }
    if roots_anchored != supports.roots.len() {
        failure_reasons.push(format!(
            "{} of {} trunks have no printed foot on the build plate or part deck",
            supports.roots.len() - roots_anchored,
            supports.roots.len()
        ));
    }
    if max_branch_angle_deg > cfg.max_branch_angle_deg + 0.5 {
        failure_reasons.push(format!(
            "a branch leans {max_branch_angle_deg:.1} deg from vertical, past the {} deg limit",
            cfg.max_branch_angle_deg
        ));
    }
    if !monotonic_z {
        failure_reasons.push("support Z decreases through the program".into());
    }
    if !inside_bed_bounds {
        failure_reasons.push("support leaves the build plate".into());
    }

    Ok(SupportVerification {
        passed: failure_reasons.is_empty(),
        failure_reasons,
        mode: supports.mode,
        rejected_gcode_lines: program.rejected.len(),
        target_count: targets.len(),
        excluded_bridge_targets,
        uncovered_bridge_targets,
        covered_targets,
        overhang_coverage_pct,
        island_targets,
        covered_island_targets,
        region_count,
        uncovered_regions,
        report_regions,
        supported_report_regions,
        ledges: report.unsupported_ledges.len(),
        supported_ledges,
        tip_count: supports.tips_mm.len(),
        unsupported_tips: supports.unsupported_tips_mm.len(),
        min_contact_gap_mm,
        max_contact_gap_mm,
        branch_count: supports.branch_count,
        trunk_count: supports.roots.len(),
        printed_feet,
        min_foot_diameter_mm,
        part_resting_beads,
        support_segments: beads.len(),
        designed_segments,
        auto_segments,
        unprintable_beads,
        unsupported_support_moves,
        skeleton_mismatch_beads,
        designed_outside_body_beads,
        same_layer_overlaps,
        unresolved_scan_intervals,
        part_penetrations,
        clearance_violations,
        min_trunk_part_clearance_mm: min_trunk,
        min_interface_part_clearance_mm: min_interface,
        unanchored_samples,
        max_branch_angle_deg,
        monotonic_z,
        inside_bed_bounds,
        support_volume_mm3: beads.iter().map(|b| b.e).sum::<f64>() * fil_area,
    })
}
