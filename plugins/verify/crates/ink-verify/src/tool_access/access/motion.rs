//! Tool poses and the world paths a stroke sweeps.

use super::EXIT_MARGIN_MM;
use crate::rigid::RigidTransform;
use crate::tool_access::tools::FlipInfo;
use crate::types::{Aabb, SweptPath};
use ink::v3::{add, cross, dot, norm, scale, sub};
use ink_core::V3;

pub(crate) use ink::v3::direction as unit;

/// The tool frame in the world: `Z` along the shaft, `X` along the handle, origin at `point`.
/// A tilt leans the shaft toward the handle.
pub(super) fn tool_pose(point: V3, axis: V3, clock_deg: f64, tilt_deg: f64) -> RigidTransform {
    let (u, v) = across(axis);
    let (s, c) = clock_deg.to_radians().sin_cos();
    let x: V3 = std::array::from_fn(|k| c * u[k] + s * v[k]);
    let y = cross(axis, x);
    let upright = RigidTransform::from_rt(std::array::from_fn(|i| [x[i], y[i], axis[i]]), point);
    if tilt_deg == 0.0 { upright } else { RigidTransform::from_axis_angle_about(y, tilt_deg.to_radians(), point).compose(&upright) }
}

/// One stroke from the engaged pose: the swing, then (for a tool that comes off between
/// strokes) off the fastener by `reindex_mm`, back round to where it started, and back into
/// engagement whenever `approach_travel_mm` did not already cover `reindex_mm`.
pub(super) fn stroke_path(point: V3, shaft: V3, withdraw: V3, angle_deg: f64, reindex_mm: Option<f64>, approach_travel_mm: f64) -> SweptPath {
    let swing = |angle_deg: f64| SweptPath::Rotate { axis_origin: point, axis: shaft, angle_deg };
    match reindex_mm {
        None => swing(angle_deg),
        Some(travel_mm) => {
            // Path segments are world motions, so the tool comes off along its swung axis.
            let direction = RigidTransform::from_axis_angle_about(shaft, angle_deg.to_radians(), point).apply_vec(withdraw);
            let mut segments = vec![swing(angle_deg), SweptPath::Linear { direction, travel_mm }, swing(-angle_deg)];
            if approach_travel_mm < travel_mm {
                segments.push(SweptPath::Linear { direction: withdraw.map(|v| -v), travel_mm });
            }
            SweptPath::MultiSegment { segments }
        }
    }
}

/// Continuous two-stroke cycle for a flipping open-end wrench:
/// Stroke 1 → withdraw → swing back → lift → 180° roll about handle → align → lower →
/// reseat on the turned nut's flats → Stroke 2 → withdraw → swing back → lift → -180° roll →
/// align → lower (→ reseat if `approach_travel_mm < reindex_mm`).
pub(super) fn flip_stroke_path(
    point: V3,
    shaft: V3,
    handle_x: V3,
    w0: V3,
    w1: V3,
    angle_deg: f64,
    reindex_mm: f64,
    flip: FlipInfo,
    lift_signed: f64,
    approach_travel_mm: f64,
) -> SweptPath {
    let swing = |deg: f64| SweptPath::Rotate { axis_origin: point, axis: shaft, angle_deg: deg };
    // Handle shift needed so the flipped jaw matches the nut's new flat phase (0° for standard 15°/30°).
    let d_clock = {
        let r = (angle_deg - flip.jaw_shift_deg + 30.0).rem_euclid(60.0) - 30.0;
        if r.abs() < 1e-9 { 0.0 } else { r }
    };
    let rot_dc = RigidTransform::from_axis_angle_about(shaft, d_clock.to_radians(), point);
    let rot_ang = RigidTransform::from_axis_angle_about(shaft, angle_deg.to_radians(), point);
    let handle_x2 = rot_dc.apply_vec(handle_x);
    let w0_dc = rot_dc.apply_vec(w0);
    let w1_dc = rot_dc.apply_vec(w1);

    let push_flip = |segs: &mut Vec<SweptPath>, roll_angle: f64, roll_axis: V3, from_w: V3, to_w: V3| {
        if lift_signed.abs() > 1e-9 {
            let dir = if lift_signed > 0.0 { shaft } else { shaft.map(|v| -v) };
            segs.push(SweptPath::Linear { direction: dir, travel_mm: lift_signed.abs() });
        }
        let roll_origin = add(add(point, scale(from_w, reindex_mm)), scale(shaft, flip.mid_z + lift_signed));
        segs.push(SweptPath::Rotate { axis_origin: roll_origin, axis: roll_axis, angle_deg: roll_angle });
        let lat = scale(sub(to_w, from_w), reindex_mm);
        let lat_len = norm(lat);
        if lat_len > 1e-9 {
            segs.push(SweptPath::Linear { direction: lat.map(|c| c / lat_len), travel_mm: lat_len });
        }
        if lift_signed.abs() > 1e-9 {
            let dir = if lift_signed > 0.0 { shaft.map(|v| -v) } else { shaft };
            segs.push(SweptPath::Linear { direction: dir, travel_mm: lift_signed.abs() });
        }
    };

    let mut segments = Vec::with_capacity(16);
    // Half-cycle 1: stroke, withdraw, swing back, flip 180°, reseat flipped at updated phase.
    segments.push(swing(angle_deg));
    segments.push(SweptPath::Linear { direction: rot_ang.apply_vec(w0), travel_mm: reindex_mm });
    if (-angle_deg + d_clock).abs() > 1e-9 {
        segments.push(swing(-angle_deg + d_clock));
    }
    push_flip(&mut segments, 180.0, handle_x2, w0_dc, w1_dc);
    segments.push(SweptPath::Linear { direction: w1_dc.map(|v| -v), travel_mm: reindex_mm });

    // Half-cycle 2: stroke flipped, withdraw, swing back, roll -180° back to starting side.
    segments.push(swing(angle_deg));
    segments.push(SweptPath::Linear { direction: rot_ang.apply_vec(w1_dc), travel_mm: reindex_mm });
    if (-angle_deg - d_clock).abs() > 1e-9 {
        segments.push(swing(-angle_deg - d_clock));
    }
    push_flip(&mut segments, -180.0, handle_x, w1, w0);
    if approach_travel_mm < reindex_mm {
        segments.push(SweptPath::Linear { direction: w0.map(|v| -v), travel_mm: reindex_mm });
    }
    SweptPath::MultiSegment { segments }
}

/// Fastener drive phase inferred from the part's local +X projected onto the plane across `axis`.
pub(super) fn part_drive_phase_deg(pose: &RigidTransform, axis: V3) -> f64 {
    let (u, v) = across(axis);
    let x = pose.apply_vec([1.0, 0.0, 0.0]);
    let cx = dot(x, u);
    let cy = dot(x, v);
    if cx.hypot(cy) < 1e-9 {
        0.0
    } else {
        let a = cy.atan2(cx).to_degrees().rem_euclid(360.0);
        if a == 360.0 || a == 0.0 { 0.0 } else { a }
    }
}

/// Travel along unit `dir` that takes `moving` wholly outside `fixed`, plus a margin.
pub(crate) fn exit_travel(moving: &Aabb, fixed: &Aabb, dir: V3) -> f64 {
    let mut travel = f64::INFINITY;
    for k in 0..3 {
        if dir[k] > 1e-9 {
            travel = travel.min((fixed.hi[k] - moving.lo[k]) / dir[k]);
        } else if dir[k] < -1e-9 {
            travel = travel.min((moving.hi[k] - fixed.lo[k]) / -dir[k]);
        }
    }
    travel.max(0.0) + EXIT_MARGIN_MM
}

/// Two unit vectors across unit `axis`, right-handed with it: the first is the world axis
/// most across `axis` (X, else Y, else Z), flattened onto the plane across it.
pub(super) fn across(axis: V3) -> (V3, V3) {
    let k = (0..3).min_by(|&i, &j| axis[i].abs().total_cmp(&axis[j].abs())).unwrap_or(0);
    let mut e = [0.0; 3];
    e[k] = 1.0;
    let along = axis[k];
    let u = unit(std::array::from_fn(|i| e[i] - along * axis[i])).unwrap_or(e);
    (u, cross(axis, u))
}
