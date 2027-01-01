use super::slice::{SliceEval, SliceVerifyField};
use super::topology::{BoundaryHit, LayerTopoCache, classify_boundary_hit, hole_loop_through};

#[derive(Clone, Copy)]
pub(super) struct HoleError {
    pub requested: f64,
    pub constrained: f64,
}

impl HoleError {
    fn unclamped(error: f64) -> Self {
        Self {
            requested: error,
            constrained: error,
        }
    }
}

/// Output of the read-only, fully parallel ray-probe phase of hole verification.
#[derive(Clone)]
pub(super) enum HoleProbe {
    Done(HoleError),
    NeedsTopo {
        p: [f64; 2],
        val_p: f64,
        best_a: f64,
        d_hole: f64,
        bead_offset: f64,
        outer_wall_offset: f64,
        /// Boundary hits `(angle, distance)`, sorted by ascending distance.
        hits: Vec<(f64, f64)>,
    },
}

/// Phase 1 of hole verification (read-only on `slice`, runs across all cores for every sample):
/// finds exact nearest air `d_hole` and collects all ray hits within `probe_r`.
pub(super) fn probe_hole_rays(
    slice: &SliceVerifyField<'_>,
    p: [f64; 2],
    n_out: [f64; 2],
    bead_offset: f64,
    outer_wall_offset: f64,
) -> HoleProbe {
    let val_p = slice.eval(p);
    if val_p > 0.0 {
        return HoleProbe::Done(HoleError::unclamped(val_p + bead_offset));
    }
    if bead_offset < outer_wall_offset {
        return HoleProbe::Done(HoleError::unclamped(exact_horizontal_offset_error(
            slice,
            p,
            n_out,
            bead_offset,
        )));
    }
    let compensated = bead_offset > outer_wall_offset;
    let wall_width = 2.0 * outer_wall_offset;
    let outer_clear = outer_wall_offset + wall_width;
    let probe_r = outer_clear.max(bead_offset + wall_width) + 0.08;
    let pad_r = probe_r + 1e-4;
    let local = slice.narrow_box([p[0] - pad_r, p[1] - pad_r], [p[0] + pad_r, p[1] + pad_r]);
    let a0 = n_out[1].atan2(n_out[0]);
    let d_n = ray_distance_to_air_from(&local, p, val_p, n_out, probe_r);
    let mut best_d = d_n;
    let mut best_a = a0;
    let mut hits: Vec<(f64, f64)> = if compensated {
        Vec::with_capacity(24)
    } else {
        Vec::new()
    };
    for k in 0..36 {
        let ang = a0 + (k as f64) * 10.0_f64.to_radians();
        let dir = [ang.cos(), ang.sin()];
        let max_t = if compensated { probe_r } else { best_d };
        let d = ray_distance_to_air_from(&local, p, val_p, dir, max_t);
        if d < best_d {
            best_d = d;
            best_a = ang;
        }
        if compensated && d < probe_r - 1e-3 {
            hits.push((ang, d));
        }
    }
    // Refine exact nearest boundary distance `d_hole` locally around `best_a`.
    let mut step = 5.0_f64.to_radians();
    for _ in 0..6 {
        let dl = ray_distance_to_air_from(
            &local,
            p,
            val_p,
            [(best_a - step).cos(), (best_a - step).sin()],
            best_d,
        );
        let dr = ray_distance_to_air_from(
            &local,
            p,
            val_p,
            [(best_a + step).cos(), (best_a + step).sin()],
            best_d,
        );
        if dl < best_d && dl <= dr {
            best_d = dl;
            best_a -= step;
        } else if dr < best_d {
            best_d = dr;
            best_a += step;
        }
        step *= 0.5;
    }
    if best_d > bead_offset + 0.005
        && let Some((distance, angle)) = closer_air(&local, p, best_d)
    {
        best_d = distance;
        best_a = angle;
        if compensated {
            hits.push((angle, distance));
        }
    }
    let d_hole = best_d;
    // Without compensation F = max(a, min(a, ...)) = a.
    if !compensated {
        return HoleProbe::Done(HoleError::unclamped((bead_offset - d_hole).abs()));
    }
    hits.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    HoleProbe::NeedsTopo {
        p,
        val_p,
        best_a,
        d_hole,
        bead_offset,
        outer_wall_offset,
        hits,
    }
}

/// Phase 2 of hole verification (per-layer with `LayerTopoCache`): classifies only the
/// boundary hits that can actually constrain the compensated hole offset.
pub(super) fn finish_hole_offset_error(
    slice: &SliceVerifyField<'_>,
    cache: &mut LayerTopoCache,
    probe: HoleProbe,
) -> HoleError {
    let HoleProbe::NeedsTopo {
        p,
        val_p,
        best_a,
        d_hole,
        bead_offset,
        outer_wall_offset,
        hits,
    } = probe
    else {
        let HoleProbe::Done(err) = probe else {
            unreachable!()
        };
        return err;
    };

    let wall_width = 2.0 * outer_wall_offset;
    let outer_clear = outer_wall_offset + wall_width;
    // Any hit farther than both caps (including generous margin for +-5 deg refinement) cannot
    // tighten `b_val` below `bead_offset - d_hole`.
    let target_b = bead_offset - d_hole;
    let outer_useful = outer_clear + target_b + 0.08;
    let sib_useful = d_hole + wall_width + 2.0 * target_b + 0.12;
    let max_useful = outer_useful.max(sib_useful);

    // Resolve the primary hole loop first. If `best_a` lands on a corner graze before the loop is
    // in `cache`, classify the nearest hits around `p` so `hole_loop_through` sees the traced loop.
    let mut min_outer = f64::INFINITY;
    let mut min_outer_a = 0.0f64;
    let mut min_sib = f64::INFINITY;
    let mut min_sib_a = 0.0f64;

    let mut primary =
        match classify_boundary_hit(slice, cache, p, [best_a.cos(), best_a.sin()], d_hole) {
            BoundaryHit::Hole(id) => Some(Some(id)),
            BoundaryHit::Outer => Some(None),
            BoundaryHit::Graze => {
                let b = [p[0] + d_hole * best_a.cos(), p[1] + d_hole * best_a.sin()];
                hole_loop_through(cache, b).map(Some)
            }
        };

    let mut hole_hits: Vec<(f64, f64, usize)> = Vec::new();
    let mut classified_all_needed = true;
    for &(ang, d) in &hits {
        if primary.is_some() {
            let need_outer = d < min_outer && d <= outer_useful;
            let need_sib = d < min_sib && d <= sib_useful;
            if !need_outer && !need_sib {
                if d >= min_outer.min(outer_useful) && d >= min_sib.min(sib_useful)
                    || d > max_useful
                {
                    break;
                }
                continue;
            }
        }
        let dir = [ang.cos(), ang.sin()];
        match classify_boundary_hit(slice, cache, p, dir, d) {
            BoundaryHit::Outer => {
                if d < min_outer {
                    min_outer = d;
                    min_outer_a = ang;
                }
            }
            BoundaryHit::Hole(loop_id) => {
                if let Some(prim) = primary {
                    if prim != Some(loop_id) && d < min_sib {
                        min_sib = d;
                        min_sib_a = ang;
                    }
                } else {
                    hole_hits.push((ang, d, loop_id));
                    let b = [p[0] + d_hole * best_a.cos(), p[1] + d_hole * best_a.sin()];
                    if let Some(id) = hole_loop_through(cache, b) {
                        primary = Some(Some(id));
                        for &(ha, hd, hid) in &hole_hits {
                            if id != hid && hd < min_sib {
                                min_sib = hd;
                                min_sib_a = ha;
                            }
                        }
                        hole_hits.clear();
                    }
                }
            }
            BoundaryHit::Graze => {}
        }
        if primary.is_none() && d > max_useful {
            classified_all_needed = false;
        }
    }

    let primary_id = match primary {
        Some(p_id) => p_id,
        None => {
            let _ = classified_all_needed;
            let mut p_id = if hole_hits.is_empty() {
                None
            } else {
                nearest_hole_loop(slice, cache, p, val_p, best_a, d_hole)
            };
            // Still unknown where the nearest air is a needle tip past the end of its own
            // hole's trace, with only grazes beside it. A hit a straight run of air joins to the
            // tip is on the tip's hole: the hole's own wall, not a neighbour's.
            if p_id.is_none()
                && let Some(tip) = air_past(slice, p, best_a, d_hole)
            {
                p_id = hole_hits
                    .iter()
                    .find(|&&(ang, d, _)| {
                        air_past(slice, p, ang, d).is_some_and(|q| air_between(slice, tip, q))
                    })
                    .map(|&(_, _, loop_id)| loop_id);
            }
            for &(ang, d, loop_id) in &hole_hits {
                if p_id != Some(loop_id) && d < min_sib {
                    min_sib = d;
                    min_sib_a = ang;
                }
            }
            p_id
        }
    };

    if min_outer.is_finite() {
        let mut s = 5.0_f64.to_radians();
        for _ in 0..4 {
            for sign in [-1.0, 1.0] {
                let a = min_outer_a + sign * s;
                let dir = [a.cos(), a.sin()];
                let d = ray_distance_to_air_from(slice, p, val_p, dir, min_outer);
                if d < min_outer
                    && matches!(
                        classify_boundary_hit(slice, cache, p, dir, d),
                        BoundaryHit::Outer
                    )
                {
                    min_outer = d;
                    min_outer_a = a;
                }
            }
            s *= 0.5;
        }
    }

    if min_sib.is_finite() {
        let mut s = 5.0_f64.to_radians();
        for _ in 0..4 {
            for sign in [-1.0, 1.0] {
                let a = min_sib_a + sign * s;
                let dir = [a.cos(), a.sin()];
                let d = ray_distance_to_air_from(slice, p, val_p, dir, min_sib);
                if d < min_sib
                    && let BoundaryHit::Hole(id) = classify_boundary_hit(slice, cache, p, dir, d)
                    && primary_id != Some(id)
                {
                    min_sib = d;
                    min_sib_a = a;
                }
            }
            s *= 0.5;
        }
    }

    let a_val = outer_wall_offset - d_hole;
    let b_val = (bead_offset - d_hole)
        .min(min_outer - outer_clear)
        .min(0.5 * (min_sib - d_hole - wall_width));
    HoleError {
        requested: (bead_offset - d_hole).abs(),
        constrained: a_val.max(b_val).abs(),
    }
}

#[cfg(test)]
pub(super) fn exact_hole_offset_error(
    slice: &SliceVerifyField<'_>,
    cache: &mut LayerTopoCache,
    p: [f64; 2],
    n_out: [f64; 2],
    bead_offset: f64,
    outer_wall_offset: f64,
) -> HoleError {
    let probe = probe_hole_rays(slice, p, n_out, bead_offset, outer_wall_offset);
    finish_hole_offset_error(slice, cache, probe)
}

/// The hole loop holding the boundary point nearest `p` (at `d_hole` along angle `a`), or `None`
/// when that point is on the exterior.
fn nearest_hole_loop(
    slice: &SliceVerifyField<'_>,
    cache: &mut LayerTopoCache,
    p: [f64; 2],
    val_p: f64,
    a: f64,
    d_hole: f64,
) -> Option<usize> {
    let dir = [a.cos(), a.sin()];
    match classify_boundary_hit(slice, cache, p, dir, d_hole) {
        BoundaryHit::Hole(id) => return Some(id),
        BoundaryHit::Outer => return None,
        BoundaryHit::Graze => {}
    }
    let b = [p[0] + d_hole * dir[0], p[1] + d_hole * dir[1]];
    if let Some(id) = hole_loop_through(cache, b) {
        return Some(id);
    }
    // A tip thinner than the traces' cells: no traced loop reaches it, so look a little to
    // either side, where the air is wide enough to trace.
    let max_t = d_hole + 0.2;
    for deg in [1.0, 2.0, 4.0, 8.0, 16.0] {
        for sign in [-1.0, 1.0] {
            let ang = a + sign * f64::to_radians(deg);
            let dir = [ang.cos(), ang.sin()];
            let d = ray_distance_to_air_from(slice, p, val_p, dir, max_t);
            if d >= max_t {
                continue;
            }
            if let BoundaryHit::Hole(id) = classify_boundary_hit(slice, cache, p, dir, d) {
                return Some(id);
            }
        }
    }
    None
}

/// Independently measure `|dist_2d(p, ∂S(z_s)) - bead_offset|` directly against Ink's
/// exact 3D SDF using the exact definition of 2D Euclidean distance to the solid/air boundary
/// `{ f_3d(x, y, z_s) > 0 }`.
pub(super) fn exact_horizontal_offset_error(
    slice: &SliceVerifyField<'_>,
    p: [f64; 2],
    n_out: [f64; 2],
    bead_offset: f64,
) -> f64 {
    // 1. Centerline must lie inside solid (`f_3d(p, z_s) <= 0`).
    let val_p = slice.eval(p);
    if val_p > 0.0 {
        return val_p + bead_offset;
    }

    // 2. Fast exact ray-to-air along the segment's outward normal `n_out`.
    let d_normal = ray_distance_to_air_from(slice, p, val_p, n_out, 2.5 * bead_offset);
    if (d_normal - bead_offset).abs() <= 0.005 {
        // Sound 2D horizontal Lipschitz certificate: if `(-val_p) / lip_xy >= bead_offset - 0.005`,
        // no air point in any 360-deg direction can lie closer than `bead_offset - 0.005`.
        if slice.lip_xy.is_finite()
            && slice.lip_xy > 0.0
            && (-val_p) / slice.lip_xy >= bead_offset - 0.005
        {
            return (d_normal - bead_offset).abs();
        }
        // Also verify no closer air exists at +-45 deg (catches points accidentally too close to another wall).
        let a0 = n_out[1].atan2(n_out[0]);
        let d_min_check = d_normal
            .min(ray_distance_to_air_from(
                slice,
                p,
                val_p,
                [(a0 + 0.7).cos(), (a0 + 0.7).sin()],
                bead_offset,
            ))
            .min(ray_distance_to_air_from(
                slice,
                p,
                val_p,
                [(a0 - 0.7).cos(), (a0 - 0.7).sin()],
                bead_offset,
            ));
        if d_min_check >= bead_offset - 0.005 {
            return (d_normal - bead_offset).abs();
        }
    }

    // 3. Full 360-degree nearest-boundary distance (handles concave fillets & rib junctions
    // where the nearest reflex corner can lie up to 90+ deg off the chord normal).
    let a0 = n_out[1].atan2(n_out[0]);
    let mut best_d = d_normal;
    let mut best_a = a0;
    let max_r = (2.5 * bead_offset).max(0.6);
    let pad_r = best_d.min(max_r) + 1e-4;
    let local = slice.narrow_box([p[0] - pad_r, p[1] - pad_r], [p[0] + pad_r, p[1] + pad_r]);
    for k in 0..72 {
        let ang = a0 + (k as f64) * 5.0_f64.to_radians();
        let d =
            ray_distance_to_air_from(&local, p, val_p, [ang.cos(), ang.sin()], best_d.min(max_r));
        if d < best_d {
            best_d = d;
            best_a = ang;
        }
    }
    // Fine local angular refinement around `best_a` (+-5 deg).
    let mut step = 2.5_f64.to_radians();
    for _ in 0..6 {
        let dl = ray_distance_to_air_from(
            &local,
            p,
            val_p,
            [(best_a - step).cos(), (best_a - step).sin()],
            best_d,
        );
        let dr = ray_distance_to_air_from(
            &local,
            p,
            val_p,
            [(best_a + step).cos(), (best_a + step).sin()],
            best_d,
        );
        if dl < best_d && dl <= dr {
            best_d = dl;
            best_a -= step;
        } else if dr < best_d {
            best_d = dr;
            best_a += step;
        }
        step *= 0.5;
    }

    if best_d > bead_offset + 0.005
        && let Some((distance, _)) = closer_air(&local, p, best_d)
    {
        best_d = distance;
    }
    (best_d - bead_offset).abs()
}

/// A narrow pocket can fall entirely between rays. Search the disk those
/// rays reported solid, pruning boxes by distance and exact field intervals.
/// Only a positive point evaluation can shorten the measured distance.
fn closer_air<S: SliceEval>(slice: &S, p: [f64; 2], radius: f64) -> Option<(f64, f64)> {
    let mut best = radius;
    let mut hit = None;
    let mut stack = vec![(p, radius)];
    while let Some(([x, y], h)) = stack.pop() {
        let dx = x - p[0];
        let dy = y - p[1];
        let lower = (dx.abs() - h).max(0.).hypot((dy.abs() - h).max(0.));
        if lower >= best - AIR_RESOLUTION_MM
            || slice.eval_interval_xy([x - h, y - h], [x + h, y + h]).hi <= 0.
        {
            continue;
        }
        let d = dx.hypot(dy);
        if d < best && slice.eval([x, y]) > 0. {
            best = d;
            hit = Some((d, dy.atan2(dx)));
        }
        if h > AIR_RESOLUTION_MM {
            let r = h * 0.5;
            // Visit the child closest to p first to tighten the search radius.
            let (rx, ry) = (r.copysign(dx), r.copysign(dy));
            for i in [rx, -rx] {
                for j in [ry, -ry] {
                    stack.push(([x + i, y + j], r));
                }
            }
        }
    }
    hit
}

/// The first air point past the crossing into air `d` along the ray from `p` at `angle`, which
/// [`ray_distance_to_air`] pins to [`CROSSING_RESOLUTION_MM`]. `None` where the air there is
/// thinner than [`AIR_RESOLUTION_MM`].
fn air_past(slice: &SliceVerifyField<'_>, p: [f64; 2], angle: f64, d: f64) -> Option<[f64; 2]> {
    [CROSSING_RESOLUTION_MM, 1e-5, AIR_RESOLUTION_MM]
        .into_iter()
        .map(|past| {
            [
                p[0] + (d + past) * angle.cos(),
                p[1] + (d + past) * angle.sin(),
            ]
        })
        .find(|&q| slice.eval(q) > 0.0)
}

/// Whether the straight line between air points `a` and `b` is air all the way, so that both
/// lie in one air region. Proven as [`Ray::first_air`] proves a stretch solid, to the same
/// resolution.
fn air_between(slice: &SliceVerifyField<'_>, a: [f64; 2], b: [f64; 2]) -> bool {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    if len <= AIR_RESOLUTION_MM {
        return true;
    }
    let ray = Ray {
        slice,
        p: a,
        dir: [(b[0] - a[0]) / len, (b[1] - a[1]) / len],
        lip: slice.lip_xy(),
    };
    let (f0, f1) = (ray.eval(0.0), ray.eval(len));
    f0 > 0.0 && f1 > 0.0 && ray.all_air(0.0, f0, len, f1)
}

/// Exact distance along 2D ray `p + t * dir` (for `t in [0, max_t]`) to the first air point
/// where `f_3d(p + t * dir, z_s) > 0.0`. Returns `max_t` if the ray stays solid throughout.
pub(super) fn ray_distance_to_air(
    slice: &SliceVerifyField<'_>,
    p: [f64; 2],
    dir: [f64; 2],
    max_t: f64,
) -> f64 {
    let f0 = slice.eval(p);
    ray_distance_to_air_from(slice, p, f0, dir, max_t)
}

#[inline]
pub(super) fn ray_distance_to_air_from<S: SliceEval>(
    slice: &S,
    p: [f64; 2],
    f0: f64,
    dir: [f64; 2],
    max_t: f64,
) -> f64 {
    if f0 > 0.0 {
        return 0.0;
    }
    if max_t <= 0.0 {
        return 0.0;
    }
    let end = [p[0] + max_t * dir[0], p[1] + max_t * dir[1]];
    let lo = [p[0].min(end[0]), p[1].min(end[1])];
    let hi = [p[0].max(end[0]), p[1].max(end[1])];
    if slice.box_is_solid(lo, hi) || slice.eval_interval_xy(lo, hi).hi <= 0.0 {
        return max_t;
    }
    let ray = Ray {
        slice,
        p,
        dir,
        lip: slice.lip_xy(),
    };
    let f_end = ray.eval(max_t);
    ray.first_air(0.0, f0, max_t, f_end).unwrap_or(max_t)
}

/// Air thinner than this along a ray may go unseen (a tenth of a micron).
const AIR_RESOLUTION_MM: f64 = 1e-4;

/// How closely [`ray_distance_to_air`] pins the crossing into air.
const CROSSING_RESOLUTION_MM: f64 = 1e-6;

struct Ray<'a, S: SliceEval> {
    slice: &'a S,
    p: [f64; 2],
    dir: [f64; 2],
    lip: f64,
}

impl<S: SliceEval> Ray<'_, S> {
    #[inline]
    fn at(&self, t: f64) -> [f64; 2] {
        [self.p[0] + t * self.dir[0], self.p[1] + t * self.dir[1]]
    }

    #[inline]
    fn eval(&self, t: f64) -> f64 {
        self.slice.eval(self.at(t))
    }

    /// The first crossing into air between `t0` (solid, `f0 <= 0`) and `t1` (value `f1`), or
    /// `None` when the stretch is proven solid. A stretch ending in air always has one.
    fn first_air(&self, t0: f64, f0: f64, t1: f64, f1: f64) -> Option<f64> {
        let len = t1 - t0;
        if f1 > 0.0 {
            if len <= CROSSING_RESOLUTION_MM {
                return Some(0.5 * (t0 + t1));
            }
        } else if self.lip * len <= -(f0 + f1) || len <= AIR_RESOLUTION_MM || {
            let (a, b) = (self.at(t0), self.at(t1));
            let lo = [a[0].min(b[0]), a[1].min(b[1])];
            let hi = [a[0].max(b[0]), a[1].max(b[1])];
            self.slice.box_is_solid(lo, hi) || self.slice.eval_interval_xy(lo, hi).hi <= 0.0
        } {
            return None;
        }
        let m = 0.5 * (t0 + t1);
        let fm = self.eval(m);
        self.first_air(t0, f0, m, fm)
            .or_else(|| self.first_air(m, fm, t1, f1))
    }

    /// Whether the stretch from `t0` to `t1`, air at both ends (`f0, f1 > 0`), is air
    /// throughout: [`Self::first_air`] with the signs exchanged.
    fn all_air(&self, t0: f64, f0: f64, t1: f64, f1: f64) -> bool {
        let len = t1 - t0;
        if self.lip * len <= f0 + f1 || len <= AIR_RESOLUTION_MM || {
            let (a, b) = (self.at(t0), self.at(t1));
            let lo = [a[0].min(b[0]), a[1].min(b[1])];
            let hi = [a[0].max(b[0]), a[1].max(b[1])];
            self.slice.eval_interval_xy(lo, hi).lo > 0.0
        } {
            return true;
        }
        let m = 0.5 * (t0 + t1);
        let fm = self.eval(m);
        fm > 0.0 && self.all_air(t0, f0, m, fm) && self.all_air(m, fm, t1, f1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::MachineSpec;
    use crate::sdf::SdfField;
    use std::path::Path;

    #[test]
    fn acute_air_pocket_between_rays_still_has_a_measurable_tip() {
        let ink = r#"(import "std")
(def slot (max (neg x) (- x 2) (- (abs y) (* 0.01 x))))
(body b (shape (subtract (box 8 8 4) slot)))
(assembly root (instance b b))"#;
        let placed = SdfField::from_ink_str(ink, "slot.ink", Path::new("."), None)
            .unwrap()
            .placed_on_bed(&MachineSpec::bambu_x2d())
            .unwrap();
        let [x, y, z] = placed.bed_offset();
        let slice = SliceVerifyField::new(&placed, z);
        let a = 2.5_f64.to_radians();
        let n = [a.cos(), a.sin()];
        // From outside the tip every ray in the 5° and 10° fans misses the slot.
        for d in [0.21, 0.26] {
            let p = [x - d, y];
            for err in [
                exact_horizontal_offset_error(&slice, p, n, 0.21),
                exact_hole_offset_error(&slice, &mut LayerTopoCache::new(), p, n, 0.21, 0.21)
                    .constrained,
            ] {
                assert!(
                    (err - (d - 0.21)).abs() < 0.001,
                    "offset {d}, measured error {err}"
                );
            }
        }
    }

    /// A block with a slot through it, crossed by a wavy sheet that peels off the slot's flat
    /// wall at `x = -2.5625` and leaves an air pocket against it, 0.0105 mm at its widest and
    /// 0.35 mm long: narrower than any trace cell. Returns the part on the bed, the bed position
    /// of the pocket's centre on the wall, and the pocket's half length.
    fn sliver_pocket() -> (SdfField, [f64; 2], f64) {
        let ink = r#"(import "std")
(def sw-g (+ (sin (- (* 0.62 x) 1.1039)) (cos (* 0.62 y))))
(def sheet (/ (- (abs sw-g) 0.56) 0.85))
(def outside-slot (- 2.5625 (abs x)))
(body sliver (shape (max (move (box 14 8 1) 0 0 0.5) (min outside-slot sheet))))
(assembly root (instance sliver sliver))"#;
        let placed = SdfField::from_ink_str(ink, "sliver.ink", Path::new("."), None)
            .unwrap()
            .placed_on_bed(&MachineSpec::bambu_x2d())
            .unwrap();
        let [x, y, _] = placed.bed_offset();
        (placed, [x - 2.5625, y], 0.175)
    }

    /// Found on `examples/x2d-gauntlet.ink` (layer 61, Z 12.3), which failed `--verify` with a
    /// hole wall "0.099 mm" off: the wall round such a pocket, a bead exactly 0.31 mm from it
    /// with no other air within 1.7 mm. Each grid shows the pocket only where a cell centre
    /// falls inside, so its traces at 0.010 and 0.016 mm were columns of different lengths, were
    /// kept as two holes, and the pocket clamped its own wall's compensation as its own
    /// neighbour.
    #[test]
    fn pocket_narrower_than_a_trace_cell_is_one_hole_at_every_cell_size() {
        let (placed, [wall, y], half) = sliver_pocket();
        let slice = SliceVerifyField::new(&placed, placed.bed_offset()[2] + 0.1);
        for px in [wall + 0.005, wall + 0.012, wall - 0.002] {
            assert_eq!(slice.eval([px, y]) > 0.0, px > wall && px < wall + 0.0105);
        }
        // One layer's cache, as the scan keeps it, read from every side of the pocket at the
        // compensated offset: along both flanks and round both tips.
        let offset = 0.31;
        let cache = &mut LayerTopoCache::new();
        let mut samples = Vec::new();
        for k in 0..=14 {
            let t = y - half + 2.0 * half * k as f64 / 14.0;
            samples.push(([wall + 0.005 + offset, t], [1.0, 0.0]));
            samples.push(([wall + 0.005 - offset, t], [-1.0, 0.0]));
        }
        for k in 1..12 {
            let a = std::f64::consts::PI * k as f64 / 12.0;
            let (c, s) = (a.cos(), a.sin());
            samples.push(([wall + 0.005 + offset * c, y + half + offset * s], [c, s]));
            samples.push(([wall + 0.005 + offset * c, y - half - offset * s], [c, -s]));
        }
        // Two points of the wall the slicer printed round it, which failed.
        samples.push(([wall - 0.13769, y - 0.45405], [0.45, 0.89]));
        samples.push(([wall - 0.30999, y + 0.11075], [1.0, 0.0]));
        for (p, n) in samples {
            let err = exact_hole_offset_error(&slice, cache, p, n, offset, 0.21);
            assert!(
                err.constrained == err.requested && err.requested < 0.012,
                "at {p:?}: requested {} mm, constrained {} mm",
                err.requested,
                err.constrained
            );
        }
        assert_eq!(cache.loops.len(), 1, "the pocket is one hole");
    }

    /// A 56-tooth internal ring gear's bore is one long loop. Hits that a fine trace of it cannot
    /// confirm used to re-walk the whole bore once each (135k walks, 4/5 of the ring gear's
    /// verify time); a walk from a crack already walked must reuse that walk.
    #[test]
    fn toothed_bore_is_walked_a_bounded_number_of_times() {
        let ink = "(import \"std\")\n(body b (shape (max \
                   (extrude-z (involute-gear-2d -56 1.6 20.0 0.12) 0 2) \
                   (extrude-z (circle-2d 50.98) 0 2))))\n(assembly root (instance b b))\n";
        let placed = SdfField::from_ink_str(ink, "ring.ink", Path::new("."), None)
            .unwrap()
            .placed_on_bed(&MachineSpec::bambu_x2d())
            .unwrap();
        let [cx, cy, z0] = placed.bed_offset();
        let z = z0 + 0.1;
        let slice = SliceVerifyField::new(&placed, z);
        let cache = &mut LayerTopoCache::new();
        let probes = 280;
        for k in 0..probes {
            let a = std::f64::consts::TAU * k as f64 / probes as f64;
            let u = [a.cos(), a.sin()];
            // The bore wall along this spoke, by bisection from the open centre outward.
            let (mut air, mut solid) = (40.0, 50.0);
            assert!(placed.eval([cx + air * u[0], cy + air * u[1], z]) > 0.0);
            assert!(placed.eval([cx + solid * u[0], cy + solid * u[1], z]) <= 0.0);
            for _ in 0..40 {
                let m = 0.5 * (air + solid);
                if placed.eval([cx + m * u[0], cy + m * u[1], z]) > 0.0 {
                    air = m;
                } else {
                    solid = m;
                }
            }
            // A compensated hole bead (0.1 mm wider than the outer wall), as the slicer emits.
            let r = solid + 0.31;
            let p = [cx + r * u[0], cy + r * u[1]];
            let err = exact_hole_offset_error(&slice, cache, p, [-u[0], -u[1]], 0.31, 0.21);
            assert!(err.constrained.is_finite(), "spoke {k}: {}", err.constrained);
        }
        let walks = cache.walk_count();
        assert!(
            (1..=12).contains(&walks),
            "{walks} bore walks for {probes} probes"
        );
    }

    #[test]
    fn rect_cavity_corner_expects_the_compensated_arc() {
        let ink = "(import \"std\")\n(body b (shape (subtract (box 24 30 12) (box 8 18 4))))\n\
                   (assembly root (instance b b))\n";
        let placed = SdfField::from_ink_str(ink, "r.ink", Path::new("."), None)
            .unwrap()
            .placed_on_bed(&MachineSpec::bambu_x2d())
            .unwrap();
        let off = placed.bed_offset();
        let slice = SliceVerifyField::new(&placed, off[2]);
        let (base, comp) = (0.21, 0.1);
        for deg in [10.0_f64, 45.0, 80.0] {
            let u = [deg.to_radians().cos(), deg.to_radians().sin()];
            let err_at = |r: f64| {
                let p = [off[0] + 4.0 + r * u[0], off[1] + 9.0 + r * u[1]];
                exact_hole_offset_error(
                    &slice,
                    &mut LayerTopoCache::new(),
                    p,
                    [-u[0], -u[1]],
                    base + comp,
                    base,
                )
                .constrained
            };
            let on_arc = err_at(base + comp);
            assert!(
                on_arc < 0.003,
                "{deg} deg: compensated arc off by {on_arc:.4}"
            );
            let plain = err_at(base);
            assert!(
                (plain - comp).abs() < 0.003,
                "{deg} deg: plain arc off by {plain:.4}"
            );
        }
    }
}
