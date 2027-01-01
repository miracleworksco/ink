//! Swept proofs for a mover that is not a scene part (an analytic tool envelope, a fixture):
//! the same prover as [`check_swept`](super::check_swept), with the mover supplied as a shape
//! and pose instead of named scene parts.

use super::body::{Body, Need, Tolerance};
use super::pair::Pair;
use super::path::segments_of;
use super::{Proofs, sweep_bounds, validate_options};
use crate::rigid::{IntervalRigid, RigidTransform};
use crate::scene::{AssemblyScene, LocalShape};
use crate::types::{SweptOptions, SweptPath, SweptResult};

/// Verify continuous zero-tunneling motion of an arbitrary external solid (`mover_shape` at
/// `mover_pose`, e.g., an analytic tool envelope) along `path` against `placed_indices` in
/// `scene`, without mutating or cloning `scene`.
pub fn check_swept_custom_mover_indices(
    scene: &AssemblyScene,
    mover_name: &str,
    mover_shape: &LocalShape,
    mover_pose: RigidTransform,
    placed_indices: &[usize],
    path: &SweptPath,
    opts: &SweptOptions,
) -> Result<SweptResult, String> {
    check_custom_mover_with_budget(scene, mover_name, mover_shape, mover_pose, placed_indices, path, opts, super::Budget::full())
}

/// [`check_swept_custom_mover_indices`], spending no more than `budget`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_custom_mover_with_budget(
    scene: &AssemblyScene,
    mover_name: &str,
    mover_shape: &LocalShape,
    mover_pose: RigidTransform,
    placed_indices: &[usize],
    path: &SweptPath,
    opts: &SweptOptions,
    budget: super::Budget<'_>,
) -> Result<SweptResult, String> {
    let started = std::time::Instant::now();
    validate_options(opts)?;
    let tol = Tolerance::of(opts.precision.tol_mm());
    let clearance = opts.min_clearance_mm;

    if !mover_shape.bounds_proven {
        return Err(format!("custom mover '{mover_name}' has no certified bounding box; swept proof requires bounded shapes"));
    }
    for &i in placed_indices {
        if i >= scene.parts.len() {
            return Err(format!("placed part index {i} out of range"));
        }
        if !scene.shapes[scene.parts[i].shape_id].bounds_proven {
            return Err(format!("part '{}' has no certified bounding box (unbounded or extent search did not finish); swept proof requires bounded shapes", scene.parts[i].name));
        }
    }
    let sliding = scene.resolve_parts(&opts.sliding_parts, "sliding")?;
    let segments = segments_of(path)?;

    let (ctx, poses) = if opts.at_time_s == scene.ctx.t {
        (scene.ctx.clone(), scene.parts.iter().map(|p| p.pose).collect::<Vec<_>>())
    } else {
        if mover_shape.depends_on_t {
            return Err(format!(
                "custom mover '{mover_name}' changes shape over time and its bounds were taken at t = {} s; load the scene at t = {} s",
                scene.ctx.t, opts.at_time_s
            ));
        }
        if let Some(&i) = placed_indices.iter().find(|&&i| scene.parts[i].deforms) {
            return Err(format!(
                "part '{}' changes shape over time and its bounds were taken at t = {} s; load the scene at t = {} s",
                scene.parts[i].name, scene.ctx.t, opts.at_time_s
            ));
        }
        if let Some(&i) = placed_indices.iter().find(|&&i| scene.parts[i].depends_on_time_solve) {
            return Err(format!("part '{}' depends on a time-dependent solve evaluated at t = {} s; load the scene at t = {} s", scene.parts[i].name, scene.ctx.t, opts.at_time_s));
        }
        let (ctx, poses, _) = scene.poses_at(opts.at_time_s);
        (ctx, poses)
    };

    let mover = Body::of(mover_shape, &ctx);
    let mut proofs = Proofs::default();
    for (k, seg) in segments.iter().enumerate() {
        let base = seg.before.compose(&IntervalRigid::from_rigid(&mover_pose));
        let (swept, speed) = sweep_bounds(k, seg, &base, mover, mover_name)?;
        for &o in placed_indices {
            let need = if clearance > 0.0 && !sliding.contains(&o) { Need::Clearance(clearance) } else { Need::Contact };
            let obstacle = Body::of(&scene.shapes[scene.parts[o].shape_id], &ctx);
            let bounds = poses[o].apply_aabb(&obstacle.shape.local_aabb);
            proofs.add(k, mover_name, &scene.parts[o].name, &swept, &bounds, need, || {
                Pair::new(seg, mover, &base, obstacle, &poses[o], need, tol, speed, None, false).map(Pair::of_tool)
            });
        }
    }
    let placed = placed_indices.iter().map(|&i| scene.parts[i].name.clone()).collect();
    Ok(proofs.conclude(&segments, tol, budget, clearance, vec![mover_name.to_string()], placed, started))
}

/// Name-based convenience wrapper around [`check_swept_custom_mover_indices`].
pub fn check_swept_custom_mover(
    scene: &AssemblyScene,
    mover_name: &str,
    mover_shape: &LocalShape,
    mover_pose: RigidTransform,
    placed_parts: Option<&[String]>,
    path: &SweptPath,
    opts: &SweptOptions,
) -> Result<SweptResult, String> {
    let placed_indices: Vec<usize> = match placed_parts {
        Some(list) => scene.resolve_parts(list, "placed")?,
        None => (0..scene.parts.len()).collect(),
    };
    check_swept_custom_mover_indices(scene, mover_name, mover_shape, mover_pose, &placed_indices, path, opts)
}
