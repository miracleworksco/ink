use super::*;

// Ericson's closest point; feature 0 face, 1..=3 vertex a/b/c, 4..=6 edge ab/bc/ca.
// Its degree-four products can overflow or underflow: those triangles take the scaled path.
#[cfg(test)]
#[inline(never)]
pub(super) fn closest_on_triangle(p: V3, a: V3, b: V3, c: V3) -> (V3, u8) {
    if !fits_triangle(a, b, c) {
        #[cfg(test)]
        MEASURED.with(|m| m.set(m.get() + 1));
        return closest_on_triangle_scaled(p, a, b, c);
    }
    closest_on_fitting(p, a, b, c)
}

#[inline(always)]
pub(super) fn closest_on_fitting(p: V3, a: V3, b: V3, c: V3) -> (V3, u8) {
    #[cfg(test)]
    MEASURED.with(|m| m.set(m.get() + 1));
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    if !(ap[0].abs() <= FIT_MOST && ap[1].abs() <= FIT_MOST && ap[2].abs() <= FIT_MOST) {
        return closest_on_triangle_scaled(p, a, b, c);
    }
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, 1);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, 2);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        if v.is_nan() {
            return closest_on_triangle_scaled(p, a, b, c);
        }
        return ([a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2]], 4);
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, 3);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        if w.is_nan() {
            return closest_on_triangle_scaled(p, a, b, c);
        }
        return ([a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2]], 6);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        if w.is_nan() {
            return closest_on_triangle_scaled(p, a, b, c);
        }
        return ([b[0] + w * (c[0] - b[0]), b[1] + w * (c[1] - b[1]), b[2] + w * (c[2] - b[2])], 5);
    }
    // A face of zero area to rounding has no inside to project to.
    let denom = 1.0 / (va + vb + vc);
    if !(va >= 0.0 && vb >= 0.0 && vc >= 0.0 && denom.is_finite()) {
        return closest_on_triangle_scaled(p, a, b, c);
    }
    let (v, w) = (vb * denom, vc * denom);
    ([a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w], 0)
}

// With edges within 2^±120 and p within 2^240 of a, no product of closest_on_fitting overflows.
pub(super) const FIT_MOST: f64 = (1u128 << 120) as f64 * (1u128 << 120) as f64;

pub(super) fn fits(e: V3) -> bool {
    const MOST: f64 = (1u128 << 120) as f64;
    e.iter().all(|&x| x == 0.0 || (1.0 / MOST..=MOST).contains(&x.abs()))
}

// Ericson's Voronoi test stays well-conditioned when edges are in range and the triangle is not
// a near-collinear sliver whose barycentric weights or edge signs suffer cancellation.
pub(super) fn fits_triangle(a: V3, b: V3, c: V3) -> bool {
    let (ab, ac, bc) = (sub(b, a), sub(c, a), sub(c, b));
    if !(fits(ab) && fits(ac) && fits(bc)) {
        return false;
    }
    let n = cross(ab, ac);
    let max_e2 = dot(ab, ab).max(dot(ac, ac)).max(dot(bc, bc));
    dot(n, n) >= 1e-4 * max_e2 * max_e2
}

// Offsets from a scaled by exact powers of two so nothing overflows; the face is found
// by its unit normal so a needle a subnormal wide keeps it.
#[cold]
#[inline(never)]
pub(super) fn closest_on_triangle_scaled(p: V3, a: V3, b: V3, c: V3) -> (V3, u8) {
    const LIMIT: f64 = f64::from_bits((1023 + 500) << 52);
    let scale = |v: V3, k: i32| v.map(|x| libm::scalbn(x, k));
    let span = |vs: &[V3]| vs.iter().flatten().fold(0.0f64, |m, x| m.max(x.abs()));
    let pre = if span(&[p, a, b, c]) >= f64::MAX / 16.0 { -4 } else { 0 };
    let (ps, vs) = (scale(p, pre), [scale(a, pre), scale(b, pre), scale(c, pre)]);
    // Anchor at the vertex nearest p so subtracting it does not round away p's offset near another corner.
    let l1 = |v: V3| sub(ps, v).into_iter().map(f64::abs).sum::<f64>();
    let rot = (0..3u8).min_by(|&i, &j| l1(vs[i as usize]).total_cmp(&l1(vs[j as usize]))).unwrap();
    let [a, b, c] = match rot {
        0 => [a, b, c],
        1 => [b, c, a],
        _ => [c, a, b],
    };
    let unrot = |feat: u8| match feat {
        1..=3 => ((feat - 1 + rot) % 3) + 1,
        4..=6 => ((feat - 4 + rot) % 3) + 4,
        _ => 0,
    };
    let [a4, b4_raw, c4_raw] = [vs[rot as usize], vs[(rot as usize + 1) % 3], vs[(rot as usize + 2) % 3]];
    let (b4, c4, p4) = (sub(b4_raw, a4), sub(c4_raw, a4), sub(ps, a4));
    let size = span(&[b4, c4]);
    if size == 0.0 {
        return (a, unrot(1));
    }
    let k = -libm::frexp(size).1;
    let n = cross(scale(b4, k), scale(c4, k));
    let area = span(&[n]);
    let n = (area > 0.0).then(|| {
        let n = scale(n, -libm::frexp(area).1);
        let len = norm(n);
        n.map(|x| x / len)
    });
    let p4 = match n {
        Some(n) if libm::scalbn(span(&[p4]), k) > LIMIT => {
            let h = dot(p4, n);
            std::array::from_fn(|x| p4[x] - h * n[x])
        }
        _ => p4,
    };
    let far = span(&[p4]);
    let k = if libm::scalbn(far, k) > LIMIT { 500 - libm::frexp(far).1 } else { k };
    let (vb, vc, vp) = (scale(b4, k), scale(c4, k), scale(p4, k));
    let corners = [[0.0; 3], vb, vc];
    let foot = match n {
        Some(n) if area >= 1.0 / (1u32 << 20) as f64 => {
            let h = dot(vp, n);
            std::array::from_fn(|x| vp[x] - h * n[x])
        }
        _ => vp,
    };
    // q is nearer than r iff (q - r).(q + r) < 2 (q - r).foot: the foot is never squared,
    // so a height off the plane swamps nothing.
    let nearer = |q: V3, r: V3| {
        let dq = sub(q, r);
        dot(dq, std::array::from_fn(|x| q[x] + r[x])) < 2.0 * dot(dq, foot)
    };
    let mut best = ([0.0; 3], 1u8);
    for (s, e, edge) in [(0, 1, 4u8), (1, 2, 5), (0, 2, 6)] {
        let (vs, se) = (corners[s], sub(corners[e], corners[s]));
        let len2 = dot(se, se);
        let t = if len2 > 0.0 { (dot(sub(vp, vs), se) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let (q, feat) = if t == 0.0 {
            (vs, s as u8 + 1)
        } else if t == 1.0 {
            (corners[e], e as u8 + 1)
        } else {
            (std::array::from_fn(|x| vs[x] + t * se[x]), edge)
        };
        if nearer(q, best.0) {
            best = (q, feat);
        }
    }
    if let Some(n) = n {
        let share = |s: usize, e: usize| dot(n, cross(sub(corners[e], corners[s]), sub(vp, corners[s])));
        // Use corner 0 (the origin) for edge 2->0 too so small vp near the anchor does not cancel against vc.
        let (sa, sb, sc) = (share(1, 2), dot(n, cross(vp, vc)), share(0, 1));
        let total = sa + sb + sc;
        if sa >= 0.0 && sb >= 0.0 && sc >= 0.0 && total > 0.0 {
            let (wb, wc) = (sb / total, sc / total);
            let q = std::array::from_fn(|x| wb * vb[x] + wc * vc[x]);
            if nearer(q, best.0) {
                best = (q, 0);
            }
        }
    }
    match best.1 {
        1 => (a, unrot(1)),
        2 => (b, unrot(2)),
        3 => (c, unrot(3)),
        feat => {
            let q = scale(best.0, -k);
            let q = scale(std::array::from_fn(|x| a4[x] + q[x]), -pre);
            (std::array::from_fn(|x| q[x].clamp(a[x].min(b[x]).min(c[x]), a[x].max(b[x]).max(c[x]))), unrot(feat))
        }
    }
}

#[inline]
pub(super) fn to_f32_down(x: f64) -> f32 {
    let y = x as f32;
    if (y as f64) > x { y.next_down() } else { y }
}

#[inline]
pub(super) fn to_f32_up(x: f64) -> f32 {
    let y = x as f32;
    if (y as f64) < x { y.next_up() } else { y }
}
