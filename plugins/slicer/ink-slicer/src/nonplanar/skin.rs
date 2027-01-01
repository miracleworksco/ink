//! The planned conformal skin and the planner that lays its beads over the printable footprint.

mod bead;
mod contour;
mod leveling;
mod raster;

use bead::{build_path, finish_path, wipe_back};
use raster::zigzag_order;
pub(super) use raster::{dominant_slope_direction, keep_components};

use super::config::{NonPlanarConfig, Resolved, Substrate};
use super::footprint::{
    Footprint, PLANNING_SLACK_MM, TIP_PLANNING_MARGIN_MM, dist3, skin_footprint_with_checker,
};
use super::scan::{lowered_on_bed, surface_normal, surface_slope, top_surface_z};
use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use crate::profile::bead_cross_section_area_mm2;
use crate::sdf::SdfField;
use crate::toolhead::{ClearanceChecker, Motion, ToolheadEnvelope};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// One conformal bead: a 3D polyline of nozzle-tip positions on the true surface, printed in
/// one go. Neighbouring raster lines are joined by a certified bead along the surface into one
/// path wherever their ends are close enough. The bead's centreline runs half its height below
/// these points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NonPlanarPath {
    pub points: Vec<[f64; 3]>,
    /// Per segment (`points.len() - 1` entries).
    pub widths_mm: Vec<f64>,
    pub heights_mm: Vec<f64>,
    /// Requested segment feeds before machine and cooling limits.
    pub feeds_mm_s: Vec<f64>,
    /// Points traversed back along the bead during retraction, ending at the certified lift.
    #[serde(default)]
    pub wipe: Vec<[f64; 3]>,
    /// Certified entry travel height. `None` uses `NonPlanarSkin::travel_z_mm`.
    #[serde(default)]
    pub entry_hop_z_mm: Option<f64>,
}

impl NonPlanarPath {
    /// Where the nozzle lifts off at the end of the path: the end of its wipe, or its last point.
    pub fn exit(&self) -> Option<[f64; 3]> {
        self.wipe.last().or(self.points.last()).copied()
    }

    pub fn length_mm(&self) -> f64 {
        self.points.windows(2).map(|w| dist3(w[0], w[1])).sum()
    }

    pub fn volume_mm3(&self) -> f64 {
        self.points
            .windows(2)
            .zip(self.widths_mm.iter().zip(&self.heights_mm))
            .map(|(w, (&wd, &h))| dist3(w[0], w[1]) * bead_cross_section_area_mm2(wd, h))
            .sum()
    }
}

/// Footprint of the skin on a raster grid, kept so the planar plan can be cut to match.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkinRegion {
    angle_rad: f64,
    u0: f64,
    v0: f64,
    du: f64,
    dv: f64,
    nu: usize,
    nv: usize,
    mask: Vec<bool>,
}

impl SkinRegion {
    fn cell_of(&self, xy: [f64; 2]) -> Option<usize> {
        let (s, c) = self.angle_rad.sin_cos();
        let u = c * xy[0] + s * xy[1];
        let v = -s * xy[0] + c * xy[1];
        let i = ((u - self.u0) / self.du).round();
        let j = ((v - self.v0) / self.dv).floor();
        if i < 0.0 || j < 0.0 || i >= self.nu as f64 || j >= self.nv as f64 {
            return None;
        }
        Some(j as usize * self.nu + i as usize)
    }

    /// True when the skin's footprint covers this bed XY position.
    pub fn contains(&self, xy: [f64; 2]) -> bool {
        self.cell_of(xy)
            .is_some_and(|k| self.mask.get(k).copied().unwrap_or(false))
    }

    pub fn area_mm2(&self) -> f64 {
        self.mask.iter().filter(|&&m| m).count() as f64 * self.du * self.dv
    }

    /// Centre-to-centre raster line pitch derived from stadium bead overlap (mm).
    pub fn line_spacing_mm(&self) -> f64 {
        self.dv
    }

    /// Tight bed-XY bounding box covering every true cell of `mask` (with half-cell padding so
    /// every point with `self.contains(xy)` lies strictly inside it).
    pub(super) fn bed_xy_bounds(&self) -> Option<([f64; 2], [f64; 2])> {
        let (mut i_min, mut i_max) = (usize::MAX, 0usize);
        let (mut j_min, mut j_max) = (usize::MAX, 0usize);
        for j in 0..self.nv {
            let row = j * self.nu;
            for i in 0..self.nu {
                if self.mask[row + i] {
                    i_min = i_min.min(i);
                    i_max = i_max.max(i);
                    j_min = j_min.min(j);
                    j_max = j_max.max(j);
                }
            }
        }
        if i_min == usize::MAX {
            return None;
        }
        let u_lo = self.u0 + (i_min as f64 - 0.5) * self.du;
        let u_hi = self.u0 + (i_max as f64 + 0.5) * self.du;
        let v_lo = self.v0 + j_min as f64 * self.dv;
        let v_hi = self.v0 + (j_max as f64 + 1.0) * self.dv;
        let (s, c) = self.angle_rad.sin_cos();
        let to_xy = |u: f64, v: f64| [c * u - s * v, s * u + c * v];
        let corners = [
            to_xy(u_lo, v_lo),
            to_xy(u_hi, v_lo),
            to_xy(u_lo, v_hi),
            to_xy(u_hi, v_hi),
        ];
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for p in corners {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        Some((lo, hi))
    }
}

/// The planned conformal skin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NonPlanarSkin {
    /// Flat radius, flank slope and planning margin for trimming the staircase at the rim.
    #[serde(default)]
    pub nozzle_clearance: [f64; 3],
    /// Apply this limit again to the serialized geometry at emission.
    #[serde(default = "default_z_speed")]
    pub max_z_speed_mm_s: f64,
    /// The visible skin, whose top is the true surface: the constant-thickness finishing shell
    /// in two passes, the variable-thickness skin in one.
    pub paths: Vec<NonPlanarPath>,
    /// The leveling pass printed before `paths` in two passes (empty in one): the same lines
    /// `finish_thickness_mm` under the true surface, each bead as thick as the gap down to the
    /// planar layer under it.
    #[serde(default)]
    pub leveling_paths: Vec<NonPlanarPath>,
    /// 2 when a leveling pass and a constant finishing shell are laid, 1 otherwise.
    #[serde(default = "one_pass")]
    pub conformal_passes: usize,
    /// Thickness of every bead of the finishing shell in two passes.
    #[serde(default)]
    pub finish_thickness_mm: Option<f64>,
    /// Why the skin was laid in one pass although two were asked for.
    #[serde(default)]
    pub single_pass_reason: Option<String>,
    pub region: SkinRegion,
    /// Slope limit taken from the toolhead's nozzle geometry.
    pub theta_max_deg: f64,
    pub raster_angle_deg: f64,
    pub line_width_mm: f64,
    pub min_skin_thickness_mm: f64,
    pub layer_height_mm: f64,
    /// Steepest surface slope actually printed.
    pub max_slope_deg: f64,
    pub region_area_mm2: f64,
    /// Top surface that is gentle enough but was trimmed because the rigid toolhead would not
    /// keep clear of the part there.
    pub toolhead_clamped_area_mm2: f64,
    /// Top surface left planar because it is steeper than `theta_max_deg`.
    pub slope_limited_area_mm2: f64,
    /// Clearance every bead, joining bead, wipe, plunge and lift of the skin was certified to
    /// keep over its whole length; infinite when there is no skin.
    pub min_planned_clearance_mm: f64,
    pub travel_z_mm: f64,
    pub volume_mm3: f64,
}

// Longer rim links stack enough plastic on the perimeter to leave a visible ridge.
const MAX_LINK_WIDTHS: f64 = 2.5;

fn default_z_speed() -> f64 {
    NonPlanarConfig::default().max_z_speed_mm_s
}

fn one_pass() -> usize {
    1
}

impl NonPlanarSkin {
    /// Centre-to-centre raster line pitch derived from stadium bead overlap (mm).
    pub fn line_spacing_mm(&self) -> f64 {
        self.region.line_spacing_mm()
    }

    /// Depth of the leveling surface under the true surface: the finishing shell's thickness in
    /// two passes, zero in one.
    pub fn level_offset_mm(&self) -> f64 {
        if self.conformal_passes == 2 {
            self.finish_thickness_mm.unwrap_or(0.0)
        } else {
            0.0
        }
    }

    /// Every path in print order: the leveling pass, then the visible skin.
    pub fn print_order(&self) -> impl Iterator<Item = &NonPlanarPath> {
        self.leveling_paths.iter().chain(&self.paths)
    }
}

/// Every support bead (`Support` / `SupportInterface`) in `plan`, plus their maximum Z
/// (`-inf` when `plan` contains no support beads). Shared by the planner and the verifier's
/// coverage footprint recomputation so both see the exact same planned support obstacles.
pub(super) fn support_beads_of_plan(
    plan: &PrintPlan,
    cfg: &NonPlanarConfig,
) -> (Vec<crate::toolhead::DepositedBead>, f64) {
    let mut beads = leveling::support_beads(plan);
    if cfg.after_layer.is_some() {
        let limit = cfg.obstacle_height(plan);
        beads.retain(|b| b.from[2] <= limit && b.to[2] <= limit);
    }
    let max_z = beads
        .iter()
        .map(|b| b.from[2].max(b.to[2]))
        .fold(f64::NEG_INFINITY, f64::max);
    (beads, max_z)
}

/// Plan a conformal skin over the printable footprint. For two passes, certify leveling
/// against the trimmed substrate and pull in obstructed edges. If that cannot clear the
/// part, fall back to one pass and record the reason on the resulting skin.
pub fn plan_nonplanar_skin(
    sdf: &SdfField,
    plan: &PrintPlan,
    toolhead: &ToolheadEnvelope,
    cfg: &NonPlanarConfig,
) -> Result<NonPlanarSkin> {
    let r = cfg.resolve(plan)?;
    let placed = sdf.placed_on_bed(&plan.machine)?;
    // Printed support beads stand outside the part SDF and remain on the plate when the skin
    // pass runs, so attach every support / support-interface bead to the collision checkers.
    let (support_beads, max_support_z) = support_beads_of_plan(plan, cfg);
    let placed_checker = ClearanceChecker::new(toolhead, &placed, cfg.obstacle_height(plan))?
        .with_deposited_beads(support_beads.clone());
    let mut reason = None;
    if let Some(h) = r.finish {
        let mut fp = skin_footprint_with_checker(
            &placed,
            plan,
            toolhead,
            cfg,
            &r,
            &placed_checker,
            max_support_z,
        )?;
        let lowered = lowered_on_bed(&placed, &plan.machine, h)?;
        let low_checker = ClearanceChecker::new(toolhead, &lowered, cfg.obstacle_height(plan))?
            .with_deposited_beads(support_beads);
        let mut last_blocked = Vec::new();
        for _ in 0..=KEEPOUT_ROUNDS {
            let mut skin = lay_skin(
                toolhead,
                &placed,
                plan,
                &placed_checker,
                Some(&low_checker),
                cfg,
                &r,
                &fp,
            )?;
            if skin.paths.is_empty() {
                reason = reason.or(Some(format!(
                    "no curved surface stands {:.2} mm above the bed, high enough for a leveling pass under the finishing shell",
                    r.min_surface_z()
                )));
                break;
            }
            let Some(blocked) =
                leveling::obstruction(sdf, &placed, &low_checker, plan, cfg, &mut skin)?
            else {
                return Ok(skin);
            };
            reason = Some(blocked.reason);
            // Pulling the edge in did not move the blocked beads: they lie on the grid.
            if blocked.moves == last_blocked {
                break;
            }
            fp.keep_out(
                blocked
                    .moves
                    .iter()
                    .map(|&(a, b)| ([a[0], a[1]], [b[0], b[1]])),
            );
            last_blocked = blocked.moves;
        }
    }
    let r1 = r.single_pass();
    let fp = skin_footprint_with_checker(
        &placed,
        plan,
        toolhead,
        cfg,
        &r1,
        &placed_checker,
        max_support_z,
    )?;
    let mut skin = lay_skin(
        toolhead,
        &placed,
        plan,
        &placed_checker,
        None,
        cfg,
        &r1,
        &fp,
    )?;
    if !skin.paths.is_empty() {
        skin.single_pass_reason = reason;
    }
    Ok(skin)
}

/// Rounds of pulling the skin's exact edge in by [`super::footprint::KEEPOUT_MM`] where the
/// leveling pass is blocked: as far as the exact edge ever runs past the grid footprint.
const KEEPOUT_ROUNDS: usize = 8;

/// Lay the skin over the footprint for one resolved set of parameters: one variable pass, or a
/// leveling pass and a finishing shell along the same lines.
fn lay_skin(
    toolhead: &ToolheadEnvelope,
    placed: &SdfField,
    plan: &PrintPlan,
    checker: &ClearanceChecker,
    low_checker: Option<&ClearanceChecker>,
    cfg: &NonPlanarConfig,
    r: &Resolved,
    fp: &Footprint,
) -> Result<NonPlanarSkin> {
    let r = *r;
    let substrate = Substrate::of_plan(plan, r.t_min);
    let need = cfg.planning_clearance_mm - PLANNING_SLACK_MM;
    let z_top = placed.bed_bounds().1[2] + 0.05;

    // A hop to the next line is printed as a bead along the surface rather than lifted over,
    // provided it stays on printable surface, the surface runs unbroken under it and the toolhead
    // clears it. Rows are carried out past the grid to meet the exact perimeter, so past the grid
    // the hop is held to the same exact rule the perimeter follows. Returns the surface points of
    // that bead between its two ends.
    let join = |prev: [f64; 3], next: [f64; 3]| -> Result<Option<Vec<[f64; 3]>>> {
        let gap = (next[0] - prev[0]).hypot(next[1] - prev[1]);
        if gap < 1e-6 || gap > MAX_LINK_WIDTHS * r.width {
            return Ok(None);
        }
        let steps = (gap / 0.05).ceil() as usize;
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            let xy = [
                prev[0] + t * (next[0] - prev[0]),
                prev[1] + t * (next[1] - prev[1]),
            ];
            let on_grid = fp.cell_of(xy).is_some_and(|cell| fp.printable[cell]);
            if !on_grid && fp.printable_at(placed, checker, need, 0.0, xy)?.is_none() {
                return Ok(None);
            }
        }
        // Surface points every sample step, each bead between them certified as the
        // perimeter's are, split at the surface where its middle strays from it.
        let pieces = (gap / cfg.sample_step_mm).ceil().max(1.0) as usize;
        let mut stations = vec![prev];
        for k in 1..pieces {
            let t = k as f64 / pieces as f64;
            let (x, y) = (
                prev[0] + t * (next[0] - prev[0]),
                prev[1] + t * (next[1] - prev[1]),
            );
            let Some(z) = top_surface_z(placed, x, y, z_top) else {
                return Ok(None);
            };
            stations.push([x, y, z]);
        }
        stations.push(next);
        let mut pts = Vec::with_capacity(stations.len());
        for w in stations.windows(2) {
            let Some(split) = contour::certify_segment(w[0], w[1], fp, placed, checker, need)?
            else {
                return Ok(None);
            };
            pts.extend(split);
            pts.push(w[1]);
        }
        pts.pop();
        Ok(Some(pts))
    };

    // 3D conformal perimeter loops on the exact boundary of each printable component, certified
    // through the exact same clearance, slope, crest, step, and plunge checks as raster runs.
    let perim_chains = contour::perimeter_chains(fp, placed, checker, &substrate, cfg, &r)?;
    let perim_segs_uv: Vec<([f64; 2], [f64; 2])> = perim_chains
        .iter()
        .flat_map(|chain| {
            chain.windows(2).map(|w| {
                (
                    fp.xy_to_uv([w[0][0], w[0][1]]),
                    fp.xy_to_uv([w[1][0], w[1][1]]),
                )
            })
        })
        .collect();

    let mut mask = vec![false; fp.nu * fp.nv];
    let mut max_slope_deg = 0.0f64;
    // The planar layers are cut down under every bead, wherever it reaches past the grid.
    let mark = |mask: &mut Vec<bool>, chain: &[[f64; 3]]| {
        for w in chain.windows(2) {
            let gap = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            let steps = (gap / 0.05).ceil().max(1.0) as usize;
            for k in 0..=steps {
                let t = k as f64 / steps as f64;
                let xy = [
                    w[0][0] + t * (w[1][0] - w[0][0]),
                    w[0][1] + t * (w[1][1] - w[0][1]),
                ];
                if let Some(cell) = fp.cell_of(xy) {
                    mask[cell] = true;
                }
            }
        }
    };
    for chain in &perim_chains {
        for &p in chain {
            max_slope_deg = max_slope_deg.max(surface_slope(placed, p).0);
        }
        mark(&mut mask, chain);
    }

    // Interior raster runs clipped back from certified 3D perimeters, ordered lobe by lobe as
    // monotonic zigzags and joined into as few paths as the surface allows.
    for j in 0..fp.nv {
        for &(a, b) in &fp.runs[j] {
            for i in a..=b {
                mask[j * fp.nu + i] = true;
            }
        }
    }
    let mut rows_by_v: Vec<(f64, Vec<Vec<[f64; 3]>>)> = (0..fp.nv)
        .into_par_iter()
        .map(|j| -> Result<(f64, Vec<Vec<[f64; 3]>>)> {
            let mut row_runs: Vec<Vec<[f64; 3]>> = Vec::new();
            for &(a, b) in &fp.runs[j] {
                row_runs.extend(contour::clip_raster_run(
                    j,
                    a,
                    b,
                    &perim_segs_uv,
                    fp,
                    placed,
                    checker,
                    cfg,
                    &r,
                )?);
            }
            Ok((fp.v_of(j), row_runs))
        })
        .collect::<Result<_>>()?;
    contour::complete_and_relax_rim_rows(
        &mut rows_by_v,
        &perim_chains,
        &perim_segs_uv,
        fp,
        placed,
        checker,
        cfg,
        &r,
    )?;
    let rows: Vec<Vec<Vec<[f64; 3]>>> = rows_by_v.into_iter().map(|(_, runs)| runs).collect();
    let start = perim_chains.last().and_then(|c| c.last()).copied();
    let ordered = zigzag_order(rows, fp.angle, MAX_LINK_WIDTHS * r.width, start);
    // Each consecutive join `(ordered[k-1].last(), ordered[k].first())` is independent because
    // the chain end after run `k-1` is always `ordered[k-1].0.last()`, whether or not run `k-1`
    // joined to `k-2`.
    let links: Vec<Option<Vec<[f64; 3]>>> = (0..ordered.len())
        .into_par_iter()
        .map(|k| -> Result<Option<Vec<[f64; 3]>>> {
            if k == 0 || !ordered[k].1 {
                return Ok(None);
            }
            let prev = *ordered[k - 1].0.last().unwrap();
            let next = ordered[k].0[0];
            join(prev, next)
        })
        .collect::<Result<_>>()?;
    let mut raster_chains: Vec<Vec<[f64; 3]>> = Vec::new();
    for ((pts, _), link) in ordered.into_iter().zip(links) {
        for &p in &pts {
            max_slope_deg = max_slope_deg.max(surface_slope(placed, p).0);
        }
        mark(&mut mask, &pts);
        match (raster_chains.last_mut(), link) {
            (Some(chain), Some(link)) => {
                // The planar layers are cut down under the joining bead too.
                let mut bead = vec![chain[chain.len() - 1]];
                bead.extend(&link);
                bead.push(pts[0]);
                mark(&mut mask, &bead);
                chain.extend(link);
                chain.extend(pts);
            }
            _ => raster_chains.push(pts),
        }
    }
    let mut chains = perim_chains;
    chains.extend(raster_chains);
    let (mut paths, mut leveling_paths): (Vec<NonPlanarPath>, Vec<NonPlanarPath>) = match r.finish {
        // The finishing shell runs along the surface at one thickness; the leveling pass runs
        // along the same lines that far lower, filling down to the planar layer under it.
        Some(h) => chains
            .iter()
            .map(|pts| {
                let low: Vec<[f64; 3]> = pts.iter().map(|p| [p[0], p[1], p[2] - h]).collect();
                (finish_path(pts, h, &r), build_path(&low, &r, &substrate))
            })
            .unzip(),
        None => (
            chains
                .iter()
                .map(|pts| build_path(pts, &r, &substrate))
                .collect(),
            Vec::new(),
        ),
    };
    // Every path ends wiping back along the bead it just laid while the filament retracts, and
    // lifts off where the lift is certified: against the finished part for the finishing shell
    // (or the one pass), against the part lowered to the leveling surface for the leveling pass.
    let wipe_mm = if plan.machine.retraction_mm > 0.0 {
        plan.machine.wipe_distance_mm
    } else {
        0.0
    };
    // The lift may touch only the surface it leaves, fixed where it leaves it: plastic standing
    // above that point is never excused as the nozzle rises.
    let lifts = |chk: &ClearanceChecker, p: [f64; 3], depth: f64| {
        chk.sweep_clears(
            p,
            [p[0], p[1], fp.travel_z],
            Motion::Touch {
                surface_normal: surface_normal(placed, [p[0], p[1], p[2] + depth]),
                anchor_bed_mm: p,
            },
            need,
            TIP_PLANNING_MARGIN_MM,
        )
    };
    let add_wipes = |paths: &mut [NonPlanarPath], checker, depth| {
        paths.par_iter_mut().try_for_each(|path| {
            path.wipe = wipe_back(&path.points, wipe_mm, |p| lifts(checker, p, depth))?;
            Ok(())
        })
    };
    add_wipes(&mut paths, checker, 0.0)?;
    if let (Some(h), Some(low_chk)) = (r.finish, low_checker)
        && wipe_mm > 0.0
    {
        add_wipes(&mut leveling_paths, low_chk, h)?;
    }
    // Prefer a certified local hop; use the global travel Z when the part blocks it.
    let local_hop_pad = cfg.travel_hop_mm.max(0.4);
    let total_paths = leveling_paths.len() + paths.len();
    let entry_hops: Vec<Option<f64>> = {
        let order: Vec<&NonPlanarPath> = leveling_paths.iter().chain(&paths).collect();
        (0..total_paths)
            .into_par_iter()
            .map(|idx| -> Result<Option<f64>> {
                if idx == 0 {
                    return Ok(None);
                }
                let (Some(from), Some(to)) = (order[idx - 1].exit(), order[idx].points.first())
                else {
                    return Ok(None);
                };
                let z_local = (from[2].max(to[2]) + local_hop_pad).min(fp.travel_z);
                if z_local < fp.travel_z - 0.1
                    && checker.sweep_clears(
                        [from[0], from[1], z_local],
                        [to[0], to[1], z_local],
                        Motion::Travel,
                        need,
                        0.0,
                    )?
                {
                    return Ok(Some(z_local));
                }
                let crossing = checker.sweep_clears(
                    [from[0], from[1], fp.travel_z],
                    [to[0], to[1], fp.travel_z],
                    Motion::Travel,
                    need,
                    0.0,
                )?;
                if !crossing {
                    return Err(SlicerError::InvalidConfig(format!(
                        "non-planar: the toolhead does not clear the part and supports at the travel height {:.2} mm; raise travel_hop_mm",
                        fp.travel_z
                    )));
                }
                Ok(Some(fp.travel_z))
            })
            .collect::<Result<_>>()?
    };
    for (path, hop) in leveling_paths.iter_mut().chain(&mut paths).zip(entry_hops) {
        path.entry_hop_z_mm = hop;
    }

    let region = SkinRegion {
        angle_rad: fp.angle,
        u0: fp.u_lo,
        v0: fp.v_lo,
        du: fp.du,
        dv: fp.dv,
        nu: fp.nu,
        nv: fp.nv,
        mask,
    };
    let region_area_mm2 = region.area_mm2();
    let volume_mm3 = leveling_paths
        .iter()
        .chain(&paths)
        .map(NonPlanarPath::volume_mm3)
        .sum();
    Ok(NonPlanarSkin {
        nozzle_clearance: [
            toolhead.tip_flat_radius_mm,
            toolhead.cone_half_angle_deg.to_radians().tan(),
            cfg.planning_clearance_mm,
        ],
        max_z_speed_mm_s: cfg.max_z_speed_mm_s,
        min_planned_clearance_mm: if paths.is_empty() {
            f64::INFINITY
        } else {
            need
        },
        conformal_passes: if r.finish.is_some() { 2 } else { 1 },
        finish_thickness_mm: r.finish,
        single_pass_reason: None,
        paths,
        leveling_paths,
        region,
        theta_max_deg: fp.theta_max,
        raster_angle_deg: fp.angle.to_degrees(),
        line_width_mm: r.width,
        min_skin_thickness_mm: r.t_min,
        layer_height_mm: r.lh,
        max_slope_deg,
        region_area_mm2,
        toolhead_clamped_area_mm2: fp.toolhead_clamped_area_mm2,
        slope_limited_area_mm2: fp.slope_limited_area_mm2,
        travel_z_mm: fp.travel_z,
        volume_mm3,
    })
}
