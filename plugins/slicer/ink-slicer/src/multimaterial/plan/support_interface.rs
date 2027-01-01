//! Dual-nozzle zero-gap support interface planner and independent G-code verifier.
//!
//! Splits a verified support-merged [`PrintPlan`] into a two-slot [`MmPlan`] where:
//! - Slot 0 (primary nozzle, e.g. Bambu Lab X2D left direct-drive `nozzle_id = 0`, heater `T1`)
//!   prints the part and breakaway support trunks (`PathRole::Support`).
//! - Slot 1 (auxiliary nozzle, e.g. Bambu Lab X2D right Bowden `nozzle_id = 1`, heater `T0`)
//!   prints all `PathRole::SupportInterface` layers in a distinct breakaway polymer at zero
//!   Z-gap (e.g. PLA interface under PETG part, or PETG interface under PLA part).
//!
//! Enforces physical nozzle reach (`X in [20.5, 256.0], Z <= 256.0` on X2D right nozzle),
//! shared bed/chamber thermal compatibility, per-slot volumetric flow ceilings, collision-free
//! prime-tower placement outside part + support footprints, and carry-over swap minimization.

use super::super::verify::{MmVerification, verify_multimaterial_motion};
use super::build::{layer_deposits, order_layers, slots_on_layer};
use super::materials::polymer_family;
use super::tower::{build_purge_volume_matrix, place_tower};
use super::{
    MmLayer, MmPlan, MultiMaterialConfig, PrimeTowerConfig, SlotMaterialConfig, ToolOrdering,
    TowerMove, ZonePlan, intersect_xy, machine_nozzle_count, machine_nozzle_reach,
};
use crate::error::{Result, SlicerError};
use crate::nonplanar::plan_volume_mm3;
use crate::plan::{LayerPlan, PathRole, PathSegment, PrintPlan, SliceStage1, ToolPath};
use crate::profile::{BambuModel, bead_cross_section_area_mm2};
use crate::program::reader::{MoveRole, parse_multimaterial};
use crate::risk::RiskReport;
use crate::seam::{ScarfConfig, ScarfVerification, verify_scarf_trace_with_config};
use crate::supports::{
    SupportConfig, SupportPlan, SupportScene, SupportVerification, verify_supports_trace,
};
use crate::verify::{Advisory, VerificationReport, labelled, part_gate, verify_trace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Configuration for scheduling `PathRole::SupportInterface` onto an independent second nozzle
/// with a distinct breakaway polymer (e.g. Bambu Lab X2D dual-nozzle zero-gap interfaces).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DualNozzleSupportConfig {
    /// Material, thermal, retraction, and physical-nozzle profile for the interface slot (Slot 1).
    pub interface_slot: SlotMaterialConfig,
    /// Prime tower geometry and purge settings shared across nozzle swaps.
    pub tower: PrimeTowerConfig,
    /// Layer tool ordering (`ToolOrdering::CarryOver` halves swaps across stacked interface layers).
    pub ordering: ToolOrdering,
    /// Optional scarf seam configuration applied to primary outer/hole walls.
    pub scarf: Option<ScarfConfig>,
    /// Active/standby nozzle thermal management (`M104`/`M109` on toolchanges).
    pub thermal_management: bool,
    /// Maximum allowed build-plate temperature spread (C) across primary + interface polymers.
    pub max_bed_temp_spread_c: Option<f64>,
}

impl DualNozzleSupportConfig {
    /// Build a Bambu Lab X2D dual-nozzle support-interface configuration using `interface_material`
    /// (`"pla"`, `"petg"`, `"abs"`, `"asa"`, `"tpu"`) on the right (auxiliary Bowden) nozzle.
    pub fn x2d(interface_material: &str) -> Result<Self> {
        let mut interface_slot =
            SlotMaterialConfig::for_material_name(interface_material)?.on_x2d_right_nozzle();
        if interface_slot.color_hex.is_none() {
            interface_slot.color_hex = Some("#22B8CF".into());
        }
        Ok(Self {
            interface_slot,
            tower: PrimeTowerConfig {
                purge_volume_mm3: 18.0,
                min_width_mm: 12.0,
                margin_mm: 6.0,
                corner_radius_mm: 2.0,
                hollow_stabilizing_shell: true,
                ..PrimeTowerConfig::default()
            },
            ordering: ToolOrdering::CarryOver,
            scarf: None,
            thermal_management: true,
            max_bed_temp_spread_c: None,
        })
    }

    /// Build a generic multi-extruder support-interface configuration for any multi-nozzle machine
    /// (Bambu X2D/H2D/H2C/H3C or Klipper IDEX/toolchanger).
    pub fn for_machine(
        machine: &crate::profile::MachineSpec,
        interface_material: &str,
    ) -> Result<Self> {
        if machine.bambu_model() == Some(BambuModel::X2D) {
            return Self::x2d(interface_material);
        }
        let mut interface_slot = SlotMaterialConfig::for_material_name(interface_material)?;
        interface_slot.nozzle_id = Some(1);
        if interface_slot.color_hex.is_none() {
            interface_slot.color_hex = Some("#22B8CF".into());
        }
        Ok(Self {
            interface_slot,
            tower: PrimeTowerConfig {
                purge_volume_mm3: 18.0,
                min_width_mm: 12.0,
                margin_mm: 6.0,
                corner_radius_mm: 2.0,
                hollow_stabilizing_shell: true,
                ..PrimeTowerConfig::default()
            },
            ordering: ToolOrdering::CarryOver,
            scarf: None,
            thermal_management: true,
            max_bed_temp_spread_c: None,
        })
    }
}

/// Independent verification report for dual-nozzle support-interface G-code.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DualNozzleSupportVerification {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    pub supports: SupportVerification,
    /// The single-nozzle part checks against the exact SDF, on what the primary nozzle prints
    /// off the tower: outer walls, holes, corners, bridges, dropped walls, protruding fill,
    /// flow and extruded volume. `passed` and `failure_reasons` are the gate's decision;
    /// what the gate leaves undecided is in `advisories`.
    pub part: VerificationReport,
    /// What the part gate decides: wall geometry is advice under variable-width walls.
    pub gate_scope: String,
    pub advisories: Vec<Advisory>,
    /// The scarf seams of the primary nozzle's walls, when the job has any: ramp heights, taper
    /// and volume, as a single-nozzle job's are checked.
    pub scarf: Option<ScarfVerification>,
    pub primary_slot: usize,
    pub interface_slot: usize,
    pub interface_moves: usize,
    pub interface_filament_mm: f64,
    pub primary_filament_mm: f64,
    pub wrong_tool_interface_moves: usize,
    pub wrong_tool_primary_moves: usize,
    pub tool_changes: usize,
    /// Machine-safety scan of the same G-code: toolchange framing and collisions, nozzle
    /// temperature at every deposit, tower travels and termination, flow, reach, and Z order.
    pub motion: MmVerification,
}

fn path_bounds_xy_z(plan: &PrintPlan) -> ([f64; 3], [f64; 3]) {
    let mut lo = plan.bed_bounds_mm.0;
    let mut hi = plan.bed_bounds_mm.1;
    for l in &plan.layers {
        for p in &l.paths {
            if p.role == PathRole::Travel {
                continue;
            }
            for seg in &p.segments {
                for pt in [seg.start(), seg.end()] {
                    lo[0] = lo[0].min(pt[0]);
                    lo[1] = lo[1].min(pt[1]);
                    hi[0] = hi[0].max(pt[0]);
                    hi[1] = hi[1].max(pt[1]);
                }
                hi[2] = hi[2].max(l.z_gcode_mm);
            }
        }
    }
    (lo, hi)
}

/// Rebuild clean travels for a filtered layer path list so removing `SupportInterface` paths from
/// Slot 0 (or isolating them on Slot 1) never leaves dangling travels to removed coordinates.
fn rebuild_layer_paths(
    orig_paths: &[ToolPath],
    keep_interface: bool,
    travel_feed_mm_s: f64,
    min_travel_mm: f64,
    max_flow_mm3_s: f64,
    flow_ratio: f64,
    layer_height_mm: f64,
) -> Vec<ToolPath> {
    let mut out: Vec<ToolPath> = Vec::with_capacity(orig_paths.len());
    let mut cursor: Option<[f64; 2]> = None;
    let mut pending_travel: Option<ToolPath> = None;

    for p in orig_paths {
        if p.role == PathRole::Travel {
            if !keep_interface {
                pending_travel = Some(p.clone());
            }
            continue;
        }
        let is_iface = p.role == PathRole::SupportInterface;
        if is_iface != keep_interface || p.segments.is_empty() {
            pending_travel = None;
            continue;
        }
        let mut kept = p.clone();
        // Clamp interface feed rate to the interface nozzle's volumetric flow ceiling.
        if keep_interface && max_flow_mm3_s.is_finite() && max_flow_mm3_s > 0.0 {
            for seg in &mut kept.segments {
                match seg {
                    PathSegment::Line {
                        width_mm,
                        feed_mm_s,
                        ..
                    }
                    | PathSegment::Arc {
                        width_mm,
                        feed_mm_s,
                        ..
                    } => {
                        let area =
                            bead_cross_section_area_mm2(*width_mm, layer_height_mm) * flow_ratio;
                        if area > 1e-9 {
                            let max_v = (max_flow_mm3_s * 0.995) / area;
                            if *feed_mm_s > max_v {
                                *feed_mm_s = max_v;
                            }
                        }
                    }
                    PathSegment::Travel { .. } => {}
                }
            }
        }
        let start = kept.segments[0].start();
        let end = kept.segments.last().unwrap().end();
        if let Some(prev) = cursor {
            let dist = (start[0] - prev[0]).hypot(start[1] - prev[1]);
            if let Some(tr) = pending_travel.take()
                && tr.segments.first().is_some_and(|s| {
                    (s.start()[0] - prev[0]).hypot(s.start()[1] - prev[1]) <= 1e-3
                        && (s.end()[0] - start[0]).hypot(s.end()[1] - start[1]) <= 1e-3
                })
            {
                out.push(tr);
            } else if dist > 0.05 {
                let crosses_air = keep_interface
                    || matches!(kept.role, PathRole::Support | PathRole::SupportInterface);
                out.push(ToolPath {
                    role: PathRole::Travel,
                    closed: false,
                    target_iso_level_mm: None,
                    segments: vec![PathSegment::Travel {
                        start: prev,
                        end: start,
                        feed_mm_s: travel_feed_mm_s,
                        retract: crosses_air && dist > min_travel_mm,
                        crosses_air,
                    }],
                });
            }
        } else {
            pending_travel = None;
        }
        cursor = Some(end);
        out.push(kept);
    }
    out
}

/// Split a support-merged `stage1` plan (from `support_geometry`) into a verified 2-slot
/// dual-nozzle [`MmPlan`] assigning all `PathRole::SupportInterface` paths to Slot 1 on an
/// independent nozzle with a distinct breakaway polymer.
pub fn plan_dual_nozzle_support_interface(
    stage1: &SliceStage1,
    supports: &SupportPlan,
    support_cfg: &SupportConfig,
    dual_cfg: &DualNozzleSupportConfig,
) -> Result<MmPlan> {
    support_cfg.validate()?;
    dual_cfg.interface_slot.validate()?;
    dual_cfg.tower.validate()?;
    if let Some(s) = &dual_cfg.scarf {
        s.validate()?;
    }

    let base_plan = &stage1.plan;
    let m = &base_plan.machine;
    let max_nozzles = machine_nozzle_count(m, true);
    if max_nozzles < 2 {
        return Err(SlicerError::InvalidConfig(format!(
            "dual-nozzle support interface requires a multi-nozzle machine (>= 2 physical nozzles), but '{}' only has {max_nozzles}",
            m.name
        )));
    }

    let primary_mat = &base_plan.material;
    let iface_mat = &dual_cfg.interface_slot.material;
    if polymer_family(&primary_mat.name) == polymer_family(&iface_mat.name) {
        return Err(SlicerError::InvalidConfig(format!(
            "dual-nozzle zero-gap support interface requires a distinct polymer family from '{}' (got '{}')",
            primary_mat.name, iface_mat.name
        )));
    }
    if (primary_mat.filament_diameter_mm - iface_mat.filament_diameter_mm).abs() > 1e-3 {
        return Err(SlicerError::InvalidConfig(format!(
            "interface filament diameter {:.2} mm conflicts with primary {:.2} mm",
            iface_mat.filament_diameter_mm, primary_mat.filament_diameter_mm
        )));
    }

    // Shared bed and chamber thermal compatibility check.
    let max_bed_spread = dual_cfg.max_bed_temp_spread_c.unwrap_or(40.0);
    let min_bed_c = primary_mat.bed_temp_c.min(iface_mat.bed_temp_c);
    let max_bed_c = primary_mat.bed_temp_c.max(iface_mat.bed_temp_c);
    let max_init_bed_c = primary_mat
        .effective_initial_layer_bed_temp_c()
        .max(iface_mat.effective_initial_layer_bed_temp_c());
    if max_bed_c - min_bed_c > max_bed_spread + 1e-6 {
        return Err(SlicerError::InvalidConfig(format!(
            "incompatible bed temperatures between primary '{}' ({:.0} C) and interface '{}' ({:.0} C): spread exceeds {:.0} C",
            primary_mat.name,
            primary_mat.bed_temp_c,
            iface_mat.name,
            iface_mat.bed_temp_c,
            max_bed_spread
        )));
    }
    let max_chamber_c = match (primary_mat.chamber_temp_c, iface_mat.chamber_temp_c) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    if let Some(ch_c) = max_chamber_c
        && ch_c >= 45.0
    {
        for mat in [primary_mat, iface_mat] {
            if polymer_family(&mat.name) == "PLA" && mat.chamber_temp_c.is_none() {
                return Err(SlicerError::InvalidConfig(format!(
                    "incompatible chamber temperature: heated chamber {:.0} C softens low-Tg PLA ('{}')",
                    ch_c, mat.name
                )));
            }
        }
    }

    // Resolve primary (Slot 0, nozzle 0) and interface (Slot 1, nozzle 1) profiles with
    // machine-enforced physical nozzle reach.
    let mut primary_profile = SlotMaterialConfig::for_material_name(&primary_mat.name)
        .unwrap_or_else(|_| SlotMaterialConfig {
            material: primary_mat.clone(),
            max_volumetric_flow_mm3_s: Some(m.max_volumetric_flow_mm3_s),
            flow_ratio: None,
            standby_temp_c: Some((primary_mat.nozzle_temp_c - 50.0).max(150.0)),
            retraction_mm: Some(m.retraction_mm),
            park_retraction_mm: None,
            nozzle_id: Some(0),
            hotend_id: -1,
            reachable_xy_mm: None,
            max_z_mm: None,
            tray_info_idx: None,
            filament_settings_id: None,
            color_hex: Some("#E8590C".into()),
        });
    primary_profile.material = primary_mat.clone();
    primary_profile.max_volumetric_flow_mm3_s = Some(
        primary_profile
            .max_volumetric_flow_mm3_s
            .map_or(m.max_volumetric_flow_mm3_s, |q| {
                q.min(m.max_volumetric_flow_mm3_s)
            }),
    );
    primary_profile.retraction_mm = Some(m.retraction_mm);
    primary_profile.nozzle_id = Some(0);
    if m.bambu_model() == Some(BambuModel::X2D) {
        primary_profile = primary_profile.on_x2d_left_nozzle();
    }
    if let Some((bounds, mz)) = machine_nozzle_reach(m, 0) {
        primary_profile.reachable_xy_mm = Some(
            primary_profile
                .reachable_xy_mm
                .map_or(bounds, |xy| intersect_xy(xy, bounds)),
        );
        primary_profile.max_z_mm = Some(primary_profile.max_z_mm.map_or(mz, |z| z.min(mz)));
    }

    let mut iface_profile = dual_cfg.interface_slot.clone();
    let iface_nid = iface_profile.nozzle_id.unwrap_or(1);
    if iface_nid == 0 || iface_nid >= max_nozzles {
        return Err(SlicerError::InvalidConfig(format!(
            "interface nozzle_id {iface_nid} must be an independent physical nozzle in 1..{max_nozzles}"
        )));
    }
    iface_profile.nozzle_id = Some(iface_nid);
    if let Some((bounds, mz)) = machine_nozzle_reach(m, iface_nid) {
        iface_profile.reachable_xy_mm = Some(
            iface_profile
                .reachable_xy_mm
                .map_or(bounds, |xy| intersect_xy(xy, bounds)),
        );
        iface_profile.max_z_mm = Some(iface_profile.max_z_mm.map_or(mz, |z| z.min(mz)));
    }

    let flow_ratio = iface_profile
        .flow_ratio
        .unwrap_or(base_plan.motion_quality.filament_flow_ratio);
    let iface_max_flow = iface_profile
        .max_volumetric_flow_mm3_s
        .unwrap_or(m.max_volumetric_flow_mm3_s);
    let min_travel = m.effective_retraction_minimum_travel_mm();

    let mut primary_plan = base_plan.clone();
    let mut iface_plan = base_plan.clone();
    iface_plan.material = iface_profile.material.clone();
    iface_plan.machine.max_volumetric_flow_mm3_s = iface_max_flow;
    if let Some(r) = iface_profile.retraction_mm {
        iface_plan.machine.retraction_mm = r;
    }

    let mut interface_segment_count = 0usize;
    for (pl, il) in primary_plan
        .layers
        .iter_mut()
        .zip(iface_plan.layers.iter_mut())
    {
        let orig = std::mem::take(&mut pl.paths);
        pl.paths = rebuild_layer_paths(
            &orig,
            false,
            m.max_travel_speed_mm_s,
            min_travel,
            m.max_volumetric_flow_mm3_s,
            base_plan.motion_quality.filament_flow_ratio,
            pl.layer_height_mm,
        );
        il.paths = rebuild_layer_paths(
            &orig,
            true,
            m.max_travel_speed_mm_s,
            min_travel,
            iface_max_flow,
            flow_ratio,
            il.layer_height_mm,
        );
        interface_segment_count += il
            .paths
            .iter()
            .filter(|p| p.role == PathRole::SupportInterface)
            .map(|p| p.segments.len())
            .sum::<usize>();
    }

    // If the part has zero overhangs/interfaces, zero-gap distinct interface scheduling is not
    // triggered (no contact exists).
    if interface_segment_count == 0 && supports.targets.is_empty() {
        primary_plan.settings.requires_distinct_interface = false;
        iface_plan.settings.requires_distinct_interface = false;
    }

    // Expand bed_bounds_mm to cover all support feet/trunks so prime-tower placement is
    // strictly collision-free with both the part AND flared support feet.
    primary_plan.bed_bounds_mm = path_bounds_xy_z(&primary_plan);
    iface_plan.bed_bounds_mm = path_bounds_xy_z(&iface_plan);

    // Enforce physical nozzle XY/Z reach on every depositing move of both slots.
    for (label, plan_ref, sp) in [
        ("primary", &primary_plan, &primary_profile),
        ("support-interface", &iface_plan, &iface_profile),
    ] {
        if let Some((rlo, rhi)) = sp.reachable_xy_mm {
            for l in &plan_ref.layers {
                for p in &l.paths {
                    if p.role == PathRole::Travel {
                        continue;
                    }
                    for seg in &p.segments {
                        for pt in [seg.start(), seg.end()] {
                            if pt[0] < rlo[0] - 1e-3
                                || pt[0] > rhi[0] + 1e-3
                                || pt[1] < rlo[1] - 1e-3
                                || pt[1] > rhi[1] + 1e-3
                            {
                                return Err(SlicerError::InvalidGeometry(format!(
                                    "{label} (nozzle {}) move ({:.2}, {:.2}) exceeds reachable XY [{:.2},{:.2}]..[{:.2},{:.2}]",
                                    sp.nozzle_id.unwrap_or(0),
                                    pt[0],
                                    pt[1],
                                    rlo[0],
                                    rlo[1],
                                    rhi[0],
                                    rhi[1]
                                )));
                            }
                        }
                    }
                }
            }
        }
        if let Some(max_z) = sp.max_z_mm
            && let Some(top) = plan_ref.layers.iter().rev().find(|l| layer_deposits(l))
            && top.z_gcode_mm > max_z + 1e-3
        {
            return Err(SlicerError::InvalidGeometry(format!(
                "{label} (nozzle {}) top Z {:.2} mm exceeds reachable height {:.2} mm",
                sp.nozzle_id.unwrap_or(0),
                top.z_gcode_mm,
                max_z
            )));
        }
    }

    let mut slot_materials = BTreeMap::new();
    slot_materials.insert(0, primary_profile.clone());
    slot_materials.insert(1, iface_profile.clone());

    let mm_cfg = MultiMaterialConfig {
        slice: crate::profile::SliceConfig {
            machine: m.clone(),
            material: primary_mat.clone(),
            intent: base_plan.intent,
            layer_height_override_mm: Some(base_plan.settings.layer_height_mm),
            ..crate::profile::SliceConfig::default()
        },
        tower: dual_cfg.tower.clone(),
        ordering: dual_cfg.ordering,
        scarf: dual_cfg.scarf.clone(),
        independent_extruders: true,
        quality: base_plan.motion_quality.clone(),
        interlock: Default::default(),
        slot_materials,
        auto_material_profiles: false,
        thermal_management: dual_cfg.thermal_management,
        max_bed_temp_spread_c: dual_cfg.max_bed_temp_spread_c,
        ..Default::default()
    };

    let mut zones = vec![
        ZonePlan {
            name: base_plan.part_name.clone(),
            slot: 0,
            color_rgb: Some([0.91, 0.35, 0.05]),
            material_name: Some(primary_mat.name.clone()),
            slot_profile: primary_profile,
            stage1: SliceStage1 {
                plan: primary_plan,
                report: stage1.report.clone(),
            },
            color_region: None,
            woven: false,
            even_field: None,
            odd_field: None,
        },
        ZonePlan {
            name: "support-interface".into(),
            slot: 1,
            color_rgb: Some([0.13, 0.72, 0.81]),
            material_name: Some(iface_mat.name.clone()),
            slot_profile: iface_profile,
            stage1: SliceStage1 {
                plan: iface_plan,
                report: stage1.report.clone(),
            },
            color_region: None,
            woven: false,
            even_field: None,
            odd_field: None,
        },
    ];

    let n_layers = base_plan.layers.len();
    let per_layer: Vec<Vec<usize>> = (0..n_layers).map(|i| slots_on_layer(&zones, i)).collect();
    let (orders, changes, initial) = order_layers(&per_layer, mm_cfg.ordering);
    let (_, fixed_changes, _) = order_layers(&per_layer, ToolOrdering::Fixed);
    let total_changes: usize = changes.iter().sum();
    if total_changes > 0 && mm_cfg.tower.z_hop_mm < 0.1 {
        return Err(SlicerError::InvalidConfig(format!(
            "prime tower z_hop_mm must be >= 0.1 mm when toolchanges occur (got {})",
            mm_cfg.tower.z_hop_mm
        )));
    }
    let last_change_layer = changes.iter().rposition(|&c| c > 0);
    let purge_volumes = build_purge_volume_matrix(&zones, &mm_cfg);
    let references: Vec<_> = base_plan.layers.iter().map(|l| (l.z_gcode_mm, l.layer_height_mm)).collect();

    let tower = place_tower(
        &mm_cfg,
        &mut zones,
        &references,
        &orders,
        initial,
        total_changes,
        &purge_volumes,
    )?;

    let layers: Vec<MmLayer> = (0..n_layers)
        .map(|i| {
            let reference: &LayerPlan = &base_plan.layers[i];
            MmLayer {
                index: i,
                z_gcode_mm: reference.z_gcode_mm,
                layer_height_mm: reference.layer_height_mm,
                order: orders[i].clone(),
                tool_changes: changes[i],
                tower: last_change_layer.is_some_and(|l| i <= l),
                interlock_phase: None,
            }
        })
        .collect();

    Ok(MmPlan {
        part_name: base_plan.part_name.clone(),
        config: mm_cfg,
        zones,
        layers,
        tower,
        initial_slot: initial,
        tool_changes: total_changes,
        fixed_order_tool_changes: fixed_changes.iter().sum(),
        interlocked_pairs: Vec::new(),
        purge_volumes,
        bed_temp_c: max_bed_c,
        initial_layer_bed_temp_c: max_init_bed_c,
        chamber_temp_c: max_chamber_c,
        support_interface_slot: Some(1),
    })
}

/// Independently verify compiled dual-nozzle support-interface G-code from text: the part
/// the primary nozzle prints against the exact SDF, as a single-nozzle job is (walls, holes,
/// corners, bridges, flow, volume); exact-SDF support contact, clearance and anchoring; every
/// `SupportInterface` move on the interface tool and every part and trunk move on the primary
/// tool; and the machine safety of the tool changes.
#[allow(clippy::too_many_arguments)]
pub fn verify_dual_nozzle_support_interface_gcode(
    gcode: &str,
    scene: &SupportScene,
    base_plan: &PrintPlan,
    report: &RiskReport,
    supports: &SupportPlan,
    support_cfg: &SupportConfig,
    mm_plan: &MmPlan,
) -> Result<DualNozzleSupportVerification> {
    let iface_slot = mm_plan.support_interface_slot.ok_or_else(|| {
        SlicerError::InvalidConfig("MmPlan has no support_interface_slot scheduled".into())
    })?;
    let primary = mm_plan
        .zones
        .iter()
        .find(|z| z.slot != iface_slot)
        .ok_or_else(|| SlicerError::InvalidConfig("MmPlan has no primary zone".into()))?;
    let primary_slot = primary.slot;
    let trace = parse_multimaterial(gcode, mm_plan);
    let sup_v = verify_supports_trace(&trace, scene, base_plan, report, supports, support_cfg)?;

    // Prime-tower and purge moves are exempted only when the entire deposit (endpoints and
    // swept arc cardinal extrema) lies inside a scheduled prime-tower footprint.
    let on_tower = |m: &crate::program::reader::Move| mm_plan.is_scheduled_tower_move(m);
    // The primary zone's plan is the part and its trunks without the interface, printed at the
    // primary slot's flow ratio.
    let mut part_plan = primary.stage1.plan.clone();
    part_plan.motion_quality.filament_flow_ratio = mm_plan.flow_ratio_for_slot(primary_slot);
    let body = trace.tool_body(primary_slot, on_tower);
    let mut part = verify_trace(&body, &scene.part, &part_plan, plan_volume_mm3(&part_plan))?;
    let gate = part_gate(&part, part_plan.motion_quality.variable_walls.is_some());
    let advisories = gate.advisory("part");
    part.passed = gate.passed;
    part.failure_reasons = gate.failures;

    let mut failures = labelled("part", &part.failure_reasons);
    let scarf = mm_plan
        .config
        .scarf
        .as_ref()
        .map(|cfg| verify_scarf_trace_with_config(&body, &part_plan, cfg));
    if let Some(v) = &scarf
        && !(v.z_ramps_ok
            && v.flow_violations == 0
            && v.max_volume_rel_error <= 0.005
            && v.missing_scarf_count == 0)
    {
        failures.push(format!(
            "scarf: scarf seam verification failed (seams {}/{}, missing {}, z ramps ok={}, flow violations={}, volume error max {:.4}%)",
            v.scarf_count,
            v.expected_scarf_count,
            v.missing_scarf_count,
            v.z_ramps_ok,
            v.flow_violations,
            v.max_volume_rel_error * 100.0
        ));
    }
    failures.extend_from_slice(&sup_v.failure_reasons);
    let mut interface_moves = 0usize;
    let mut interface_filament_mm = 0.0f64;
    let mut primary_filament_mm = 0.0f64;
    let mut wrong_tool_interface_moves = 0usize;
    let mut wrong_tool_primary_moves = 0usize;
    let mut tower_crossing_moves = 0usize;

    for m in trace.moves.iter().filter(|m| m.extrudes() && !on_tower(m)) {
        if mm_plan.classify_tower_move(
            [m.from[0], m.from[1]],
            [m.to[0], m.to[1]],
            m.arc.map(|ccw| (m.center, ccw)),
        ) == TowerMove::Crossing
        {
            tower_crossing_moves += 1;
        }
        match m.role {
            MoveRole::SupportInterface => {
                interface_moves += 1;
                if m.tool != iface_slot {
                    wrong_tool_interface_moves += 1;
                } else {
                    interface_filament_mm += m.e;
                }
            }
            MoveRole::Other | MoveRole::Support => {
                if m.tool != primary_slot {
                    wrong_tool_primary_moves += 1;
                } else {
                    primary_filament_mm += m.e;
                }
            }
        }
    }

    if tower_crossing_moves > 0 {
        failures.push(format!(
            "{tower_crossing_moves} depositing move(s) crossed the prime-tower boundary"
        ));
    }

    if wrong_tool_interface_moves > 0 {
        failures.push(format!("{wrong_tool_interface_moves} SupportInterface moves executed on the wrong tool (expected T{iface_slot})"));
    }
    if wrong_tool_primary_moves > 0 {
        failures.push(format!("{wrong_tool_primary_moves} part/trunk moves executed on the wrong tool (expected T{primary_slot})"));
    }
    if !supports.targets.is_empty() && (interface_moves == 0 || interface_filament_mm <= 0.0) {
        failures.push(format!("support interface tool T{iface_slot} deposited no interface filament for {} overhang targets", supports.targets.len()));
    }
    let motion = verify_multimaterial_motion(gcode, mm_plan)?;
    failures.extend(
        motion
            .failure_reasons
            .iter()
            .map(|r| format!("dual-nozzle G-code: {r}")),
    );

    Ok(DualNozzleSupportVerification {
        passed: failures.is_empty(),
        failure_reasons: failures,
        supports: sup_v,
        part,
        gate_scope: gate.scope.into(),
        advisories,
        scarf,
        primary_slot,
        interface_slot: iface_slot,
        interface_moves,
        interface_filament_mm,
        primary_filament_mm,
        wrong_tool_interface_moves,
        wrong_tool_primary_moves,
        tool_changes: mm_plan.tool_changes,
        motion,
    })
}
