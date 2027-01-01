//! A spool can be shared by several regions with different local heights
//! at the same Z stop. Reconstruct each pass from the actual extrusion.
use super::MmPlan;
use crate::PathRole;
use crate::adaptive_z::{MAX_LAYER_HEIGHT_STEP_MM, layer_height_bounds_mm};
use crate::profile::bead_width_from_area;
use crate::supports::beads::{ANCHOR_TOL_MM, BeadGrid};
use std::collections::HashMap;

struct Pass {
    rows: Option<std::collections::HashSet<[i64; 4]>>,
    height: f64,
    planned: f64,
    measured: f64,
    shell: f64,
    measured_shell: f64,
}

pub(super) struct ColorScan {
    pub region: Option<usize>,
    pub violations: usize,
    pub backing_violations: usize,
    pub examples: Vec<String>,
    passes: HashMap<(usize, usize, usize), Pass>,
    // Only beads within one maximum layer height of the active surface.
    beads: HashMap<(i64, i64), BeadGrid>,
    max_height: i64,
}

fn key(z: f64) -> i64 {
    (z * 10000.).round() as i64
}

fn shell(role: PathRole) -> bool {
    matches!(
        role,
        PathRole::OuterWall | PathRole::HoleOuterWall | PathRole::ThinWall
    )
}

impl ColorScan {
    pub fn new(plan: &MmPlan) -> Option<Self> {
        plan.zones.first()?.color_region?;
        let (min, max) =
            layer_height_bounds_mm(plan.config.slice.machine.nozzle_diameter_mm).ok()?;
        let mut scan = Self {
            region: None,
            violations: 0,
            backing_violations: 0,
            examples: Vec::new(),
            passes: HashMap::new(),
            beads: HashMap::new(),
            max_height: key(max),
        };
        let mut planes = HashMap::new();
        for zone in &plan.zones {
            let region = zone.color_region?;
            let flow = plan.flow_ratio_for_slot(zone.slot);
            let area = zone.slot_profile.material.filament_area_mm2();
            for l in zone
                .stage1
                .plan
                .layers
                .iter()
                .filter(|l| l.has_deposition())
            {
                let ratio = plan.config.quality.bridge_flow_ratio;
                let pass = Pass {
                    rows: zone.woven.then(|| {
                        l.paths
                            .iter()
                            .flat_map(|p| &p.segments)
                            .map(|s| {
                                let [x, y] = s.start();
                                let [u, v] = s.end();
                                [x, y, u, v].map(key)
                            })
                            .collect()
                    }),
                    height: l.layer_height_mm,
                    planned: l.volume_mm3(ratio) * flow / area,
                    shell: l
                        .paths
                        .iter()
                        .filter(|p| shell(p.role))
                        .map(|p| p.volume_mm3(l.layer_height_mm, ratio))
                        .sum::<f64>()
                        * flow
                        / area,
                    measured: 0.,
                    measured_shell: 0.,
                };
                if key(pass.height) < key(min)
                    || key(pass.height) > key(max)
                    || (l.z_sample_mm - (l.z_gcode_mm - 0.5 * pass.height)).abs() > 1e-6
                    || plan
                        .layers
                        .get(l.index)
                        .is_none_or(|stop| key(stop.z_gcode_mm) != key(l.z_gcode_mm))
                    // Multiple spools may share a region only for woven
                    // rows on exactly the same physical plane.
                    || planes.insert((l.index,region),(zone.woven,key(pass.height)))
                        .is_some_and(|(woven,h)| !woven || !zone.woven || h!=key(pass.height))
                    || scan.passes.insert((l.index, region, zone.slot), pass).is_some()
                {
                    scan.violations += 1;
                }
            }
        }
        Some(scan)
    }

    pub fn deposit(
        &mut self,
        plan: &MmPlan,
        li: usize,
        slot: usize,
        z: f64,
        e: f64,
        len: f64,
        mut start: [f64; 2],
        points: &[[f64; 2]],
        role: Option<PathRole>,
    ) -> usize {
        let region = self.region.unwrap_or(usize::MAX);
        let Some(pass) = self.passes.get_mut(&(li, region, slot)) else {
            self.violations += 1;
            return region;
        };
        if len <= 0. {
            self.violations += 1;
            return region;
        }
        if let Some(rows) = &mut pass.rows {
            let [x, y] = start;
            let [u, v] = points[points.len() - 1];
            if role != Some(PathRole::TopSkin)
                || !rows.remove(&[x, y, u, v].map(key))
                || points
                    .iter()
                    .any(|p| ((p[0] - x) * (v - y) - (p[1] - y) * (u - x)).abs() > 1e-7)
            {
                self.violations += 1;
            }
        }
        pass.measured += e;
        let wall = role.is_some_and(shell);
        if wall {
            pass.measured_shell += e;
        }
        let section = e * plan.slot_profile(slot).material.filament_area_mm2()
            / (len * plan.flow_ratio_for_slot(slot));
        let width = bead_width_from_area(pass.height, section);
        let top = key(z);
        let h = key(pass.height);
        let bottom = top - h;
        self.beads.retain(|&(k, _), _| k >= top - self.max_height);
        // Require shell backing at the bead's local base and a legal step
        // from that substrate, even across different regions or spools.
        // Interior spans can cross sparse infill. A coarse pass must never
        // cut through an intervening finer layer.
        for &end in points {
            let unsupported = (wall || pass.rows.is_some())
                && bottom != 0
                && !self.beads.iter().any(|(&(k, prev), grid)| {
                    k == bottom
                        && (prev - h).abs() <= key(MAX_LAYER_HEIGHT_STEP_MM)
                        && grid.covers_segment(start, end, width, ANCHOR_TOL_MM)
                });
            let overlap = self.beads.iter().any(|(&(k, _), g)| {
                k > bottom && k < top && g.overlaps_any(start, end, width, ANCHOR_TOL_MM)
            });
            for (failed, kind) in [
                (unsupported, "unsupported shell or illegal height step"),
                (overlap, "intervening sublayer overlap"),
            ] {
                if !failed {
                    continue;
                }
                self.backing_violations += 1;
                // Bound diagnostics on a large floating part. Report the tested segment,
                // not an invented point of failure within it.
                if self.examples.len() < 4 {
                    let [dx, dy, dz] = plan.zones[0].stage1.plan.bed_offset_mm;
                    self.examples.push(format!(
                        "{kind} on layer {li}, region {region}, T{slot}, model XY ({:.3}, {:.3}) to ({:.3}, {:.3}), Z {:.3} to {:.3} mm",
                        start[0]-dx, start[1]-dy, end[0]-dx, end[1]-dy, z-pass.height-dz, z-dz
                    ));
                }
            }
            self.beads
                .entry((top, h))
                .or_default()
                .insert(start, end, width);
            start = end;
        }
        region
    }

    pub fn finish(self) -> usize {
        self.violations
            + self
                .passes
                .values()
                .filter(|p| {
                    p.rows.as_ref().is_some_and(|rows| !rows.is_empty())
                        || p.measured == 0.
                        || (p.measured - p.planned).abs() > 0.01 * p.planned
                        || (p.measured_shell - p.shell).abs() > 0.01 * p.shell
                })
                .count()
    }
}
