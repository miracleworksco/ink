pub fn blend(a: &[f64; 12], b: &[f64; 12], s: f64) -> ([f64; 12], bool) {
    if a == b {
        return (*a, true);
    }
    let (ra, ta) = split(a);
    let (rb, tb) = split(b);
    let mixed = || (std::array::from_fn(|k| a[k] + (b[k] - a[k]) * s), false);
    let Some(ia) = inv3(&ra) else { return mixed() };
    let q = mul(&rb, &ia);
    let qtq = mul(&transpose(&q), &q);
    let off = (0..3).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| (qtq[r][c] - if r == c { 1.0 } else { 0.0 }).abs()).fold(0.0, f64::max);
    if off > 1e-5 || det3(&q) < 0.0 {
        return mixed();
    }
    let d = sub(tb, apply(&q, ta));
    let (w, v) = quaternion(&q);
    let half = v.iter().map(|x| x * x).sum::<f64>().sqrt().atan2(w);
    let theta = 2.0 * half;
    let (rs, ts) = if theta < 1e-9 {
        (ra, add(ta, scale(d, s)))
    } else {
        let axis = scale(v, 1.0 / half.sin());
        let along = scale(axis, dot(axis, d));
        let across = sub(d, along);
        let c = scale(add(across, scale(cross(axis, across), 1.0 / (theta / 2.0).tan())), 0.5);
        let qs = rotation(axis, s * theta);
        (mul(&qs, &ra), add(add(apply(&qs, sub(ta, c)), c), scale(along, s)))
    };
    let mut out = [0.0; 12];
    for r in 0..3 {
        out[r * 4..r * 4 + 3].copy_from_slice(&rs[r]);
        out[r * 4 + 3] = ts[r];
    }
    (out, true)
}

/// Bound all eight corners throughout an interpolated step, including between samples.
pub(crate) fn expand_sweep(a: &[f64; 12], b: &[f64; 12], corners: &[V3; 8], lo: &mut V3, hi: &mut V3) {
    // A screw moves each corner on a circular arc plus linear travel along its axis.
    // Its midpoint departs from the chord by D = R(1 - cos(theta/2)). For theta <= pi,
    // acceleration R theta² <= pi² D. Linear interpolation on intervals of length h
    // therefore misses by at most pi² D h² / 8. Translation and linear blends need no pad.
    const N: usize = 4;
    let samples: [_; N + 1] = if (0..12).all(|i| i % 4 == 3 || a[i] == b[i]) {
        std::array::from_fn(|k| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * (k as f64 / N as f64)))
    } else {
        std::array::from_fn(|k| blend(a, b, k as f64 / N as f64).0)
    };
    for &p in corners {
        let at = |x: &[f64; 12]| -> V3 { std::array::from_fn(|r| x[r * 4] * p[0] + x[r * 4 + 1] * p[1] + x[r * 4 + 2] * p[2] + x[r * 4 + 3]) };
        let points = samples.map(|x| at(&x));
        let d = sub(points[N / 2], scale(add(points[0], points[N]), 0.5));
        let pad = dot(d, d).sqrt() * (std::f64::consts::PI / N as f64).powi(2) / 8.0;
        // Also include the stored endpoint, which can differ slightly after f32 rounding.
        let end = at(b);
        for j in 0..3 {
            lo[j] = lo[j].min(end[j]).min(points.iter().map(|q| q[j]).fold(f64::INFINITY, f64::min) - pad);
            hi[j] = hi[j].max(end[j]).max(points.iter().map(|q| q[j]).fold(f64::NEG_INFINITY, f64::max) + pad);
        }
    }
}

pub fn swept(a: &[f64; 12], b: &[f64; 12], p: [f64; 3]) -> ([f64; 3], f64) {
    let at = |x: &[f64; 12]| -> V3 { std::array::from_fn(|r| x[r * 4] * p[0] + x[r * 4 + 1] * p[1] + x[r * 4 + 2] * p[2] + x[r * 4 + 3]) };
    let (pa, pb) = (at(a), at(b));
    (scale(add(pa, pb), 0.5), 0.5 * dot(sub(pb, pa), sub(pb, pa)).sqrt())
}

type M3 = [[f64; 3]; 3];
type V3 = [f64; 3];

fn split(x: &[f64; 12]) -> (M3, V3) {
    (std::array::from_fn(|r| std::array::from_fn(|c| x[r * 4 + c])), std::array::from_fn(|r| x[r * 4 + 3]))
}
fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}
fn transpose(a: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| a[c][r]))
}
fn apply(a: &M3, v: V3) -> V3 {
    std::array::from_fn(|r| (0..3).map(|k| a[r][k] * v[k]).sum())
}
fn det3(m: &M3) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}
fn inv3(m: &M3) -> Option<M3> {
    let d = det3(m);
    if d.abs() < 1e-12 {
        return None;
    }
    let c = |r: usize, k: usize| m[(r + 1) % 3][(k + 1) % 3] * m[(r + 2) % 3][(k + 2) % 3] - m[(r + 1) % 3][(k + 2) % 3] * m[(r + 2) % 3][(k + 1) % 3];
    Some(std::array::from_fn(|r| std::array::from_fn(|k| c(k, r) / d)))
}
fn add(a: V3, b: V3) -> V3 {
    std::array::from_fn(|k| a[k] + b[k])
}
fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|k| a[k] - b[k])
}
fn scale(a: V3, s: f64) -> V3 {
    a.map(|x| x * s)
}
fn dot(a: V3, b: V3) -> f64 {
    (0..3).map(|k| a[k] * b[k]).sum()
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn quaternion(m: &M3) -> (f64, V3) {
    let tr = m[0][0] + m[1][1] + m[2][2];
    let (w, v) = if tr >= m[0][0].max(m[1][1]).max(m[2][2]) {
        let w = (1.0 + tr).max(0.0).sqrt() / 2.0;
        (w, [(m[2][1] - m[1][2]) / (4.0 * w), (m[0][2] - m[2][0]) / (4.0 * w), (m[1][0] - m[0][1]) / (4.0 * w)])
    } else {
        let i = if m[0][0] >= m[1][1] && m[0][0] >= m[2][2] {
            0
        } else if m[1][1] >= m[2][2] {
            1
        } else {
            2
        };
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let x = (1.0 + m[i][i] - m[j][j] - m[k][k]).max(0.0).sqrt() / 2.0;
        let mut v = [0.0; 3];
        v[i] = x;
        v[j] = (m[j][i] + m[i][j]) / (4.0 * x);
        v[k] = (m[k][i] + m[i][k]) / (4.0 * x);
        ((m[k][j] - m[j][k]) / (4.0 * x), v)
    };
    let n = (w * w + dot(v, v)).sqrt();
    if w < 0.0 { (-w / n, scale(v, -1.0 / n)) } else { (w / n, scale(v, 1.0 / n)) }
}
fn rotation(axis: V3, angle: f64) -> M3 {
    let (s, c) = angle.sin_cos();
    let [x, y, z] = axis;
    let t = 1.0 - c;
    [[c + x * x * t, x * y * t - z * s, x * z * t + y * s], [y * x * t + z * s, c + y * y * t, y * z * t - x * s], [z * x * t - y * s, z * y * t + x * s, c + z * z * t]]
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn apart(a: &[f64; 12], b: &[f64; 12], lo: [f64; 3], hi: [f64; 3]) -> f64 {
        let mut most: f64 = 0.0;
        for k in 0..8 {
            let p: [f64; 3] = std::array::from_fn(|j| if k >> j & 1 == 0 { lo[j] } else { hi[j] });
            let g: f64 = (0..3).map(|r| ((0..3).map(|c| (a[r * 4 + c] - b[r * 4 + c]) * p[c]).sum::<f64>() + a[r * 4 + 3] - b[r * 4 + 3]).powi(2)).sum();
            most = most.max(g.sqrt());
        }
        most
    }

    fn place(r: M3, t: V3) -> [f64; 12] {
        let mut x = [0.0; 12];
        for i in 0..3 {
            x[i * 4..i * 4 + 3].copy_from_slice(&r[i]);
            x[i * 4 + 3] = t[i];
        }
        x
    }
    #[test]
    fn a_steady_screw_is_followed_exactly() {
        let axis = {
            let a = [0.3, -0.5, 0.8];
            scale(a, 1.0 / dot(a, a).sqrt())
        };
        let pivot = [120.0, -40.0, 15.0];
        let start = place(rotation([0.0, 0.6, 0.8], 0.7), [5.0, 9.0, -3.0]);
        let at = |u: f64| {
            let q = rotation(axis, u * 1.3);
            let (r, t) = split(&start);
            let t = add(add(apply(&q, sub(t, pivot)), pivot), scale(axis, 17.0 * u));
            place(mul(&q, &r), t)
        };
        for span in [0.01, 0.4, 2.3] {
            for k in 0..=10 {
                let s = k as f64 / 10.0;
                let (x, rigid) = blend(&at(0.0), &at(span / 1.3), s);
                assert!(rigid);
                let e = apart(&x, &at(s * span / 1.3), [-50.0; 3], [50.0; 3]);
                assert!(e < 1e-9, "span {span} s {s}: {e} mm");
            }
        }
    }
    #[test]
    fn a_blended_point_stays_in_its_swept_ball() {
        let pi = std::f64::consts::PI;
        let axes = [[0.0, 0.0, 1.0], [0.3, -0.5, 0.8], [1.0, 0.0, 0.0]];
        for axis in axes {
            let axis = scale(axis, 1.0 / dot(axis, axis).sqrt());
            for angle in [0.0, 0.3, 1.0, pi / 2.0, 2.5, pi - 1e-6, pi] {
                for (pivot, slide) in [([0.0; 3], 0.0), ([30.0, -10.0, 4.0], 0.0), ([-7.0, 25.0, 0.0], 12.0), ([100.0, 0.0, 0.0], -3.0)] {
                    let start = place(rotation([0.0, 0.6, 0.8], 0.7), [5.0, -3.0, 2.0]);
                    let (r, t) = split(&start);
                    let q = rotation(axis, angle);
                    let end = place(mul(&q, &r), add(add(apply(&q, sub(t, pivot)), pivot), scale(axis, slide)));
                    let corners = std::array::from_fn(|c| std::array::from_fn(|j| if c >> j & 1 == 0 { -10.0 - j as f64 } else { 10.0 + 3.0 * j as f64 }));
                    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                    expand_sweep(&start, &end, &corners, &mut lo, &mut hi);
                    for p in corners {
                        let (centre, radius) = swept(&start, &end, p);
                        for k in 0..=100 {
                            let (x, _) = blend(&start, &end, k as f64 / 100.0);
                            let (rx, tx) = split(&x);
                            let point = add(apply(&rx, p), tx);
                            assert!((0..3).all(|j| (lo[j] - 1e-9..=hi[j] + 1e-9).contains(&point[j])));
                            let d = sub(point, centre);
                            let far = dot(d, d).sqrt();
                            assert!(
                                far <= radius * (1.0 + 1e-9) + 1e-9,
                                "axis {axis:?} angle {angle} pivot {pivot:?} slide {slide} corner {p:?} at {k}%: {far} from the middle, the ball {radius}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn halfway_through_a_turn_is_turned_not_shrunk() {
        let a = place(rotation([0.0, 0.0, 1.0], 0.0), [0.0; 3]);
        let b = place(rotation([0.0, 0.0, 1.0], std::f64::consts::FRAC_PI_2), [0.0; 3]);
        let (x, _) = blend(&a, &b, 0.5);
        let mixed: [f64; 12] = std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
        let truth = place(rotation([0.0, 0.0, 1.0], std::f64::consts::FRAC_PI_4), [0.0; 3]);
        assert!(apart(&x, &truth, [100.0, 0.0, 0.0], [100.0, 0.0, 0.0]) < 1e-12);
        assert!(apart(&mixed, &truth, [100.0, 0.0, 0.0], [100.0, 0.0, 0.0]) > 29.0);
        assert!(apart(&blend(&a, &b, 1.0).0, &b, [-1.0; 3], [1.0; 3]) < 1e-12);
        let c = place(rotation([0.0, 0.0, 1.0], 0.0), [10.0, 20.0, 30.0]);
        assert_eq!(blend(&a, &c, 0.25).0[3], 2.5);
    }
}
