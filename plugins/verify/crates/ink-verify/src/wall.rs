//! Measure wall thickness and thin features with midpoint-checked inward rays.
//!
//! For each sampled surface point `p` (outward unit normal `n`) of a part's exact local SDF,
//! a ray is fired along `-n` into the material and the FIRST exit crossing is located:
//!
//! 1. Seeds come from the shape's interval-octree boundary leaves (area-weighted, low-discrepancy)
//!    and are Newton-projected onto the exact zero set `f = 0`.
//! 2. Seeds on sharp creases (normal unstable under tiny tangent probes) are skipped: their
//!    inward direction is ill-defined, and the smooth faces on either side measure the wall.
//! 3. The march is interval-certified: a step `[t, t + dt]` is taken only when the outward-rounded
//!    interval of `f` over the segment's AABB is strictly negative, so no exit wall or internal
//!    cavity can be stepped over. Bracketing steps are subdivided in order to find the first
//!    crossing, then bisected below `1e-6` mm.
//! 4. Runout's guards: the 1/4, 1/2 and 3/4 points of the chord must be strictly inside
//!    (exterior air gaps never read as walls), and the exit normal must oppose the entry normal
//!    within `max_opening_deg` (rays leaving through an adjacent face are not walls).
//! 5. Where two sides converge on a flat lip, also measure across that flat.
//!    Its width is independent of the opening allowed for ordinary chords.

use crate::octree::SdfOctree;
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, DEFAULT_OCTREE_DEPTH, DEFAULT_OCTREE_MAX_NODES, LocalShape};
use crate::types::{Aabb, DfmFlag, WallOptions, WallSpot, WallThicknessResult};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_grads, eval_interval_in, eval_point};
use ink_core::interval::{I, add_o, mul_o};
use ink_core::tape::{Names, Tape};
use ink_core::v3::{add, cross, direction, dot, mid, norm, scale, sub};
use ink_kernel::query::{Extent, bounds_quick, extent};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

/// Process-level thresholds (mm) for the DFM flags.
/// Two lines of a 0.4 mm nozzle. A slicer draws a wall between one line and two as one line of varying width
/// (help.prusa3d.com, "Arachne perimeter generator", PrusaSlicer's own since 2.5), so it prints, and is weak: that warns.
/// Under one line fails.
pub const FDM_MIN_WALL_MM: f64 = 0.8;
pub const SLA_MIN_WALL_MM: f64 = 0.5;
pub const CNC_MIN_WALL_MM: f64 = 1.0;
pub const INJECTION_MOLD_MIN_WALL_MM: f64 = 0.75;
pub const HIGH_SLENDERNESS_RATIO: f64 = 15.0;
/// Maximum number of spatially distinct thin spots reported.
pub const MAX_THIN_SPOTS: usize = 10;

/// Normals at the tangent probes must stay within this angle of the seed normal.
const CREASE_MAX_DEG: f64 = 25.0;
/// Final crossing bracket width (mm).
const BISECT_TOL_MM: f64 = 1e-7;
/// Finer floor (mm) used only to certify angled/tapered interior spans whose coarse box touches air.
const INTERIOR_CERT_TOL_MM: f64 = 1e-11;
/// Hard per-step subdivision cap so grazing tangents terminate quickly as `Unresolved`.
const MAX_STEP_SPLITS: usize = 256;

/// Why each cast ray did or did not produce a wall measurement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WallRayStats {
    /// Rays requested (one per surface seed).
    pub n_rays: usize,
    /// Rays that produced a confirmed wall measurement.
    pub n_valid_hits: usize,
    /// Seeds whose Newton projection did not reach `|f| <= tol` with a usable gradient.
    pub n_unconverged_projection: usize,
    /// Seeds skipped because the normal is unstable (sharp edge / crease).
    pub n_rejected_crease: usize,
    /// Rays whose first interior step was not strictly inside (`f(p(t_start)) >= 0`).
    pub n_rejected_start: usize,
    /// Rays that found no exit within `1.05 * diag`.
    pub n_no_exit: usize,
    /// Rays whose chord 1/4, 1/2 or 3/4 point was not strictly inside.
    pub n_rejected_exterior_midpoint: usize,
    /// Rays outside `max_opening_deg` that also found no flat lip.
    pub n_rejected_opening_angle: usize,
    /// Rays whose interval march hit an uncertifiable grazing/ambiguous span.
    pub n_unresolved: usize,
    /// Number of octree boundary leaves the seeds were drawn from.
    pub n_seed_leaves: usize,
    /// Outward-rounded interval evaluations used by the certified march.
    pub n_interval_evals: usize,
    /// Point (value or gradient) evaluations.
    pub n_point_evals: usize,
}

// Keep the original normal chord for pin, tall-wall and sheet geometry even
// when the same ray found a narrower lip. Count each ray only once for walls.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Measurement {
    Normal,
    NormalWithLip,
    FlatLip,
}

/// One confirmed local-frame wall measurement.
#[derive(Clone, Copy, Debug)]
struct Chord {
    thickness: f64,
    a: V3,
    b: V3,
    na: V3,
    nb: V3,
    kind: Measurement,
}

impl Chord {
    fn placed(&self, pose: &RigidTransform) -> WallSpot {
        WallSpot {
            thickness_mm: self.thickness,
            point_a: pose.apply_point(self.a),
            point_b: pose.apply_point(self.b),
            normal_a: pose.apply_vec(self.na),
            normal_b: pose.apply_vec(self.nb),
            flat_lip: self.kind == Measurement::FlatLip,
        }
    }
}

/// One projected local-frame surface sample (reused by DFM checks without re-projecting).
#[derive(Clone, Copy, Debug)]
struct LocalSample {
    p: V3,
    n: V3,
    crease: bool,
}

/// Local-frame X-ray of one unique shape (shared by every instance of it).
struct ShapeXray {
    chords: Vec<Chord>,
    samples: Vec<LocalSample>,
    stats: WallRayStats,
    local_aabb: Aabb,
    threshold_eps: f64,
    ms: f64,
}

enum Ray {
    Hit(Chord),
    Refined(Box<(Chord, Chord)>),
    Unconverged,
    Crease,
    Start,
    NoExit,
    Midpoint,
    Opening,
    Unresolved,
}

/// Point/gradient/interval evaluation of a local shape, using the octree's narrowed sub-tapes
/// only where they are valid (inside the root box, at the octree's own context).
struct Field<'a> {
    full: &'a Arc<Tape>,
    oct: &'a SdfOctree,
    root: Aabb,
    ctx: &'a Ctx,
}

impl<'a> Field<'a> {
    #[inline]
    fn tape_at(&self, p: V3) -> &'a Tape {
        if contains(&self.root, p) { self.oct.tape_at(p, self.full) } else { self.full }
    }

    #[inline]
    fn tape_over(&self, b: &Aabb) -> &'a Tape {
        if contains(&self.root, b.lo) && contains(&self.root, b.hi) { self.oct.tape_over(b, self.full) } else { self.full }
    }

    #[inline]
    fn f(&self, p: V3, n: &mut usize) -> f64 {
        *n += 1;
        eval_point(self.tape_at(p), self.ctx, p)
    }

    #[inline]
    fn grad(&self, p: V3, n: &mut usize) -> [f64; 4] {
        *n += 1;
        eval_grad(self.tape_at(p), self.ctx, p)
    }

    #[inline]
    fn interval(&self, b: &Aabb, slots: &mut Vec<I>, n: &mut usize) -> I {
        *n += 1;
        eval_interval_in(self.tape_over(b), self.ctx, b.to_intervals(), None, slots)
    }
}

/// Measure wall thickness of `scene.parts[part_idx]` using exact-SDF analytic normals and
/// midpoint-interior confirmed inward sphere-tracing.
pub fn check_wall_thickness(scene: &AssemblyScene, part_idx: usize, opts: &WallOptions) -> Result<WallThicknessResult, String> {
    check_wall_thickness_detailed(scene, part_idx, opts).map(|(r, _)| r)
}

/// [`check_wall_thickness`] plus the per-reason ray accounting.
pub fn check_wall_thickness_detailed(scene: &AssemblyScene, part_idx: usize, opts: &WallOptions) -> Result<(WallThicknessResult, WallRayStats), String> {
    let part = scene.parts.get(part_idx).ok_or_else(|| format!("part index {part_idx} out of range"))?;
    validate(opts)?;
    let (ctx, poses) = eval_context(scene, opts);
    let pose = poses.map_or(part.pose, |p| p[part_idx]);
    let xray = xray_shape(scene, &scene.shapes[part.shape_id], &ctx, opts, false);
    Ok((summarize(&part.name, &pose, &xray, opts), xray.stats))
}

/// One immutable scene and evaluation context (including time and parameters),
/// one set of sampling, precision and tracing options. Only the shape varies.
pub(crate) struct WallMeasurements<'a> {
    scene: &'a AssemblyScene,
    ctx: Ctx,
    poses: Option<Vec<RigidTransform>>,
    opts: WallOptions,
    cache_octree: bool,
    by_shape: Vec<OnceLock<ShapeXray>>,
}

pub(crate) struct PlacedWall<'a> {
    pub report: WallThicknessResult,
    pose: RigidTransform,
    xray: &'a ShapeXray,
}

impl<'a> WallMeasurements<'a> {
    pub fn new(scene: &'a AssemblyScene, opts: WallOptions) -> Result<Self, String> {
        Self::with_octree_cache(scene, opts, true)
    }

    fn with_octree_cache(scene: &'a AssemblyScene, opts: WallOptions, cache_octree: bool) -> Result<Self, String> {
        validate(&opts)?;
        let (ctx, poses) = eval_context(scene, &opts);
        let by_shape = (0..scene.shapes.len()).map(|_| OnceLock::new()).collect();
        Ok(Self { scene, ctx, poses, opts, cache_octree, by_shape })
    }

    pub fn part(&self, i: usize, min_wall_mm: Option<f64>) -> Result<PlacedWall<'_>, String> {
        let opts = WallOptions { min_wall_mm, ..self.opts };
        validate(&opts)?;
        let part = &self.scene.parts[i];
        let pose = self.poses.as_ref().map_or(part.pose, |p| p[i]);
        // Compute outside `OnceLock::get_or_init`: `xray_shape` runs Rayon `par_iter` internally,
        // so initializing under `OnceLock` would self-deadlock if called concurrently from Rayon.
        let xray =
            ink_kernel::once::get_or_compute(&self.by_shape[part.shape_id], || xray_shape(self.scene, &self.scene.shapes[part.shape_id], &self.ctx, &self.opts, self.cache_octree));
        let report = summarize(&part.name, &pose, xray, &opts);
        Ok(PlacedWall { report, pose, xray })
    }

    pub fn release(&mut self, shape: usize) {
        self.by_shape[shape].take();
    }
}

impl PlacedWall<'_> {
    pub fn below(&self, thickness: f64, limit: f64) -> bool {
        self.xray.below(thickness, limit)
    }

    /// Sheet DFM needs every chord, including bridges beyond the public shortlist.
    pub fn chords(&self) -> impl Iterator<Item = WallSpot> + Clone {
        self.xray.chords.iter().filter(|c| c.kind != Measurement::FlatLip).map(|c| c.placed(&self.pose))
    }

    pub fn measurements(&self) -> impl Iterator<Item = WallSpot> {
        self.xray.measurements().map(|c| c.placed(&self.pose))
    }

    /// World-frame Newton-projected surface samples already computed during the wall X-ray.
    pub(crate) fn surface_samples(&self) -> Vec<crate::dfm::geom::Sample> {
        self.xray.samples.iter().map(|s| crate::dfm::geom::Sample { p: self.pose.apply_point(s.p), n: self.pose.apply_vec(s.n), crease: s.crease }).collect()
    }
}

impl ShapeXray {
    fn measurements(&self) -> impl Iterator<Item = &Chord> {
        self.chords.iter().filter(|c| c.kind != Measurement::NormalWithLip)
    }

    fn below(&self, thickness: f64, limit: f64) -> bool {
        thickness + self.threshold_eps < limit
    }
}

/// Check all parts in the scene. Each unique shape is X-rayed once and reported per instance.
pub fn check_all_walls(scene: &AssemblyScene, opts: &WallOptions) -> Result<Vec<WallThicknessResult>, String> {
    let walls = WallMeasurements::with_octree_cache(scene, opts.clone(), false)?;
    (0..scene.parts.len()).map(|i| walls.part(i, opts.min_wall_mm).map(|p| p.report)).collect()
}

fn validate(opts: &WallOptions) -> Result<(), String> {
    if !(opts.max_opening_deg.is_finite() && opts.max_opening_deg > 0.0 && opts.max_opening_deg < 180.0) {
        return Err(format!("max_opening_deg must be in (0, 180), got {}", opts.max_opening_deg));
    }
    if let Some(w) = opts.min_wall_mm
        && !(w.is_finite() && w >= 0.0)
    {
        return Err(format!("min_wall_mm must be finite and >= 0, got {w}"));
    }
    Ok(())
}

/// Context at `opts.at_time_s`, plus re-evaluated poses when that differs from the scene's time.
fn eval_context(scene: &AssemblyScene, opts: &WallOptions) -> (Ctx, Option<Vec<RigidTransform>>) {
    if opts.at_time_s == scene.ctx.t {
        (scene.ctx.clone(), None)
    } else {
        let (ctx, poses, _) = scene.poses_at(opts.at_time_s);
        (ctx, Some(poses))
    }
}

#[cfg(test)]
thread_local! { static XRAYS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

fn xray_shape(scene: &AssemblyScene, shape: &LocalShape, ctx: &Ctx, opts: &WallOptions, cache_octree: bool) -> ShapeXray {
    #[cfg(test)]
    XRAYS.set(XRAYS.get() + 1);
    let t0 = std::time::Instant::now();
    // For deforming shapes evaluated at another time (including nested CornerReach/Read tapes),
    // recompute local bounds and octree at `ctx` so seeds, sub-tapes, and ray limits stay current.
    let fresh_oct = if ctx.t != scene.ctx.t && (shape.depends_on_t || Names::of(&[shape.tape.as_ref()], ctx).reads_t) {
        let window = ([-500.0; 3], [500.0; 3]);
        let aabb = match extent(&shape.tape, ctx, window) {
            Extent::Bounded(lo, hi) => bounds_quick(&shape.tape, ctx, lo, hi).map_or(Aabb::new(lo, hi), |(tlo, thi, _)| Aabb::new(tlo, thi)),
            _ => bounds_quick(&shape.tape, ctx, window.0, window.1).map_or(shape.local_aabb, |(lo, hi, _)| Aabb::new(lo, hi)),
        };
        let oct = SdfOctree::build(&shape.tape, ctx, aabb, DEFAULT_OCTREE_DEPTH, DEFAULT_OCTREE_MAX_NODES);
        Some((aabb, oct))
    } else if !cache_octree && shape.octree_if_built().is_none() {
        // Standalone wall checks keep the X-ray for every copy, but need the tree only during this scan.
        let aabb = shape.local_aabb;
        Some((aabb, SdfOctree::build(&shape.tape, &scene.ctx, aabb, DEFAULT_OCTREE_DEPTH, DEFAULT_OCTREE_MAX_NODES)))
    } else {
        None
    };

    let (local_aabb, oct) = match &fresh_oct {
        Some((aabb, oct)) => (*aabb, oct),
        None => (shape.local_aabb, shape.octree(&scene.ctx)),
    };
    let field = Field { full: &shape.tape, oct, root: local_aabb, ctx };

    let mut leaves: Vec<Aabb> = oct.boundary_leaves.iter().map(|&i| oct.nodes[i as usize].aabb).collect();
    if leaves.is_empty() {
        leaves.push(local_aabb);
    }
    let seeds = surface_seeds(&leaves, opts.n_samples, opts.seed);

    let diag = local_aabb.diag().max(1e-9);
    let surf_tol = (opts.precision.tol_mm() * 1e-6).clamp(1e-11, 1e-8);
    let cfg = RayCfg {
        diag,
        surf_tol,
        t_start: (4.0 * surf_tol).max(BISECT_TOL_MM),
        min_step: (1e-4 * diag).clamp(1e-5, 5e-3),
        t_max: 1.05 * diag,
        crease_eps: (2e-5 * diag).clamp(1e-5, 1e-3),
        crease_cos: CREASE_MAX_DEG.to_radians().cos(),
        opening_cos: opts.max_opening_deg.to_radians().cos(),
    };
    let threshold_eps = (2.0 * surf_tol + 2.0 * BISECT_TOL_MM).max(1e-6);

    let rays: Vec<(Ray, Option<LocalSample>, usize, usize)> = seeds
        .par_iter()
        .map_init(Vec::new, |slots, &(leaf, p)| {
            let mut n_pt = 0;
            let mut n_iv = 0;
            let (r, sample) = cast(&field, &cfg, p, leaves[leaf].diag().max(cfg.t_start), slots, &mut n_pt, &mut n_iv);
            (r, sample, n_pt, n_iv)
        })
        .collect();

    let mut stats = WallRayStats { n_rays: seeds.len(), n_seed_leaves: leaves.len(), ..Default::default() };
    let mut chords = Vec::new();
    let mut samples = Vec::with_capacity(rays.len());
    for (r, sample, n_pt, n_iv) in rays {
        stats.n_point_evals += n_pt;
        stats.n_interval_evals += n_iv;
        if let Some(s) = sample {
            samples.push(s);
        }
        match r {
            Ray::Hit(c) => chords.push(c),
            Ray::Refined(pair) => {
                let (normal, lip) = *pair;
                chords.extend([normal, lip]);
            }
            Ray::Unconverged => stats.n_unconverged_projection += 1,
            Ray::Crease => stats.n_rejected_crease += 1,
            Ray::Start => stats.n_rejected_start += 1,
            Ray::NoExit => stats.n_no_exit += 1,
            Ray::Midpoint => stats.n_rejected_exterior_midpoint += 1,
            Ray::Opening => stats.n_rejected_opening_angle += 1,
            Ray::Unresolved => stats.n_unresolved += 1,
        }
    }
    stats.n_valid_hits = chords.iter().filter(|c| c.kind != Measurement::NormalWithLip).count();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    chords.sort_by(|a, b| a.thickness.total_cmp(&b.thickness));
    ShapeXray { chords, samples, stats, local_aabb, threshold_eps, ms }
}

struct RayCfg {
    diag: f64,
    surf_tol: f64,
    t_start: f64,
    min_step: f64,
    t_max: f64,
    crease_eps: f64,
    crease_cos: f64,
    opening_cos: f64,
}

/// Outward-rounded AABB enclosing the mathematical ray segment `p + [s0, s1] * d`.
#[inline]
pub(crate) fn seg_box(p: V3, d: V3, s0: f64, s1: f64) -> Aabb {
    let s = I::new(s0, s1);
    let bx: [I; 3] = std::array::from_fn(|k| add_o(I::point(p[k]), mul_o(s, I::point(d[k]))));
    Aabb::new([bx[0].lo, bx[1].lo, bx[2].lo], [bx[0].hi, bx[1].hi, bx[2].hi])
}

/// Project one seed onto the surface and X-ray the wall beneath it.
fn cast(field: &Field, cfg: &RayCfg, seed: V3, max_step: f64, slots: &mut Vec<I>, n_pt: &mut usize, n_iv: &mut usize) -> (Ray, Option<LocalSample>) {
    let Some((p, n)) = project(field, seed, max_step, cfg.surf_tol, n_pt) else {
        return (Ray::Unconverged, None);
    };
    let (n, crease) = facing(field, p, n, cfg, n_pt);
    // Real-boundary confirmation (air just outside, material just inside) for DFM reuse,
    // without perturbing wall X-ray ray-stat accounting.
    let e = (1e-5 * cfg.diag).clamp(1e-6, 1e-3);
    let mut aux_pt = 0usize;
    let p_out = [p[0] + e * n[0], p[1] + e * n[1], p[2] + e * n[2]];
    let p_in = [p[0] - e * n[0], p[1] - e * n[1], p[2] - e * n[2]];
    let sample = (field.f(p_out, &mut aux_pt) > 0.0 && field.f(p_in, &mut aux_pt) < 0.0).then_some(LocalSample { p, n, crease });
    if crease {
        return (Ray::Crease, sample);
    }

    let d = [-n[0], -n[1], -n[2]];
    let at = |t: f64| [p[0] + t * d[0], p[1] + t * d[1], p[2] + t * d[2]];
    // Start certified marching right at the sub-micron entry (`<= 1e-7 mm`), so no micron-scale
    // skin + air gap can ever be stepped over before interval certification begins.
    let f0 = field.f(at(cfg.t_start), n_pt);
    if !(f0 < 0.0) {
        return (Ray::Start, sample);
    }

    // Interval-certified march to the first exit bracket `(lo, hi)` of width `<= BISECT_TOL_MM`.
    let mut t = cfg.t_start;
    let mut ft = f0;
    let (lo, hi) = loop {
        if t >= cfg.t_max {
            return (Ray::NoExit, sample);
        }
        let dt = (0.9 * -ft).max(cfg.min_step).min(cfg.t_max - t);
        let b = t + dt;
        match first_crossing(field, p, d, t, b, slots, n_pt, n_iv) {
            Span::Exit(lo, hi) => break (lo, hi),
            Span::Unresolved => return (Ray::Unresolved, sample),
            Span::Inside => {
                // Entire [t, b] is certified strictly inside via outward-rounded interval eval.
                t = b;
                ft = field.f(at(b), n_pt);
                if !(ft < 0.0) {
                    return (Ray::Unresolved, sample);
                }
            }
        }
    };
    let t_hit = 0.5 * (lo + hi);

    // Midpoint-interior confirmation: the chord must lie in material, not cross air.
    for q in [0.25, 0.5, 0.75] {
        if !(field.f(at(q * t_hit), n_pt) < 0.0) {
            return (Ray::Midpoint, sample);
        }
    }

    // Opposing-normal opening-angle filter at the exit.
    let b = at(hi);
    let g = field.grad(b, n_pt);
    let gn = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
    if !(gn > 1e-6) {
        return (Ray::Opening, sample);
    }
    let nb = [g[1] / gn, g[2] / gn, g[3] / gn];
    let chord = Chord { thickness: t_hit, a: p, b: at(t_hit), na: n, nb, kind: Measurement::Normal };
    let hit = match (dot(n, nb) <= -cfg.opening_cos, flat_lip(field, &chord, cfg, slots, n_pt, n_iv)) {
        (false, None) => Ray::Opening,
        (true, None) => Ray::Hit(chord),
        (false, Some(lip)) => Ray::Hit(lip),
        (true, Some(lip)) => Ray::Refined(Box::new((Chord { kind: Measurement::NormalWithLip, ..chord }, lip))),
    };
    (hit, sample)
}

/// The ordinary ray can leave a tapered rib at a steep angle. Follow the
/// two tangent planes towards their intersection. A lip has a third plane
/// across them before they meet, with material behind it.
fn flat_lip(field: &Field, chord: &Chord, cfg: &RayCfg, slots: &mut Vec<I>, n_pt: &mut usize, n_iv: &mut usize) -> Option<Chord> {
    let Chord { a, b, na, nb, thickness, .. } = *chord;
    let cosine = -dot(na, nb);
    if !(cosine > 1e-6 && cosine < 1. - 1e-6) {
        return None;
    }
    let ridge = cross(na, nb);
    let edge = direction(ridge)?;
    let (ta, tb) = (cross(edge, na), cross(nb, edge));
    let apex = add(a, scale(ta, thickness * cosine / norm(ridge)));
    let center = mid(a, b);
    let d = sub(apex, center);
    let reach = norm(d);
    let d = direction(d)?;
    // Stay local to the sampled wall even if its sides are nearly parallel.
    let end = reach.min(2. * thickness);
    if field.f(add(center, scale(d, end)), n_pt) <= cfg.surf_tol {
        return None;
    }
    let Span::Exit(_, hi) = first_crossing(field, center, d, 0., end, slots, n_pt, n_iv) else { return None };
    let (top, n) = project(field, add(center, scale(d, hi)), cfg.min_step, cfg.surf_tol, n_pt)?;
    // The cap runs along the edge. Both sides must widen (or stay straight)
    // into the solid. A corner or the flank of a groove is not a cap.
    if dot(n, edge).abs() > 1e-6 || dot(n, na) < -1e-6 || dot(n, nb) < -1e-6 {
        return None;
    }
    let corner = |p, t| {
        let rise = dot(n, t);
        (rise > 1e-6).then(|| add(p, scale(t, dot(n, sub(top, p)) / rise)))
    };
    let (left, right) = (corner(a, ta)?, corner(b, tb)?);
    let width = dist(left, right);
    // Both ends of the ray must be on the flanks adjoining this flat.
    // A ray starting at a chamfer on a drafted block exits far from it.
    if !(width > cfg.t_start && width < thickness && dist(left, a) <= width && dist(right, b) <= width) {
        return None;
    }
    let middle = mid(left, right);
    let across = sub(right, left);
    let tol = 4. * BISECT_TOL_MM;
    if field.f(left, n_pt).abs() > tol || field.f(right, n_pt).abs() > tol {
        return None;
    }
    // Check all three planes on the solid itself. In particular, tangent
    // planes of a countersink or a thread are not straight along the ridge.
    let mut on = |p, expected| {
        let [f, x, y, z] = field.grad(p, n_pt);
        f.abs() <= tol && direction([x, y, z]).is_some_and(|g| dot(g, expected) > 1. - 1e-8)
    };
    for along in [-0.5, 0., 0.5] {
        let shift = scale(edge, along * width);
        let m = add(middle, shift);
        if !on(m, n) || !on(add(m, scale(across, -0.4)), n) || !on(add(m, scale(across, 0.4)), n) {
            return None;
        }
        for (point, t, normal) in [(left, ta, na), (right, tb, nb)] {
            let p = add(point, shift);
            if !on(sub(p, scale(t, 0.1 * width)), normal) || !on(sub(p, scale(t, width)), normal) {
                return None;
            }
        }
    }
    // The entire span just below the lip must be inside. A slot between
    // separate flanges must not become a wall.
    let inside = sub(middle, scale(n, 0.1 * width));
    let start = sub(inside, scale(across, 0.49));
    if !(field.f(start, n_pt) < 0.) || !matches!(first_crossing(field, start, direction(across)?, 0., 0.98 * width, slots, n_pt, n_iv), Span::Inside) {
        return None;
    }
    Some(Chord { thickness: width, a: left, b: right, na, nb, kind: Measurement::FlatLip })
}

/// About `n` points spread over a shape's surface by area, in its own frame: the same ones each time.
pub(crate) fn surface_points(shape: &LocalShape, ctx: &Ctx, n: usize) -> Vec<V3> {
    let oct = shape.octree(ctx);
    let field = Field { full: &shape.tape, oct, root: shape.local_aabb, ctx };
    let mut leaves: Vec<Aabb> = oct.boundary_leaves.iter().map(|&i| oct.nodes[i as usize].aabb).collect();
    if leaves.is_empty() {
        leaves.push(shape.local_aabb);
    }
    let seeds = surface_seeds(&leaves, n, 0);
    seeds.par_iter().filter_map(|&(leaf, p)| project(&field, p, leaves[leaf].diag(), 1e-6, &mut 0).map(|s| s.0)).collect()
}

/// Damped Newton projection onto `f = 0`; returns the surface point and its outward unit normal.
fn project(field: &Field, mut p: V3, max_step: f64, tol: f64, n_pt: &mut usize) -> Option<(V3, V3)> {
    for _ in 0..32 {
        let [f, gx, gy, gz] = field.grad(p, n_pt);
        let gn = (gx * gx + gy * gy + gz * gz).sqrt();
        if !(f.is_finite() && gn > 1e-6) {
            return None;
        }
        if f.abs() <= tol {
            return Some((p, [gx / gn, gy / gn, gz / gn]));
        }
        let step = (f / gn).clamp(-max_step, max_step);
        p = [p[0] - step * gx / gn, p[1] - step * gy / gn, p[2] - step * gz / gn];
    }
    None
}

/// Which way the surface faces at `p`, and whether that is a crease: it turns by more than
/// `CREASE_MAX_DEG` within `crease_eps` along the surface.
///
/// Where several surfaces are zero along one line (an arc's end, on the flat it runs into) the gradient
/// `n` is a mean of theirs, buried ones too, and can lean off a smooth wall. A true normal lies between
/// those on either side of it. Where these are nearer each other than either is to `n`, take theirs.
fn facing(field: &Field, p: V3, n: V3, cfg: &RayCfg, n_pt: &mut usize) -> (V3, bool) {
    let mut beside = |t1: V3, t2: V3| -> Vec<Option<V3>> {
        let (t1, t2) = (scale(t1, cfg.crease_eps), scale(t2, cfg.crease_eps));
        let probes = [add(p, t1), sub(p, t1), add(p, t2), sub(p, t2)];
        let mut bx = Aabb::new(p, p);
        for q in &probes {
            bx = bx.union(&Aabb::new(*q, *q));
        }
        *n_pt += probes.len();
        let normal = |g: &[f64; 4]| {
            let g = [g[1], g[2], g[3]];
            (norm(g) > 1e-6).then(|| scale(g, 1.0 / norm(g)))
        };
        eval_grads(field.tape_over(&bx), field.ctx, &probes).iter().map(normal).collect()
    };
    let crease = |n: V3, beside: &[Option<V3>]| beside.iter().any(|m| m.is_none_or(|m| dot(n, m) < cfg.crease_cos));
    let (t1, t2) = tangents(n);
    let square = beside(t1, t2);
    if crease(n, &square) {
        return (n, true);
    }
    let turned = beside(mid(t1, t2), mid(t1, scale(t2, -1.0)));
    let apart = |a: V3, b: V3| norm(sub(a, b));
    // What each of the four lines through `p` says instead of `n`. One that says the same, but for rounding, says nothing.
    let theirs: Vec<V3> = turned
        .chunks(2)
        .chain(square.chunks(2))
        .filter_map(|side| {
            let (a, b) = (side[0]?, side[1]?);
            direction(add(a, b)).filter(|&m| apart(a, b) < apart(a, n).min(apart(b, n)) && dot(m, n) < 1.0 - 1e-8)
        })
        .collect();
    // One of the lines can run along the seam, where every gradient is such a mean: it takes two to correct `n`.
    // Exactly on a surface a gradient can also point backwards. The wall is known to face within a crease of `n`.
    match theirs[..] {
        [m, _, ..] if dot(m, n) >= cfg.crease_cos && !crease(m, &turned) => (m, false),
        _ => (n, false),
    }
}

enum Span {
    Inside,
    Exit(f64, f64),
    Unresolved,
}

/// First exit bracket `(lo, hi)` of width `<= BISECT_TOL_MM` in `[a, b]`, searched in strict ray
/// order from `a` using outward-rounded interval enclosures. Ambiguous interior spans (`f(s1) < 0`)
/// refine down to `INTERIOR_CERT_TOL_MM` (capped at `MAX_STEP_SPLITS`) so angled/tapered walls
/// certify cleanly; any remaining uncertified span returns `Span::Unresolved` (never skipped).
/// Requires `f(p(a)) < 0`.
fn first_crossing(field: &Field, p: V3, d: V3, a: f64, b: f64, slots: &mut Vec<I>, n_pt: &mut usize, n_iv: &mut usize) -> Span {
    let at = |t: f64| [p[0] + t * d[0], p[1] + t * d[1], p[2] + t * d[2]];
    let mut stack = vec![(a, b)];
    let mut splits = 0usize;
    while let Some((s0, s1)) = stack.pop() {
        let seg = seg_box(p, d, s0, s1);
        if field.interval(&seg, slots, n_iv).hi < 0.0 {
            continue;
        }
        let width = s1 - s0;
        if width <= BISECT_TOL_MM && !(field.f(at(s1), n_pt) < 0.0) {
            return Span::Exit(s0, s1);
        }
        if width <= INTERIOR_CERT_TOL_MM || splits >= MAX_STEP_SPLITS {
            return Span::Unresolved;
        }
        let m = 0.5 * (s0 + s1);
        if m == s0 || m == s1 {
            return if !(field.f(at(s1), n_pt) < 0.0) { Span::Exit(s0, s1) } else { Span::Unresolved };
        }
        splits += 1;
        stack.push((m, s1));
        stack.push((s0, m));
    }
    Span::Inside
}

/// Deterministic area-weighted low-discrepancy seeds `(leaf index, local point)`.
///
/// Leaves are chosen by a golden-ratio sequence through the cumulative leaf-area distribution
/// (proportional, stratified allocation), and points within each leaf follow an R2 sequence
/// with a per-leaf Cranley-Patterson offset derived from `seed`.
pub(crate) fn surface_seeds(leaves: &[Aabb], n: usize, seed: u64) -> Vec<(usize, V3)> {
    const INV_PHI: f64 = 0.618_033_988_749_894_8;
    const PHI3: f64 = 1.220_744_084_605_759_5;
    let alpha = [1.0 / PHI3, 1.0 / (PHI3 * PHI3), 1.0 / (PHI3 * PHI3 * PHI3)];

    let mut cdf = Vec::with_capacity(leaves.len());
    let mut acc = 0.0;
    for l in leaves {
        let d = l.diag();
        acc += (d * d).max(1e-30);
        cdf.push(acc);
    }
    for c in &mut cdf {
        *c /= acc;
    }

    let u0 = unit(splitmix(seed));
    let mut counts = vec![0usize; leaves.len()];
    (0..n)
        .map(|i| {
            let u = (u0 + i as f64 * INV_PHI).fract();
            let j = cdf.partition_point(|&c| c <= u).min(leaves.len() - 1);
            let k = counts[j];
            counts[j] += 1;
            let h = splitmix(seed ^ (j as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let off = [unit(h), unit(splitmix(h)), unit(splitmix(splitmix(h)))];
            let l = &leaves[j];
            let e = l.extents();
            let p = std::array::from_fn(|a| l.lo[a] + (off[a] + (k + 1) as f64 * alpha[a]).fract() * e[a]);
            (j, p)
        })
        .collect()
}

fn summarize(name: &str, pose: &RigidTransform, xray: &ShapeXray, opts: &WallOptions) -> WallThicknessResult {
    let chords: Vec<_> = xray.measurements().collect();
    let n_valid = chords.len();
    let q = |f: f64| {
        if n_valid == 0 { f64::INFINITY } else { chords[((n_valid - 1) as f64 * f).round() as usize].thickness }
    };
    let thinnest = q(0.0);
    let n_violations = opts.min_wall_mm.map_or(0, |w| chords.iter().take_while(|c| xray.below(c.thickness, w)).count());
    let violation_area_frac = if n_valid > 0 { n_violations as f64 / n_valid as f64 } else { 0.0 };
    let e = xray.local_aabb.extents();
    let max_extent = e[0].max(e[1]).max(e[2]);
    let slenderness_ratio = (thinnest > 0.0 && thinnest.is_finite()).then(|| max_extent / thinnest);

    let sep = (2.0 * thinnest).max(0.5);
    let mut thin_spots: Vec<WallSpot> = Vec::new();
    for c in &chords {
        if thin_spots.len() >= MAX_THIN_SPOTS {
            break;
        }
        let s = c.placed(pose);
        if thin_spots.iter().all(|t| dist(t.point_a, s.point_a) > sep && dist(t.point_b, s.point_a) > sep && dist(t.point_a, s.point_b) > sep && dist(t.point_b, s.point_b) > sep) {
            thin_spots.push(s);
        }
    }

    let mut dfm_flags = Vec::new();
    if n_valid > 0 {
        for (lim, flag) in [
            (FDM_MIN_WALL_MM, DfmFlag::FdmThinWall),
            (SLA_MIN_WALL_MM, DfmFlag::SlaThinWall),
            (CNC_MIN_WALL_MM, DfmFlag::CncThinWall),
            (INJECTION_MOLD_MIN_WALL_MM, DfmFlag::InjectionMoldThinWall),
        ] {
            if xray.below(thinnest, lim) {
                dfm_flags.push(flag);
            }
        }
        if slenderness_ratio.is_some_and(|s| s > HIGH_SLENDERNESS_RATIO) {
            dfm_flags.push(DfmFlag::HighSlenderness);
        }
        if dfm_flags.is_empty() {
            dfm_flags.push(DfmFlag::PassedAllDfm);
        }
    }

    WallThicknessResult {
        part: name.to_string(),
        passed: opts.min_wall_mm.map(|w| n_valid > 0 && !xray.below(thinnest, w)),
        thinnest_measured_mm: thinnest,
        p01_mm: q(0.01),
        p05_mm: q(0.05),
        median_mm: q(0.5),
        worst_point_a: chords.first().map(|c| pose.apply_point(c.a)),
        worst_point_b: chords.first().map(|c| pose.apply_point(c.b)),
        n_rays: xray.stats.n_rays,
        n_valid_hits: n_valid,
        n_rejected_exterior_midpoint: xray.stats.n_rejected_exterior_midpoint,
        n_rejected_opening_angle: xray.stats.n_rejected_opening_angle,
        n_violations,
        violation_area_frac,
        slenderness_ratio,
        min_wall_mm: opts.min_wall_mm,
        max_opening_deg: opts.max_opening_deg,
        dfm_flags,
        thin_spots,
        wall_ms: xray.ms,
        backend: "cpu-rayon".into(),
    }
}

#[inline]
fn contains(b: &Aabb, p: V3) -> bool {
    (0..3).all(|i| p[i] >= b.lo[i] && p[i] <= b.hi[i])
}

#[inline]
fn dist(a: V3, b: V3) -> f64 {
    norm(sub(a, b))
}

/// Orthonormal tangent pair for unit normal `n`.
fn tangents(n: V3) -> (V3, V3) {
    let a = if n[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let c = cross(n, a);
    let cn = norm(c);
    let t1 = [c[0] / cn, c[1] / cn, c[2] / cn];
    (t1, cross(n, t1))
}

#[inline]
fn splitmix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn unit(x: u64) -> f64 {
    (x >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dfm::{DfmOptions, DfmReport, check_dfm};
    use crate::types::PrecisionPreset;

    fn plates(thickness: f64) -> AssemblyScene {
        let src = format!(
            r#"(import "std")
            (param gauge {thickness})
            (body plate (shape (box 10 10 gauge)) (attr process "fdm"))
            (assembly root (for i (range 12) (instance p-$i plate (at (rot-x (* i 15)) (move (* i 15) 0 0)))))"#
        );
        AssemblyScene::load_str(&src, "plates.ink", std::path::Path::new("."), None).unwrap()
    }

    #[test]
    fn dfm_measures_twelve_placements_once_and_reports_each_as_if_alone() {
        let scene = plates(0.6);
        assert_eq!((scene.parts.len(), scene.shapes.len()), (12, 1));
        let opts = DfmOptions { n_samples: 256, max_findings_per_check: 2, ..Default::default() };
        XRAYS.set(0);
        let report = check_dfm(&scene, &opts).unwrap();
        assert_eq!(XRAYS.get(), 1);
        assert!(!report.with_code("fdm_thin_wall").is_empty());
        let mut diagnostics = Vec::new();
        for part in &scene.parts {
            let single = DfmOptions { parts: Some(vec![part.name.clone()]), ..opts.clone() };
            diagnostics.extend(check_dfm(&scene, &single).unwrap().diagnostics);
        }
        assert_eq!(report, DfmReport::from_diagnostics(opts.process, 12, diagnostics, report.wall_ms));
    }

    #[test]
    fn distinct_shapes_do_not_share_chords() {
        let src = r#"(import "std")
            (body thin (shape (box 10 10 0.6))) (body thick (shape (box 10 10 1.2)))
            (assembly root (instance a thin) (instance b thick) (instance c thin))"#;
        let scene = AssemblyScene::load_str(src, "two.ink", std::path::Path::new("."), None).unwrap();
        XRAYS.set(0);
        let reports = check_all_walls(&scene, &WallOptions { min_wall_mm: Some(0.8), n_samples: 256, ..Default::default() }).unwrap();
        assert_eq!(reports.iter().map(|r| r.passed).collect::<Vec<_>>(), [Some(false), Some(true), Some(false)]);
        assert_eq!(XRAYS.get(), 2);
    }

    #[test]
    fn wall_reuse_is_local_to_one_evaluation_and_preserves_world_chords() {
        let base = WallOptions { n_samples: 256, ..Default::default() };
        for scene in [plates(0.8), plates(1.2)] {
            for opts in [
                base.clone(),
                WallOptions { n_samples: 512, ..base },
                WallOptions { seed: 17, ..base },
                WallOptions { at_time_s: 1.0, ..base },
                WallOptions { precision: PrecisionPreset::Fine, ..base },
                WallOptions { max_opening_deg: 10.0, ..base },
            ] {
                XRAYS.set(0);
                let walls = WallMeasurements::new(&scene, opts.clone()).unwrap();
                let first = walls.part(0, None).unwrap().report;
                let rotated = walls.part(3, None).unwrap();
                let chords: Vec<_> = rotated.chords().collect();
                assert_eq!(chords.len(), first.n_valid_hits);
                assert!(chords.len() > MAX_THIN_SPOTS);
                assert_ne!(first.worst_point_a, Some(chords[0].point_a));
                assert_eq!(XRAYS.get(), 1);
                for limit in [first.thinnest_measured_mm, first.thinnest_measured_mm + 2e-6] {
                    let mut shared = walls.part(3, Some(limit)).unwrap().report;
                    let (solo, stats) = check_wall_thickness_detailed(&scene, 3, &WallOptions { min_wall_mm: Some(limit), ..opts }).unwrap();
                    shared.wall_ms = solo.wall_ms;
                    assert_eq!(shared, solo);
                    assert_eq!(shared.passed, Some(limit == first.thinnest_measured_mm));
                    assert_eq!(rotated.xray.stats, stats);
                    assert_eq!(shared.thin_spots[0], chords[0]);
                }
            }
        }
    }

    #[test]
    fn wall_measurements_in_rayon_does_not_deadlock() {
        use std::sync::mpsc;
        use std::time::Duration;

        let scene = plates(0.6);
        let opts = WallOptions { n_samples: 256, ..Default::default() };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(16).build().unwrap();
            let mut last = Vec::new();
            for _ in 0..4 {
                let walls = WallMeasurements::new(&scene, opts.clone()).unwrap();
                last = pool.install(|| {
                    let (_, res) = rayon::join(
                        || walls.part(0, Some(0.8)).unwrap().report.passed,
                        || (0..scene.parts.len()).into_par_iter().map(|i| walls.part(i, Some(0.8)).unwrap().report.passed).collect::<Vec<_>>(),
                    );
                    res
                });
            }
            _ = tx.send(last);
        });
        let passed = rx.recv_timeout(Duration::from_secs(60)).expect("WallMeasurements::part deadlocked inside 16-thread Rayon par_iter");
        assert_eq!(passed, vec![Some(false); 12]);
    }
}
