//! Exact-SDF pairwise clearance, penetration depth, and witness points.
//!
//! `pair_query` bounds the signed clearance of two placed solids with outward-rounded
//! interval arithmetic: a reported bound is a proof, not a sample. Signed clearance is the
//! distance between the solids where they are apart, and `min max(f_A, f_B)` (negative)
//! where their interiors meet.
//!
//! 1. **AABB rejection**: world boxes farther apart than `max_dist_mm` return at once.
//! 2. **Dual-tree branch and bound** (the lower bound): each solid is covered by boxes in
//!    its own frame, its `SdfOctree`'s while its tape is long (built once per unique shape),
//!    halved on demand below that. A pair of boxes, one from each cover, is bounded by
//!    - the gap between the boxes;
//!    - the half-space each box confines its solid to, one per term of the field whose
//!      partials are bounded over the box (a face, or each face at an edge);
//!    - one box's surroundings against the other's field: the field above 0 throughout the
//!      region within reach of the first box's solid, by its range or to first order.
//!
//!    The smallest bound over the open pairs bounds the clearance for any field: no slope
//!    bound is assumed. Most pairs whose world boxes overlap are far apart, and the boxes
//!    alone prove it without one evaluation of a witness.
//! 3. **Local search** (the upper bound): alternating surface projection with sliding along
//!    faces and edges finds a closest pair, whose points are then proven to lie in their
//!    solids. A point proven strictly inside both is an overlap witness.
//! 4. **Single-frame branch and bound** (an overlap): once a witness exists, the minimum of
//!    `max(f_A, f_B)` is bounded on boxes of one solid's frame.
//!
//! This is what movement, build order, retention and tool access measure with. Whether parts
//! clash is `ink interfere`'s to say, never this.
//!
//! What is not proven is reported as such. A search that runs out of budget returns the
//! bounds it has (`sdf_bounded`). Contact is proven to the preset's tolerance in depth: an
//! overlap shallower than that is sought by descent but not excluded, and the lower bound
//! says how deep one could be.

mod bounds;
mod geom;
mod overlap;
mod query;
mod search;
mod side;

pub use geom::prepare_shape;

use crate::rigid::{IntervalRigid, RigidTransform};
use crate::scene::LocalShape;
use crate::types::{PairQueryResult, PrecisionPreset};
use geom::Rel;
use ink_core::V3;
use ink_core::eval::Ctx;
use overlap::Overlap;
use query::{Query, Separation};
use side::Side;

#[derive(Clone, Debug)]
pub struct NarrowphaseOptions {
    /// Pairs proven farther apart than `max_dist_mm` may early-exit with a certified lower bound.
    pub max_dist_mm: f64,
    /// Precision preset controlling convergence tolerance.
    pub precision: PrecisionPreset,
}

impl Default for NarrowphaseOptions {
    fn default() -> Self {
        Self { max_dist_mm: f64::INFINITY, precision: PrecisionPreset::Standard }
    }
}

/// A certified upper bound at or below this is reported as contact (distance 0).
pub const CONTACT_EPS_MM: f64 = 1.0e-6;

const NONE: u32 = u32::MAX;
const OPEN: u8 = 0;
const SPLIT: u8 = 1;
const TERMINAL: u8 = 2;
const EMPTY: u8 = 3;
const LIN_UNTRIED: u8 = 0;
const LIN_NONE: u8 = 1;
const LIN_SOME: u8 = 2;

/// Work limits per pair: the search stops there and reports the bounds it has proven.
/// `work` counts tape instructions evaluated, so a long tape gets fewer boxes than a short
/// one and a pair's time stays bounded whatever its shapes.
#[derive(Clone, Copy)]
struct Budget {
    pops: usize,
    cells: usize,
    work: u64,
}

fn budget_for(p: PrecisionPreset) -> Budget {
    let (pops, work) = match p {
        PrecisionPreset::Draft => (4_000, 600_000),
        PrecisionPreset::Standard => (30_000, 2_500_000),
        PrecisionPreset::Fine => (60_000, 6_000_000),
        PrecisionPreset::PressFit => (120_000, 12_000_000),
        PrecisionPreset::Metrology => (300_000, 40_000_000),
    };
    Budget { pops, cells: 2 * pops, work }
}

/// Evaluating partials over a box costs about this many plain range evaluations.
const GRAD_COST: u64 = 6;
/// A pair's own arithmetic, in tape instructions.
const PAIR_COST: u64 = 48;

fn far_result(lb: f64, decided_by: &str, n_evals: usize, t0: std::time::Instant) -> PairQueryResult {
    PairQueryResult {
        min_distance_mm: lb,
        max_penetration_mm: 0.0,
        signed_clearance_mm: lb,
        lower_bound_mm: lb,
        upper_bound_mm: f64::INFINITY,
        witness_a: None,
        witness_b: None,
        is_penetrating: false,
        overlap_mm3: None,
        overlap_bounds_mm3: None,
        decided_by: decided_by.into(),
        n_evals,
        wall_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Exact SDF pairwise clearance & interference query between two placed rigid shapes.
///
/// `lower_bound_mm <= signed clearance <= upper_bound_mm` always holds. `decided_by` says how
/// far the proof got:
/// - `aabb`, `octree_pruned`, `sdf_far`: proven farther apart than `max_dist_mm` (by the
///   world boxes, the covers' boxes, or the fields); the clearance reported is the bound.
/// - `sdf_exact`: apart, the witness distance and the proven bound within the tolerance.
/// - `contact`: touching, with no overlap deeper than the tolerance possible.
/// - `sdf_bounded`: out of budget or resolution; the bounds are those proven so far.
/// - `overlap_witness`: a point proven strictly inside both; `max_penetration_mm` is the
///   depth of the deepest one found, `lower_bound_mm` the deepest any could be.
/// - `unbounded`: a placement or bounds that are not finite; nothing is proven.
pub fn pair_query(shape_a: &LocalShape, pose_a: &RigidTransform, shape_b: &LocalShape, pose_b: &RigidTransform, ctx: &Ctx, opts: &NarrowphaseOptions) -> PairQueryResult {
    let t0 = std::time::Instant::now();
    let aabb_a = pose_a.apply_aabb(&shape_a.local_aabb);
    let aabb_b = pose_b.apply_aabb(&shape_b.local_aabb);
    if !(shape_a.bounds_proven && shape_b.bounds_proven && aabb_a.is_valid() && aabb_b.is_valid()) {
        return PairQueryResult { lower_bound_mm: f64::NEG_INFINITY, signed_clearance_mm: 0.0, min_distance_mm: 0.0, ..far_result(0.0, "unbounded", 0, t0) };
    }
    let aabb_gap = aabb_a.gap_down(&aabb_b);
    let max_dist = if opts.max_dist_mm.is_nan() { f64::INFINITY } else { opts.max_dist_mm.max(0.0) };
    if aabb_gap > max_dist {
        return far_result(aabb_gap, "aabb", 0, t0);
    }
    let tol = opts.precision.tol_mm();
    let budget = budget_for(opts.precision);
    let mut q = Query {
        a: Side::new(shape_a, pose_a, ctx, 0.25 * tol, budget.cells),
        b: Side::new(shape_b, pose_b, ctx, 0.25 * tol, budget.cells),
        ba: Rel::new(pose_b, pose_a),
        ab: Rel::new(pose_a, pose_b),
        tol,
        max_dist,
        budget,
        ub: f64::INFINITY,
        wa: [0.0; 3],
        wb: [0.0; 3],
        pen: None,
        one_sided: true,
    };
    let outcome = q.separate();
    let evals = |q: &Query| q.a.n_evals + q.b.n_evals;
    let wall = |t0: std::time::Instant| t0.elapsed().as_secs_f64() * 1000.0;
    match outcome {
        Separation::Far(lb) => {
            let lb = if aabb_gap > 0.0 { lb.max(aabb_gap) } else { lb };
            let by = if q.a.refined || q.b.refined { "sdf_far" } else { "octree_pruned" };
            let mut r = far_result(lb, by, evals(&q), t0);
            if q.ub.is_finite() {
                (r.upper_bound_mm, r.witness_a, r.witness_b) = (q.ub, Some(q.wa), Some(q.wb));
                r.lower_bound_mm = lb.min(q.ub);
                r.min_distance_mm = r.lower_bound_mm;
                r.signed_clearance_mm = r.lower_bound_mm;
            }
            r
        }
        Separation::Bounded(lb) => {
            // Overlapping AABBs (`aabb_gap == 0`) do NOT prove `clearance >= 0`; never let 0
            // erase a negative lower bound from an unresolved search.
            let lb = if aabb_gap > 0.0 { lb.max(aabb_gap) } else { lb }.min(q.ub);
            let contact = q.ub <= CONTACT_EPS_MM;
            // With no witness the distance is known only from below.
            let dist = if contact {
                0.0
            } else if q.ub.is_finite() {
                q.ub
            } else {
                lb.max(0.0)
            };
            let lb = if contact { lb.min(0.0) } else { lb };
            let tight = opts.precision.resolves_clearance(lb, q.ub);
            PairQueryResult {
                min_distance_mm: dist,
                max_penetration_mm: 0.0,
                signed_clearance_mm: dist,
                lower_bound_mm: lb,
                upper_bound_mm: q.ub,
                witness_a: q.ub.is_finite().then_some(q.wa),
                witness_b: q.ub.is_finite().then_some(q.wb),
                is_penetrating: false,
                overlap_mm3: None,
                overlap_bounds_mm3: None,
                decided_by: (if !tight {
                    "sdf_bounded"
                } else if contact {
                    "contact"
                } else {
                    "sdf_exact"
                })
                .into(),
                n_evals: evals(&q),
                wall_ms: wall(t0),
            }
        }
        Separation::Penetrating => {
            let (start, _) = q.pen.expect("an overlap witness");
            measure(&mut q.a, &mut q.b, start, opts, t0)
        }
    }
}

/// The depth of an overlap, measured from `start`, a point proven strictly inside both.
fn measure<'a>(a: &mut Side<'a>, b: &mut Side<'a>, start: V3, opts: &NarrowphaseOptions, t0: std::time::Instant) -> PairQueryResult {
    let (tol, budget) = (opts.precision.tol_mm(), budget_for(opts.precision));
    let a_frame = a.shape.local_aabb.volume() <= b.shape.local_aabb.volume();
    let (f, o) = if a_frame { (&mut *a, &mut *b) } else { (&mut *b, &mut *a) };
    let back = IntervalRigid::relative(o.pose, f.pose).apply_aabb(&o.shape.local_aabb);
    let region = f.shape.local_aabb.intersect(&back).unwrap_or(f.shape.local_aabb);
    let rel = IntervalRigid::relative(f.pose, o.pose);
    let mut ov = Overlap { f, o, rel, region, tol };
    let is_draft = opts.precision == PrecisionPreset::Draft;
    let (d_max, d_in, deepest) = ov.depth_geom(start, budget.work / 20, is_draft);
    PairQueryResult {
        min_distance_mm: 0.0,
        max_penetration_mm: d_in,
        // Not `-d_in`, which reports a depth of 0 as "-0.0 mm".
        signed_clearance_mm: 0.0 - d_in,
        lower_bound_mm: 0.0 - d_max,
        upper_bound_mm: 0.0 - d_in,
        witness_a: Some(deepest),
        witness_b: Some(deepest),
        is_penetrating: true,
        overlap_mm3: None,
        overlap_bounds_mm3: None,
        decided_by: "overlap_witness".into(),
        n_evals: a.n_evals + b.n_evals,
        wall_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}
