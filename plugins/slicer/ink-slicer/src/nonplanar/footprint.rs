//! Where the conformal skin can be printed: the raster grid, the exact surface under it, and
//! the runs the toolhead can reach.

use super::config::{NonPlanarConfig, Resolved, Substrate};
use super::scan::{
    UnresolvedScanInterval, surface_slope_and_normal, top_surface_z, top_surface_z_checked,
};
use super::skin::{dominant_slope_direction, keep_components};
use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use crate::sdf::SdfField;
use crate::toolhead::{ClearanceChecker, Motion, ToolheadEnvelope};
use rayon::prelude::*;

/// Precomputed unit vectors for the 16 ring directions (`k * TAU / 16`) sampled by
/// [`Footprint::printable_at`].
const RING_DIRS_16: [[f64; 2]; 16] = {
    const D: f64 = std::f64::consts::FRAC_1_SQRT_2;
    const C1: f64 = 0.9238795325112867; // cos(pi / 8)
    const S1: f64 = 0.3826834323650898; // sin(pi / 8)
    [
        [1.0, 0.0],
        [C1, S1],
        [D, D],
        [S1, C1],
        [0.0, 1.0],
        [-S1, C1],
        [-D, D],
        [-C1, S1],
        [-1.0, 0.0],
        [-C1, -S1],
        [-D, -D],
        [-S1, -C1],
        [0.0, -1.0],
        [S1, -C1],
        [D, -D],
        [C1, -S1],
    ]
};

#[inline]
pub(crate) fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (dx, dy, dz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    xy: [f64; 2],
    z: f64,
    pub(super) slope_deg: f64,
    normal: [f64; 3],
    has_surface: bool,
}

/// The planner keeps the wetted tip this far clear of plastic that is not the surface it
/// prints on; the verifier only asks for more than zero (mm).
pub(super) const TIP_PLANNING_MARGIN_MM: f64 = 0.0025;
/// The planner certifies its clearance to within this of the configured value (mm).
pub(super) const PLANNING_SLACK_MM: f64 = 2e-3;
/// No bead segment is written shorter than this: below it the text's E resolution no longer
/// carries the bead's section (mm).
pub(super) const MIN_PIECE_MM: f64 = 0.03;
/// The exact perimeter stops where the rigid toolhead keeps this much more than the planning
/// clearance, so the beads between its vertices, whose sweeps are certified to within the
/// clearance checker's 0.001 mm resolution, still keep the planning clearance (mm). The grid
/// footprint keeps it too, so the perimeter never falls inside the runs it frames.
pub(super) const BOUNDARY_SLACK_MM: f64 = 0.002;
/// In two passes the skin's bead keeps this much beyond half its width from where the top
/// surface ends (mm).
const EDGE_MARGIN_MM: f64 = 0.02;

/// Where the conformal skin can be printed: the raster grid over the part, the exact surface
/// at every sample, and the runs of samples along each raster line that the toolhead can
/// reach, bead and plunge alike. It depends only on the SDF, the toolhead and the settings, so
/// the planner lays its beads from it and the verifier recomputes it to know what must be
/// covered.
pub(super) struct Footprint {
    scope: Option<crate::intent::Volume>,
    mask: Option<crate::intent::Mask>,
    pub(super) angle: f64,
    pub(super) u_lo: f64,
    pub(super) v_lo: f64,
    pub(super) du: f64,
    pub(super) dv: f64,
    pub(super) nu: usize,
    pub(super) nv: usize,
    pub(super) samples: Vec<Sample>,
    /// Samples a bead may run over: gentle, clear of the region's edge, on a curved patch.
    pub(super) printable: Vec<bool>,
    /// Per raster line, inclusive sample ranges in ascending order.
    pub(super) runs: Vec<Vec<(usize, usize)>>,
    pub(super) theta_max: f64,
    /// The skin keeps this far from where the top surface ends, and from surface that goes on
    /// too steep or too low (mm).
    pub(super) edge_inset: f64,
    pub(super) steep_inset: f64,
    pub(super) min_surface_z: f64,
    /// Height every top-surface scan starts from.
    pub(super) z_top: f64,
    pub(super) travel_z: f64,
    pub(super) toolhead_clamped_area_mm2: f64,
    pub(super) slope_limited_area_mm2: f64,
    pub(super) unresolved: Vec<UnresolvedScanInterval>,
    /// Bed XY segments the skin's exact edge keeps [`KEEPOUT_MM`] off: where a leveling pass
    /// laid there would come too close to the planar print left standing beside it. Only the
    /// exact rule ([`Footprint::printable_at`]) reads them; the grid footprint, which the
    /// verifier recomputes and asks to be covered, never changes.
    keepout: Vec<([f64; 2], [f64; 2])>,
    /// Bounding box of `keepout` grown by [`KEEPOUT_MM`], lower and upper corner: a point
    /// outside it is off every keepout segment without scanning them.
    keepout_box: ([f64; 2], [f64; 2]),
    /// In two passes, the planar layers the leveling pass fills down to, with each layer's
    /// slicing height, and the finishing thickness: see [`Footprint::floored`].
    floor: Option<(Substrate, Vec<(f64, f64)>, f64)>,
}

/// How far the skin's exact edge is pulled in, per round, off a blocked leveling move (mm).
pub(super) const KEEPOUT_MM: f64 = 0.1;

impl Footprint {
    /// Keep the skin's exact edge [`KEEPOUT_MM`] off the bed XY segments `segs` too.
    pub(super) fn keep_out(&mut self, segs: impl IntoIterator<Item = ([f64; 2], [f64; 2])>) {
        for (a, b) in segs {
            for p in [a, b] {
                for k in 0..2 {
                    self.keepout_box.0[k] = self.keepout_box.0[k].min(p[k] - KEEPOUT_MM);
                    self.keepout_box.1[k] = self.keepout_box.1[k].max(p[k] + KEEPOUT_MM);
                }
            }
            self.keepout.push((a, b));
        }
    }

    /// True when `xy` lies within [`KEEPOUT_MM`] of a keepout segment.
    fn kept_out(&self, xy: [f64; 2]) -> bool {
        let (lo, hi) = self.keepout_box;
        (0..2).all(|k| xy[k] >= lo[k] && xy[k] <= hi[k])
            && self
                .keepout
                .iter()
                .any(|&(a, b)| seg_dist(xy, a, b) < KEEPOUT_MM)
    }

    pub(super) fn point(&self, j: usize, i: usize) -> [f64; 3] {
        let s = &self.samples[j * self.nu + i];
        [s.xy[0], s.xy[1], s.z]
    }

    /// The sample whose cell of the raster grid holds a bed XY position.
    pub(super) fn cell_of(&self, xy: [f64; 2]) -> Option<usize> {
        let (s, c) = self.angle.sin_cos();
        let i = ((c * xy[0] + s * xy[1] - self.u_lo) / self.du).round();
        let j = ((-s * xy[0] + c * xy[1] - self.v_lo) / self.dv).floor();
        (i >= 0.0 && j >= 0.0 && i < self.nu as f64 && j < self.nv as f64)
            .then(|| j as usize * self.nu + i as usize)
    }

    pub(super) fn u_of(&self, i: usize) -> f64 {
        self.u_lo + i as f64 * self.du
    }

    pub(super) fn v_of(&self, j: usize) -> f64 {
        self.v_lo + (j as f64 + 0.5) * self.dv
    }

    pub(super) fn uv_to_xy(&self, u: f64, v: f64) -> [f64; 2] {
        let (s, c) = self.angle.sin_cos();
        [c * u - s * v, s * u + c * v]
    }

    pub(super) fn xy_to_uv(&self, xy: [f64; 2]) -> [f64; 2] {
        let (s, c) = self.angle.sin_cos();
        [c * xy[0] + s * xy[1], -s * xy[0] + c * xy[1]]
    }

    /// True when the planar layer that a leveling bead under the surface point at `xy`, `z`
    /// fills down to is printed at `xy`: the part is solid there at the height that layer is
    /// sliced at. Under a wall that flares outward going up, that layer stops short of where the
    /// top surface ends, and a leveling bead out there would hang over nothing. Always true in
    /// one pass, and on the bed.
    pub(super) fn floored(&self, placed: &SdfField, xy: [f64; 2], z: f64) -> bool {
        let Some((substrate, layers, h)) = &self.floor else {
            return true;
        };
        let top = substrate.level(z - h);
        layers
            .iter()
            .find(|l| (l.0 - top).abs() < 1e-6)
            .is_none_or(|&(_, z_sample)| placed.eval([xy[0], xy[1], z_sample]) <= 0.0)
    }

    /// Largest height step a bead may take over a horizontal distance `d`.
    pub(super) fn max_step(&self, d: f64) -> f64 {
        d * (self.theta_max.to_radians().tan() * 1.5) + 0.02
    }

    /// The surface point at bed XY `xy` when the skin may run there: the same rules the grid
    /// footprint applies cell by cell, at any point. The surface is high enough and no steeper
    /// than the toolhead allows; within `edge_inset` the top surface does not end (it neither
    /// stops nor jumps more than a bead may step), and within `steep_inset` it does not turn too
    /// steep or too low, sampled on rings in 16 directions; and the toolhead parked there keeps
    /// `need` plus `slack` of clearance, and its wetted tip the planning tip margin.
    pub(super) fn printable_at(
        &self,
        placed: &SdfField,
        checker: &ClearanceChecker,
        need: f64,
        slack: f64,
        xy: [f64; 2],
    ) -> Result<Option<[f64; 3]>> {
        if self.kept_out(xy) {
            return Ok(None);
        }
        let Some(z) = top_surface_z(placed, xy[0], xy[1], self.z_top) else {
            return Ok(None);
        };
        let p = [xy[0], xy[1], z];
        if self.scope.is_some_and(|b| !b.contains(p))
            || self.mask.as_ref().is_some_and(|m| !m.on_surface(p))
        {
            return Ok(None);
        }
        let (slope, grad, surface_normal) = surface_slope_and_normal(placed, p);
        if z < self.min_surface_z || slope > self.theta_max || !self.floored(placed, xy, z) {
            return Ok(None);
        }
        let reach = self.edge_inset.max(self.steep_inset);
        let rings = (reach / RING_STEP_MM).ceil().max(1.0) as usize;
        // Include an explicit boundary ring just inside both `edge_inset` and `steep_inset` so a
        // coarse `RING_STEP_MM` never leaves a gap below the actual inset radius (e.g. 2-pass's
        // 0.23 mm edge inset would otherwise only sample 0.15 mm).
        let mut radii: Vec<f64> = (1..=rings)
            .map(|ring| (ring as f64 * RING_STEP_MM).min(reach - 1e-3))
            .collect();
        for inset in [self.edge_inset, self.steep_inset] {
            if inset > 2e-3 {
                radii.push(inset - 1e-3);
            }
        }
        radii.sort_by(f64::total_cmp);
        radii.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        for r in radii {
            let step = self.max_step(r);
            for &[ca, sa] in &RING_DIRS_16 {
                let (dx, dy) = (r * ca, r * sa);
                let q = [xy[0] + dx, xy[1] + dy];
                // The surface carried on to `q` along its slope here.
                let zq = z + grad[0] * dx + grad[1] * dy;
                // Solid just under the level a bead may step down to, air just over the level it
                // may step up to: the top surface goes on to `q`, over the planar layer a
                // leveling bead there would fill down to. Where it does not, it ends.
                let goes_on = placed.eval([q[0], q[1], z - step]) <= 0.0
                    && placed.eval([q[0], q[1], z + step]) > 0.0
                    && self.floored(placed, q, zq);
                if !goes_on {
                    if r < self.edge_inset {
                        return Ok(None);
                    }
                    continue;
                }
                if r < self.steep_inset
                    && (zq < self.min_surface_z
                        || surface_slope_and_normal(placed, [q[0], q[1], zq]).0 > self.theta_max)
                {
                    return Ok(None);
                }
            }
        }
        let clear = checker.sweep_clears(
            p,
            p,
            Motion::Extrude { surface_normal },
            need + slack,
            TIP_PLANNING_MARGIN_MM,
        )?;
        Ok(clear.then_some(p))
    }
}

/// Distance from `p` to the segment `a`-`b`.
fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// Spacing of the rings [`Footprint::printable_at`] samples the inset on (mm).
const RING_STEP_MM: f64 = 0.15;

fn mean_normal(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(super) fn skin_footprint_with_checker(
    placed: &SdfField,
    plan: &PrintPlan,
    toolhead: &ToolheadEnvelope,
    cfg: &NonPlanarConfig,
    r: &Resolved,
    checker: &ClearanceChecker,
    max_obstacle_z: f64,
) -> Result<Footprint> {
    toolhead.validate()?;
    let (blo, bhi) = placed.bed_bounds();
    let z_top = bhi[2] + 0.05;
    let travel_z = bhi[2].min(cfg.obstacle_height(plan)).max(max_obstacle_z) + cfg.travel_hop_mm;
    if travel_z > plan.machine.bed_size_mm[2] {
        return Err(SlicerError::InvalidConfig(format!(
            "non-planar: travel height {travel_z:.2} mm exceeds the machine's Z range"
        )));
    }
    let theta_max = toolhead.max_safe_tilt_deg();
    let min_surface_z = r.min_surface_z();

    // Raster direction: along the dominant slope direction of the finishable surface.
    let angle = match cfg.raster_angle_deg {
        Some(a) => a.to_radians(),
        None => dominant_slope_direction(placed, blo, bhi, z_top, theta_max, cfg.min_slope_deg),
    };
    let (sn, cs) = angle.sin_cos();
    let to_uv = |x: f64, y: f64| [cs * x + sn * y, -sn * x + cs * y];
    let corners = [
        to_uv(blo[0], blo[1]),
        to_uv(bhi[0], blo[1]),
        to_uv(blo[0], bhi[1]),
        to_uv(bhi[0], bhi[1]),
    ];
    let u_lo = corners.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min);
    let u_hi = corners
        .iter()
        .map(|c| c[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let v_lo = corners.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min);
    let v_hi = corners
        .iter()
        .map(|c| c[1])
        .fold(f64::NEG_INFINITY, f64::max);
    let du = cfg.sample_step_mm;
    let dv = r.spacing;
    let nu = ((u_hi - u_lo) / du).floor() as usize + 1;
    let nv = ((v_hi - v_lo) / dv).ceil().max(1.0) as usize;
    if nu.saturating_mul(nv) > 40_000_000 {
        return Err(SlicerError::InvalidConfig(
            "non-planar: sample grid too large; raise sample_step_mm".into(),
        ));
    }
    let xy_of = |i: usize, j: usize| {
        let u = u_lo + i as f64 * du;
        let v = v_lo + (j as f64 + 0.5) * dv;
        [cs * u - sn * v, sn * u + cs * v]
    };

    // 1. Exact surface height, slope and normal at every sample, retaining unresolved brackets.
    let scanned: Vec<(Sample, Vec<[f64; 2]>)> = (0..nu * nv)
        .into_par_iter()
        .map(|k| {
            let xy = xy_of(k % nu, k / nu);
            let (hit, unres) = top_surface_z_checked(placed, xy[0], xy[1], z_top);
            let sample = match hit.filter(|&z| {
                cfg.surface.is_none_or(|b| b.contains([xy[0], xy[1], z]))
                    && cfg
                        .surface_mask
                        .as_ref()
                        .is_none_or(|m| m.on_surface([xy[0], xy[1], z]))
            }) {
                Some(z) => {
                    let (slope_deg, _, normal) =
                        surface_slope_and_normal(placed, [xy[0], xy[1], z]);
                    Sample {
                        xy,
                        z,
                        slope_deg,
                        normal,
                        has_surface: true,
                    }
                }
                None => Sample {
                    xy,
                    z: 0.0,
                    slope_deg: 90.0,
                    normal: [0.0, 0.0, 1.0],
                    has_surface: false,
                },
            };
            (sample, unres)
        })
        .collect();
    let mut samples = Vec::with_capacity(scanned.len());
    let mut unresolved = Vec::new();
    for (sample, unres) in scanned {
        for z_range_mm in unres {
            unresolved.push(UnresolvedScanInterval {
                xy_mm: sample.xy,
                z_range_mm,
            });
        }
        samples.push(sample);
    }
    let mut fp = Footprint {
        scope: cfg.surface,
        mask: cfg.surface_mask.clone(),
        angle,
        u_lo,
        v_lo,
        du,
        dv,
        nu,
        nv,
        samples,
        printable: Vec::new(),
        runs: vec![Vec::new(); nv],
        theta_max,
        edge_inset: 0.0,
        steep_inset: 0.0,
        min_surface_z,
        z_top,
        travel_z,
        toolhead_clamped_area_mm2: 0.0,
        slope_limited_area_mm2: 0.0,
        unresolved,
        keepout: Vec::new(),
        keepout_box: ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
        floor: r.finish.map(|h| {
            let layers = plan
                .layers
                .iter()
                .map(|l| (l.z_gcode_mm, l.z_sample_mm))
                .collect();
            (Substrate::of_plan(plan, r.t_min), layers, h)
        }),
    };
    let samples = &fp.samples;

    // 2. Where the top surface ends (no surface, a cliff the nozzle would have to jump, or in
    // two passes no planar layer under the leveling bead), and where it goes on but is too steep
    // or too low for the skin.
    let cell_area = du * dv;
    let edge: Vec<bool> = (0..nu * nv)
        .into_par_iter()
        .map(|k| {
            let s = &samples[k];
            if !s.has_surface || !fp.floored(placed, s.xy, s.z) {
                return true;
            }
            let (i, j) = (k % nu, k / nu);
            let level = |kk: usize, d: f64| {
                samples[kk].has_surface && (samples[kk].z - s.z).abs() <= fp.max_step(d)
            };
            !((i == 0 || level(k - 1, du))
                && (i + 1 >= nu || level(k + 1, du))
                && (j == 0 || level(k - nu, dv))
                && (j + 1 >= nv || level(k + nu, dv)))
        })
        .collect();
    let steep: Vec<bool> = (0..nu * nv)
        .map(|k| !edge[k] && (samples[k].slope_deg > theta_max || samples[k].z < min_surface_z))
        .collect();
    let gentle: Vec<bool> = (0..nu * nv).map(|k| !edge[k] && !steep[k]).collect();
    let slope_limited_area_mm2 = samples
        .iter()
        .filter(|s| {
            s.has_surface && s.z >= min_surface_z && s.slope_deg > theta_max && s.slope_deg < 89.0
        })
        .count() as f64
        * cell_area;

    // 3. Keep the bead, and the planar perimeters beside it, off the region's edge. Measure to
    // each neighbour cell's near boundary (`(|d| - 0.5) * step`) so the true Euclidean inset holds
    // even when `dv = r.spacing < r.width`.
    //
    // A leveling pass cannot stop short of where the top surface ends: its nozzle, a finishing
    // shell's thickness under the surface, would run into the planar perimeters left standing
    // beside it at full height. So in two passes the skin runs out over those perimeters to half a
    // bead from the edge, and only keeps the full inset from surface that goes on too steep.
    let steep_inset = plan.settings.outer_wall_width_mm + 0.5 * r.width;
    let edge_inset = if r.finish.is_some() {
        0.5 * r.width + EDGE_MARGIN_MM
    } else {
        steep_inset
    };
    let inset = steep_inset.max(edge_inset);
    fp.edge_inset = edge_inset;
    fp.steep_inset = steep_inset;
    let samples = &fp.samples;
    let (ri, rj) = (
        (inset / du + 0.5).ceil() as isize,
        (inset / dv + 0.5).ceil() as isize,
    );
    let inner: Vec<bool> = (0..nu * nv)
        .into_par_iter()
        .map(|k| {
            if !gentle[k] {
                return false;
            }
            let (i, j) = ((k % nu) as isize, (k / nu) as isize);
            for dj in -rj..=rj {
                for di in -ri..=ri {
                    let dx = (di.unsigned_abs() as f64 - 0.5).max(0.0) * du;
                    let dy = (dj.unsigned_abs() as f64 - 0.5).max(0.0) * dv;
                    let d = dx.hypot(dy);
                    if d >= inset - 1e-9 {
                        continue;
                    }
                    let (ii, jj) = (i + di, j + dj);
                    let outside = ii < 0 || jj < 0 || ii >= nu as isize || jj >= nv as isize;
                    let kk = if outside {
                        0
                    } else {
                        jj as usize * nu + ii as usize
                    };
                    if (d < edge_inset - 1e-9 && (outside || edge[kk]))
                        || (d < steep_inset - 1e-9 && !outside && steep[kk])
                    {
                        return false;
                    }
                }
            }
            true
        })
        .collect();

    // 4. Drop regions with nothing to gain (flat everywhere) before the costly toolhead check.
    let curved = keep_components(&inner, nu, nv, |cells| {
        cells
            .iter()
            .any(|&k| samples[k].slope_deg >= cfg.min_slope_deg)
    });

    // 5. Sweep between neighbouring samples against the structure present at
    // the finish layer. Keep the perimeter's boundary slack so it reaches
    // past the grid runs it frames.
    let need = cfg.planning_clearance_mm - PLANNING_SLACK_MM;
    let point = |k: usize| [samples[k].xy[0], samples[k].xy[1], samples[k].z];
    let stretches: Vec<bool> = (0..nu * nv)
        .into_par_iter()
        .map(|k| {
            if k % nu + 1 >= nu || !curved[k] || !curved[k + 1] {
                return Ok(false);
            }
            let surface_normal = mean_normal(samples[k].normal, samples[k + 1].normal);
            checker.sweep_clears(
                point(k),
                point(k + 1),
                Motion::Extrude { surface_normal },
                need + BOUNDARY_SLACK_MM,
                TIP_PLANNING_MARGIN_MM,
            )
        })
        .collect::<Result<_>>()?;
    let reachable = |k: usize| stretches[k] || (!k.is_multiple_of(nu) && stretches[k - 1]);
    let toolhead_clamped_area_mm2 =
        (0..nu * nv).filter(|&k| curved[k] && !reachable(k)).count() as f64 * cell_area;

    // 6. Runs of clear stretches along each line, cut back until both ends can be reached by a
    // vertical plunge from the travel height.
    let plunge_clear = |k: usize| -> Result<bool> {
        let p = point(k);
        checker.sweep_clears(
            p,
            [p[0], p[1], travel_z],
            Motion::Touch {
                surface_normal: samples[k].normal,
                anchor_bed_mm: p,
            },
            need,
            TIP_PLANNING_MARGIN_MM,
        )
    };
    let min_pts = ((cfg.min_path_length_mm / du).ceil() as usize + 1).max(2);
    let runs: Vec<Vec<(usize, usize)>> = (0..nv)
        .into_par_iter()
        .map(|j| {
            let mut runs = Vec::new();
            let mut i = 0;
            while i + 1 < nu {
                if !stretches[j * nu + i] {
                    i += 1;
                    continue;
                }
                let mut a = i;
                while i + 1 < nu && stretches[j * nu + i] {
                    i += 1;
                }
                let mut b = i;
                let mut tries = 0;
                while a < b && tries < 6 && !plunge_clear(j * nu + a)? {
                    a += 1;
                    tries += 1;
                }
                tries = 0;
                while a < b && tries < 6 && !plunge_clear(j * nu + b)? {
                    b -= 1;
                    tries += 1;
                }
                if b + 1 - a >= min_pts && plunge_clear(j * nu + a)? && plunge_clear(j * nu + b)? {
                    runs.push((a, b));
                }
            }
            Ok(runs)
        })
        .collect::<Result<_>>()?;

    fp.runs = runs;
    fp.printable = curved;
    fp.toolhead_clamped_area_mm2 = toolhead_clamped_area_mm2;
    fp.slope_limited_area_mm2 = slope_limited_area_mm2;
    Ok(fp)
}
