//! Unit vector helper for 2D contour offset fields.

#[inline]
pub(super) fn unit_from(p: [f64; 2], q: [f64; 2], d: f64) -> [f64; 2] {
    if d > 1e-10 && d.is_finite() {
        [(p[0] - q[0]) / d, (p[1] - q[1]) / d]
    } else {
        [0.0, 0.0]
    }
}
