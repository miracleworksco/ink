mod affine;
mod branch;
mod cases;
mod context;
mod corner;
mod diagnostics;
mod fork;
mod gradient;
mod join;
mod linear;
mod point;
mod poly;
mod promise;
mod range;
mod scope;
mod seam;
mod series;

#[cfg(test)]
mod batch_tests;

#[cfg(test)]
mod fork_depth_tests;

#[cfg(test)]
mod gradient_tests;

#[cfg(test)]
mod cases_tests;

#[cfg(test)]
mod coincident_tests;

#[cfg(test)]
mod remainder_tests;

pub use branch::eval_interval_derivative_cases;
pub use cases::{Moment, eval_interval_cases, eval_interval_cases_none_inside, eval_interval_switches_none_inside, moment};
pub use context::{Ctx, Derivations, Derive, Inputs, MAX_INPUTS, ParamSpan, ParamSpans, span_mid};
pub(crate) use context::{fixed, fixed_value};
pub use diagnostics::{Undefined, construction_scalar, decided_names, names_on_paths, provenance, undefined_cases};
pub use fork::{forked_count, throttled_count};
pub use gradient::{
    CubeEvalCache, GradTimeCache, eval_interval_every, eval_interval_every_in, eval_interval_every_live, eval_interval_every_live_in, eval_interval_grad, eval_interval_grad_every,
    eval_interval_grad_every_in, eval_interval_grad_live, eval_interval_grad_live_in,
};
pub use join::{ContinuityError, time_continuity};
pub use linear::{Region, eval_interval_linear};
pub use point::{
    L, eval_dual, eval_dual_params, eval_dual_ranged, eval_grad, eval_grads, eval_grads_at, eval_grads_at_live_in, eval_point, eval_points, eval_points_guarded, eval_points_many,
    eval_points_many_par, eval_points_par, eval_times_many,
};
pub use promise::promise_valid;
pub use range::{
    Rates, Rays, SpatialIntervals, eval_interval, eval_interval_clamped, eval_interval_clamped_ssa, eval_interval_clamped_while, eval_interval_in, eval_interval_plain_in,
    eval_interval_rounded_far, eval_interval_rounded_while, eval_interval_sign, obstacle_bounds, rotation_tights,
};
pub(crate) use range::{obstacle_ranges, sign_from_plain};
pub use scope::{
    Scoped, continuous_in_time, eval_interval_by_rates, eval_interval_rates, eval_interval_rates_across, eval_interval_rates_jump, eval_interval_scope, eval_interval_scope_blur,
    eval_interval_scope_blur_jump, eval_interval_scope_every, eval_interval_scope_once, unbroken_in_time,
};
pub(crate) use seam::{Seams, float as exact_float};
pub use series::{Series, TERMS, eval_series, eval_series_every};
