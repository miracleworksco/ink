//! Independent verification of multi-material G-code against the zone SDFs (including
//! alternating-layer mechanical interlocks), the prime tower plan, nozzle thermal limits,
//! per-slot volumetric flow caps, reach bounds, completeness, and zero unexpanded placeholders.

mod color;
mod gcode;
mod geometry;

use self::gcode::scan_gcode;
use super::{MmPlan, MultiMaterialPart};
use crate::error::{Result, SlicerError};
use geometry::Geometry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Independent multi-material verification parsed back from G-code.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MmVerification {
    pub tool_changes: usize,
    /// Tool changes issued with the nozzle outside the tower footprint or below hop height.
    pub tool_change_collisions: usize,
    /// Travels between tower and part made at layer height instead of hop height.
    pub low_tower_travels: usize,
    pub tower_overlaps_part: bool,
    pub purges: usize,
    /// Largest `|V_purged - V_target| / V_target` over all purges (checked against the plan's
    /// resolved `(from_slot, to_slot)` purge matrix).
    pub max_purge_rel_error: f64,
    /// Measured purged filament volume (mm^3) for each `(from_slot, to_slot)` transition observed.
    #[serde(default, with = "pair_entries")]
    pub per_pair_purged_mm3: BTreeMap<(usize, usize), Vec<f64>>,
    /// Extrusion points (tool `t`, outside the tower) that fall outside zone `t` beyond tolerance.
    pub wrong_zone_points: usize,
    /// Extrusion points of tool `t` that lie inside another zone (material leak).
    pub leak_points: usize,
    pub checked_points: usize,
    /// Source boxes where the bounded search could establish neither air nor solid.
    #[serde(default)]
    pub undecided_source_boxes: usize,
    /// Unsupported or overlapping sublayers in the emitted job.
    #[serde(default)]
    pub color_backing_violations: usize,
    /// Worst exact 2D offset error of zone outer walls from their planned level (`-w/2`, deeper
    /// by the elephant-foot compensation on layer 0), over all zones (mm).
    pub outer_wall_max_error_mm: f64,
    pub outer_wall_samples: usize,
    pub per_tool_e_mm: Vec<f64>,
    /// Moves (part or prime tower) outside machine bed bounds or the active nozzle's reachable volume.
    #[serde(default)]
    pub out_of_bounds_moves: usize,
    /// True iff zero prime-tower extrusions appear on any layer above the final toolchange layer.
    #[serde(default)]
    pub prime_tower_terminates_cleanly: bool,
    /// True iff CarryOver ordering minimized toolchanges on every layer (starting with previous
    /// layer's ending slot whenever present).
    #[serde(default)]
    pub toolchange_ordering_minimized: bool,
    /// Peak commanded nozzle temperature (C) parsed from `M104`/`M109`.
    #[serde(default)]
    pub max_nozzle_temp_c: f64,
    /// Deposits on a separate nozzle with no known per-heater target.
    /// Counted for offline geometry studies. Never proof of a safe cycle.
    #[serde(default)]
    pub unknown_heater_moves: usize,
    /// Count of unsafe, uncommanded, or mismatched nozzle temperature states.
    #[serde(default)]
    pub temp_violations: usize,
    /// Peak observed volumetric flow (mm^3/s) per slot parsed from raw G-code.
    #[serde(default)]
    pub per_tool_max_flow_mm3_s: Vec<f64>,
    /// Count of depositing moves exceeding their active slot's volumetric flow ceiling.
    #[serde(default)]
    pub flow_violations: usize,
    /// Count of non-comment G-code lines carrying unexpanded `{...}` or `[...]` placeholders.
    #[serde(default)]
    pub unexpanded_placeholders: usize,
    /// Violations of `; TOOLCHANGE_BLOCK_START`..`; TOOLCHANGE_BLOCK_END` discipline (unclosed,
    /// nested, unexpected, extruding over part inside block, or missing abs XYZ restore after).
    #[serde(default)]
    pub toolchange_block_violations: usize,
    /// Planned `(layer, slot)` pairs that were missing depositing extrusions in G-code.
    #[serde(default)]
    pub missing_layer_slots: usize,
    /// Depositing points on even interlock bands physically crossing into a neighbor's nominal SDF.
    #[serde(default)]
    pub interlock_even_crossings: usize,
    /// Depositing points on odd interlock bands physically crossing into a neighbor's nominal SDF.
    #[serde(default)]
    pub interlock_odd_crossings: usize,
    /// Maximum measured penetration depth (mm) across nominal material boundaries on even bands.
    #[serde(default)]
    pub interlock_max_even_depth_mm: f64,
    /// Maximum measured penetration depth (mm) across nominal material boundaries on odd bands.
    #[serde(default)]
    pub interlock_max_odd_depth_mm: f64,
    /// True iff SDF mechanical interlocks were configured AND verified alternating on even & odd
    /// layers with zero same-layer leaks, zero ownership flips, and zero exterior breaches.
    #[serde(default)]
    pub interlock_verified: bool,
    /// Overall pass/fail across all multi-material safety & geometric invariants.
    #[serde(default)]
    pub passed: bool,
    #[serde(default)]
    pub failure_reasons: Vec<String>,
}

/// Verify multi-material G-code against the zone SDFs (including alternating interlock fields),
/// prime tower geometry, per-slot flow/thermal limits, completeness, and template cleanliness.
pub fn verify_multimaterial_gcode(
    gcode: &str,
    plan: &MmPlan,
    part: &MultiMaterialPart,
) -> Result<MmVerification> {
    let base = &plan
        .zones
        .first()
        .ok_or_else(|| SlicerError::VerificationFailed("multi-material plan has no zones".into()))?
        .stage1
        .plan;
    if plan.zones.iter().any(|z| z.color_region.is_some())
        && (plan
            .zones
            .iter()
            .any(|z| z.color_region.is_none_or(|r| r >= part.zones.len()))
            || (0..part.zones.len()).any(|r| !plan.zones.iter().any(|z| z.color_region == Some(r))))
    {
        return Err(SlicerError::VerificationFailed(
            "Palette source regions do not match part".into(),
        ));
    }
    let mut geometry = Geometry::new(plan, part, base)?;
    Ok(verify_with(
        gcode,
        plan,
        base,
        Some(&mut geometry),
        plan.zones.iter().map(|z| z.slot + 1).max().unwrap_or(1),
    ))
}

/// The machine-safety half of [`verify_multimaterial_gcode`] for plans whose slots split one part
/// by path role rather than by zone SDF (the dual-nozzle support interface): toolchange framing
/// and collisions, tower travels and termination, nozzle temperature at every deposit, per-slot
/// flow and reach, Z order, purge volumes, completeness, and placeholders. Zone-membership,
/// leak, outer-wall, and interlock checks need zone SDFs and are left to the caller.
pub(crate) fn verify_multimaterial_motion(gcode: &str, plan: &MmPlan) -> Result<MmVerification> {
    let base = &plan
        .zones
        .first()
        .ok_or_else(|| SlicerError::VerificationFailed("multi-material plan has no zones".into()))?
        .stage1
        .plan;
    let slots = plan.zones.iter().map(|z| z.slot + 1).max().unwrap_or(0);
    Ok(verify_with(gcode, plan, base, None, slots))
}

fn verify_with(
    gcode: &str,
    plan: &MmPlan,
    base: &crate::plan::PrintPlan,
    mut geometry: Option<&mut Geometry<'_>>,
    slot_count: usize,
) -> MmVerification {
    let mut v = MmVerification::default();
    let tower = plan.tower;
    let (plo, phi) = base.bed_bounds_mm;
    v.tower_overlaps_part = tower.lo[0] < phi[0]
        && tower.hi[0] > plo[0]
        && tower.lo[1] < phi[1]
        && tower.hi[1] > plo[1];

    let n_slots = slot_count.max(1);
    v.per_tool_e_mm = vec![0.0; n_slots];
    v.per_tool_max_flow_mm3_s = vec![0.0; n_slots];

    let expected = expected_extrusion(plan, n_slots);
    let scan = scan_gcode(gcode, plan, base, geometry.as_deref_mut(), &mut v);
    for pair in expected.by_layer_slot.keys() {
        if !scan.extrusion.by_layer_slot.contains_key(pair) {
            v.missing_layer_slots += 1;
        }
    }
    if let Some(geometry) = &geometry {
        geometry.check_outer_walls(&mut v, scan.outer_pts);
    }

    let interlock_requested =
        plan.config.interlock.is_enabled() && !plan.interlocked_pairs.is_empty();
    v.interlock_verified = interlock_requested
        && v.interlock_even_crossings > 0
        && v.interlock_odd_crossings > 0
        && v.interlock_max_even_depth_mm > 0.05
        && v.interlock_max_odd_depth_mm > 0.05
        && v.wrong_zone_points == 0
        && v.leak_points == 0;

    let mut failures = Vec::new();
    if let Some(geometry) = &geometry {
        geometry.check_sources(&mut v, &mut failures);
    }
    let trace = crate::program::reader::parse_multimaterial(gcode, plan);
    if let Some(reason) = trace.on(&plan.config.slice.machine).rejection() {
        failures.push(reason);
    }
    if geometry.is_some() && !expected.by_layer_slot.is_empty() && v.checked_points == 0 {
        failures.push("zero part extrusion points verified (missing or skipped print body)".into());
    }
    if v.missing_layer_slots > 0 {
        failures.push(format!(
            "{} planned (layer, slot) deposit region(s) missing from G-code",
            v.missing_layer_slots
        ));
    }
    for (slot, &exp_e) in expected.by_slot.iter().enumerate() {
        if exp_e > 0.1 {
            let obs_e = scan.extrusion.by_slot.get(slot).copied().unwrap_or(0.0);
            let rel_err = (obs_e - exp_e).abs() / exp_e;
            if rel_err > 0.08 {
                failures.push(format!("slot T{slot} part filament completeness mismatch: observed {obs_e:.2} mm vs planned {exp_e:.2} mm"));
            }
        }
    }
    for (&(li, slot), &exp_e) in &expected.by_layer_slot {
        if exp_e > 0.2 {
            let obs_e = scan
                .extrusion
                .by_layer_slot
                .get(&(li, slot))
                .copied()
                .unwrap_or(0.0);
            let rel_err = (obs_e - exp_e).abs() / exp_e;
            if rel_err > 0.15 {
                failures.push(format!("layer {li} slot T{slot} completeness mismatch: observed {obs_e:.2} mm vs planned {exp_e:.2} mm"));
            }
        }
    }
    if v.color_backing_violations > 0 {
        failures.push(format!(
            "{} Palette sublayer backing or overlap violation(s): {}",
            v.color_backing_violations,
            scan.backing_examples.join("; ")
        ));
    }
    if scan.color_violations > 0 {
        failures.push(format!(
            "{} Palette region, order or volume violation(s)",
            scan.color_violations
        ));
    }
    if scan.z_height_violations > 0 {
        failures.push(format!(
            "{} deposit Z height violation(s) (non-monotonic or shifted from planned layer Z)",
            scan.z_height_violations
        ));
    }
    if scan.bad_extrusion_moves > 0 {
        failures.push(format!(
            "{} illegal extrusion move(s) (G0 carrying E or stationary blob exceeding retraction)",
            scan.bad_extrusion_moves
        ));
    }
    if scan.mid_print_homing_moves > 0 {
        failures.push(format!(
            "{} illegal mid-print homing/probing command(s) (G28/G29/G38) inside print body",
            scan.mid_print_homing_moves
        ));
    }
    if v.toolchange_block_violations > 0 {
        failures.push(format!(
            "{} TOOLCHANGE_BLOCK safety/framing violation(s)",
            v.toolchange_block_violations
        ));
    }
    if v.tool_changes != plan.tool_changes {
        failures.push(format!(
            "toolchange count mismatch: G-code has {}, plan expects {}",
            v.tool_changes, plan.tool_changes
        ));
    }
    if v.purges > 0 && v.max_purge_rel_error > 0.02 {
        failures.push(format!(
            "purge volume relative error {:.4} exceeds 2% limit",
            v.max_purge_rel_error
        ));
    }
    if v.tool_change_collisions > 0 {
        failures.push(format!(
            "{} toolchange collision(s) outside tower or below hop height",
            v.tool_change_collisions
        ));
    }
    if v.low_tower_travels > 0 {
        failures.push(format!(
            "{} low tower travel(s) crossing part below hop height",
            v.low_tower_travels
        ));
    }
    if v.tower_overlaps_part {
        failures.push("prime tower overlaps part footprint".into());
    }
    if !v.prime_tower_terminates_cleanly {
        failures.push(format!(
            "{} prime tower extrusions appear above the last toolchange layer",
            scan.tower_extrusions_after_last_change
        ));
    }
    if !v.toolchange_ordering_minimized {
        failures.push("CarryOver toolchange minimization violated on at least one layer".into());
    }
    if v.out_of_bounds_moves > 0 {
        failures.push(format!(
            "{} out-of-bounds move(s) exceeding bed or nozzle reach",
            v.out_of_bounds_moves
        ));
    }
    if v.wrong_zone_points > 0 {
        failures.push(format!(
            "{} extrusion point(s) fell outside their assigned zone",
            v.wrong_zone_points
        ));
    }
    if scan.tower_boundary_crossings > 0 {
        failures.push(format!(
            "{} extrusion move(s) crossed the prime-tower boundary",
            scan.tower_boundary_crossings
        ));
    }
    if v.leak_points > 0 {
        failures.push(format!(
            "{} material leak point(s) entered another zone",
            v.leak_points
        ));
    }
    if v.outer_wall_samples > 0 && v.outer_wall_max_error_mm > 0.05 {
        failures.push(format!(
            "outer wall max SDF offset error {:.4} mm exceeds 0.05 mm limit",
            v.outer_wall_max_error_mm
        ));
    }
    if v.flow_violations > 0 {
        failures.push(format!(
            "{} move(s) exceeded their active slot's volumetric flow ceiling",
            v.flow_violations
        ));
    }
    if v.temp_violations > 0 {
        failures.push(format!(
            "{} unsafe, uncommanded, or mismatched nozzle temperature state(s)",
            v.temp_violations
        ));
    }
    if v.unexpanded_placeholders > 0 {
        failures.push(format!(
            "{} unexpanded template placeholder(s) found in G-code",
            v.unexpanded_placeholders
        ));
    }
    if interlock_requested && !v.interlock_verified {
        failures.push(format!(
            "mechanical interlock not verified across both even ({} crossings, max {:.3} mm) and odd ({} crossings, max {:.3} mm) layers",
            v.interlock_even_crossings, v.interlock_max_even_depth_mm, v.interlock_odd_crossings, v.interlock_max_odd_depth_mm,
        ));
    }
    v.passed = failures.is_empty();
    v.failure_reasons = failures;
    v
}

/// JSON object keys must be strings, so a map keyed by `(from, to)` slot pairs travels as a list
/// of `[from, to, volumes]` entries.
mod pair_entries {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    type PairMap = BTreeMap<(usize, usize), Vec<f64>>;

    pub(super) fn serialize<S: Serializer>(map: &PairMap, s: S) -> Result<S::Ok, S::Error> {
        let entries: Vec<(usize, usize, &Vec<f64>)> =
            map.iter().map(|(&(a, b), v)| (a, b, v)).collect();
        entries.serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PairMap, D::Error> {
        let entries = Vec::<(usize, usize, Vec<f64>)>::deserialize(d)?;
        Ok(entries.into_iter().map(|(a, b, v)| ((a, b), v)).collect())
    }
}

struct Extrusion {
    by_slot: Vec<f64>,
    by_layer_slot: BTreeMap<(usize, usize), f64>,
}

impl Extrusion {
    fn new(n_slots: usize) -> Self {
        Self {
            by_slot: vec![0.0; n_slots],
            by_layer_slot: BTreeMap::new(),
        }
    }

    fn record(&mut self, layer: usize, slot: usize, e: f64) {
        *self.by_layer_slot.entry((layer, slot)).or_insert(0.0) += e;
        if slot < self.by_slot.len() {
            self.by_slot[slot] += e;
        }
    }
}

fn expected_extrusion(plan: &MmPlan, n_slots: usize) -> Extrusion {
    // Precompute expected part-only E per slot and per `(layer_idx, slot)` directly from the
    // planned zones so missing extrusions / gutted layers / deleted materials can NEVER sneak past!
    let mut expected = Extrusion::new(n_slots);
    for zp in &plan.zones {
        let slot_fil = zp.slot_profile.material.filament_area_mm2();
        let slot_flow_ratio = plan.flow_ratio_for_slot(zp.slot);
        for l in &zp.stage1.plan.layers {
            let layer_e = l.volume_mm3(zp.stage1.plan.motion_quality.bridge_flow_ratio)
                * slot_flow_ratio
                / slot_fil;
            if layer_e > 1e-3 {
                expected.record(l.index, zp.slot, layer_e);
            }
        }
    }

    expected
}
