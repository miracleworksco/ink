use super::Step;
use std::f64::consts::TAU;

pub type Poly = [f64; 10];

#[inline]
pub fn smax(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}
#[inline]
pub fn smin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}
#[inline]
pub fn c_int(x: f64) -> i32 {
    if x.is_nan() || x >= 2147483648.0 || x <= -2147483649.0 { i32::MIN } else { x as i32 }
}

#[inline]
pub fn deg_of(p: &Poly) -> u8 {
    if p[4] != 0.0 || p[5] != 0.0 || p[6] != 0.0 || p[7] != 0.0 || p[8] != 0.0 || p[9] != 0.0 {
        2
    } else if p[1] != 0.0 || p[2] != 0.0 || p[3] != 0.0 {
        1
    } else {
        0
    }
}
#[inline]
pub fn add_deg(a: &Poly, da: u8, b: &Poly, db: u8, k: f64) -> (Poly, u8) {
    let d = da.max(db);
    let mut r = [0.0; 10];
    match d {
        0 => {
            r[0] = a[0] + k * b[0];
            (r, 0)
        }
        1 => {
            r[0] = a[0] + k * b[0];
            r[1] = a[1] + k * b[1];
            r[2] = a[2] + k * b[2];
            r[3] = a[3] + k * b[3];
            let rd = u8::from(r[1] != 0.0 || r[2] != 0.0 || r[3] != 0.0);
            (r, rd)
        }
        _ => {
            for i in 0..10 {
                r[i] = a[i] + k * b[i];
            }
            let rd = deg_of(&r);
            (r, rd)
        }
    }
}
#[inline]
pub fn times_deg(a: &Poly, da: u8, k: f64) -> (Poly, u8) {
    let mut r = [0.0; 10];
    match da {
        0 => {
            r[0] = a[0] * k;
            (r, 0)
        }
        1 => {
            r[0] = a[0] * k;
            r[1] = a[1] * k;
            r[2] = a[2] * k;
            r[3] = a[3] * k;
            let rd = u8::from(r[1] != 0.0 || r[2] != 0.0 || r[3] != 0.0);
            (r, rd)
        }
        _ => {
            for i in 0..10 {
                r[i] = a[i] * k;
            }
            let rd = deg_of(&r);
            (r, rd)
        }
    }
}
#[inline]
pub fn mul_deg(a: &Poly, da: u8, b: &Poly, db: u8) -> Option<(Poly, u8)> {
    if da == 0 || db == 0 {
        let (p, dp, k) = if da == 0 { (b, db, a[0]) } else { (a, da, b[0]) };
        if k == 0.0 {
            return Some(([0.0; 10], 0));
        }
        let (mut r, rd) = times_deg(p, dp, k);
        let end = match rd {
            0 => 1,
            1 => 4,
            _ => 10,
        };
        for v in &mut r[..end] {
            *v += 0.0;
        }
        return Some((r, rd));
    }
    if da > 1 || db > 1 {
        return None;
    }
    let mut r = outer(a, b);
    for v in &mut r {
        *v += 0.0;
    }
    let rd = deg_of(&r);
    Some((r, rd))
}
/// The product of two affine polynomials, a quadric.
#[inline]
fn outer(a: &Poly, b: &Poly) -> Poly {
    let (a0, a1, a2, a3) = (a[0], a[1], a[2], a[3]);
    let (b0, b1, b2, b3) = (b[0], b[1], b[2], b[3]);
    [a0 * b0, a0 * b1 + a1 * b0, a0 * b2 + a2 * b0, a0 * b3 + a3 * b0, a1 * b1, a2 * b2, a3 * b3, a1 * b2 + a2 * b1, a1 * b3 + a3 * b1, a2 * b3 + a3 * b2]
}
#[inline]
pub fn square_poly_deg(a: &Poly, da: u8) -> Option<(Poly, u8)> {
    if da == 0 {
        let mut r = [0.0; 10];
        r[0] = a[0] * a[0] + 0.0;
        return Some((r, 0));
    }
    if da > 1 {
        return None;
    }
    let (a0, a1, a2, a3) = (a[0], a[1], a[2], a[3]);
    let t0 = 2.0 * a0;
    let mut r = [a0 * a0, t0 * a1, t0 * a2, t0 * a3, a1 * a1, a2 * a2, a3 * a3, 2.0 * a1 * a2, 2.0 * a1 * a3, 2.0 * a2 * a3];
    for v in &mut r {
        *v += 0.0;
    }
    let rd = deg_of(&r);
    Some((r, rd))
}
#[inline]
pub fn finite_deg(p: &Poly, deg: u8) -> bool {
    match deg {
        0 => p[0].is_finite(),
        1 => p[0].is_finite() && p[1].is_finite() && p[2].is_finite() && p[3].is_finite(),
        _ => finite(p),
    }
}
#[inline]
pub fn pval_deg(p: &Poly, deg: u8, x: f64, y: f64, z: f64) -> f64 {
    match deg {
        0 => p[0],
        1 => p[0] + p[1] * x + p[2] * y + p[3] * z,
        _ => pval(p, x, y, z),
    }
}
#[inline]
pub fn add(mut a: Poly, b: &Poly, k: f64) -> Poly {
    for i in 0..10 {
        a[i] += k * b[i];
    }
    a
}
#[inline]
pub fn times(mut a: Poly, k: f64) -> Poly {
    for x in &mut a {
        *x *= k;
    }
    a
}
#[inline]
pub fn mul(a: &Poly, b: &Poly) -> Option<Poly> {
    let mut r = if constant(a) {
        if a[0] == 0.0 {
            return Some([0.0; 10]);
        }
        times(*b, a[0])
    } else if constant(b) {
        if b[0] == 0.0 {
            return Some([0.0; 10]);
        }
        times(*a, b[0])
    } else if !affine(a) || !affine(b) {
        return None;
    } else {
        outer(a, b)
    };
    for v in &mut r {
        *v += 0.0;
    }
    Some(r)
}
#[inline]
pub fn constant(p: &Poly) -> bool {
    p[1] == 0.0 && p[2] == 0.0 && p[3] == 0.0 && p[4] == 0.0 && p[5] == 0.0 && p[6] == 0.0 && p[7] == 0.0 && p[8] == 0.0 && p[9] == 0.0
}
#[inline]
pub fn affine(p: &Poly) -> bool {
    p[4] == 0.0 && p[5] == 0.0 && p[6] == 0.0 && p[7] == 0.0 && p[8] == 0.0 && p[9] == 0.0
}
#[inline]
pub fn finite(p: &Poly) -> bool {
    p.iter().all(|v| v.is_finite())
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Form {
    pub p: Poly,
    pub q: Poly,
    pub k: f64,
}

impl Form {
    pub fn number(v: f64) -> Form {
        let mut f = Form::default();
        f.p[0] = v;
        f
    }
    pub fn bits(&self) -> [u64; 21] {
        let mut b = [0u64; 21];
        for i in 0..10 {
            b[i] = self.p[i].to_bits();
            b[10 + i] = self.q[i].to_bits();
        }
        b[20] = self.k.to_bits();
        b
    }
}

pub fn combine(a: &Form, b: &Form, op: u8) -> Option<Form> {
    match op {
        15 | 16 => {
            let s = if op == 15 { 1.0 } else { -1.0 };
            if a.k != 0.0 && b.k != 0.0 && a.q != b.q {
                return None;
            }
            Some(Form { p: add(a.p, &b.p, s), q: if a.k != 0.0 { a.q } else { b.q }, k: a.k + s * b.k })
        }
        17 => {
            if a.k != 0.0 && b.k != 0.0 {
                return None;
            }
            if a.k != 0.0 {
                if !constant(&b.p) {
                    return None;
                }
                return Some(Form { p: times(a.p, b.p[0]), q: a.q, k: a.k * b.p[0] });
            }
            if b.k != 0.0 {
                return combine(b, a, 17);
            }
            Some(Form { p: mul(&a.p, &b.p)?, q: [0.0; 10], k: 0.0 })
        }
        18 => {
            if b.k != 0.0 || !constant(&b.p) || b.p[0] == 0.0 {
                return None;
            }
            Some(Form { p: times(a.p, 1.0 / b.p[0]), q: a.q, k: a.k / b.p[0] })
        }
        _ => None,
    }
}

pub fn pval(p: &Poly, x: f64, y: f64, z: f64) -> f64 {
    p[0] + p[1] * x + p[2] * y + p[3] * z + p[4] * x * x + p[5] * y * y + p[6] * z * z + p[7] * x * y + p[8] * x * z + p[9] * y * z
}
pub fn fval(f: &Form, x: f64, y: f64, z: f64) -> f64 {
    let mut v = pval(&f.p, x, y, z);
    if f.k != 0.0 {
        v += f.k * smax(pval(&f.q, x, y, z), 0.0).sqrt();
    }
    v
}

pub fn jlin2(a: &Poly, b: &Poly) -> Poly {
    let mut r = [0.0; 10];
    r[4] = a[1] * b[1];
    r[5] = a[2] * b[2];
    r[6] = a[3] * b[3];
    r[7] = a[1] * b[2] + a[2] * b[1];
    r[8] = a[1] * b[3] + a[3] * b[1];
    r[9] = a[2] * b[3] + a[3] * b[2];
    r
}
pub fn jmul(a: &Poly, b: &Poly) -> Poly {
    let mut r = jlin2(a, b);
    r[0] = a[0] * b[0];
    for i in 1..10 {
        r[i] += a[0] * b[i] + b[0] * a[i];
    }
    r
}
pub fn jcomp(a: &Poly, f0: f64, f1: f64, f2: f64) -> Poly {
    let mut r = times(jlin2(a, a), 0.5 * f2);
    for i in 1..10 {
        r[i] += f1 * a[i];
    }
    r[0] = f0;
    r
}
pub fn jconst(v: f64) -> Poly {
    let mut r = [0.0; 10];
    r[0] = v;
    r
}
pub fn jsqrt(a: &Poly) -> Poly {
    if !(a[0] > 0.0) {
        return jconst(0.0);
    }
    let v = a[0].sqrt();
    jcomp(a, v, 0.5 / v, -0.25 / (v * a[0]))
}

pub fn branch(c: &Step, a: f64, b: f64) -> i32 {
    match c.op {
        6 | 24 | 7 | 10 => {
            if a < 0.0 || ((c.op == 7 || c.op == 10) && a == 0.0) {
                0
            } else {
                1
            }
        }
        19 => (!(a <= b)) as i32,
        20 => (!(a >= b)) as i32,
        14 => c_int(a.floor()),
        23 => {
            if a.max(b) > 0.0 {
                (a > 0.0) as i32 | ((b > 0.0) as i32) << 1
            } else if a >= b {
                4
            } else {
                5
            }
        }
        21 if b < 0.0 => {
            if a >= 0.0 {
                1
            } else {
                2
            }
        }
        _ => 0,
    }
}

pub fn jet_step(x: &Step, k: i32, a: &Poly, b: &Poly, cj: &Poly, c: &[f64; 3]) -> Poly {
    let nan = f64::NAN;
    let mut v = [0.0; 10];
    match x.op {
        0 => v[0] = x.v,
        1..=3 => {
            v[0] = c[x.op as usize - 1];
            v[x.op as usize] = 1.0;
        }
        4 => {}
        5 => v = times(*a, -1.0),
        6 => v = if k == 0 { times(*a, -1.0) } else { *a },
        7 => {
            v = if k == 0 {
                jconst(0.0)
            } else if a[0] > 0.0 {
                jsqrt(a)
            } else {
                jconst(nan)
            }
        }
        8 => v = jmul(a, a),
        9 => {
            let e = a[0].exp();
            v = jcomp(a, e, e, e)
        }
        10 => {
            v = if k == 0 {
                jconst(0.0)
            } else if a[0] > 0.0 {
                jcomp(a, a[0].ln(), 1.0 / a[0], -1.0 / (a[0] * a[0]))
            } else {
                jconst(nan)
            }
        }
        11 => v = jcomp(a, a[0].sin(), a[0].cos(), -a[0].sin()),
        12 => v = jcomp(a, a[0].cos(), -a[0].sin(), -a[0].cos()),
        13 => {
            let t = a[0].tan();
            v = jcomp(a, t, 1.0 + t * t, 2.0 * t * (1.0 + t * t))
        }
        14 => v = jconst(k as f64),
        15 => v = add(*a, b, 1.0),
        16 => v = add(*a, b, -1.0),
        17 => v = jmul(a, b),
        18 => {
            v = if b[0] != 0.0 { jmul(a, &jcomp(b, 1.0 / b[0], -1.0 / (b[0] * b[0]), 2.0 / (b[0] * b[0] * b[0]))) } else { jconst(0.0) };
        }
        19 | 20 => v = if k == 0 { *a } else { *b },
        21 => {
            let (aa, bb) = (a[0], b[0]);
            let r = aa * aa + bb * bb;
            if r == 0.0 {
                return jconst(nan);
            }
            let (mut da, mut db) = (*a, *b);
            da[0] = 0.0;
            db[0] = 0.0;
            v = add(times(da, bb / r), &times(db, -aa / r), 1.0);
            v = add(v, &times(jlin2(&da, &da), -aa * bb / (r * r)), 1.0);
            v = add(v, &times(jlin2(&db, &db), aa * bb / (r * r)), 1.0);
            v = add(v, &times(jlin2(&da, &db), (aa * aa - bb * bb) / (r * r)), 1.0);
            v[0] = aa.atan2(bb);
            let here = branch(x, aa, bb);
            if k != 0 && here != 0 && k != here {
                v[0] += if k == 1 { TAU } else { -TAU };
            }
        }
        22 => {
            if !(a[0] > 0.0) {
                return jconst(nan);
            }
            let l = jmul(b, &jcomp(a, a[0].ln(), 1.0 / a[0], -1.0 / (a[0] * a[0])));
            let e = l[0].exp();
            v = jcomp(&l, e, e, e)
        }
        23 => {
            if k == 3 {
                let q = add(jmul(a, a), &jmul(b, b), 1.0);
                v = if q[0] > 0.0 { jsqrt(&q) } else { jconst(nan) };
            } else {
                v = if k == 1 || k == 4 { *a } else { *b };
            }
        }
        24 => v = if k == 0 { *b } else { *cj },
        _ => {}
    }
    v
}

pub fn to_global(l: &Poly, c: &[f64; 3]) -> Poly {
    let mut g = *l;
    g[1] = l[1] - 2.0 * l[4] * c[0] - l[7] * c[1] - l[8] * c[2];
    g[2] = l[2] - 2.0 * l[5] * c[1] - l[7] * c[0] - l[9] * c[2];
    g[3] = l[3] - 2.0 * l[6] * c[2] - l[8] * c[0] - l[9] * c[1];
    g[0] = l[0] - l[1] * c[0] - l[2] * c[1] - l[3] * c[2]
        + l[4] * c[0] * c[0]
        + l[5] * c[1] * c[1]
        + l[6] * c[2] * c[2]
        + l[7] * c[0] * c[1]
        + l[8] * c[0] * c[2]
        + l[9] * c[1] * c[2];
    g
}

#[cfg(test)]
pub fn values_at(s: &[Step], pt: &[[f64; 3]; 27]) -> [f64; 27] {
    let mut o = Vec::with_capacity(s.len());
    let mut kc = Vec::with_capacity(s.len());
    values_at_in(s, pt, &mut o, &mut kc)
}

/// Evaluate `s` at `N` points using caller-owned flat scratch buffer `buf` (length >= `s.len() * N`),
/// hoisting constant subexpressions (evaluated once and splatted) and borrowing operands in place.
fn values_at_n<const N: usize>(s: &[Step], xs: [f64; N], ys: [f64; N], zs: [f64; N], buf: &mut Vec<[f64; 27]>, is_const: &mut Vec<bool>) -> [f64; N] {
    #[cfg(target_arch = "x86_64")]
    {
        if N >= 9 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: CPU support for `avx2` was checked immediately above.
            return unsafe { values_at_n_avx2::<N>(s, xs, ys, zs, buf, is_const) };
        }
    }
    values_at_n_impl::<N>(s, xs, ys, zs, buf, is_const)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn values_at_n_avx2<const N: usize>(s: &[Step], xs: [f64; N], ys: [f64; N], zs: [f64; N], buf: &mut Vec<[f64; 27]>, is_const: &mut Vec<bool>) -> [f64; N] {
    values_at_n_impl::<N>(s, xs, ys, zs, buf, is_const)
}

#[inline(always)]
fn values_at_n_impl<const N: usize>(s: &[Step], xs: [f64; N], ys: [f64; N], zs: [f64; N], buf: &mut Vec<[f64; 27]>, is_const: &mut Vec<bool>) -> [f64; N] {
    let slots_needed = (s.len() * N).div_ceil(27);
    if buf.len() < slots_needed {
        buf.resize(slots_needed, [0.0; 27]);
    }
    let flat: &mut [f64] = buf.as_flattened_mut();
    let o: &mut [[f64; N]] = flat[..s.len() * N].as_chunks_mut::<N>().0;
    is_const.clear();
    is_const.reserve(s.len());
    for (idx, c) in s.iter().enumerate() {
        let (prev, rest) = o.split_at_mut(idx);
        let out = &mut rest[0];
        let kc = match c.op {
            0 => {
                *out = [c.v; N];
                true
            }
            1 => {
                *out = xs;
                false
            }
            2 => {
                *out = ys;
                false
            }
            3 => {
                *out = zs;
                false
            }
            4 => {
                *out = [0.0; N];
                true
            }
            op => {
                let ai = c.a as usize;
                let bi = if op >= 15 { c.b as usize } else { ai };
                let ci = if op == 24 { c.c as usize } else { ai };
                let all_const = is_const[ai] && (op < 15 || is_const[bi]) && (op != 24 || is_const[ci]);
                if all_const {
                    let r = crate::compiled::value_of(op as u32, prev[ai][0], prev[bi][0], prev[ci][0]);
                    *out = [r; N];
                    true
                } else {
                    let a = &prev[ai];
                    match op {
                        5 => {
                            for n in 0..N {
                                out[n] = -a[n];
                            }
                        }
                        6 => {
                            for n in 0..N {
                                out[n] = a[n].abs();
                            }
                        }
                        7 => {
                            for n in 0..N {
                                out[n] = a[n].max(0.0).sqrt();
                            }
                        }
                        8 => {
                            for n in 0..N {
                                out[n] = a[n] * a[n];
                            }
                        }
                        14 => {
                            for n in 0..N {
                                out[n] = a[n].floor();
                            }
                        }
                        15 => {
                            let b = &prev[bi];
                            for n in 0..N {
                                let v = a[n] + b[n];
                                out[n] = if v.is_nan() { 0.0 } else { v };
                            }
                        }
                        16 => {
                            let b = &prev[bi];
                            for n in 0..N {
                                let v = a[n] - b[n];
                                out[n] = if v.is_nan() { 0.0 } else { v };
                            }
                        }
                        17 => {
                            let b = &prev[bi];
                            for n in 0..N {
                                let v = a[n] * b[n];
                                out[n] = if v.is_nan() { 0.0 } else { v };
                            }
                        }
                        18 => {
                            let b = &prev[bi];
                            for n in 0..N {
                                let v = if b[n] == 0.0 { 0.0 } else { a[n] / b[n] };
                                out[n] = if v.is_nan() { 0.0 } else { v };
                            }
                        }
                        19 => {
                            let b = &prev[bi];
                            for n in 0..N {
                                out[n] = a[n].min(b[n]);
                            }
                        }
                        20 => {
                            let b = &prev[bi];
                            for n in 0..N {
                                out[n] = a[n].max(b[n]);
                            }
                        }
                        24 => {
                            let b = &prev[bi];
                            let cc = &prev[ci];
                            for n in 0..N {
                                out[n] = if a[n] < 0.0 { b[n] } else { cc[n] };
                            }
                        }
                        _ => {
                            let b = &prev[bi];
                            let cc = &prev[ci];
                            macro_rules! by_kind {
                                ($($k:literal)*) => {
                                    match op {
                                        $($k => for n in 0..N { out[n] = crate::compiled::value_of($k, a[n], b[n], cc[n]); },)*
                                        _ => panic!("a step of kind {op} in a fitted body"),
                                    }
                                };
                            }
                            by_kind!(9 10 11 12 13 21 22 23)
                        }
                    }
                    false
                }
            }
        };
        is_const.push(kc);
    }
    o[s.len() - 1]
}

/// Evaluate `s` at 27 points (`n = ix + 3*iy + 9*iz`), evaluating only the `3^k` unique points
/// along axes actually referenced by `s` and replicating to all 27 entries bit-identically.
pub fn values_at_in(s: &[Step], pt: &[[f64; 3]; 27], o: &mut Vec<[f64; 27]>, is_const: &mut Vec<bool>) -> [f64; 27] {
    match super::boxes::active_axes(s) {
        0b111 => {
            let xs: [f64; 27] = std::array::from_fn(|n| pt[n][0]);
            let ys: [f64; 27] = std::array::from_fn(|n| pt[n][1]);
            let zs: [f64; 27] = std::array::from_fn(|n| pt[n][2]);
            values_at_n::<27>(s, xs, ys, zs, o, is_const)
        }
        0b011 => {
            // Z unused: points 0..9 repeat identically for iz = 0, 1, 2.
            let xs: [f64; 9] = std::array::from_fn(|n| pt[n][0]);
            let ys: [f64; 9] = std::array::from_fn(|n| pt[n][1]);
            let v = values_at_n::<9>(s, xs, ys, [0.0; 9], o, is_const);
            std::array::from_fn(|n| v[n % 9])
        }
        0b101 => {
            // Y unused: ix = n % 3, iz = n / 9.
            let xs: [f64; 9] = std::array::from_fn(|k| pt[(k % 3) + 9 * (k / 3)][0]);
            let zs: [f64; 9] = std::array::from_fn(|k| pt[(k % 3) + 9 * (k / 3)][2]);
            let v = values_at_n::<9>(s, xs, [0.0; 9], zs, o, is_const);
            std::array::from_fn(|n| v[(n % 3) + 3 * (n / 9)])
        }
        0b110 => {
            // X unused: iy = (n / 3) % 3, iz = n / 9.
            let ys: [f64; 9] = std::array::from_fn(|k| pt[3 * (k % 3) + 9 * (k / 3)][1]);
            let zs: [f64; 9] = std::array::from_fn(|k| pt[3 * (k % 3) + 9 * (k / 3)][2]);
            let v = values_at_n::<9>(s, [0.0; 9], ys, zs, o, is_const);
            std::array::from_fn(|n| v[(n / 3) % 3 + 3 * (n / 9)])
        }
        0b001 => {
            let xs = [pt[0][0], pt[1][0], pt[2][0]];
            let v = values_at_n::<3>(s, xs, [0.0; 3], [0.0; 3], o, is_const);
            std::array::from_fn(|n| v[n % 3])
        }
        0b010 => {
            let ys = [pt[0][1], pt[3][1], pt[6][1]];
            let v = values_at_n::<3>(s, [0.0; 3], ys, [0.0; 3], o, is_const);
            std::array::from_fn(|n| v[(n / 3) % 3])
        }
        0b100 => {
            let zs = [pt[0][2], pt[9][2], pt[18][2]];
            let v = values_at_n::<3>(s, [0.0; 3], [0.0; 3], zs, o, is_const);
            std::array::from_fn(|n| v[n / 9])
        }
        _ => {
            let v = values_at_n::<1>(s, [pt[0][0]], [pt[0][1]], [pt[0][2]], o, is_const);
            [v[0]; 27]
        }
    }
}
