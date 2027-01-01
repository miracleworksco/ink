//! Verify depositing segments and outer wall offsets against the placed material fields.

use super::{MmPlan, MmVerification, MultiMaterialPart};
use crate::contour::SliceField2D;
use crate::error::Result;
use crate::multimaterial::{InterlockPhase, TowerGeometry, ZonePlan};
use crate::plan::PrintPlan;
use crate::sdf::SdfField;
use ink_core::eval::eval_interval;
use ink_core::interval::I;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};

pub(super) type OuterPoint = (f64, usize, usize, [f64; 2]);
type PhaseFields = Vec<(usize, Option<SdfField>)>;

pub(super) struct Geometry<'a> {
    base: &'a PrintPlan,
    tower: TowerGeometry,
    local_samples: HashMap<(usize, usize), (f64, f64)>,
    z0: f64,
    half_depth: f64,
    layer_phase_by_idx: HashMap<usize, Option<InterlockPhase>>,
    candidates: HashMap<([i32; 4], u64), Vec<usize>>,
    candidate_layer: Option<usize>,
    placed_raw: Vec<(usize, SdfField)>,
    // Source fields are independent of the planner's surviving layer/slot pairs.
    // One obligation per zone plus any isolated branches inside it.
    pending: HashMap<usize, Vec<(usize, Option<usize>)>>,
    placed_even: Option<PhaseFields>,
    placed_odd: Option<PhaseFields>,
    placed_nominal: Option<Vec<(usize, SdfField)>>,
}

impl<'a> Geometry<'a> {
    pub(super) fn new(
        plan: &MmPlan,
        part: &MultiMaterialPart,
        base: &'a PrintPlan,
    ) -> Result<Self> {
        let m = &base.machine;
        let color = plan.zones[0].color_region.is_some();
        let placed_raw = part
            .zones
            .iter()
            .enumerate()
            .map(|(i, z)| {
                let owner = if color { i } else { z.slot };
                z.field.placed_on_bed(m).map(|f| (owner, f))
            })
            .collect::<Result<Vec<_>>>()?;

        let mut pending = HashMap::<_, Vec<_>>::new();
        for (i, (owner, field)) in placed_raw.iter().enumerate() {
            let entries = pending.entry(*owner).or_default();
            entries.push((i, None));
            entries.extend((0..field.regions.len()).map(|j| (i, Some(j))));
        }

        let has_interlock_fields = plan.layers.iter().any(|l| l.interlock_phase.is_some());
        let place_phase =
            |field: fn(&ZonePlan) -> &Option<SdfField>| -> Result<Option<PhaseFields>> {
                if !has_interlock_fields {
                    return Ok(None);
                }
                plan.zones
                    .iter()
                    .map(|z| {
                        Ok((
                            z.slot,
                            field(z).as_ref().map(|f| f.placed_on_bed(m)).transpose()?,
                        ))
                    })
                    .collect::<Result<_>>()
                    .map(Some)
            };
        let placed_even = place_phase(|z| &z.even_field)?;
        let placed_odd = place_phase(|z| &z.odd_field)?;

        let placed_nominal = if has_interlock_fields {
            part.build_nominal_tie_fields()?
                .map(|fields| {
                    part.zones
                        .iter()
                        .zip(fields)
                        .map(|(z, f)| f.placed_on_bed(m).map(|f| (z.slot, f)))
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?
        } else {
            None
        };

        let layer_phase_by_idx: HashMap<usize, Option<InterlockPhase>> = plan
            .layers
            .iter()
            .map(|l| (l.index, l.interlock_phase))
            .collect();

        let mut local_samples = HashMap::new();
        for zone in &plan.zones {
            if let Some(region) = zone.color_region {
                for layer in zone
                    .stage1
                    .plan
                    .layers
                    .iter()
                    .filter(|l| l.has_deposition())
                {
                    local_samples.insert(
                        (layer.index, region),
                        (layer.z_sample_mm, layer.layer_height_mm),
                    );
                }
            }
        }
        Ok(Self {
            base,
            local_samples,
            tower: plan.tower,
            z0: base.layers.first().map_or(f64::NAN, |l| l.z_gcode_mm),
            half_depth: 0.5 * plan.config.interlock.depth_mm,
            layer_phase_by_idx,
            candidates: HashMap::new(),
            candidate_layer: None,
            placed_raw,
            pending,
            placed_even,
            placed_odd,
            placed_nominal,
        })
    }

    fn phase(&self, layer: usize) -> Option<InterlockPhase> {
        self.layer_phase_by_idx.get(&layer).copied().flatten()
    }

    fn phase_fields(&self, phase: Option<InterlockPhase>) -> Option<&PhaseFields> {
        match phase {
            Some(InterlockPhase::Even) => self.placed_even.as_ref(),
            Some(InterlockPhase::Odd) => self.placed_odd.as_ref(),
            None => None,
        }
    }

    fn is_layer0(&self, layer_z: f64) -> bool {
        (layer_z - self.z0).abs() < 1e-4
    }

    fn slice_z(&self, layer_z: f64, layer: usize, owner: usize) -> f64 {
        if let Some(&(z, _)) = self.local_samples.get(&(layer, owner)) {
            return z;
        }
        if self.is_layer0(layer_z) {
            let h = self.base.settings.layer0_height_mm();
            layer_z - h + crate::profile::bed_section_mm(h)
        } else {
            layer_z - 0.5 * self.base.settings.layer_height_mm
        }
    }

    fn wall_offset(&self, layer_z: f64) -> f64 {
        if self.is_layer0(layer_z) {
            0.5 * self.base.settings.layer0_outer_wall_width_mm()
                + self.base.motion_quality.elephant_foot_compensation_mm
        } else {
            0.5 * self.base.settings.outer_wall_width_mm
        }
    }

    pub(super) fn check_deposition(
        &mut self,
        v: &mut MmVerification,
        layer_idx: usize,
        layer_z: f64,
        tool: usize,
        start: [f64; 2],
        move_pts: &[[f64; 2]],
        section: f64,
    ) {
        // Count only moving extrusion in the original region, never prime,
        // tool-change, or an interlocking tooth inside a different material.
        let phase = self.phase(layer_idx);
        let zs = self.slice_z(layer_z, layer_idx, tool);
        let first_layer = self.is_layer0(layer_z);
        if let Some(entries) = self.pending.get_mut(&tool) {
            let height = self.local_samples.get(&(layer_idx, tool)).map_or_else(
                || {
                    if first_layer {
                        self.base.settings.layer0_height_mm()
                    } else {
                        self.base.settings.layer_height_mm
                    }
                },
                |&(_, h)| h,
            );
            let radius = 0.5 * crate::profile::bead_width_from_area(height, section);
            entries.retain(|&(i, branch)| {
                let field = &self.placed_raw[i].1;
                let mut prev = start;
                !move_pts.iter().any(|&pt| {
                    let tangent = [pt[0] - prev[0], pt[1] - prev[1]];
                    prev = pt;
                    if tangent == [0., 0.] || self.tower.contains(pt, 1e-6) {
                        return false;
                    }
                    let p = field.to_model([pt[0], pt[1], zs]);
                    match branch {
                        Some(j) => crate::verify::source::witnesses(
                            &field.regions[j],
                            field,
                            p,
                            tangent,
                            radius,
                        ),
                        None => ink_core::eval::eval_point(field.tape(), field.ctx(), p) < 0.,
                    }
                })
            });
        }
        let tol = 0.02;
        let active_placed: Vec<(usize, &SdfField)> =
            if !self.local_samples.is_empty() && phase.is_none() {
                // A many-color model has dozens of remote fields per move.
                // Enclose the entire move, including arc samples, and discard
                // only fields proven outside tolerance over that whole box.
                if self.candidate_layer != Some(layer_idx) {
                    self.candidates.clear();
                    self.candidate_layer = Some(layer_idx);
                }
                let mut lo = start;
                let mut hi = start;
                for p in move_pts {
                    for k in 0..2 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
                const CELL: f64 = 4.;
                let [x, y] = lo.map(|a| (a / CELL).floor() as i32);
                let [u, v] = hi.map(|a| (a / CELL).ceil() as i32);
                let fields = &self.placed_raw;
                let ids = self
                    .candidates
                    .entry(([x, y, u, v], zs.to_bits()))
                    .or_insert_with(|| {
                        let a = [f64::from(x) * CELL, f64::from(y) * CELL, zs];
                        let b = [f64::from(u) * CELL, f64::from(v) * CELL, zs];
                        fields
                            .iter()
                            .enumerate()
                            .filter_map(|(i, (_, field))| {
                                if field.eval_interval_box(a, b).lo > tol {
                                    None
                                } else {
                                    Some(i)
                                }
                            })
                            .collect()
                    });
                ids.iter().map(|&i| (fields[i].0, &fields[i].1)).collect()
            } else {
                match self.phase_fields(phase) {
                    Some(fields) => fields
                        .iter()
                        .filter_map(|(s, f)| f.as_ref().map(|f| (*s, f)))
                        .collect(),
                    None => self.placed_raw.iter().map(|(s, f)| (*s, f)).collect(),
                }
            };
        let own_fields: Vec<&SdfField> = active_placed
            .iter()
            .filter(|(s, _)| *s == tool)
            .map(|(_, f)| *f)
            .collect();

        let mut prev_pt = start;
        for &pt in move_pts {
            if !self.tower.contains(pt, 1e-6) {
                v.checked_points += 1;
                let mut own_d = f64::INFINITY;
                let mut other_min_d = f64::INFINITY;
                for &(slot, f) in &active_placed {
                    let d = f.eval([pt[0], pt[1], zs]);
                    if slot == tool {
                        own_d = own_d.min(d);
                    } else {
                        other_min_d = other_min_d.min(d);
                    }
                }
                if own_d > tol {
                    v.wrong_zone_points += 1;
                }
                if other_min_d < -tol || (other_min_d <= 1e-6 && own_d < -tol) {
                    v.leak_points += 1;
                }

                // Compare with the nominal partition to reject exterior breaches and ownership
                // flips, and measure penetration into the neighboring material.
                if let Some(ph) = phase {
                    let nom_ref = self.placed_nominal.as_deref().unwrap_or(&self.placed_raw);
                    let mut whole_d = f64::INFINITY;
                    let mut own_nom_d = f64::INFINITY;
                    let mut other_nom_d = f64::INFINITY;
                    for (slot, nf) in nom_ref {
                        let d = nf.eval([pt[0], pt[1], zs]);
                        whole_d = whole_d.min(d);
                        if *slot == tool {
                            own_nom_d = own_nom_d.min(d);
                        } else {
                            other_nom_d = other_nom_d.min(d);
                        }
                    }
                    if whole_d > tol || own_nom_d > self.half_depth + 0.05 {
                        v.wrong_zone_points += 1;
                    }
                    if other_nom_d < -0.05 {
                        let depth = -other_nom_d;
                        match ph {
                            InterlockPhase::Even => {
                                v.interlock_even_crossings += 1;
                                v.interlock_max_even_depth_mm =
                                    v.interlock_max_even_depth_mm.max(depth);
                            }
                            InterlockPhase::Odd => {
                                v.interlock_odd_crossings += 1;
                                v.interlock_max_odd_depth_mm =
                                    v.interlock_max_odd_depth_mm.max(depth);
                            }
                        }
                    }
                }
            }
            if !self.tower.contains(prev_pt, 1e-6) && !self.tower.contains(pt, 1e-6) {
                if !segment_stays_in_any_zone(&own_fields, prev_pt, pt, zs, tol) {
                    v.wrong_zone_points += 1;
                }
                for &(slot, other_f) in &active_placed {
                    if slot != tool && segment_leaks_into_zone(other_f, prev_pt, pt, zs, tol) {
                        v.leak_points += 1;
                    }
                }
            }
            prev_pt = pt;
        }
    }

    pub(super) fn check_sources(&self, v: &mut MmVerification, failures: &mut Vec<String>) {
        for &(i, branch) in self.pending.values().flatten() {
            let field = &self.placed_raw[i].1;
            let (tape, lo, hi, label) = if let Some(j) = branch {
                let r = &field.regions[j];
                (&r.tape, r.lo, r.hi, &r.label)
            } else {
                let (a, b) = field.refined_bed_bounds(0.001);
                (
                    field.tape(),
                    field.to_model(a),
                    field.to_model(b),
                    &field.name,
                )
            };
            if let Some(p) = crate::verify::source::solid_witness(
                tape,
                field.ctx(),
                lo,
                hi,
                &mut v.undecided_source_boxes,
            ) {
                failures.push(crate::verify::source::diagnosis(&format!(
                    "{label} near model XYZ {p:?}"
                )));
            }
        }
    }

    pub(super) fn check_outer_walls(&self, v: &mut MmVerification, outer_pts: Vec<OuterPoint>) {
        // Exact 2D offset of each zone's outer walls against its active layer-phase field.
        let mut by_layer: BTreeMap<(i64, usize, usize), Vec<[f64; 2]>> = BTreeMap::new();
        for (zz, li, slot, p) in outer_pts {
            by_layer
                .entry(((zz * 1e4).round() as i64, li, slot))
                .or_default()
                .push(p);
        }
        let errs: Vec<(f64, usize)> = by_layer
            .par_iter()
            .filter_map(|(&(zk, li, slot), pts)| {
                let layer_z = zk as f64 / 1e4;
                let zs = self.slice_z(layer_z, li, slot);
                let half_w = self.wall_offset(layer_z);
                let field = self
                    .phase_fields(self.phase(li))
                    .and_then(|fields| fields.iter().find(|(s, _)| *s == slot))
                    .and_then(|(_, f)| f.as_ref())
                    .or_else(|| {
                        self.placed_raw
                            .iter()
                            .find(|(s, _)| *s == slot)
                            .map(|(_, f)| f)
                    })?;
                let tape = field.focus_slice(zs, 2.0);
                let f2 = SliceField2D::from_slice(
                    field,
                    tape,
                    zs,
                    self.base.settings.contour_grid_step_mm,
                );
                let mut worst = 0.0f64;
                let mut n = 0;
                for &p in pts.iter() {
                    let d = f2.eval(p);
                    worst = worst.max((d + half_w).abs());
                    n += 1;
                }
                Some((worst, n))
            })
            .collect();
        for (w, n) in errs {
            v.outer_wall_max_error_mm = v.outer_wall_max_error_mm.max(w);
            v.outer_wall_samples += n;
        }
    }
}

fn segment_interval(f: &SdfField, a: [f64; 2], b: [f64; 2], zs: f64) -> I {
    let ma = f.to_model([a[0], a[1], zs]);
    let mb = f.to_model([b[0], b[1], zs]);
    eval_interval(
        f.tape(),
        f.ctx(),
        [
            I::new(ma[0].min(mb[0]), ma[0].max(mb[0])),
            I::new(ma[1].min(mb[1]), ma[1].max(mb[1])),
            I::new(ma[2], ma[2]),
        ],
        None,
    )
}

/// Exact interval-verified check that segment `[a, b]` at slice `zs` stays inside the union of
/// `fields` (`min_f f <= tol`). Subdivides only when interval bounds cannot prove containment,
/// down to 0.01 mm.
fn segment_stays_in_any_zone(
    fields: &[&SdfField],
    a: [f64; 2],
    b: [f64; 2],
    zs: f64,
    tol: f64,
) -> bool {
    let mut all_outside = true;
    for f in fields {
        let bi = segment_interval(f, a, b, zs);
        if bi.hi <= tol {
            return true;
        }
        if bi.lo <= tol {
            all_outside = false;
        }
    }
    if all_outside {
        return false;
    }
    let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    if !fields.iter().any(|f| f.eval([mid[0], mid[1], zs]) <= tol) {
        return false;
    }
    if (b[0] - a[0]).hypot(b[1] - a[1]) <= 0.01 {
        return true;
    }
    segment_stays_in_any_zone(fields, a, mid, zs, tol)
        && segment_stays_in_any_zone(fields, mid, b, zs, tol)
}

/// Exact interval-verified check whether segment `[a, b]` at slice `zs` enters `other_f < -tol`.
fn segment_leaks_into_zone(f: &SdfField, a: [f64; 2], b: [f64; 2], zs: f64, tol: f64) -> bool {
    let bi = segment_interval(f, a, b, zs);
    if bi.lo >= -tol {
        return false;
    }
    if bi.hi < -tol {
        return true;
    }
    let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    if f.eval([mid[0], mid[1], zs]) < -tol {
        return true;
    }
    if (b[0] - a[0]).hypot(b[1] - a[1]) <= 0.01 {
        return false;
    }
    segment_leaks_into_zone(f, a, mid, zs, tol) || segment_leaks_into_zone(f, mid, b, zs, tol)
}
