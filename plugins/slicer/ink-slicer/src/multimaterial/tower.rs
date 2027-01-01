//! Prime-tower path geometry and per-layer purge support lengths.

use super::{MmPlan, TowerGeometry};
use crate::error::{Result, SlicerError};
use crate::ops::{Geometry, Job, ProcessConstraints, Section, xyz};
use crate::profile::{MachineSpec, bead_cross_section_area_mm2};

// H3C Studio uses 0.50 mm supports alongside 0.80 mm wipes.
pub(super) const SUPPORT_RATIO: f64 = 0.5 / 0.8;
pub(super) const MAX_RIB_SPACING: f64 = 8.6;

pub(super) fn layer_purge_length(
    order: &[usize],
    current: &mut usize,
    area: f64,
    volume: impl Fn(usize, usize) -> f64,
    flow: impl Fn(usize) -> f64,
    align: impl Fn(f64) -> f64,
) -> (f64, usize) {
    let mut length = 0.0;
    let mut changes = 0;
    for &slot in order {
        if slot != *current {
            changes += 1;
            let vol = volume(*current, slot);
            length = align(length + vol / (area * flow(slot)));
            *current = slot;
        }
    }
    (length, changes)
}

pub(super) fn tower_support_lengths(plan: &MmPlan, m: &MachineSpec) -> Result<Vec<f64>> {
    // Precompute how much serpentine length each layer's tower interior must carry so every
    // purge row printed on any higher layer has support underneath it, and reject
    // any tower Z-hop that would exceed the machine's build height.
    let tcfg = &plan.config.tower;
    let mut needed_tower_s = vec![0.0f64; plan.layers.len()];
    let mut sim_slot = plan.initial_slot;
    let path = Serpentine::new(&plan.tower);
    for (needed, layer) in needed_tower_s.iter_mut().zip(&plan.layers) {
        let area = bead_cross_section_area_mm2(plan.tower.line_width_mm, layer.layer_height_mm);
        let (s_need, changes) = layer_purge_length(
            &layer.order,
            &mut sim_slot,
            area,
            |from, to| plan.purge_volume_mm3(from, to),
            |slot| plan.flow_ratio_for_slot(slot),
            |s| if tcfg.sparse_ribs { path.anchor(s) } else { s },
        );
        if (changes > 0 || layer.tower)
            && layer.z_gcode_mm + tcfg.z_hop_mm > m.bed_size_mm[2] + 1e-6
        {
            return Err(SlicerError::InvalidGeometry(format!(
                "layer {}: prime tower Z-hop ({:.3} mm) exceeds machine bed height ({:.3} mm)",
                layer.index,
                layer.z_gcode_mm + tcfg.z_hop_mm,
                m.bed_size_mm[2]
            )));
        }
        if changes > 0 {
            if s_need > path.capacity() + 1e-4 {
                return Err(SlicerError::InvalidConfig(
                    "planned purges exceed prime tower capacity".into(),
                ));
            }
            *needed = s_need.min(path.capacity());
        }
    }
    // The envelope of future purges needs support on every lower layer.
    // Dense paths or a transverse grid supply that support at emission.
    let mut running_max = 0.0f64;
    for needed in needed_tower_s.iter_mut().rev() {
        *needed = running_max.max(*needed);
        running_max = if tcfg.sparse_ribs {
            path.row_end(*needed)
        } else {
            *needed
        };
    }
    Ok(needed_tower_s)
}

/// Serpentine purge path inside the tower interior, parametrised by arc length so a purge of
/// any volume stops exactly where its length runs out.
pub(super) struct Serpentine {
    lo: [f64; 2],
    hi: [f64; 2],
    w: f64,
    /// Arc length already purged on this layer (mm).
    pub(super) s: f64,
}

impl Serpentine {
    pub(super) fn new(t: &TowerGeometry) -> Self {
        let w = t.line_width_mm;
        // Inset past outer shell(s) and corner rounding so purge stripes never overlap shell walls.
        let wall_inset = if t.hollow_shell { 2.5 * w } else { 1.5 * w };
        let inset = wall_inset.max(0.5 * t.corner_radius_mm + w);
        let lo_x = t.lo[0] + inset;
        let lo_y = t.lo[1] + inset;
        let hi_x = (t.hi[0] - inset).max(lo_x + w);
        let hi_y = (t.hi[1] - inset).max(lo_y + w);
        Self {
            lo: [lo_x, lo_y],
            hi: [hi_x, hi_y],
            w,
            s: 0.0,
        }
    }

    fn rows(&self) -> usize {
        (((self.hi[1] - self.lo[1]) / self.w).floor() as usize).max(1)
    }

    fn row_len(&self) -> f64 {
        (self.hi[0] - self.lo[0]).max(self.w)
    }

    /// Total purge path length available on one layer.
    pub(super) fn capacity(&self) -> f64 {
        self.rows() as f64 * (self.row_len() + self.w) - self.w
    }

    pub(super) fn point_at(&self, s: f64) -> [f64; 2] {
        let period = self.row_len() + self.w;
        let r = (s / period).floor().max(0.0);
        let rem = s - r * period;
        let r = (r as usize) % self.rows();
        let y0 = self.lo[1] + r as f64 * self.w;
        let forward = r.is_multiple_of(2);
        if rem <= self.row_len() {
            let x = if forward {
                self.lo[0] + rem
            } else {
                self.hi[0] - rem
            };
            [x, y0]
        } else {
            let x = if forward {
                self.lo[0] + self.row_len()
            } else {
                self.hi[0] - self.row_len()
            };
            [x, y0 + (rem - self.row_len())]
        }
    }

    /// Emit lines along the serpentine up to arc length `target` (used both for measured purges
    /// and for supporting interior rows under future purge layers).
    pub(super) fn advance_to(&mut self, wr: &mut Job<'_>, target: f64, feed: f64) {
        let period = self.row_len() + self.w;

        if target <= self.s + 1e-9 {
            return;
        }
        let mut points = vec![xyz(self.point_at(self.s), wr.z)];
        while self.s < target - 1e-9 {
            let r = (self.s / period).floor();
            let rem = self.s - r * period;
            let next_break = if rem < self.row_len() - 1e-9 {
                r * period + self.row_len()
            } else {
                (r + 1.0) * period
            };
            // Float residue can leave `s` a hair short of a breakpoint: never stall on it.
            let next_break = if next_break <= self.s + 1e-9 {
                next_break
                    + if rem < self.row_len() - 1e-9 {
                        self.w
                    } else {
                        self.row_len()
                    }
            } else {
                next_break
            };
            let s_next = next_break.min(target);
            points.push(xyz(self.point_at(s_next), wr.z));
            self.s = s_next;
        }
        tower_bead(wr, Geometry::Polyline3(points.into_boxed_slice()), feed);
    }

    // Studio's H3C empty grid spans at most 8.6 mm between ribs.
    fn intervals(&self) -> usize {
        (self.row_len() / MAX_RIB_SPACING).ceil() as usize
    }

    /// End a wipe on a rib, including when it runs into a row connector.
    pub(super) fn anchor(&self, s: f64) -> f64 {
        let pitch = self.row_len() + self.w;
        let start = (s / pitch).floor() * pitch;
        let step = self.row_len() / self.intervals() as f64;
        let offset = s - start;
        if offset > self.row_len() + 1e-8 {
            start + pitch
        } else {
            start + ((offset - 1e-8) / step).ceil() * step
        }
    }

    fn row_end(&self, s: f64) -> f64 {
        if s <= 1e-8 {
            return 0.;
        }
        let pitch = self.row_len() + self.w;
        ((s + self.w - 1e-8) / pitch).ceil() * pitch - self.w
    }

    /// Support the remaining wipe area with Y ribs like Studio's empty grid.
    /// Keep X positions identical across layers so ribs stack against one
    /// another even when the number of occupied wipe rows changes.
    pub(super) fn support_grid(&mut self, wr: &mut Job<'_>, target: f64, feed: f64) {
        let pitch = self.row_len() + self.w;
        let occupied = self.row_end(self.s);
        if target - occupied <= pitch + 1e-8 {
            self.advance_to(wr, target, feed);
            return;
        }
        self.advance_to(wr, occupied, feed);
        let width = wr.tower_width;
        let rib = width * SUPPORT_RATIO;
        // Touch the last wipe row (or the inside of the wall).
        let rows = ((occupied + self.w) / pitch).round();
        let y0 = self.lo[1] + rows * self.w - (width - rib) / 2.;
        let y1 = self.point_at(target)[1];
        let intervals = self.intervals();
        wr.tower_width = rib;
        wr.firmware(format!("; ROLE:PrimeTowerSupport W:{rib:.3}"));
        for i in 0..=intervals {
            let x = self.lo[0] + self.row_len() * i as f64 / intervals as f64;
            let (a, b) = if i % 2 == 0 { (y0, y1) } else { (y1, y0) };
            tower_bead(wr, Geometry::Line3([x, a, wr.z], [x, b, wr.z]), feed);
        }
        wr.tower_width = width;
    }

    /// Emit lines commanding exactly `volume` mm^3 of filament at cross-section `area` (the
    /// writer's flow ratio scales commanded E, so the purge runs `1 / ratio` longer); fails closed
    /// if the purge would exceed the tower layer's capacity rather than wrapping and overprinting.
    pub(super) fn purge(
        &mut self,
        wr: &mut Job<'_>,
        volume: f64,
        area: f64,
        feed: f64,
    ) -> Result<()> {
        let target = self.s + volume / (area * wr.flow_ratio);
        let cap = self.capacity();
        if target > cap + 1e-4 {
            return Err(SlicerError::InvalidConfig(format!(
                "prime tower serpentine length {target:.2} mm exceeds single-layer capacity {cap:.2} mm"
            )));
        }
        self.advance_to(wr, target, feed);
        Ok(())
    }
}

fn tower_bead(wr: &mut Job<'_>, geometry: Geometry, feed: f64) {
    wr.deposit(
        geometry,
        Section::Fused {
            width: wr.tower_width,
            height: wr.height,
        },
        ProcessConstraints {
            speed_mm_s: feed,
            fan_min: 0,
            overhang_band: None,
            flow_ratio: wr.flow_ratio,
        },
    );
}

/// Emit a single closed rectangular or rounded-corner stabilizing perimeter loop inset by `inset`
/// from `[t.lo, t.hi]`.
pub(super) fn emit_tower_loop(wr: &mut Job<'_>, t: &TowerGeometry, inset: f64, feed: f64) {
    let x0 = t.lo[0] + inset;
    let y0 = t.lo[1] + inset;
    let x1 = t.hi[0] - inset;
    let y1 = t.hi[1] - inset;
    if x1 <= x0 + 0.1 || y1 <= y0 + 0.1 {
        return;
    }
    let r = (t.corner_radius_mm - inset).clamp(0., 0.4 * (x1 - x0).min(y1 - y0));
    let z = wr.z;
    if r <= 0.2 {
        tower_bead(
            wr,
            Geometry::Polyline3(Box::new([
                [x0, y0, z],
                [x1, y0, z],
                [x1, y1, z],
                [x0, y1, z],
                [x0, y0, z],
            ])),
            feed,
        );
        return;
    }
    let mut from = [x0 + r, y0, z];
    for (line, to, center) in [
        ([x1 - r, y0, z], [x1, y0 + r, z], [x1 - r, y0 + r]),
        ([x1, y1 - r, z], [x1 - r, y1, z], [x1 - r, y1 - r]),
        ([x0 + r, y1, z], [x0, y1 - r, z], [x0 + r, y1 - r]),
        ([x0, y0 + r, z], [x0 + r, y0, z], [x0 + r, y0 + r]),
    ] {
        tower_bead(wr, Geometry::Line3(from, line), feed);
        tower_bead(
            wr,
            Geometry::ArcXY {
                from: line,
                to,
                center,
                ccw: true,
            },
            feed,
        );
        from = to;
    }
}

#[test]
fn sparse_wipes_land_on_ribs_and_backing_covers_the_whole_row() {
    let path = Serpentine::new(&TowerGeometry {
        lo: [0., 0.],
        hi: [43.5, 43.5],
        line_width_mm: 0.8,
        corner_radius_mm: 0.,
        hollow_shell: false,
    });
    let pitch = path.row_len() + path.w;
    assert_eq!(path.row_end(0.), 0.);
    for row in 0..path.rows() {
        let start = row as f64 * pitch;
        let end = start + path.row_len();
        for offset in [0., 0.01, 8.22, 24., path.row_len()] {
            let s = start + offset;
            let stop = path.anchor(s);
            assert!((s - 1e-8..=s + 8.6).contains(&stop));
            let [x, _] = path.point_at(stop);
            let rib = (x - path.lo[0]) / path.row_len() * path.intervals() as f64;
            assert!((rib - rib.round()).abs() < 1e-8);
            let expected = if s == 0. { 0. } else { end };
            assert!((path.row_end(stop) - expected).abs() < 1e-8);
        }
        if row + 1 < path.rows() {
            let stop = path.anchor(end + 0.1);
            assert!((stop - start - pitch).abs() < 1e-8);
            assert!((path.row_end(stop) - end - pitch).abs() < 1e-8);
        }
    }
}
