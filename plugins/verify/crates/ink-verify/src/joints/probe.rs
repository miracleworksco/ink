//! One part sampled in another's frame.

use crate::octree::{PointClass, SdfOctree};
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, LocalShape};
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_point};

const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// The four axes across, and the four ways between.
pub(crate) const DIRS8: [[f64; 2]; 8] = [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0], [H, H], [-H, H], [H, -H], [-H, -H]];
/// Which of them are opposite.
pub(crate) const OPPOSITE: [(usize, usize); 4] = [(0, 1), (2, 3), (4, 7), (5, 6)];

/// Precomputed neighbor evaluator in an anchor part's local frame (one rigid transform per probe,
/// direct octree short-circuiting without per-eval `OnceLock` loads).
pub(crate) struct RelPart<'a> {
    pub idx: usize,
    pub shape: &'a LocalShape,
    pub oct: Option<&'a SdfOctree>,
    pub rel_pose: RigidTransform,
    pub local_aabb: Aabb,
    pub can_cull: bool,
}

impl<'a> RelPart<'a> {
    pub fn new(scene: &'a AssemblyScene, anchor_pose: &RigidTransform, other_idx: usize) -> Self {
        Self::at(scene, anchor_pose, other_idx, &scene.parts[other_idx].pose)
    }

    /// As [`RelPart::new`], with the other part at `other_pose`.
    pub fn at(scene: &'a AssemblyScene, anchor_pose: &RigidTransform, other_idx: usize, other_pose: &RigidTransform) -> Self {
        let shape = &scene.shapes[scene.parts[other_idx].shape_id];
        let oct = (!shape.depends_on_t).then(|| shape.octree_if_built()).flatten();
        Self { idx: other_idx, shape, oct, rel_pose: other_pose.inverse().compose(anchor_pose), local_aabb: shape.local_aabb, can_cull: !shape.depends_on_t && shape.bounds_proven }
    }

    /// The same part, asked in a frame moved by `off` across the anchor's axis.
    pub fn beside(mut self, off: [f64; 2]) -> Self {
        self.rel_pose = self.rel_pose.compose(&RigidTransform::from_translation([off[0], off[1], 0.0]));
        self
    }

    #[inline]
    pub fn eval(&self, local_pt: V3, ctx: &Ctx) -> f64 {
        let q = self.rel_pose.apply_point(local_pt);
        let t = self.oct.map_or(&self.shape.tape, |oct| oct.tape_at(q, &self.shape.tape));
        eval_point(t, ctx, q)
    }

    /// Evaluate the SDF only when `local_pt` is NOT proven outside the part by its AABB or octree;
    /// returns `None` if proven strictly outside (`f > 0`), avoiding full tape evaluation on
    /// empty-space probes checking strict penetration (`f < -tol` for `tol > 0`).
    #[inline]
    pub fn eval_if_not_outside(&self, local_pt: V3, ctx: &Ctx) -> Option<f64> {
        let q = self.rel_pose.apply_point(local_pt);
        if !q[0].is_finite() || !q[1].is_finite() || !q[2].is_finite() {
            return None;
        }
        if self.can_cull
            && (q[0] < self.local_aabb.lo[0]
                || q[0] > self.local_aabb.hi[0]
                || q[1] < self.local_aabb.lo[1]
                || q[1] > self.local_aabb.hi[1]
                || q[2] < self.local_aabb.lo[2]
                || q[2] > self.local_aabb.hi[2])
        {
            return None;
        }
        if let Some(oct) = self.oct {
            return match oct.classify_point(q, &self.shape.tape) {
                PointClass::Outside => None,
                PointClass::Inside => Some(eval_point(&self.shape.tape, ctx, q)),
                PointClass::Boundary(t) => Some(eval_point(t, ctx, q)),
            };
        }
        Some(eval_point(&self.shape.tape, ctx, q))
    }

    #[inline]
    pub fn is_solid(&self, local_pt: V3, ctx: &Ctx) -> bool {
        let q = self.rel_pose.apply_point(local_pt);
        if !q[0].is_finite() || !q[1].is_finite() || !q[2].is_finite() {
            return false;
        }
        if self.can_cull
            && (q[0] < self.local_aabb.lo[0]
                || q[0] > self.local_aabb.hi[0]
                || q[1] < self.local_aabb.lo[1]
                || q[1] > self.local_aabb.hi[1]
                || q[2] < self.local_aabb.lo[2]
                || q[2] > self.local_aabb.hi[2])
        {
            return false;
        }
        if let Some(oct) = self.oct {
            return match oct.classify_point(q, &self.shape.tape) {
                PointClass::Outside => false,
                PointClass::Inside => true,
                PointClass::Boundary(t) => {
                    let v = eval_point(t, ctx, q);
                    v.is_finite() && v < 0.0
                }
            };
        }
        let v = eval_point(&self.shape.tape, ctx, q);
        v.is_finite() && v < 0.0
    }

    #[inline]
    pub fn aabb_hits_sphere(&self, local_center: V3, radius: f64) -> bool {
        if !self.can_cull {
            return true;
        }
        let c = self.rel_pose.apply_point(local_center);
        !(c[0] + radius < self.local_aabb.lo[0]
            || c[0] - radius > self.local_aabb.hi[0]
            || c[1] + radius < self.local_aabb.lo[1]
            || c[1] - radius > self.local_aabb.hi[1]
            || c[2] + radius < self.local_aabb.lo[2]
            || c[2] - radius > self.local_aabb.hi[2])
    }
}
