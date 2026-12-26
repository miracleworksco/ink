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
        b[..10].copy_from_slice(&self.p.map(f64::to_bits));
        // In p + k*sqrt(q), only a zero multiplier makes q irrelevant.
        if self.k != 0.0 {
            b[10..20].copy_from_slice(&self.q.map(f64::to_bits));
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

/// The form's gradient at `at`; of its root none where that has no slope (a cone's tip).
pub fn gradient(f: &Form, [x, y, z]: [f64; 3]) -> [f64; 3] {
    let of = |p: &Poly| [p[1] + 2.0 * p[4] * x + p[7] * y + p[8] * z, p[2] + 2.0 * p[5] * y + p[7] * x + p[9] * z, p[3] + 2.0 * p[6] * z + p[8] * x + p[9] * y];
    let mut g = of(&f.p);
    let q = if f.k != 0.0 { pval(&f.q, x, y, z) } else { 0.0 };
    if q > 0.0 {
        let (r, s) = (of(&f.q), 0.5 * f.k / q.sqrt());
        g = std::array::from_fn(|a| g[a] + s * r[a]);
    }
    g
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

/// Start on the kernel's branch (+pi for either zero on the negative x axis)
/// before continuing the selected piece across the cut.
pub(super) fn polar_angle(x: &Step, k: i32, a: f64, b: f64) -> f64 {
    let angle = crate::compiled::value_of(21, a, b, 0.0);
    let here = branch(x, a, b);
    if k != 0 && here != 0 && k != here { angle + if k == 1 { TAU } else { -TAU } } else { angle }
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
        11 => {
            let (s, c) = (a[0].sin(), a[0].cos());
            v = jcomp(a, s, c, -s);
        }
        12 => {
            let (s, c) = (a[0].sin(), a[0].cos());
            v = jcomp(a, c, -s, -c);
        }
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
            v[0] = polar_angle(x, k, aa, bb);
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

/// Evaluate `f(n)` only on the distinct grid indices required by axis bitmask `ax` and
/// replicate bit-identically across all `N` grid points (`N` in `{1, 3, 9, 27, 64}`).
#[inline(always)]
pub(crate) fn fill_axes<const N: usize>(ax: u8, out: &mut [f64; N], mut f: impl FnMut(usize) -> f64) {
    if ax == 0 || N == 1 {
        *out = [f(0); N];
        return;
    }
    if N == 27 {
        match ax {
            0b001 => {
                let (v0, v1, v2) = (f(0), f(1), f(2));
                for k in (0..27).step_by(3) {
                    out[k] = v0;
                    out[k + 1] = v1;
                    out[k + 2] = v2;
                }
            }
            0b010 => {
                let (v0, v1, v2) = (f(0), f(3), f(6));
                for iz in (0..27).step_by(9) {
                    out[iz..iz + 3].fill(v0);
                    out[iz + 3..iz + 6].fill(v1);
                    out[iz + 6..iz + 9].fill(v2);
                }
            }
            0b100 => {
                out[0..9].fill(f(0));
                out[9..18].fill(f(9));
                out[18..27].fill(f(18));
            }
            0b011 => {
                for (n, slot) in out.iter_mut().enumerate().take(9) {
                    *slot = f(n);
                }
                out.copy_within(0..9, 9);
                out.copy_within(0..9, 18);
            }
            0b101 => {
                for iz in (0..27).step_by(9) {
                    out[iz] = f(iz);
                    out[iz + 1] = f(iz + 1);
                    out[iz + 2] = f(iz + 2);
                    out.copy_within(iz..iz + 3, iz + 3);
                    out.copy_within(iz..iz + 3, iz + 6);
                }
            }
            0b110 => {
                for base in (0..27).step_by(3) {
                    out[base..base + 3].fill(f(base));
                }
            }
            _ => {
                for (n, slot) in out.iter_mut().enumerate().take(27) {
                    *slot = f(n);
                }
            }
        }
        return;
    }
    if N == 64 {
        match ax {
            0b001 => {
                let (v0, v1, v2, v3) = (f(0), f(1), f(2), f(3));
                for k in (0..64).step_by(4) {
                    out[k] = v0;
                    out[k + 1] = v1;
                    out[k + 2] = v2;
                    out[k + 3] = v3;
                }
            }
            0b010 => {
                let (v0, v1, v2, v3) = (f(0), f(4), f(8), f(12));
                for iz in (0..64).step_by(16) {
                    out[iz..iz + 4].fill(v0);
                    out[iz + 4..iz + 8].fill(v1);
                    out[iz + 8..iz + 12].fill(v2);
                    out[iz + 12..iz + 16].fill(v3);
                }
            }
            0b100 => {
                out[0..16].fill(f(0));
                out[16..32].fill(f(16));
                out[32..48].fill(f(32));
                out[48..64].fill(f(48));
            }
            0b011 => {
                for (n, slot) in out.iter_mut().enumerate().take(16) {
                    *slot = f(n);
                }
                out.copy_within(0..16, 16);
                out.copy_within(0..16, 32);
                out.copy_within(0..16, 48);
            }
            0b101 => {
                for iz in (0..64).step_by(16) {
                    for ix in 0..4 {
                        out[iz + ix] = f(iz + ix);
                    }
                    out.copy_within(iz..iz + 4, iz + 4);
                    out.copy_within(iz..iz + 4, iz + 8);
                    out.copy_within(iz..iz + 4, iz + 12);
                }
            }
            0b110 => {
                for base in (0..64).step_by(4) {
                    out[base..base + 4].fill(f(base));
                }
            }
            _ => {
                for (n, slot) in out.iter_mut().enumerate().take(64) {
                    *slot = f(n);
                }
            }
        }
        return;
    }
    if N == 9 {
        match ax {
            0b01 => {
                let (v0, v1, v2) = (f(0), f(1), f(2));
                for k in (0..9).step_by(3) {
                    out[k] = v0;
                    out[k + 1] = v1;
                    out[k + 2] = v2;
                }
            }
            0b10 => {
                out[0..3].fill(f(0));
                out[3..6].fill(f(3));
                out[6..9].fill(f(6));
            }
            _ => {
                for (n, slot) in out.iter_mut().enumerate().take(9) {
                    *slot = f(n);
                }
            }
        }
        return;
    }
    for (n, slot) in out.iter_mut().enumerate() {
        *slot = f(n);
    }
}

pub fn values_at(s: &[Step], pt: &[[f64; 3]; 27]) -> [f64; 27] {
    let mut o = Vec::with_capacity(s.len());
    let mut axes = Vec::with_capacity(s.len());
    let xs: [f64; 27] = std::array::from_fn(|n| pt[n][0]);
    let ys: [f64; 27] = std::array::from_fn(|n| pt[n][1]);
    let zs: [f64; 27] = std::array::from_fn(|n| pt[n][2]);
    // Callers in tests may pass arbitrary 27-point batches (not a 3x3x3 tensor grid),
    // so mark every coordinate with full mask `0b111` (const hoisting still applies).
    values_at_n::<27>(s, xs, ys, zs, [0b111, 0b111, 0b111], &mut o, &mut axes)
}

/// Evaluate `s` at `N` points using caller-owned flat scratch buffer `buf` (length >= `s.len() * N`),
/// tracking per-step axis dependence so constant and lower-dimensional subexpressions only compute
/// their unique grid points and replicate bit-identically across all `N` entries.
fn values_at_n<const N: usize>(s: &[Step], xs: [f64; N], ys: [f64; N], zs: [f64; N], coord_bits: [u8; 3], buf: &mut Vec<[f64; 27]>, step_axes: &mut Vec<u8>) -> [f64; N] {
    #[cfg(target_arch = "x86_64")]
    {
        if N >= 9 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: CPU support for `avx2` was checked immediately above.
            return unsafe { values_at_n_avx2::<N>(s, xs, ys, zs, coord_bits, buf, step_axes) };
        }
    }
    values_at_n_impl::<N>(s, xs, ys, zs, coord_bits, buf, step_axes)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn values_at_n_avx2<const N: usize>(
    s: &[Step],
    xs: [f64; N],
    ys: [f64; N],
    zs: [f64; N],
    coord_bits: [u8; 3],
    buf: &mut Vec<[f64; 27]>,
    step_axes: &mut Vec<u8>,
) -> [f64; N] {
    values_at_n_impl::<N>(s, xs, ys, zs, coord_bits, buf, step_axes)
}

#[inline(always)]
fn values_at_n_impl<const N: usize>(s: &[Step], xs: [f64; N], ys: [f64; N], zs: [f64; N], coord_bits: [u8; 3], buf: &mut Vec<[f64; 27]>, step_axes: &mut Vec<u8>) -> [f64; N] {
    let slots_needed = (s.len() * N).div_ceil(27);
    if buf.len() < slots_needed {
        buf.resize(slots_needed, [0.0; 27]);
    }
    let flat: &mut [f64] = buf.as_flattened_mut();
    let o: &mut [[f64; N]] = flat[..s.len() * N].as_chunks_mut::<N>().0;
    step_axes.clear();
    step_axes.reserve(s.len());
    let full_mask: u8 = if N == 27 {
        0b111
    } else if N == 9 {
        0b11
    } else {
        0b1
    };
    for (idx, c) in s.iter().enumerate() {
        let (prev, rest) = o.split_at_mut(idx);
        let out = &mut rest[0];
        let ax = match c.op {
            0 => {
                *out = [c.v; N];
                0
            }
            1 => {
                *out = xs;
                coord_bits[0]
            }
            2 => {
                *out = ys;
                coord_bits[1]
            }
            3 => {
                *out = zs;
                coord_bits[2]
            }
            4 => {
                *out = [0.0; N];
                0
            }
            op => {
                let ai = c.a as usize;
                let bi = if op >= 15 { c.b as usize } else { ai };
                let ci = if op == 24 { c.c as usize } else { ai };
                let ax = step_axes[ai] | if op >= 15 { step_axes[bi] } else { 0 } | if op == 24 { step_axes[ci] } else { 0 };
                if ax == 0 {
                    let r = crate::compiled::value_of(op as u32, prev[ai][0], prev[bi][0], prev[ci][0]);
                    *out = [r; N];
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
                            if ax == full_mask {
                                for n in 0..N {
                                    out[n] = a[n].max(0.0).sqrt();
                                }
                            } else {
                                fill_axes(ax, out, |n| a[n].max(0.0).sqrt());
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
                                        $($k => {
                                            if ax == full_mask {
                                                for n in 0..N {
                                                    out[n] = crate::compiled::value_of($k, a[n], b[n], cc[n]);
                                                }
                                            } else {
                                                fill_axes(ax, out, |n| crate::compiled::value_of($k, a[n], b[n], cc[n]));
                                            }
                                        })*
                                        _ => panic!("a step of kind {op} in a fitted body"),
                                    }
                                };
                            }
                            by_kind!(9 10 11 12 13 21 22 23)
                        }
                    }
                }
                ax
            }
        };
        step_axes.push(ax);
    }
    o[s.len() - 1]
}

/// Evaluate `s` at 27 points (`n = ix + 3*iy + 9*iz`), evaluating only the `3^k` unique points
/// along axes actually referenced by `s` and replicating to all 27 entries bit-identically.
pub fn values_at_in(s: &[Step], pt: &[[f64; 3]; 27], o: &mut Vec<[f64; 27]>, step_axes: &mut Vec<u8>) -> [f64; 27] {
    debug_assert!(
        (0..27).all(|n| pt[n][0].to_bits() == pt[n % 3][0].to_bits()
            && pt[n][1].to_bits() == pt[((n / 3) % 3) * 3][1].to_bits()
            && pt[n][2].to_bits() == pt[(n / 9) * 9][2].to_bits()),
        "values_at_in requires a 3x3x3 tensor-product grid"
    );
    match super::boxes::active_axes(s) {
        0b111 => {
            let xs: [f64; 27] = std::array::from_fn(|n| pt[n][0]);
            let ys: [f64; 27] = std::array::from_fn(|n| pt[n][1]);
            let zs: [f64; 27] = std::array::from_fn(|n| pt[n][2]);
            values_at_n::<27>(s, xs, ys, zs, [1, 2, 4], o, step_axes)
        }
        0b011 => {
            // Z unused: points 0..9 repeat identically for iz = 0, 1, 2.
            let xs: [f64; 9] = std::array::from_fn(|n| pt[n][0]);
            let ys: [f64; 9] = std::array::from_fn(|n| pt[n][1]);
            let v = values_at_n::<9>(s, xs, ys, [0.0; 9], [1, 2, 0], o, step_axes);
            std::array::from_fn(|n| v[n % 9])
        }
        0b101 => {
            // Y unused: ix = n % 3, iz = n / 9.
            let xs: [f64; 9] = std::array::from_fn(|k| pt[(k % 3) + 9 * (k / 3)][0]);
            let zs: [f64; 9] = std::array::from_fn(|k| pt[(k % 3) + 9 * (k / 3)][2]);
            let v = values_at_n::<9>(s, xs, [0.0; 9], zs, [1, 0, 2], o, step_axes);
            std::array::from_fn(|n| v[(n % 3) + 3 * (n / 9)])
        }
        0b110 => {
            // X unused: iy = (n / 3) % 3, iz = n / 9.
            let ys: [f64; 9] = std::array::from_fn(|k| pt[3 * (k % 3) + 9 * (k / 3)][1]);
            let zs: [f64; 9] = std::array::from_fn(|k| pt[3 * (k % 3) + 9 * (k / 3)][2]);
            let v = values_at_n::<9>(s, [0.0; 9], ys, zs, [0, 1, 2], o, step_axes);
            std::array::from_fn(|n| v[(n / 3) % 3 + 3 * (n / 9)])
        }
        0b001 => {
            let xs = [pt[0][0], pt[1][0], pt[2][0]];
            let v = values_at_n::<3>(s, xs, [0.0; 3], [0.0; 3], [1, 0, 0], o, step_axes);
            std::array::from_fn(|n| v[n % 3])
        }
        0b010 => {
            let ys = [pt[0][1], pt[3][1], pt[6][1]];
            let v = values_at_n::<3>(s, [0.0; 3], ys, [0.0; 3], [0, 1, 0], o, step_axes);
            std::array::from_fn(|n| v[(n / 3) % 3])
        }
        0b100 => {
            let zs = [pt[0][2], pt[9][2], pt[18][2]];
            let v = values_at_n::<3>(s, [0.0; 3], [0.0; 3], zs, [0, 0, 1], o, step_axes);
            std::array::from_fn(|n| v[n / 9])
        }
        _ => {
            let v = values_at_n::<1>(s, [pt[0][0]], [pt[0][1]], [pt[0][2]], [0, 0, 0], o, step_axes);
            [v[0]; 27]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_scalar(s: &[Step], p: [f64; 3]) -> f64 {
        let mut v = vec![0.0; s.len()];
        for (i, x) in s.iter().enumerate() {
            v[i] = match x.op {
                0 => x.v,
                1 => p[0],
                2 => p[1],
                3 => p[2],
                4 => 0.0,
                op => {
                    let a = v[x.a as usize];
                    let b = if op >= 15 { v[x.b as usize] } else { 0.0 };
                    let c = if op == 24 { v[x.c as usize] } else { 0.0 };
                    crate::compiled::value_of(op as u32, a, b, c)
                }
            };
        }
        v[s.len() - 1]
    }

    #[test]
    fn values_at_in_per_step_axes_matches_scalar_bit_for_bit() {
        let st = |op: u8, a: u32, b: u32, v: f64| Step { op, a, b, c: 0, v };
        // Mixes const, 1D (x, y, z), 2D (xy, xz, yz), and 3D transcendental ops in one formula.
        let s = vec![
            st(1, 0, 0, 0.0),    // 0: x
            st(2, 0, 0, 0.0),    // 1: y
            st(3, 0, 0, 0.0),    // 2: z
            st(0, 0, 0, 1.25),   // 3: const
            st(11, 0, 0, 0.0),   // 4: sin(x) (0b001)
            st(12, 1, 0, 0.0),   // 5: cos(y) (0b010)
            st(9, 2, 0, 0.0),    // 6: exp(z) (0b100)
            st(21, 0, 1, 0.0),   // 7: atan2(x, y) (0b011)
            st(23, 0, 2, 0.0),   // 8: emax(x, z) (0b101)
            st(7, 1, 0, 0.0),    // 9: sqrt(y) (0b010)
            st(15, 9, 2, 0.0),   // 10: sqrt(y) + z (0b110)
            st(11, 10, 0, 0.0),  // 11: sin(sqrt(y) + z) (0b110)
            st(15, 4, 5, 0.0),   // 12
            st(15, 12, 6, 0.0),  // 13
            st(15, 13, 7, 0.0),  // 14
            st(15, 14, 8, 0.0),  // 15
            st(15, 15, 11, 0.0), // 16
            st(15, 16, 3, 0.0),  // 17
        ];
        let pt: [[f64; 3]; 27] = std::array::from_fn(|n| [0.3 + (n % 3) as f64 * 0.7, 0.4 + ((n / 3) % 3) as f64 * 0.6, -0.5 + (n / 9) as f64 * 0.8]);
        let mut buf = Vec::new();
        let mut axes = Vec::new();
        let fast = values_at_in(&s, &pt, &mut buf, &mut axes);
        let direct = values_at(&s, &pt);
        for n in 0..27 {
            let exact = eval_scalar(&s, pt[n]);
            assert_eq!(fast[n].to_bits(), exact.to_bits(), "values_at_in mismatch at point {n}: fast={} exact={}", fast[n], exact);
            assert_eq!(direct[n].to_bits(), exact.to_bits(), "values_at mismatch at point {n}: direct={} exact={}", direct[n], exact);
        }
        // Also verify all 8 axis masks on 64-point 4x4x4 grids.
        let pts64: [[f64; 3]; 64] = std::array::from_fn(|n| [(n & 3) as f64 * 0.5 + 0.1, ((n >> 2) & 3) as f64 * 0.4 + 0.2, ((n >> 4) & 3) as f64 * 0.3 - 0.1]);
        for ax in 0u8..=7 {
            let eval = |n: usize| {
                let mut acc = 0.25;
                if ax & 1 != 0 {
                    acc += pts64[n][0].sin();
                }
                if ax & 2 != 0 {
                    acc += pts64[n][1].cos();
                }
                if ax & 4 != 0 {
                    acc += pts64[n][2].exp();
                }
                acc
            };
            let mut out = [0.0; 64];
            fill_axes(ax, &mut out, eval);
            for (n, &got) in out.iter().enumerate() {
                assert_eq!(got.to_bits(), eval(n).to_bits(), "64-pt mismatch ax={ax} n={n}");
            }
        }
    }
}
