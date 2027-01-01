//! Feed policy and scalar acceleration equations shared by the scheduler and plan preview.
use crate::PathRole;
pub(crate) fn throttled_feed_mm_s(
    feed: f64,
    cap: f64,
    speed_scale: f64,
    slow_down_min_speed_mm_s: Option<f64>,
) -> f64 {
    match slow_down_min_speed_mm_s {
        Some(min_v) if speed_scale < 1.0 => {
            let floor = min_v.min(feed.min(cap));
            (feed * speed_scale).min(cap).max(floor)
        }
        Some(_) => feed.min(cap).max(1.0_f64.min(cap)),
        None => (feed * speed_scale).min(cap).max(5.0_f64.min(cap)),
    }
}

pub(crate) fn first_layer_cap_mm_s(
    role: PathRole,
    first_layer: f64,
    first_layer_infill: f64,
) -> f64 {
    match role {
        PathRole::BottomSkin
        | PathRole::InternalSolid
        | PathRole::TopSkin
        | PathRole::Infill
        | PathRole::Bridge => first_layer_infill,
        _ => first_layer,
    }
}

/// Whether `role` is a visible cosmetic surface whose speed is preserved first during
/// minimum-layer-time cooling throttling to prevent shiny/matte gloss banding.
pub(crate) fn is_cosmetic_surface_role(role: PathRole) -> bool {
    matches!(
        role,
        PathRole::OuterWall | PathRole::HoleOuterWall | PathRole::TopSkin
    )
}

pub(crate) fn junction_speed(v_max: f64, cos_turn: f64, scv: f64) -> f64 {
    let turn_deg = cos_turn.acos().to_degrees();
    if turn_deg <= 15.0 {
        return v_max;
    }
    let s = ((turn_deg - 15.0) / 75.0).clamp(0.0, 1.0);
    let v_floor = scv.min(v_max);
    v_floor + (v_max - v_floor) * (1.0 - s).powi(2)
}

/// Exact trapezoidal / triangular acceleration motion time (s) over length `len` (mm) with target
/// cruise speed `v` (mm/s), acceleration `a` (mm/s^2), and boundary speeds `v0`, `v1`.
pub(crate) fn trapezoidal_segment_time(len: f64, v: f64, a: f64, v0: f64, v1: f64) -> f64 {
    if len <= 1e-12 || v <= 1e-6 {
        return 0.0;
    }
    let a = a.max(1.0);
    let v0 = v0.clamp(0.0, v);
    let v1 = v1.clamp(0.0, v);
    let d_acc = (v * v - v0 * v0) / (2.0 * a);
    let d_dec = (v * v - v1 * v1) / (2.0 * a);
    if d_acc + d_dec <= len {
        (v - v0) / a + (v - v1) / a + (len - d_acc - d_dec) / v
    } else {
        let v_peak = (a * len + 0.5 * (v0 * v0 + v1 * v1)).max(0.0).sqrt();
        if v_peak >= v0.max(v1) {
            (2.0 * v_peak - v0 - v1) / a
        } else {
            let v_avg = 0.5 * (v0 + v1);
            if v_avg > 1e-6 {
                len / v_avg
            } else {
                2.0 * (len / a).sqrt()
            }
        }
    }
}
