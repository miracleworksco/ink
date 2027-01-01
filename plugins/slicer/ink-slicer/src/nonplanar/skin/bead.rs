//! Form conformal bead runs, splitting at substrate steps, and plan their wipe tails.

use super::NonPlanarPath;
use crate::error::Result;
use crate::nonplanar::config::{Resolved, STEP_MARGIN_MM, Substrate};
use crate::nonplanar::footprint::{MIN_PIECE_MM, dist3};

/// The wipe at the end of a path: points walked back along it from its last point, for up to
/// `dist` mm, cut back to the farthest one the nozzle `lifts` off from. Each stretch of it runs
/// along a bead of the path, so it rides the surface that bead was certified on. Empty when no
/// stretch of at least [`MIN_PIECE_MM`] is left.
pub(super) fn wipe_back(
    points: &[[f64; 3]],
    dist: f64,
    mut lifts: impl FnMut([f64; 3]) -> Result<bool>,
) -> Result<Vec<[f64; 3]>> {
    let mut wipe: Vec<[f64; 3]> = Vec::new();
    let Some(&last) = points.last() else {
        return Ok(wipe);
    };
    let mut at = last;
    let mut left = dist;
    for &p in points.iter().rev().skip(1) {
        if left < MIN_PIECE_MM {
            break;
        }
        let d = dist3(at, p);
        if d > left {
            let t = left / d;
            wipe.push(std::array::from_fn(|a| at[a] + t * (p[a] - at[a])));
            break;
        }
        wipe.push(p);
        left -= d;
        at = p;
    }
    while let Some(&end) = wipe.last() {
        let prev = wipe.len().checked_sub(2).map_or(last, |k| wipe[k]);
        if dist3(prev, end) >= MIN_PIECE_MM && lifts(end)? {
            break;
        }
        wipe.pop();
    }
    Ok(wipe)
}

/// Bead geometry and speed for one run of surface points. A stretch whose height crosses a
/// step in the planar layers under the skin is cut at the step, so every bead segment lies on
/// one layer and is as thick as the gap down to that layer.
pub(super) fn build_path(pts: &[[f64; 3]], r: &Resolved, substrate: &Substrate) -> NonPlanarPath {
    // Surface points and the cuts between them, flagged.
    let mut marked: Vec<([f64; 3], bool)> = Vec::with_capacity(pts.len() + 8);
    marked.extend(pts.first().map(|&p| (p, false)));
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        for z in substrate.steps_between(a[2], b[2], STEP_MARGIN_MM) {
            let t = (z - a[2]) / (b[2] - a[2]);
            marked.push((
                [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), z],
                true,
            ));
        }
        marked.push((b, false));
    }
    // A cut that lands within a sliver of a surface point takes that point's place, so the
    // bead still changes thickness exactly on the step and no sliver is written.
    let near_cut = |k: usize| {
        [k.wrapping_sub(1), k + 1].iter().any(|&n| {
            marked
                .get(n)
                .is_some_and(|&(q, cut)| cut && dist3(q, marked[k].0) < MIN_PIECE_MM)
        })
    };
    let mut points: Vec<[f64; 3]> = Vec::with_capacity(marked.len());
    for (k, &(p, is_cut)) in marked.iter().enumerate() {
        if !is_cut && near_cut(k) {
            continue;
        }
        // Two cuts that land within a sliver of each other (e.g. a perimeter bead grazing
        // tangent to a substrate step) collapse to one point on the step so no micro-segment
        // with coarse E quantisation is emitted.
        if let Some(last) = points.last_mut()
            && dist3(*last, p) < MIN_PIECE_MM
        {
            if is_cut {
                *last = [
                    0.5 * (last[0] + p[0]),
                    0.5 * (last[1] + p[1]),
                    0.5 * (last[2] + p[2]),
                ];
            }
            continue;
        }
        points.push(p);
    }
    let heights = points
        .windows(2)
        .map(|w| {
            let z = 0.5 * (w[0][2] + w[1][2]);
            z - substrate.level(z)
        })
        .collect();
    path(points, heights, r)
}

/// A finishing shell has one thickness along the whole surface run.
pub(super) fn finish_path(pts: &[[f64; 3]], h: f64, r: &Resolved) -> NonPlanarPath {
    path(pts.to_vec(), vec![h; pts.len().saturating_sub(1)], r)
}

fn path(points: Vec<[f64; 3]>, heights_mm: Vec<f64>, r: &Resolved) -> NonPlanarPath {
    NonPlanarPath {
        widths_mm: vec![r.width; heights_mm.len()],
        // Flow and vertical speed depend on the final rounded 3D tangent.
        feeds_mm_s: vec![r.feed; heights_mm.len()],
        points,
        heights_mm,
        wipe: Vec::new(),
        entry_hop_z_mm: None,
    }
}
