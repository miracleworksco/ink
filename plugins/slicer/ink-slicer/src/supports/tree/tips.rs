//! Contact-tip settling, guide-aware reachability verification, and direct part-deck landing
//! validation for organic tree supports.

use super::super::beads::{CLEARANCE_TOL_MM, ClearanceRule};
use super::super::config::SupportTarget;
use super::super::guide::{
    Grower, Guide, PART_LANDING_PENALTY_MM, PartDeckSite, deck_footprint, unit_nz,
};
use super::super::slice::{
    MIN_FOOT_ARC_SEGMENTS, MIN_RING_SEGMENTS, MIN_TOP_ARC_SEGMENTS, advance_foot_layer,
};
use super::super::targets::{hyp, underside_joins};
use crate::nonplanar::column_crossings;
use rayon::prelude::*;
use std::f64::consts::TAU;

/// A contact tip held up by one straight column onto the surface right below it (the build plate
/// or an upward-facing part surface), for overhangs too close to that surface for a branch to
/// keep its full trunk clearance: the whole column sits in the interface and landing zones, where
/// the clearance rule asks only for the contact gaps.
#[derive(Clone, Copy, Debug)]
pub(super) struct ShortDrop {
    pub(super) root_xy: [f64; 2],
    pub(super) root_z: f64,
    pub(super) landing_top_z: f64,
    pub(super) r_foot: f64,
    pub(super) on_part: bool,
    /// Where the column bends, inside the top interface zone, when the tip sits too close to a
    /// wall for one straight column (a tip near a bore's mouth, off its axis).
    pub(super) knee: Option<[f64; 3]>,
}

/// What a column meets first going down: see [`Landing::surface_below`].
enum Below {
    Bed,
    Deck(f64, f64),
    Blocked,
}

/// Geometry shared by contact-tip settling, part-surface landing and short drops: everything
/// that needs the part and the clearance rule but not the routing guide.
pub(super) struct Landing<'a> {
    pub(super) rule: &'a ClearanceRule,
    pub(super) grow: &'a Grower<'a>,
    pub(super) lh: f64,
    pub(super) dz: f64,
    pub(super) tan_max: f64,
    bottom_zone_max_above: f64,
    planner_min_nz: f64,
    tan_max_land: f64,
}

/// [`Landing`] plus the routing guide, for reachability checks and branch growth.
pub(super) struct LandingCtx<'a> {
    land: &'a Landing<'a>,
    pub(super) guide: &'a Guide,
}

impl<'a> std::ops::Deref for LandingCtx<'a> {
    type Target = Landing<'a>;
    fn deref(&self) -> &Landing<'a> {
        self.land
    }
}

impl<'a> LandingCtx<'a> {
    pub(super) fn new(land: &'a Landing<'a>, guide: &'a Guide) -> Self {
        Self { land, guide }
    }
}

impl<'a> Landing<'a> {
    pub(super) fn new(
        rule: &'a ClearanceRule,
        grow: &'a Grower<'a>,
        lh: f64,
        dz: f64,
        tan_max: f64,
    ) -> Self {
        let cfg = grow.cfg;
        let bottom_zone_max_above = cfg
            .min_part_clearance_mm
            .max(cfg.bottom_z_distance_mm + cfg.interface_layers as f64 * lh)
            + 0.05;
        let planner_min_nz = (cfg.min_part_landing_nz() + 0.015).min(0.99);
        let tan_max_land = (1.0 - planner_min_nz * planner_min_nz).max(0.0).sqrt() / planner_min_nz;
        Self {
            rule,
            grow,
            lh,
            dz,
            tan_max,
            bottom_zone_max_above,
            planner_min_nz,
            tan_max_land,
        }
    }

    /// How far a tip face at `(xy, z)` falls short of clearing the part by the contact gap (and
    /// designed obstacles by a bead), with the gradient that points out of the worst contact.
    /// Clear when the shortfall is not positive.
    fn face_shortfall(&self, xy: [f64; 2], z: f64) -> (f64, [f64; 3]) {
        let (placed, cfg, width) = (self.grow.placed, self.grow.cfg, self.grow.width);
        let need_v = cfg.z_contact_gap_mm - 1e-6;
        let obs_need = cfg.tip_radius_mm + 0.5 * width + 0.05;
        let mut worst_short = 0.0f64;
        let mut worst_grad = [0.0, 0.0, 0.0];
        for i in 0..9 {
            let q = if i == 8 {
                [xy[0], xy[1], z]
            } else {
                let a = TAU * i as f64 / 8.0;
                [
                    xy[0] + cfg.tip_radius_mm * a.cos(),
                    xy[1] + cfg.tip_radius_mm * a.sin(),
                    z,
                ]
            };
            let (v, grad) = placed.eval_grad(q);
            let short = need_v - v;
            if short > worst_short {
                worst_short = short;
                worst_grad = grad;
            }
        }
        if cfg.is_zero_gap_top() {
            let z_side = (z - 0.5 * self.lh).max(0.05);
            let r_side = cfg.tip_radius_mm + cfg.interface_xy_clearance_mm;
            for i in 0..12 {
                let a = TAU * i as f64 / 12.0;
                let (dx, dy) = (a.cos(), a.sin());
                let q = [xy[0] + r_side * dx, xy[1] + r_side * dy, z_side];
                let v = placed.eval(q);
                if v <= 0.0 {
                    let short = (-v + 0.02).max(0.05);
                    if short > worst_short {
                        worst_short = short;
                        worst_grad = [-dx, -dy, 0.0];
                    }
                }
            }
        }
        for obs in self.grow.designed_obstacles {
            let (ov, og) = obs.eval_grad([xy[0], xy[1], z]);
            let short = obs_need - ov;
            if short > worst_short {
                worst_short = short;
                worst_grad = [og[0], og[1], 0.0];
            }
        }
        (worst_short, worst_grad)
    }

    /// Settle one candidate contact point `(p_xy, p_z)` so its whole tip face clears the part and
    /// any designed obstacles while remaining underneath solid part material.
    pub(super) fn settle_tip(&self, p: [f64; 3]) -> Option<[f64; 3]> {
        self.settle_tip_under(p, 0.0)
    }

    /// [`Self::settle_tip`], letting the tip centre slide under part material up to `roof_slack`
    /// above `p`: a ledge narrower than a tip beside a wall keeps its pad, reaching out under the
    /// ledge, while the centre sits under the slightly higher roof next to it.
    pub(super) fn settle_tip_under(&self, p: [f64; 3], roof_slack: f64) -> Option<[f64; 3]> {
        let (placed, cfg) = (self.grow.placed, self.grow.cfg);
        let probes = (roof_slack / 0.05).ceil().max(0.0) as usize;
        let under_part = |xy: [f64; 2]| {
            (0..=probes).any(|k| placed.eval([xy[0], xy[1], p[2] + 0.05 * (k + 1) as f64]) <= 0.0)
        };
        let (_, g) = placed.eval_grad(p);
        let tan_beta = if g[2] < -1e-9 {
            g[0].hypot(g[1]) / -g[2]
        } else {
            0.0
        };
        let mut xy = [p[0], p[1]];
        let mut z = p[2] - cfg.z_contact_gap_mm - cfg.tip_radius_mm * tan_beta.min(1.5);
        for _ in 0..60 {
            let (worst_short, worst_grad) = self.face_shortfall(xy, z);
            if worst_short <= 0.0 {
                break;
            }
            let gh = worst_grad[0].hypot(worst_grad[1]);
            let gn = (gh * gh + worst_grad[2] * worst_grad[2]).sqrt();
            if gh > 0.7 * gn && gh > 1e-9 {
                let step = (worst_short / gh + 0.02).min(0.3);
                let cand = [
                    xy[0] + step * worst_grad[0] / gh,
                    xy[1] + step * worst_grad[1] / gh,
                ];
                if under_part(cand) {
                    xy = cand;
                } else {
                    let (tx, ty) = (-worst_grad[1] / gh, worst_grad[0] / gh);
                    let t1 = [xy[0] + step * tx, xy[1] + step * ty];
                    let t2 = [xy[0] - step * tx, xy[1] - step * ty];
                    if under_part(t1) {
                        xy = t1;
                    } else if under_part(t2) {
                        xy = t2;
                    } else {
                        z -= 0.05;
                    }
                }
            } else {
                z -= 0.05;
            }
        }
        let reach_up =
            (p[2] - z).max(0.0) + cfg.tip_radius_mm * tan_beta.min(1.5) + 0.25 + roof_slack;
        let steps = (reach_up / 0.02).ceil().max(1.0) as usize;
        if z < self.lh
            || hyp(xy, [p[0], p[1]]) >= cfg.tip_spacing_mm
            || !(1..=steps).any(|s| placed.eval([xy[0], xy[1], z + 0.02 * s as f64]) <= 0.0)
        {
            return None;
        }
        Some([xy[0], xy[1], z])
    }

    /// Check if a straight landing segment `(from_xy, from_z) -> (q, root_z)` with radius
    /// `r_foot` onto a flat, sloped, or curved upward-facing part surface (`site`) satisfies lean
    /// limits, designed-obstacle clearance, slope-aware bottom-surface anchoring, and exact
    /// `ClearanceRule::bead_clears` across every sliced layer (including stair-stepped sloped foot
    /// layers and upper trunk layers). Returns `Some((q_root, root_z, landing_top_z))` on success.
    pub(super) fn landing_clears(
        &self,
        from_xy: [f64; 2],
        from_z: f64,
        from_r: f64,
        q: [f64; 2],
        site: PartDeckSite,
        r_foot: f64,
    ) -> Option<([f64; 2], f64, f64)> {
        let (placed, cfg, width) = (self.grow.placed, self.grow.cfg, self.grow.width);
        let lh = self.lh;
        let deck_min = f64::from(site.z_min);
        let deck_max = f64::from(site.z_max);
        let raw_root_z = deck_min + cfg.bottom_z_distance_mm;
        let lean_uphill_rise = hyp(q, from_xy) * self.tan_max_land;
        let landing_top_z = deck_max
            + lean_uphill_rise
            + cfg.bottom_z_distance_mm / self.planner_min_nz
            + 0.5 * width * self.tan_max_land
            + lh;
        let z_bot_start = ((raw_root_z - 1e-6) / lh).ceil().max(0.0) * lh;
        let z_first_cand = z_bot_start + lh;
        let z_last = (from_z / lh).floor() * lh;
        if z_last < z_first_cand - 1e-6 || from_z - raw_root_z <= 0.1 * lh {
            return None;
        }
        if hyp(q, from_xy) > (from_z - raw_root_z) * self.tan_max + 1e-9 {
            return None;
        }
        // Fast point-SDF pre-check before running per-layer ring `bead_clears`.
        let min_foot_sdf = (cfg.bottom_z_distance_mm - 0.03).max(0.02);
        let z_probe_top = (deck_max + cfg.bottom_z_distance_mm + 0.5 * lh).min(z_last - 0.5 * lh);
        if z_probe_top > deck_min && placed.eval([q[0], q[1], z_probe_top]) < min_foot_sdf {
            return None;
        }
        let n_layers = (((z_last - z_first_cand) / lh).round().max(0.0) as usize) + 1;
        let simulate_from = |q_base: [f64; 2], root_z: f64| -> Option<f64> {
            let land_rise = from_z - root_z;
            if land_rise <= 0.1 * lh || hyp(q_base, from_xy) > land_rise * self.tan_max + 1e-9 {
                return None;
            }
            // A small foot prints a 12-sided ring. A coarser octagon can
            // straddle the landing zone boundary on every chord even when
            // the printed ring has clear, anchored arcs on both sides.
            let mut active = [false; MIN_RING_SEGMENTS];
            let mut previous_ring = None;
            let mut first_printed_z_bot: Option<f64> = None;
            let stride_above = (n_layers / 8).max(1);
            for li in 0..n_layers {
                let z_top = z_first_cand + li as f64 * lh;
                let z_bot = z_top - lh;
                if z_bot < root_z - 1e-6 {
                    continue;
                }
                let in_slope_band = z_bot <= landing_top_z + lh + 1e-6;
                if !in_slope_band && li + 1 != n_layers && li % stride_above != 0 {
                    continue;
                }
                let z_mid = z_top - 0.5 * lh;
                let u = ((z_mid - root_z) / land_rise).clamp(0.0, 1.0);
                let px = q_base[0] + u * (from_xy[0] - q_base[0]);
                let py = q_base[1] + u * (from_xy[1] - q_base[1]);
                let r_here = r_foot + u * (from_r - r_foot);
                let outer_r = (r_here - 0.5 * width).max(0.5 * width);
                let obs_need = r_here + 0.5 * width + 0.05;
                if self
                    .grow
                    .designed_obstacles
                    .iter()
                    .any(|obs| obs.eval([px, py, z_mid]) < obs_need)
                {
                    return None;
                }
                let (next_active, count) = advance_foot_layer(
                    placed,
                    self.rule,
                    cfg,
                    px,
                    py,
                    outer_r,
                    z_top,
                    lh,
                    width,
                    self.planner_min_nz,
                    in_slope_band,
                    previous_ring,
                    active,
                );
                if count < MIN_FOOT_ARC_SEGMENTS {
                    // A layer below the first printable arc cannot back the next one.
                    if first_printed_z_bot.is_none() && in_slope_band {
                        continue;
                    }
                    return None;
                }
                first_printed_z_bot.get_or_insert(z_bot);
                previous_ring = Some(([px, py], outer_r));
                active = next_active;
            }
            let first_z = first_printed_z_bot?;
            let final_count = active.iter().filter(|&&c| c).count();
            (final_count >= MIN_TOP_ARC_SEGMENTS).then_some(first_z)
        };
        let first_z = simulate_from(q, raw_root_z)?;
        let (q_root, root_z) = if (first_z - raw_root_z).abs() > 1e-4 {
            // Interpolate the trunk centerline at `first_z` so lifting the root Z to the first
            // printed layer bottom preserves the exact branch lean angle `<= max_branch_angle_deg`.
            let u_first = ((first_z - raw_root_z) / (from_z - raw_root_z)).clamp(0.0, 0.99);
            let q_first = [
                q[0] + u_first * (from_xy[0] - q[0]),
                q[1] + u_first * (from_xy[1] - q[1]),
            ];
            simulate_from(q_first, first_z)?;
            (q_first, first_z)
        } else {
            (q, raw_root_z)
        };
        Some((q_root, root_z, landing_top_z.max(root_z)))
    }

    /// Try landing a branch from `(from_xy, from_z, from_r)` onto `site` at `q`, attempting
    /// `r_pref` (clamped to `site.max_r`) and then `cfg.tip_radius_mm`.
    pub(super) fn try_land_at_site(
        &self,
        from_xy: [f64; 2],
        from_z: f64,
        from_r: f64,
        q: [f64; 2],
        site: PartDeckSite,
        r_pref: f64,
    ) -> Option<([f64; 2], f64, f64, f64)> {
        let cfg = self.grow.cfg;
        let r_hi = r_pref.min(f64::from(site.max_r)).max(cfg.tip_radius_mm);
        self.try_land_radii(from_xy, from_z, from_r, q, site, [r_hi, cfg.tip_radius_mm])
    }

    fn try_land_radii(
        &self,
        from_xy: [f64; 2],
        from_z: f64,
        from_r: f64,
        q: [f64; 2],
        site: PartDeckSite,
        radii: [f64; 2],
    ) -> Option<([f64; 2], f64, f64, f64)> {
        radii.into_iter().find_map(|r_foot| {
            self.landing_clears(from_xy, from_z, from_r, q, site, r_foot)
                .map(|(q_root, root_z, landing_top_z)| (q_root, root_z, landing_top_z, r_foot))
        })
    }

    /// Tallest column [`Self::find_short_drop`] tries: the top interface zone, the bottom landing
    /// zone and two routing steps. Taller drops are left to branches, which merge and thicken.
    fn short_drop_max_height(&self) -> f64 {
        let cfg = self.grow.cfg;
        cfg.z_contact_gap_mm
            + cfg.interface_height_mm
            + self.lh
            + self.bottom_zone_max_above / self.planner_min_nz
            + 2.0 * self.dz
    }

    /// A straight column from `tip` (a contact tip, or the lowest node of a branch of radius
    /// `from_r`) onto the first surface below it, the build plate or an upward-facing part
    /// surface, leaning at most `max_branch_angle_deg`, or bending once inside the top interface
    /// zone. Every layer of the column is checked with the exact planner [`ClearanceRule`] the
    /// slicer applies, so the reduced contact gaps it relies on are the ones the verifier grants
    /// in the interface and landing zones, never a looser clearance.
    pub(super) fn find_short_drop(&self, tip: [f64; 3], from_r: f64) -> Option<ShortDrop> {
        if let Some(d) = self.find_straight_drop(tip, from_r) {
            return Some(d);
        }
        // Lean first toward open space while still inside the top interface zone, where only
        // the contact gap is owed, then drop straight from that knee.
        let (placed, cfg) = (self.grow.placed, self.grow.cfg);
        for depth in [0.5 * cfg.interface_height_mm, cfg.interface_height_mm] {
            let z_k = tip[2] - depth;
            if z_k <= self.lh {
                break;
            }
            let reach = 0.95 * depth * self.tan_max;
            let mut knees: Vec<(f64, [f64; 2])> = (0..17)
                .map(|k| {
                    let xy = if k == 0 {
                        [tip[0], tip[1]]
                    } else {
                        let a = TAU * ((k - 1) % 8) as f64 / 8.0;
                        let r = if k <= 8 { 0.5 * reach } else { reach };
                        [tip[0] + r * a.cos(), tip[1] + r * a.sin()]
                    };
                    (placed.eval([xy[0], xy[1], z_k]), xy)
                })
                .collect();
            // Zero-gap pads must keep lateral clearance even in a bore.
            // The open column through its middle can fall between the two
            // search radii. Follow the horizontal distance gradient with
            // successively smaller steps to find the ridge between walls.
            let mut extra = 0;
            if cfg.is_zero_gap_top() {
                let origin = [tip[0], tip[1]];
                let (mut best, mut q) = knees[0];
                let mut step = reach;
                for _ in 0..8 {
                    let (_, g) = placed.eval_grad([q[0], q[1], z_k]);
                    let len = g[0].hypot(g[1]);
                    if len < 1e-9 {
                        break;
                    }
                    let cand = [q[0] + step * g[0] / len, q[1] + step * g[1] / len];
                    let d = placed.eval([cand[0], cand[1], z_k]);
                    if d > best && hyp(cand, origin) <= reach {
                        q = cand;
                        best = d;
                    }
                    step *= 0.5;
                }
                if q != origin {
                    knees.push((best, q));
                    extra = 1;
                }
            }
            knees.sort_by(|a, b| b.0.total_cmp(&a.0));
            for &(_, xy) in knees.iter().take(4 + extra) {
                let mid = [0.5 * (tip[0] + xy[0]), 0.5 * (tip[1] + xy[1])];
                let clear = self
                    .grow
                    .clear_with_flare(xy, z_k, from_r, depth, 0.0, false)
                    .is_some()
                    && self
                        .grow
                        .clear_with_margin(
                            mid,
                            tip[2] - 0.5 * depth,
                            from_r,
                            0.5 * depth,
                            0.0,
                            false,
                            0.015,
                        )
                        .is_some();
                if !clear {
                    continue;
                }
                if let Some(d) = self.find_straight_drop([xy[0], xy[1], z_k], from_r) {
                    return Some(ShortDrop {
                        knee: Some([xy[0], xy[1], z_k]),
                        ..d
                    });
                }
            }
        }
        None
    }

    /// The first surface straight below `(xy, z_top)`, found by stepping down by the field's
    /// own distance bound: the build plate, the top of solid part material, or `Blocked` below
    /// `z_floor` or where the column runs into the part's side or meets a zero-thickness sheet
    /// of the field with no material under it (the front chassis has one 0.05 mm over the
    /// plate). A column that grazes the part this closely cannot hold a ring of beads anyway.
    fn surface_below(&self, xy: [f64; 2], z_top: f64, z_floor: f64) -> Below {
        let placed = self.grow.placed;
        let mut z = z_top;
        for _ in 0..4096 {
            if z <= 0.0 {
                return Below::Bed;
            }
            if z < z_floor {
                return Below::Blocked;
            }
            let v = placed.eval([xy[0], xy[1], z]);
            if v < 0.01 {
                // Bracket the surface with air above (`hi`) and solid below (`lo`); a step can
                // land exactly on it.
                let (mut lo, mut hi) = if v <= 0.0 {
                    (z, (z + 0.01).min(z_top))
                } else {
                    ((z - 0.06).max(0.0), z)
                };
                if placed.eval([xy[0], xy[1], lo]) > 0.0 || placed.eval([xy[0], xy[1], hi]) <= 0.0 {
                    return Below::Blocked;
                }
                for _ in 0..30 {
                    let m = 0.5 * (lo + hi);
                    if placed.eval([xy[0], xy[1], m]) <= 0.0 {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                let zs = 0.5 * (lo + hi);
                return match unit_nz(placed, [xy[0], xy[1], zs]) {
                    Some(nz) if nz > 0.0 => Below::Deck(zs, nz),
                    _ => Below::Blocked,
                };
            }
            z -= v.max(0.01);
        }
        Below::Blocked
    }

    /// [`Self::find_short_drop`] without a knee: one straight column from `tip`.
    pub(super) fn find_straight_drop(&self, tip: [f64; 3], from_r: f64) -> Option<ShortDrop> {
        let (placed, cfg, width) = (self.grow.placed, self.grow.cfg, self.grow.width);
        let max_h = self.short_drop_max_height();
        // Lean reach from the depth of the surface straight below the tip.
        let z_floor = tip[2] - max_h;
        let z_below = match self.surface_below([tip[0], tip[1]], tip[2], z_floor) {
            Below::Bed => 0.0,
            Below::Deck(z, _) => z,
            Below::Blocked => return None,
        };
        let reach = (tip[2] - z_below) * self.tan_max;
        let radii = [
            cfg.branch_radius_mm.max(cfg.tip_radius_mm),
            cfg.tip_radius_mm,
        ];
        // Feet within the lean reach, ranked by how open the straight column from there up to
        // the tip is. A column whose centre passes closer to the part than the contact gap
        // cannot hold a ring of beads around it. Only the most open few are traced down to
        // their surface and get the exact layer-by-layer check.
        let least_gap = cfg.z_contact_gap_mm.min(cfg.bottom_z_distance_mm) - 1e-6;
        let mut cands: Vec<(f64, [f64; 2])> = Vec::new();
        for (frac, dirs) in [(0.0, 1usize), (0.3, 8), (0.6, 8), (0.9, 16)] {
            for k in 0..dirs {
                let a = TAU * k as f64 / dirs as f64;
                let q = [
                    tip[0] + frac * reach * a.cos(),
                    tip[1] + frac * reach * a.sin(),
                ];
                if q[0] < self.grow.lo[0]
                    || q[0] > self.grow.hi[0]
                    || q[1] < self.grow.lo[1]
                    || q[1] > self.grow.hi[1]
                {
                    continue;
                }
                // From the first layer the column prints (over the plate, or a landing gap over
                // a part surface) up to the tip.
                let z_lo = if z_below > 0.0 {
                    z_below + cfg.bottom_z_distance_mm + 0.5 * self.lh
                } else {
                    0.5 * self.lh
                };
                let openness = [0.0, 0.5, 0.85]
                    .into_iter()
                    .map(|u| {
                        let z = z_lo + u * (tip[2] - z_lo);
                        let v = ((z - z_below) / (tip[2] - z_below)).clamp(0.0, 1.0);
                        placed.eval([q[0] + v * (tip[0] - q[0]), q[1] + v * (tip[1] - q[1]), z])
                    })
                    .fold(f64::INFINITY, f64::min);
                if openness >= least_gap {
                    cands.push((openness, q));
                }
            }
        }
        cands.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut tried = 0;
        for &(_, q) in &cands {
            if tried == 6 {
                break;
            }
            let surface = match self.surface_below(q, tip[2], z_floor) {
                Below::Blocked => continue,
                Below::Bed => None,
                Below::Deck(z, nz) => {
                    if cfg.build_plate_only || nz < self.planner_min_nz {
                        continue;
                    }
                    Some((z, nz))
                }
            };
            let z_base = surface.map_or(0.0, |(z, _)| z);
            if tip[2] - z_base > max_h
                || hyp(q, [tip[0], tip[1]]) > (tip[2] - z_base) * self.tan_max
            {
                continue;
            }
            tried += 1;
            match surface {
                None => {
                    if let Some(r_foot) = radii
                        .into_iter()
                        .find(|&r| self.bed_drop_clears([tip[0], tip[1]], tip[2], from_r, q, r))
                    {
                        return Some(ShortDrop {
                            root_xy: q,
                            root_z: 0.0,
                            landing_top_z: 0.0,
                            r_foot,
                            on_part: false,
                            knee: None,
                        });
                    }
                }
                Some((z_surf, nz)) => {
                    for r_try in radii {
                        let Some((z_min, z_max, min_nz)) = deck_footprint(
                            placed,
                            q,
                            z_surf,
                            nz,
                            r_try.max(width),
                            self.planner_min_nz,
                            self.tan_max_land,
                            tip[2],
                        ) else {
                            continue;
                        };
                        let site = PartDeckSite {
                            z_min: z_min as f32,
                            z_max: z_max as f32,
                            max_r: r_try as f32,
                            slope_penalty: (15.0 * (1.0 - min_nz)) as f32,
                        };
                        if let Some((root_xy, root_z, landing_top_z)) =
                            self.landing_clears([tip[0], tip[1]], tip[2], from_r, q, site, r_try)
                        {
                            return Some(ShortDrop {
                                root_xy,
                                root_z,
                                landing_top_z,
                                r_foot: r_try,
                                on_part: true,
                                knee: None,
                            });
                        }
                    }
                }
            }
        }
        None
    }

    /// Whether a column from `(from_xy, from_z)` down to the build plate at `q`, tapering from
    /// `r_foot` to `from_r` and flared near the plate as the slicer will flare it, keeps an
    /// anchored octagon of beads clear of the part on every layer.
    fn bed_drop_clears(
        &self,
        from_xy: [f64; 2],
        from_z: f64,
        from_r: f64,
        q: [f64; 2],
        r_foot: f64,
    ) -> bool {
        let (placed, cfg, width, lh) = (self.grow.placed, self.grow.cfg, self.grow.width, self.lh);
        let n_layers = (from_z / lh + 1e-6).floor() as usize;
        if n_layers == 0 || hyp(q, from_xy) > from_z * self.tan_max + 1e-9 {
            return false;
        }
        let mut active = [true; 8];
        for li in 0..n_layers {
            let z_top = (li + 1) as f64 * lh;
            let z_mid = z_top - 0.5 * lh;
            let u = (z_mid / from_z).clamp(0.0, 1.0);
            let px = q[0] + u * (from_xy[0] - q[0]);
            let py = q[1] + u * (from_xy[1] - q[1]);
            let r_here = cfg.flared(r_foot + u * (from_r - r_foot), z_mid);
            let obs_need = r_here + 0.5 * width + 0.05;
            if self
                .grow
                .designed_obstacles
                .iter()
                .any(|obs| obs.eval([px, py, z_mid]) < obs_need)
            {
                return false;
            }
            let outer_r = (r_here - 0.5 * width).max(0.5 * width);
            let (next, count) = advance_foot_layer(
                placed,
                self.rule,
                cfg,
                px,
                py,
                outer_r,
                z_top,
                lh,
                width,
                self.planner_min_nz,
                false,
                None,
                active,
            );
            if count < 2 {
                return false;
            }
            active = next;
        }
        active.iter().filter(|&&c| c).count() >= 3
    }
}

impl LandingCtx<'_> {
    /// Shared direct part-surface landing search (flat, sloped, or curved upward-facing surfaces)
    /// used by both `tip_has_route` and branch growth so any tip certified for part landing is
    /// guaranteed to find the exact same landing route.
    pub(super) fn find_direct_deck_landing(
        &self,
        from_xy: [f64; 2],
        from_z: f64,
        base_lvl: usize,
        r_pref: f64,
    ) -> Option<([f64; 2], f64, f64, f64)> {
        let cfg = self.grow.cfg;
        if cfg.build_plate_only || base_lvl == 0 {
            return None;
        }
        let try_at = |q: [f64; 2], site: PartDeckSite| {
            let r_hi = r_pref.min(f64::from(site.max_r)).max(cfg.tip_radius_mm);
            let first = if (r_hi - cfg.tip_radius_mm).abs() > 1e-4 {
                r_hi
            } else {
                cfg.tip_radius_mm
            };
            self.try_land_radii(from_xy, from_z, r_pref, q, site, [first, cfg.tip_radius_mm])
        };
        if let Some(site) = self.guide.deck_at(base_lvl + 1, from_xy)
            && !self.guide.at(base_lvl, from_xy).is_finite()
            && let Some(hit) = try_at(from_xy, site)
        {
            return Some(hit);
        }
        for dl in 0..=4usize {
            let Some(dlvl) = (base_lvl + 1).checked_sub(dl) else {
                break;
            };
            if dlvl == 0 {
                break;
            }
            let z_cand = dlvl as f64 * self.dz;
            let drop_z = (from_z - z_cand).max(0.0);
            if drop_z
                > self.bottom_zone_max_above / self.planner_min_nz
                    + cfg.interface_height_mm
                    + 2.5 * self.dz
            {
                break;
            }
            let r_reach =
                ((drop_z + self.bottom_zone_max_above + 0.5 * self.dz) * self.tan_max).min(3.5);
            for frac in [0.0, 0.25, 0.5, 0.7, 0.88, 1.0] {
                let dirs = if frac == 0.0 { 1 } else { 16 };
                for k in 0..dirs {
                    let q = if frac == 0.0 {
                        from_xy
                    } else {
                        let a = TAU * k as f64 / dirs as f64;
                        let step = frac * r_reach;
                        [from_xy[0] + step * a.cos(), from_xy[1] + step * a.sin()]
                    };
                    if let Some(site) = self.guide.deck_at(dlvl, q) {
                        let land_max = (from_z
                            - (f64::from(site.z_min) + cfg.bottom_z_distance_mm))
                            * self.tan_max;
                        let d_q = hyp(q, from_xy);
                        let q_try = if land_max > 0.0 && d_q > land_max {
                            let s = 0.98 * land_max / d_q;
                            [
                                from_xy[0] + s * (q[0] - from_xy[0]),
                                from_xy[1] + s * (q[1] - from_xy[1]),
                            ]
                        } else {
                            q
                        };
                        if let Some(hit) = try_at(q_try, site) {
                            return Some(hit);
                        }
                    }
                }
            }
        }
        None
    }

    /// Real guide-reachability check for a settled tip: steps down through the overhang roof's
    /// clearance shadow (`z_roof - z < min_part_clearance + 0.15`, where `free[lvl]` is naturally
    /// false directly beneath a flat roof) and verifies the tip reaches a finite `guide` cell with
    /// full trunk clearance, OR lands cleanly on a verified flat part deck.
    fn tip_has_route(&self, tip: [f64; 3]) -> bool {
        let (placed, cfg) = (self.grow.placed, self.grow.cfg);
        let roof_z = tip[2] + cfg.z_contact_gap_mm;
        let roof_shadow = cfg.min_part_clearance_mm + 0.15;
        let lvl_below = ((tip[2] - 0.25 * self.dz).max(0.0) / self.dz).floor() as usize;
        let max_shadow_steps = ((roof_shadow / self.dz).ceil() as usize + 1).max(2);

        let mut frontier: Vec<([f64; 2], f64)> = vec![([tip[0], tip[1]], tip[2])];
        for step_idx in 0..max_shadow_steps {
            let Some(lvl) = lvl_below.checked_sub(step_idx) else {
                break;
            };
            let z_l = lvl as f64 * self.dz;
            let in_roof_shadow = lvl > 0 && (roof_z - z_l) < roof_shadow;
            let mut next_best: Option<(f64, [f64; 2])> = None;

            for &(cur_xy, cur_z) in &frontier {
                let rise = (cur_z - z_l).max(0.0);
                let reach = rise * self.tan_max;
                let depth = tip[2] - z_l;
                for k in 0..=16usize {
                    let q = if k == 0 {
                        cur_xy
                    } else {
                        let a = TAU * (k - 1) as f64 / 16.0;
                        let step = if k <= 8 { reach } else { 0.5 * reach };
                        [cur_xy[0] + step * a.cos(), cur_xy[1] + step * a.sin()]
                    };
                    let cost_q = f64::from(self.guide.at(lvl, q));
                    if cost_q.is_finite() {
                        let is_part = cost_q >= f64::from(PART_LANDING_PENALTY_MM) - 1.0;
                        let use_flare = !is_part && (lvl == 0 || z_l < cfg.flare_height_mm);
                        if let Some(xy) = self.grow.clear_with_flare(
                            q,
                            z_l,
                            cfg.tip_radius_mm,
                            depth,
                            reach,
                            use_flare,
                        ) && hyp(xy, cur_xy) <= reach + 1e-6
                            && self.guide.at(lvl, xy).is_finite()
                        {
                            // If this finite cell is a part-deck landing cell, verify
                            // `landing_clears` before certifying so tips cannot walk into an
                            // un-landable fillet shoulder cell.
                            if is_part && self.guide.deck_at(lvl, xy).is_some() {
                                if self
                                    .find_direct_deck_landing(cur_xy, cur_z, lvl, cfg.tip_radius_mm)
                                    .is_some()
                                    || (lvl > 0
                                        && self
                                            .find_direct_deck_landing(
                                                xy,
                                                z_l,
                                                lvl - 1,
                                                cfg.tip_radius_mm,
                                            )
                                            .is_some())
                                {
                                    return true;
                                }
                            } else {
                                return true;
                            }
                        }
                    } else if in_roof_shadow {
                        let use_flare = z_l < cfg.flare_height_mm;
                        if let Some(xy) = self.grow.clear_with_flare(
                            q,
                            z_l,
                            cfg.tip_radius_mm,
                            depth,
                            reach,
                            use_flare,
                        ) && hyp(xy, cur_xy) <= reach + 1e-6
                        {
                            // Prefer the candidate with the most open space one level below
                            // (steers out of tight curved-fillet creases toward open air).
                            let clearance_below =
                                placed.eval([xy[0], xy[1], (z_l - self.dz).max(0.1)]);
                            if next_best.is_none_or(|(bc, _)| clearance_below > bc) {
                                next_best = Some((clearance_below, xy));
                            }
                        }
                    }
                }
            }
            if !in_roof_shadow {
                break;
            }
            if let Some((_, best_xy)) = next_best {
                frontier.clear();
                frontier.push((best_xy, z_l));
            } else {
                break;
            }
        }
        self.find_direct_deck_landing([tip[0], tip[1]], tip[2], lvl_below, cfg.tip_radius_mm)
            .is_some()
    }

    /// Whether the pad printed under `tip` touches the underside of target `t`, by the rule the
    /// verifier applies: a point of the pad within two sample pitches of `t` has the surface
    /// right above it run unbroken into `t`'s, and `t` sits no higher above it than the contact
    /// gap, a layer and its slope's rise across the pad. Settling and steering can carry a tip under a neighbouring surface or well below
    /// `t`; such a tip supports something, but not `t`.
    fn pad_covers(&self, tip: [f64; 3], t: &SupportTarget, index: &TargetIndex) -> bool {
        let (placed, cfg, lh, width) = (self.grow.placed, self.grow.cfg, self.lh, self.grow.width);
        let p = t.point_mm;
        let pad_z = (tip[2] / lh + 1e-6).floor() * lh;
        let contact_reach = cfg.z_contact_gap_mm + lh + cfg.tip_radius_mm + 0.05;
        let (z_lo, min_gap) = if cfg.is_zero_gap_top() {
            ((pad_z - 0.01).max(0.0), -CLEARANCE_TOL_MM)
        } else {
            (pad_z, 0.0)
        };
        let gap = p[2] - pad_z;
        if gap < min_gap {
            return false;
        }
        let rise = (90.0 - t.angle_deg).to_radians().tan().min(1.0);
        let cover_r = cfg.tip_spacing_mm + cfg.tip_radius_mm;
        // The pad's own bead points: its centre, its outer ring and one ring between. The outer
        // ring is taken 0.1 mm in, since the printed ring's vertices need not fall on the very
        // point closest to `t`.
        let outer = (cfg.tip_radius_mm - 0.5 * width).max(0.0);
        let mut samples = vec![[tip[0], tip[1]]];
        for rho in [0.5 * outer, (outer - 0.1).max(0.0)] {
            for i in 0..8 {
                let a = TAU * i as f64 / 8.0;
                samples.push([tip[0] + rho * a.cos(), tip[1] + rho * a.sin()]);
            }
        }
        samples.into_iter().any(|q| {
            let d = hyp(q, [p[0], p[1]]);
            if d > cover_r
                || gap > cfg.z_contact_gap_mm + lh + (d + cfg.tip_radius_mm) * rise + 0.05
            {
                return false;
            }
            if !self.rule.bead_clears(placed, q, q, pad_z, lh, width) {
                return false;
            }
            let Some((a, b, _)) = column_crossings(placed, q[0], q[1], z_lo, pad_z + contact_reach)
                .into_iter()
                .find(|c| c.2)
            else {
                return false;
            };
            index.region_of(
                [q[0], q[1], 0.5 * (a + b)],
                placed,
                2.0 * cfg.target_sample_mm,
            ) == Some(t.region)
        })
    }

    /// How a settled tip reaches its anchor: `Some(None)` by growing a branch, `Some(Some(drop))`
    /// by a straight column onto the surface right below, `None` when neither works.
    fn route(&self, tip: [f64; 3]) -> Option<Option<ShortDrop>> {
        if self.tip_has_route(tip) {
            Some(None)
        } else {
            self.find_short_drop(tip, self.grow.cfg.tip_radius_mm)
                .map(Some)
        }
    }

    /// A contact for `target` when the tip settled right under it has no route: the nearest
    /// routable tip on the same underside within pad reach, else a clear tip face on a small
    /// grid right under it, else a tip slid under the slightly higher roof beside a ledge too
    /// narrow for it.
    fn fallback_tip(
        &self,
        target: &SupportTarget,
        index: &TargetIndex,
    ) -> Option<([f64; 3], Option<ShortDrop>)> {
        let (placed, cfg) = (self.grow.placed, self.grow.cfg);
        let p = target.point_mm;
        // A tip in a tight curved-fillet crease or beside a designed fin: search nearby points
        // on the same connected underside, nearest ring first.
        let max_steer_r = cfg.tip_spacing_mm + 0.8 * cfg.tip_radius_mm;
        for frac in [0.3, 0.6, 0.85, 1.0, 1.1] {
            let rad = (frac * cfg.tip_spacing_mm).min(max_steer_r);
            let nearest = (0..16)
                .into_par_iter()
                .filter_map(|dir| {
                    let a = TAU * dir as f64 / 16.0;
                    let (cx, cy) = (p[0] + rad * a.cos(), p[1] + rad * a.sin());
                    let (za, zb, _) =
                        column_crossings(placed, cx, cy, (p[2] - 1.5).max(self.lh), p[2] + 1.5)
                            .into_iter()
                            .find(|cr| cr.2)?;
                    let surf = [cx, cy, 0.5 * (za + zb)];
                    if !underside_joins(placed, surf, p) {
                        return None;
                    }
                    let t = self.settle_tip(surf)?;
                    let d = hyp([t[0], t[1]], [p[0], p[1]]);
                    (d <= max_steer_r && self.pad_covers(t, target, index) && self.tip_has_route(t))
                        .then_some((d, t))
                })
                .collect::<Vec<_>>()
                .into_iter()
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, t)) = nearest {
                return Some((t, None));
            }
        }
        // Settling follows the field away from the nearest wall, which can carry a tip off a
        // narrow face between a slope and a wall. Try tip faces right under the target's own
        // underside on a small grid instead, nearest and highest first.
        let mut faces: Vec<(f64, [f64; 3])> = Vec::new();
        for (rho, dirs) in [(0.0, 1usize), (0.3, 8), (0.6, 12), (0.9, 12)] {
            for k in 0..dirs {
                let a = TAU * k as f64 / dirs as f64;
                let xy = [p[0] + rho * a.cos(), p[1] + rho * a.sin()];
                let Some((za, zb, _)) =
                    column_crossings(placed, xy[0], xy[1], (p[2] - 1.5).max(self.lh), p[2] + 1.0)
                        .into_iter()
                        .find(|c| c.2)
                else {
                    continue;
                };
                let roof = 0.5 * (za + zb);
                // Route from a printable layer top. On a leaning branch, starting between
                // layers shifts the last ring sideways and can miss a narrow underside.
                // Search down through the full depth a pad can reach under this roof.
                let top = ((roof - cfg.z_contact_gap_mm) / self.lh).floor() as usize;
                let reach = cfg.z_contact_gap_mm + self.lh + cfg.tip_radius_mm + 0.05;
                for layer in (1..=top).rev() {
                    let z = layer as f64 * self.lh;
                    if roof - z > reach {
                        break;
                    }
                    if self.face_shortfall(xy, z).0 <= 0.0 {
                        faces.push((rho + 0.5 * (p[2] - z), [xy[0], xy[1], z]));
                        break;
                    }
                }
            }
        }
        faces.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(_, t) in faces.iter().take(8) {
            if self.pad_covers(t, target, index)
                && let Some(drop) = self.route(t)
            {
                return Some((t, drop));
            }
        }
        let t = self
            .settle_tip_under(p, self.lh + 0.05)
            .filter(|&t| self.pad_covers(t, target, index))?;
        self.route(t).map(|drop| (t, drop))
    }

    /// Select settled, routable contact tips covering `tree_targets`, returning
    /// `(contacts, passed_over_targets)`. A contact carries its [`ShortDrop`] when it lands by a
    /// straight column instead of a branch.
    pub(super) fn select_contact_tips(
        &self,
        tree_targets: &[SupportTarget],
    ) -> (Vec<([f64; 3], Option<ShortDrop>)>, Vec<([f64; 3], usize)>) {
        let (placed, cfg) = (self.grow.placed, self.grow.cfg);
        // Contact tips: highest Z band first, and within each Z band prefer targets with the most
        // open clearance below (away from curved fillets, walls, and designed obstacles) so open
        // routable tips are chosen before tight fillet creases.
        let tip_clearance_score: Vec<f64> = tree_targets
            .par_iter()
            .map(|t| {
                let p = t.point_mm;
                let z_probe = (p[2] - cfg.interface_height_mm).max(0.1);
                let mut d = placed.eval([p[0], p[1], z_probe]);
                for obs in self.grow.designed_obstacles {
                    d = d.min(obs.eval([p[0], p[1], p[2] - cfg.z_contact_gap_mm]));
                }
                d
            })
            .collect();
        let mut order: Vec<usize> = (0..tree_targets.len()).collect();
        order.sort_by(|&a, &b| {
            let (pa, pb) = (tree_targets[a].point_mm, tree_targets[b].point_mm);
            let za = (pa[2] / (2.0 * self.lh)).round() as i64;
            let zb = (pb[2] / (2.0 * self.lh)).round() as i64;
            zb.cmp(&za)
                .then(tip_clearance_score[b].total_cmp(&tip_clearance_score[a]))
                .then(pb[2].total_cmp(&pa[2]))
                .then(pa[0].total_cmp(&pb[0]))
                .then(pa[1].total_cmp(&pb[1]))
        });
        let near = |a: [f64; 3], b: [f64; 3]| {
            let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
            dx * dx + dy * dy + dz * dz < cfg.tip_spacing_mm * cfg.tip_spacing_mm
        };
        // Settling a target does not depend on the tips chosen before it, so settle every target
        // at once; the greedy pass below only reads the results.
        let direct: Vec<Option<[f64; 3]>> = tree_targets
            .par_iter()
            .map(|t| self.settle_tip(t.point_mm))
            .collect();
        let index = TargetIndex::new(tree_targets);
        let mut contacts: Vec<([f64; 3], Option<ShortDrop>)> = Vec::new();
        // Each chosen tip with the height of the target it was chosen for and that target's region.
        let mut chosen: Vec<([f64; 3], f64, usize)> = Vec::new();
        let mut passed_over: Vec<([f64; 3], usize)> = Vec::new();
        // Targets whose own tip has no route fall back to a wider search. Its outcome does not
        // depend on earlier choices either, so it runs with the routing below.
        // A tip chosen nearby on the same underside covers a target only if its pad also sits
        // close enough under it: a pad on the flank of an arch is too low for the flat crown.
        let outer = (cfg.tip_radius_mm - 0.5 * self.grow.width).max(0.0);
        let if_layers = cfg.interface_layers.max(1);
        let min_gap = if cfg.is_zero_gap_top() {
            -CLEARANCE_TOL_MM
        } else {
            0.0
        };
        let covered = |chosen: &[([f64; 3], f64, usize)], k: usize| {
            let t = &tree_targets[k];
            let p = t.point_mm;
            let rise = (90.0 - t.angle_deg).to_radians().tan().min(1.0);
            chosen.iter().any(|&(tip, z_chosen, r)| {
                let pad_z = (tip[2] / self.lh + 1e-6).floor() * self.lh;
                // On positive-gap supports the `interface_layers` stack down to `pad_z_low`
                // shares the contact zone; on zero-gap supports strict XY wall trimming confines
                // contact reliably to the top layer `pad_z`.
                let pad_z_low = if cfg.is_zero_gap_top() {
                    pad_z
                } else {
                    (pad_z - (if_layers - 1) as f64 * self.lh).max(0.0)
                };
                let d = (hyp([tip[0], tip[1]], [p[0], p[1]]) - outer).max(0.0);
                r == t.region
                    && near(p, [tip[0], tip[1], z_chosen])
                    && p[2] - pad_z_low >= min_gap
                    && p[2] - pad_z
                        <= cfg.z_contact_gap_mm + self.lh + (d + cfg.tip_radius_mm) * rise + 0.05
            })
        };
        // A wide search that keeps failing means the space under the part is closed (the front
        // chassis has a zero-thickness sheet of its field over the plate under 5100 mm2 of
        // pockets). Past 1% of the targets, the remaining ones without a route of their own are
        // reported at once instead of searched one by one: the part is refused either way.
        // The budget is checked once per 256 targets of the order.
        let fallback_budget = (tree_targets.len() / 100).max(200);
        let mut failed_fallbacks = 0usize;
        // Routing a target is as independent as settling it, but only a target no earlier tip
        // covers is ever routed, and most are covered (the aerospace pod's 3306 targets need 224
        // tips). So route the next few targets still uncovered at once, rather than all up front.
        let batch = 4 * rayon::current_num_threads();
        for chunk in order.chunks(256) {
            let searching = failed_fallbacks < fallback_budget;
            let mut rest = chunk;
            while !rest.is_empty() {
                // The skipped targets are covered already, and stay covered: `chosen` only grows.
                let mut picked = Vec::with_capacity(batch);
                let mut taken = 0;
                for &k in rest {
                    taken += 1;
                    if !covered(&chosen, k) {
                        picked.push(k);
                        if picked.len() == batch {
                            break;
                        }
                    }
                }
                rest = &rest[taken..];
                type Routed = (Option<Option<ShortDrop>>, Option<([f64; 3], Option<ShortDrop>)>);
                let routed: Vec<Routed> = picked
                    .par_iter()
                    .map(|&k| {
                        let target = &tree_targets[k];
                        let route = direct[k]
                            .filter(|&t| self.pad_covers(t, target, &index))
                            .and_then(|t| self.route(t));
                        let fallback = if searching && route.is_none() {
                            self.fallback_tip(target, &index)
                        } else {
                            None
                        };
                        (route, fallback)
                    })
                    .collect();
                for (&k, (route, fallback)) in picked.iter().zip(routed) {
                    let (p, region) = (tree_targets[k].point_mm, tree_targets[k].region);
                    if covered(&chosen, k) {
                        continue;
                    }
                    let chosen_tip = match (direct[k], route) {
                        (Some(t), Some(drop)) => Some((t, drop)),
                        _ => fallback,
                    };
                    let Some((tip, drop)) = chosen_tip else {
                        failed_fallbacks += 1;
                        passed_over.push((p, region));
                        continue;
                    };
                    chosen.push((tip, p[2], region));
                    contacts.push((tip, drop));
                }
            }
        }
        (contacts, passed_over)
    }
}

/// Targets binned on a 1 mm grid, to find which region a pad point is credited to.
struct TargetIndex<'a> {
    targets: &'a [SupportTarget],
    cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
}

impl<'a> TargetIndex<'a> {
    fn new(targets: &'a [SupportTarget]) -> Self {
        let mut cells: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
        for (i, t) in targets.iter().enumerate() {
            cells
                .entry((t.point_mm[0].floor() as i64, t.point_mm[1].floor() as i64))
                .or_default()
                .push(i);
        }
        Self { targets, cells }
    }

    /// The region a pad point under `surface` is credited to, as `evaluate_target_coverage`
    /// credits it: that of the nearest of the eight closest targets within `claim_r` whose
    /// underside `surface` joins.
    fn region_of(
        &self,
        surface: [f64; 3],
        placed: &crate::sdf::SdfField,
        claim_r: f64,
    ) -> Option<usize> {
        let (ci, cj) = (surface[0].floor() as i64, surface[1].floor() as i64);
        let reach = claim_r.ceil() as i64;
        let mut near: Vec<(f64, usize)> = (cj - reach..=cj + reach)
            .flat_map(|j| (ci - reach..=ci + reach).map(move |i| (i, j)))
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
            .map(|&i| {
                let t = self.targets[i].point_mm;
                (hyp([t[0], t[1]], [surface[0], surface[1]]), i)
            })
            .filter(|&(d, _)| d <= claim_r)
            .collect();
        near.sort_by(|x, y| x.0.total_cmp(&y.0));
        near.iter()
            .take(8)
            .find(|&&(_, i)| underside_joins(placed, surface, self.targets[i].point_mm))
            .map(|&(_, i)| self.targets[i].region)
    }
}
