//! The cheap way to find a block: points inside the tool tested against the parts.

use super::TOOL_SAMPLES;
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, LocalShape};
use ink_core::V3;
use ink_core::interval::I;

/// Points inside a tool's envelope, in its own frame: a grid over its bounding box, finer
/// across its thin directions, kept where the field is negative.
pub(super) fn interior_points(shape: &LocalShape, scene: &AssemblyScene) -> Vec<V3> {
    let (lo, ext) = (shape.local_aabb.lo, shape.local_aabb.extents());
    let spacing = (ext[0] * ext[1] * ext[2] / TOOL_SAMPLES).cbrt();
    let n: [usize; 3] = std::array::from_fn(|k| ((ext[k] / spacing).ceil() as usize).clamp(6, 96));
    let at = |k: usize, i: usize| lo[k] + ext[k] * (i as f64 + 0.5) / n[k] as f64;
    let mut points = Vec::new();
    for i in 0..n[0] {
        for j in 0..n[1] {
            for l in 0..n[2] {
                let p = [at(0, i), at(1, j), at(2, l)];
                if shape.eval_local(p, &scene.ctx) < 0.0 {
                    points.push(p);
                }
            }
        }
    }
    points
}

/// The first of `obstacles` the posed tool is proven to overlap, and where: one of the tool's
/// `points` with the cube of half-width `depth` about it inside both.
pub(super) fn overlap(scene: &AssemblyScene, shape: &LocalShape, points: &[V3], pose: &RigidTransform, obstacles: &[usize], depth: f64) -> Option<(usize, V3)> {
    let reach = pose.apply_aabb(&shape.local_aabb);
    let near: Vec<usize> = obstacles.iter().copied().filter(|&i| reach.intersect(&scene.parts[i].world_aabb).is_some()).collect();
    if near.is_empty() {
        return None;
    }
    let mut slots = Vec::new();
    const COARSE_STRIDE: usize = 16;

    let pose_inv = pose.inverse();
    // Two-pass coarse-then-fine check per obstacle: coarse stride catches solid obstructions in
    // ~1/16th the queries, while the fine pass preserves 100% point coverage for thin slivers.
    for &i in &near {
        let part = &scene.parts[i];
        let Some(inter) = reach.intersect(&part.world_aabb) else { continue };
        let tool_cull = pose_inv.apply_aabb(&inter);
        let obstacle = &scene.shapes[part.shape_id];
        let rel_pose = part.pose.inverse().compose(pose);

        let mut test_point = |local: V3| -> Option<V3> {
            if local[0] < tool_cull.lo[0]
                || local[0] > tool_cull.hi[0]
                || local[1] < tool_cull.lo[1]
                || local[1] > tool_cull.hi[1]
                || local[2] < tool_cull.lo[2]
                || local[2] > tool_cull.hi[2]
            {
                return None;
            }
            let q_obs = rel_pose.apply_point(local);
            if !obstacle.is_solid_local(q_obs, &scene.ctx) {
                return None;
            }
            let p = pose.apply_point(local);
            // The proof: both fields negative over the whole cube about the point.
            let cube = p.map(|v| I::new(v - depth, v + depth));
            if obstacle.eval_world_interval(&cube, &part.pose, &scene.ctx, &mut slots).hi < 0.0 && shape.eval_world_interval(&cube, pose, &scene.ctx, &mut slots).hi < 0.0 {
                return Some(p);
            }
            None
        };

        for &local in points.iter().step_by(COARSE_STRIDE) {
            if let Some(p) = test_point(local) {
                return Some((i, p));
            }
        }
        for (idx, &local) in points.iter().enumerate() {
            if idx % COARSE_STRIDE == 0 {
                continue;
            }
            if let Some(p) = test_point(local) {
                return Some((i, p));
            }
        }
    }
    None
}
