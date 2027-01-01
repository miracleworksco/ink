//! 3-vector, 2D-vector (`v2`) and decimal-rounding helpers shared across the crate.

#[inline]
pub fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

#[inline]
pub fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub fn scale3(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

#[inline]
pub fn norm3(a: [f64; 3]) -> f64 {
    dot3(a, a).sqrt()
}

/// Normalize the plane only when constructing geometry. Ink field arithmetic
/// and blends depend on the scale of the original equation.
pub fn unit_plane(normal: [f64; 3], offset: f64) -> Result<([f64; 3], f64), String> {
    let [x, y, z] = normal;
    let len = x.hypot(y).hypot(z);
    if !(len > 0.0 && len.is_finite() && (offset / len).is_finite()) {
        return Err("invalid half-space plane".into());
    }
    Ok((normal.map(|v| v / len), offset / len))
}

/// `a` scaled to unit length, or +Z when it is (nearly) zero.
#[inline]
pub fn normalize3(a: [f64; 3]) -> [f64; 3] {
    let n = norm3(a);
    if n > 1e-15 { [a[0] / n, a[1] / n, a[2] / n] } else { [0.0, 0.0, 1.0] }
}

#[inline]
pub fn round2(v: f64) -> f64 {
    (v * 1e2).round() * 1e-2
}

#[inline]
pub fn round3(v: f64) -> f64 {
    (v * 1e3).round() * 1e-3
}

#[inline]
pub fn round4(v: f64) -> f64 {
    (v * 1e4).round() * 1e-4
}

#[inline]
pub fn round5(v: f64) -> f64 {
    (v * 1e5).round() * 1e-5
}

#[inline]
pub fn round6(v: f64) -> f64 {
    (v * 1e6).round() * 1e-6
}

/// 2D points and vectors as `[x, y]`.
pub mod v2 {
    pub type P = [f64; 2];

    #[inline]
    pub fn sub(a: P, b: P) -> P {
        [a[0] - b[0], a[1] - b[1]]
    }
    #[inline]
    pub fn add(a: P, b: P) -> P {
        [a[0] + b[0], a[1] + b[1]]
    }
    #[inline]
    pub fn mul(a: P, s: f64) -> P {
        [a[0] * s, a[1] * s]
    }
    #[inline]
    pub fn dot(a: P, b: P) -> f64 {
        a[0] * b[0] + a[1] * b[1]
    }
    #[inline]
    pub fn cross(a: P, b: P) -> f64 {
        a[0] * b[1] - a[1] * b[0]
    }
    #[inline]
    pub fn norm(a: P) -> f64 {
        dot(a, a).sqrt()
    }
    #[inline]
    pub fn unit(a: P) -> P {
        mul(a, 1.0 / norm(a))
    }
    /// The left normal of unit `u` (the material side of a loop with material on its left).
    #[inline]
    pub fn left(u: P) -> P {
        [-u[1], u[0]]
    }
}
