//! Rounding and small vector arithmetic for the facts' numbers.

pub(crate) fn round3(x: f64) -> f64 {
    (x * 1e3).round() / 1e3
}

pub(crate) fn ceil3(x: f64) -> f64 {
    (x * 1e3).ceil() / 1e3
}

/// Next float up; 0 stays 0.
pub(crate) fn up(x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { x.next_up() }
}

pub(crate) fn floor3(x: f64) -> f64 {
    (x * 1e3).floor() / 1e3
}

pub(crate) fn norm3(v: [f64; 3]) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}

pub(crate) fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}

pub(crate) fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

pub(crate) fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(crate) fn across(v: [f64; 3], axis: usize) -> f64 {
    (0..3).filter(|&k| k != axis).map(|k| v[k]).fold(0.0, f64::hypot)
}

pub(crate) fn rounding_note(rounding: f64, unit: &str) -> Option<String> {
    (round3(rounding) > 0.0).then(|| {
        format!(
            "and within {} {unit} more either way: its rounding, of the sums it is read from and of what each balance's rounding moves it by through the couplings",
            ceil3(rounding)
        )
    })
}
