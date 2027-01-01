//! Bead geometry shared by slicing and verification: intervals, coverage grids, clearance.

use super::config::{SupportConfig, SupportPath, SupportTarget};
use super::slice::above_part_landing_surface;
use super::targets::{hyp, underside_joins};
use crate::nonplanar::column_crossings;
use crate::sdf::SdfField;
use crate::toolhead::{ClearanceSolid, solids_clear};
use rayon::prelude::*;
use std::collections::HashMap;

/// The planner only keeps a bead whose centreline is at least this much closer to a bead of
/// the layer below than the two beads' half widths together, so the overlap survives the
/// chords the rings are drawn with and the rounding of the written coordinates (mm).
pub(crate) const ANCHOR_PLAN_MARGIN_MM: f64 = 0.08;
/// Two rings on one layer whose centrelines come closer than this share of a bead width would
/// lay bead on bead; one of them gives way there.
pub(super) const BEAD_ON_BEAD: f64 = 0.35;
/// The verifier counts two beads as overlapping when their centrelines are closer than their
/// half widths together by at least this (mm).
pub(crate) const ANCHOR_TOL_MM: f64 = 0.02;
/// The verifier allows a bead this much less than the configured clearance, for the rounding
/// of the written coordinates and the resolution of the search (mm).
pub(super) const CLEARANCE_TOL_MM: f64 = 0.005;

/// Exact parameter interval `t in [0, 1]` along `a..b` lying inside the closed disk of radius
/// `radius` centred at `center`.
fn segment_disk_interval(
    a: [f64; 2],
    b: [f64; 2],
    center: [f64; 2],
    radius: f64,
) -> Option<(f64, f64)> {
    if !(radius >= 0.0) {
        return None;
    }
    let d = [b[0] - a[0], b[1] - a[1]];
    let f = [a[0] - center[0], a[1] - center[1]];
    let qa = d[0] * d[0] + d[1] * d[1];
    let qc = f[0] * f[0] + f[1] * f[1] - radius * radius;
    if qa <= 1e-18 {
        return (qc <= 0.0).then_some((0.0, 1.0));
    }
    let qb = 2.0 * (f[0] * d[0] + f[1] * d[1]);
    let disc = qb * qb - 4.0 * qa * qc;
    if disc < 0.0 {
        return None;
    }
    let sq = disc.sqrt();
    let t0 = ((-qb - sq) / (2.0 * qa)).max(0.0);
    let t1 = ((-qb + sq) / (2.0 * qa)).min(1.0);
    (t0 <= t1).then_some((t0, t1))
}

fn clip_linear_slab(t0: &mut f64, t1: &mut f64, v0: f64, dv: f64, lo: f64, hi: f64) -> bool {
    if dv.abs() <= 1e-18 {
        return v0 >= lo && v0 <= hi;
    }
    let mut u0 = (lo - v0) / dv;
    let mut u1 = (hi - v0) / dv;
    if u0 > u1 {
        std::mem::swap(&mut u0, &mut u1);
    }
    *t0 = (*t0).max(u0);
    *t1 = (*t1).min(u1);
    *t0 <= *t1
}

/// Exact parameter interval `t in [0, 1]` along `u_a..u_b` lying within distance `radius` of
/// segment `l_a..l_b` (a convex stadium, so the intersection is always a single interval).
pub(crate) fn segment_capsule_interval(
    u_a: [f64; 2],
    u_b: [f64; 2],
    l_a: [f64; 2],
    l_b: [f64; 2],
    radius: f64,
) -> Option<(f64, f64)> {
    if !(radius >= 0.0) {
        return None;
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut merge = |iv: Option<(f64, f64)>| {
        if let Some((a, b)) = iv {
            lo = lo.min(a);
            hi = hi.max(b);
        }
    };
    merge(segment_disk_interval(u_a, u_b, l_a, radius));
    merge(segment_disk_interval(u_a, u_b, l_b, radius));
    let len = hyp(l_a, l_b);
    if len > 1e-12 {
        let et = [(l_b[0] - l_a[0]) / len, (l_b[1] - l_a[1]) / len];
        let en = [-et[1], et[0]];
        let p0 = [u_a[0] - l_a[0], u_a[1] - l_a[1]];
        let du = [u_b[0] - u_a[0], u_b[1] - u_a[1]];
        let (mut t0, mut t1) = (0.0, 1.0);
        if clip_linear_slab(
            &mut t0,
            &mut t1,
            p0[0] * et[0] + p0[1] * et[1],
            du[0] * et[0] + du[1] * et[1],
            0.0,
            len,
        ) && clip_linear_slab(
            &mut t0,
            &mut t1,
            p0[0] * en[0] + p0[1] * en[1],
            du[0] * en[0] + du[1] * en[1],
            -radius,
            radius,
        ) {
            merge(Some((t0, t1)));
        }
    }
    (lo <= hi).then_some((lo, hi))
}

fn merge_unit_intervals(mut ivs: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    ivs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(ivs.len());
    for (a, b) in ivs {
        if let Some(last) = merged.last_mut()
            && a <= last.1 + 1e-9
        {
            last.1 = last.1.max(b);
        } else {
            merged.push((a, b));
        }
    }
    merged
}

/// The beads of one layer, binned on a 1 mm XY grid for overlap queries.
#[derive(Clone, Default)]
pub(crate) struct BeadGrid {
    /// Centreline ends and width.
    pub(super) beads: Vec<([f64; 2], [f64; 2], f64)>,
    cells: HashMap<(i64, i64), Vec<usize>>,
    widest: f64,
}

impl BeadGrid {
    pub(super) fn from_paths(paths: &[SupportPath], default_width: f64) -> Self {
        let mut grid = Self::default();
        for p in paths {
            let w = p.width_mm.unwrap_or(default_width);
            for win in p.points.windows(2) {
                grid.insert(win[0], win[1], w);
            }
            if let (true, Some(&a), Some(&b)) = (p.closed, p.points.last(), p.points.first()) {
                grid.insert(a, b, w);
            }
        }
        grid
    }
    pub(crate) fn insert(&mut self, a: [f64; 2], b: [f64; 2], width: f64) {
        let cell = |v: f64| v.floor() as i64;
        let (i0, i1) = (cell(a[0].min(b[0])), cell(a[0].max(b[0])));
        let (j0, j1) = (cell(a[1].min(b[1])), cell(a[1].max(b[1])));
        // A bead longer than the bed is not one the grid needs to answer for.
        if i1 - i0 > 2048 || j1 - j0 > 2048 {
            return;
        }
        for j in j0..=j1 {
            for i in i0..=i1 {
                self.cells.entry((i, j)).or_default().push(self.beads.len());
            }
        }
        self.beads.push((a, b, width));
        self.widest = self.widest.max(width);
    }

    fn candidates_near(&self, u_a: [f64; 2], u_b: [f64; 2], reach: i64) -> Vec<usize> {
        let i0 = u_a[0].min(u_b[0]).floor() as i64 - reach;
        let i1 = u_a[0].max(u_b[0]).floor() as i64 + reach;
        let j0 = u_a[1].min(u_b[1]).floor() as i64 - reach;
        let j1 = u_a[1].max(u_b[1]).floor() as i64 + reach;
        let mut seen: Vec<usize> = Vec::new();
        for j in j0..=j1 {
            for i in i0..=i1 {
                if let Some(ids) = self.cells.get(&(i, j)) {
                    seen.extend_from_slice(ids);
                }
            }
        }
        seen.sort_unstable();
        seen.dedup();
        seen
    }

    /// Exact merged parameter intervals `t in [0, 1]` along `u_a..u_b` where a bead `width` wide
    /// overlaps some bead in this layer by at least `margin` (and within `max_reach`, if set, to
    /// enforce layer-to-layer lean limits).
    pub(super) fn covered_intervals(
        &self,
        u_a: [f64; 2],
        u_b: [f64; 2],
        width: f64,
        margin: f64,
        max_reach: Option<f64>,
    ) -> Vec<(f64, f64)> {
        if self.beads.is_empty() {
            return Vec::new();
        }
        let max_r = (0.5 * (width + self.widest) - margin).min(max_reach.unwrap_or(f64::INFINITY));
        if !(max_r > 0.0) {
            return Vec::new();
        }
        let reach = max_r.ceil().clamp(1.0, 8.0) as i64;
        let mut intervals: Vec<(f64, f64)> = Vec::new();
        for k in self.candidates_near(u_a, u_b, reach) {
            let (l_a, l_b, l_w) = self.beads[k];
            let r = (0.5 * (width + l_w) - margin).min(max_reach.unwrap_or(f64::INFINITY));
            if r > 0.0
                && let Some(iv) = segment_capsule_interval(u_a, u_b, l_a, l_b, r)
            {
                intervals.push(iv);
            }
        }
        merge_unit_intervals(intervals)
    }

    /// Count exact uncovered sub-spans along `u_a..u_b` where a bead `width` wide does not
    /// overlap any bead in this layer by at least `margin`. Zero means the union of lower-bead
    /// overlap intervals covers the entire segment `[0, 1]`.
    pub(super) fn uncovered_spans(
        &self,
        u_a: [f64; 2],
        u_b: [f64; 2],
        width: f64,
        margin: f64,
    ) -> usize {
        if self.beads.is_empty() {
            return 1;
        }
        let merged = self.covered_intervals(u_a, u_b, width, margin, None);
        let (mut gaps, mut covered) = (0usize, 0.0f64);
        for (a, b) in merged {
            if a > covered + 1e-7 {
                gaps += 1;
            }
            covered = covered.max(b);
        }
        gaps + usize::from(covered < 1.0 - 1e-7)
    }

    pub(crate) fn covers_segment(
        &self,
        u_a: [f64; 2],
        u_b: [f64; 2],
        width: f64,
        margin: f64,
    ) -> bool {
        self.uncovered_spans(u_a, u_b, width, margin) == 0
    }

    /// True when ANY point along segment `u_a..u_b` (width `width`) comes closer than
    /// `0.5 * (width + other_width) - tol` to ANY bead stored in this grid (catching both full
    /// and partial crossings).
    pub(crate) fn overlaps_any(&self, u_a: [f64; 2], u_b: [f64; 2], width: f64, tol: f64) -> bool {
        if self.beads.is_empty() {
            return false;
        }
        let reach = (0.5 * (width + self.widest)).ceil().clamp(1.0, 8.0) as i64;
        for k in self.candidates_near(u_a, u_b, reach) {
            let (l_a, l_b, l_w) = self.beads[k];
            let r = 0.5 * (width + l_w) - tol;
            if r > 0.0 && segment_capsule_interval(u_a, u_b, l_a, l_b, r).is_some() {
                return true;
            }
        }
        false
    }
}

/// The volume one straight bead deposits: a box along its centreline with a half cylinder at
/// either end, from the layer's underside up to the nozzle height.
pub(super) fn bead_solids(
    a: [f64; 2],
    b: [f64; 2],
    z_top: f64,
    height: f64,
    width: f64,
) -> [ClearanceSolid; 3] {
    let cap = |c: [f64; 2]| ClearanceSolid::Cylinder {
        center_xy_mm: c,
        radius_mm: 0.5 * width,
        z0_mm: z_top - height,
        z1_mm: z_top,
    };
    [
        ClearanceSolid::OrientedBox {
            center_mm: [
                0.5 * (a[0] + b[0]),
                0.5 * (a[1] + b[1]),
                z_top - 0.5 * height,
            ],
            half_mm: [0.5 * hyp(a, b), 0.5 * width, 0.5 * height],
            yaw_deg: (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees(),
            pitch_deg: 0.0,
            roll_deg: 0.0,
        },
        cap(a),
        cap(b),
    ]
}

/// How far a support bead must stay from the part, decided from the part alone: inside the
/// top interface zone under an overhang target `z_contact_gap_mm`, inside the bottom interface
/// zone above a part-resting foot `bottom_z_distance_mm`, and everywhere else the full clearance.
pub(super) struct ClearanceRule {
    targets: PointGrid,
    /// The zone under a target: this far sideways and this far down.
    zone_xy: f64,
    depth: f64,
    build_plate_only: bool,
    /// Maximum perpendicular height above an upward-facing part surface (`g_z / |g| >= min_landing_nz`)
    /// where a bead qualifies for bottom-interface clearance instead of full trunk clearance.
    bottom_zone_max_above: f64,
    /// Minimum upward normal Z component (`cos(max_part_landing_angle_deg)`) for bottom landings.
    min_landing_nz: f64,
    /// Extra conservative margin applied in the planner (`shrink > 0`) so rounded G-code always
    /// clears the verifier with zero violations.
    planner_margin: f64,
    pub(super) gap: f64,
    pub(super) bottom_gap: f64,
    pub(super) side_xy_gap: f64,
    pub(super) clearance: f64,
}

impl ClearanceRule {
    /// `shrink` narrows the interface zone a hair, which the planner uses so that a bead it
    /// holds to the full clearance is never read back, after rounding, as owing only the gap.
    pub(super) fn new(
        targets: &[SupportTarget],
        cfg: &SupportConfig,
        layer_height: f64,
        shrink: f64,
    ) -> Self {
        let is_planner = shrink > 0.0;
        let bottom_zone_max_above = cfg
            .min_part_clearance_mm
            .max(cfg.bottom_z_distance_mm + cfg.interface_layers as f64 * layer_height)
            + 0.05;
        Self {
            targets: PointGrid::new(targets.iter().map(|t| t.point_mm)),
            zone_xy: (cfg.tip_radius_mm + cfg.target_sample_mm - shrink).max(0.0),
            depth: cfg.z_contact_gap_mm + cfg.interface_height_mm + layer_height - shrink,
            build_plate_only: cfg.build_plate_only,
            bottom_zone_max_above,
            min_landing_nz: cfg.min_part_landing_nz(),
            planner_margin: if is_planner { 0.005 } else { 0.0 },
            gap: cfg.z_contact_gap_mm,
            bottom_gap: cfg.bottom_z_distance_mm,
            side_xy_gap: cfg.interface_xy_clearance_mm,
            clearance: cfg.min_part_clearance_mm,
        }
    }

    /// Split segment `a..b` at height `z_top` into exact sub-segments classified as
    /// `(top_interface, bottom_landing, outside)` using the exact part SDF for bottom landings.
    #[allow(clippy::type_complexity)]
    pub(super) fn classify_bead_zones(
        &self,
        placed: &SdfField,
        a: [f64; 2],
        b: [f64; 2],
        z_top: f64,
        height: f64,
        width: f64,
    ) -> (
        Vec<([f64; 2], [f64; 2])>,
        Vec<([f64; 2], [f64; 2])>,
        Vec<([f64; 2], [f64; 2])>,
    ) {
        let reach_xy = (self.zone_xy - 0.5 * width).max(0.0);
        let reach = reach_xy.ceil() as i64;
        let i0 = a[0].min(b[0]).floor() as i64 - reach;
        let i1 = a[0].max(b[0]).floor() as i64 + reach;
        let j0 = a[1].min(b[1]).floor() as i64 - reach;
        let j1 = a[1].max(b[1]).floor() as i64 + reach;
        let mut top_ivs: Vec<(f64, f64)> = Vec::new();
        for j in j0..=j1 {
            for i in i0..=i1 {
                if let Some(pts) = self.targets.cells.get(&(i, j)) {
                    for &t in pts {
                        let above_top = t[2] - z_top;
                        let above_bot = t[2] - (z_top - height);
                        if above_top >= -1e-6
                            && above_bot <= self.depth
                            && let Some(iv) = segment_disk_interval(a, b, [t[0], t[1]], reach_xy)
                        {
                            top_ivs.push(iv);
                        }
                    }
                }
            }
        }
        let top_merged = merge_unit_intervals(top_ivs);

        let at = |u: f64| [a[0] + u * (b[0] - a[0]), a[1] + u * (b[1] - a[1])];
        let len = hyp(a, b);
        let mut top_out = Vec::new();
        for &(u0, u1) in &top_merged {
            if (u1 - u0) * len > 1e-5 || (len <= 1e-5 && u1 >= u0) {
                top_out.push((at(u0), at(u1)));
            }
        }

        let mut raw_outside = Vec::new();
        let mut cur = 0.0f64;
        for (u0, u1) in top_merged {
            if u0 > cur + 1e-7 && (u0 - cur) * len > 1e-5 {
                raw_outside.push((at(cur), at(u0)));
            }
            cur = cur.max(u1);
        }
        if cur < 1.0 - 1e-7 && (1.0 - cur) * len > 1e-5 {
            raw_outside.push((at(cur), at(1.0)));
        } else if top_out.is_empty() && raw_outside.is_empty() {
            raw_outside.push((a, b));
        }

        let mut bot = Vec::new();
        let mut outside = Vec::new();
        let z_bot = z_top - height;
        for (p, q) in raw_outside {
            if !self.build_plate_only
                && above_part_landing_surface(
                    placed,
                    p,
                    q,
                    z_bot,
                    self.bottom_zone_max_above,
                    self.bottom_gap,
                    width,
                    self.min_landing_nz,
                    self.planner_margin,
                )
            {
                bot.push((p, q));
            } else {
                outside.push((p, q));
            }
        }
        (top_out, bot, outside)
    }

    /// True when the bead's horizontal footprint (including rounded end caps at `a` and `b`)
    /// keeps at least `side_xy_gap` horizontal XY clearance from any solid part material at the
    /// bead's own Z elevation (`z_bot + 0.15 * height` and `z_mid = z_top - 0.5 * height`).
    ///
    /// When `ignore_landable_slope_nz` is `Some(min_nz)` (used exclusively for positive-gap
    /// bottom-landing beads that already pass exact 3D `solids_clear >= bottom_gap`), hits on a
    /// gentle upward-facing landing slope (`g_z / |g| >= min_nz`) are ignored while every
    /// vertical or steep side wall (`g_z / |g| < min_nz`) is still rejected.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn horizontal_wall_clears(
        placed: &SdfField,
        a: [f64; 2],
        b: [f64; 2],
        z_top: f64,
        height: f64,
        width: f64,
        side_xy_gap: f64,
        ignore_landable_slope_nz: Option<f64>,
    ) -> bool {
        let len = hyp(a, b);
        let n = ((len / 0.25).ceil() as usize).clamp(1, 200);
        let z_lo = z_top - 0.85 * height;
        let z_mid = z_top - 0.5 * height;
        let z_hi = z_top - 0.15 * height;
        let hw = 0.5 * width;
        // Probe at multiple radii up to `hw + side_xy_gap` so thin ribs narrower than
        // `side_xy_gap` cannot hide between the bead edge and the outer probe ring.
        let r_inner = hw;
        let r_mid = hw + 0.5 * side_xy_gap;
        let r_outer = hw + side_xy_gap;
        // Every probe below lies in this box, and only a probe where the field is <= 0 blocks.
        // Where the outward-rounded interval bound keeps the whole box in air, none can.
        let pad = r_outer + 1e-6;
        let box_lo = [a[0].min(b[0]) - pad, a[1].min(b[1]) - pad, z_lo - 1e-6];
        let box_hi = [a[0].max(b[0]) + pad, a[1].max(b[1]) + pad, z_hi + 1e-6];
        if placed.eval_interval_box(box_lo, box_hi).lo > 1e-9 {
            return true;
        }
        const DIRS: usize = 12;
        let mut dirs = [[0.0f64; 2]; DIRS];
        for (i, d) in dirs.iter_mut().enumerate() {
            let ang = std::f64::consts::TAU * i as f64 / DIRS as f64;
            *d = [ang.cos(), ang.sin()];
        }
        let blocks = |q: [f64; 3]| -> bool {
            if placed.eval(q) > 0.0 {
                return false;
            }
            if let Some(min_nz) = ignore_landable_slope_nz {
                let (_, g) = placed.eval_grad(q);
                let gn = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
                if gn > 1e-9 && g[2] / gn >= min_nz {
                    return false;
                }
            }
            true
        };
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let cx = a[0] + t * (b[0] - a[0]);
            let cy = a[1] + t * (b[1] - a[1]);
            for z in [z_lo, z_mid, z_hi] {
                if placed.eval([cx, cy, z]) <= 0.0 {
                    return false;
                }
                for &[dx, dy] in &dirs {
                    for r in [r_inner, r_mid, r_outer] {
                        if blocks([cx + r * dx, cy + r * dy, z]) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    pub(super) fn bead_clears(
        &self,
        placed: &SdfField,
        a: [f64; 2],
        b: [f64; 2],
        z_top: f64,
        height: f64,
        width: f64,
    ) -> bool {
        self.bead_clears_with_outer(placed, a, b, z_top, height, width, self.clearance)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bead_clears_with_outer(
        &self,
        placed: &SdfField,
        a: [f64; 2],
        b: [f64; 2],
        z_top: f64,
        height: f64,
        width: f64,
        outer_clearance: f64,
    ) -> bool {
        // Both ends of the bead's centreline lie inside it, so where the part comes closer to
        // either than the smallest gap any zone allows, no zone split can clear it. Deciding that
        // from two field values spares the interval search below for beads that plainly collide.
        let least_need = self.gap.min(self.bottom_gap).min(outer_clearance) - 1e-6;
        let z_mid = z_top - 0.5 * height;
        if placed.eval([a[0], a[1], z_mid]) < least_need
            || placed.eval([b[0], b[1], z_mid]) < least_need
        {
            return false;
        }
        let (top, bot, outside) = self.classify_bead_zones(placed, a, b, z_top, height, width);
        let check_zone = |segs: &[([f64; 2], [f64; 2])],
                          need: f64,
                          always_check_side: bool,
                          slope_nz: Option<f64>| {
            segs.iter().all(|&(p, q)| {
                let clear = solids_clear(placed, &bead_solids(p, q, z_top, height, width), need);
                if !clear {
                    return false;
                }
                if need <= 1e-9 || always_check_side {
                    Self::horizontal_wall_clears(
                        placed,
                        p,
                        q,
                        z_top,
                        height,
                        width,
                        self.side_xy_gap + self.planner_margin,
                        if need > 1e-9 { slope_nz } else { None },
                    )
                } else {
                    true
                }
            })
        };
        check_zone(&top, self.gap, false, None)
            && check_zone(
                &bot,
                self.bottom_gap,
                true,
                Some((self.min_landing_nz + 0.015).min(0.99)),
            )
            && outside.iter().all(|&(p, q)| {
                solids_clear(
                    placed,
                    &bead_solids(p, q, z_top, height, width),
                    outer_clearance + self.planner_margin,
                )
            })
    }
}

/// One ring of a branch on one layer: its vertices and, for the bead from each vertex to the
/// next, whether it is printed.
pub(super) struct Ring {
    pub(super) interface: bool,
    pub(super) points: Vec<[f64; 2]>,
    pub(super) keep: Vec<bool>,
}

/// Points of a set binned on a 1 mm XY grid for neighbour queries.
pub(super) struct PointGrid {
    cells: HashMap<(i64, i64), Vec<[f64; 3]>>,
}

impl PointGrid {
    pub(super) fn new(points: impl Iterator<Item = [f64; 3]>) -> Self {
        let mut cells: HashMap<(i64, i64), Vec<[f64; 3]>> = HashMap::new();
        for p in points {
            cells
                .entry((p[0].floor() as i64, p[1].floor() as i64))
                .or_default()
                .push(p);
        }
        Self { cells }
    }

    /// True when some point within `radius` in XY satisfies `accept`.
    pub(super) fn any_within(
        &self,
        xy: [f64; 2],
        radius: f64,
        accept: impl Fn([f64; 3]) -> bool,
    ) -> bool {
        let reach = radius.ceil() as i64;
        let (ci, cj) = (xy[0].floor() as i64, xy[1].floor() as i64);
        for j in cj - reach..=cj + reach {
            for i in ci - reach..=ci + reach {
                if let Some(pts) = self.cells.get(&(i, j))
                    && pts
                        .iter()
                        .any(|&p| hyp([p[0], p[1]], xy) <= radius && accept(p))
                {
                    return true;
                }
            }
        }
        false
    }
}

/// Evaluate which `targets` on `placed` are physically supported by interface pad `samples`,
/// matching each pad sample to the connected underside region it touches within `contact_reach`.
pub(super) fn evaluate_target_coverage<S: Sync>(
    placed: &SdfField,
    targets: &[SupportTarget],
    samples: &[S],
    extract: impl Fn(&S) -> Option<[f64; 3]> + Sync,
    cfg: &SupportConfig,
    lh: f64,
    z_lo: impl Fn(f64) -> f64 + Sync,
    min_gap: f64,
) -> Vec<bool> {
    if targets.is_empty() || samples.is_empty() {
        return vec![false; targets.len()];
    }
    let mut target_grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, t) in targets.iter().enumerate() {
        target_grid
            .entry((t.point_mm[0].floor() as i64, t.point_mm[1].floor() as i64))
            .or_default()
            .push(i);
    }
    let contact_reach = cfg.z_contact_gap_mm + lh + cfg.tip_radius_mm + 0.05;
    let pad_regions: Vec<Option<([f64; 3], usize)>> = samples
        .par_iter()
        .map(|s| {
            let p = extract(s)?;
            let (a, b, _) = column_crossings(placed, p[0], p[1], z_lo(p[2]), p[2] + contact_reach)
                .into_iter()
                .find(|c| c.2)?;
            let surface = [p[0], p[1], 0.5 * (a + b)];
            let (ci, cj) = (p[0].floor() as i64, p[1].floor() as i64);
            let mut near: Vec<(f64, usize)> = (cj - 1..=cj + 1)
                .flat_map(|j| (ci - 1..=ci + 1).map(move |i| (i, j)))
                .filter_map(|cell| target_grid.get(&cell))
                .flatten()
                .map(|&i| {
                    let t = targets[i].point_mm;
                    (hyp([t[0], t[1]], [p[0], p[1]]), i)
                })
                .filter(|&(d, _)| d <= 2.0 * cfg.target_sample_mm)
                .collect();
            near.sort_by(|x, y| x.0.total_cmp(&y.0));
            near.iter()
                .take(8)
                .find(|&&(_, i)| underside_joins(placed, surface, targets[i].point_mm))
                .map(|&(_, i)| (p, targets[i].region))
        })
        .collect();
    let mut pads: HashMap<usize, Vec<[f64; 3]>> = HashMap::new();
    for (p, region) in pad_regions.into_iter().flatten() {
        pads.entry(region).or_default().push(p);
    }
    let pads: HashMap<usize, PointGrid> = pads
        .into_iter()
        .map(|(region, pts)| (region, PointGrid::new(pts.into_iter())))
        .collect();
    let cover_r = cfg.tip_spacing_mm + cfg.tip_radius_mm;
    targets
        .par_iter()
        .map(|t| {
            let rise = (90.0 - t.angle_deg).to_radians().tan().min(1.0);
            pads.get(&t.region).is_some_and(|grid| {
                grid.any_within([t.point_mm[0], t.point_mm[1]], cover_r, |p| {
                    let gap = t.point_mm[2] - p[2];
                    let reach =
                        hyp([p[0], p[1]], [t.point_mm[0], t.point_mm[1]]) + cfg.tip_radius_mm;
                    gap >= min_gap && gap <= cfg.z_contact_gap_mm + lh + reach * rise + 0.05
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Beside the lip of the cradle window, moving the vertical scan endpoints
    /// moved the estimated crossing from the side of the lip onto its top.
    #[test]
    fn planning_cannot_turn_a_wall_into_a_landing() {
        let part = SdfField::from_ink_str(
            "(import \"std\") (body lip (shape (box-bounds -4 0 -2 2 0 4.6)))",
            "lip.ink",
            Path::new("."),
            None,
        )
        .unwrap();
        let cfg = SupportConfig::default();
        let plan = ClearanceRule::new(&[], &cfg, 0.2, 1e-3);
        let readback = ClearanceRule::new(&[], &cfg, 0.2, 0.0);
        let landing = |rule: &ClearanceRule, x| {
            let (_, deck, _) = rule.classify_bead_zones(&part, [x, 0.0], [x, 0.15], 5.2, 0.2, 0.44);
            !deck.is_empty()
        };
        assert!(landing(&plan, -1.0));
        assert!(!landing(&readback, -0.0009));
        assert!(!landing(&plan, -0.0009));
    }
}
