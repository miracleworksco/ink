//! A sample's planes and their bends: the material one plane, a bent face or a rim of faces holds.

use super::Cov;
use super::faces::{Faces, read_offset};
use super::parts::sets_part;
use crate::cells::K;
use crate::eval::{Ctx, eval_interval};
use crate::hold::{self, PAIRS};
use crate::tape::Tape;
use ink_core::{V3, interval, v3};

pub(super) const NONE: (f64, V3, Cov) = (0.0, [0.0; 3], [0.0; 6]);

pub(super) fn all(s: f64) -> (f64, V3, Cov) {
    let whole = s * s / 12.0;
    (1.0, [0.0; 3], [whole, whole, whole, 0.0, 0.0, 0.0])
}

pub(crate) fn unit_normal(g: &[f64; 4]) -> Option<V3> {
    let n = unit(g);
    (n != [0.0; 3]).then_some(n)
}

/// Largest gradient component and the unit normal's: their ratio is |grad| without squaring extremes.
fn max_parts(g: &[f64; 4], n: V3) -> (f64, f64) {
    (g[1].abs().max(g[2].abs()).max(g[3].abs()), n[0].abs().max(n[1].abs()).max(n[2].abs()))
}

/// `(n, d)` with material where `n . x <= d`, finite across the whole f64 range of `g`.
#[inline]
pub(crate) fn unit_plane(g: &[f64; 4]) -> Option<(V3, f64)> {
    let (gx, gy, gz) = (g[1], g[2], g[3]);
    let m2 = gx * gx + gy * gy + gz * gz;
    if m2 > 1e-200 && m2 < 1e200 {
        let l = m2.sqrt();
        let d = -g[0] / l;
        if d.is_finite() {
            return Some(([gx / l, gy / l, gz / l], d));
        }
    }
    unit_plane_extreme(g)
}

#[cold]
fn unit_plane_extreme(g: &[f64; 4]) -> Option<(V3, f64)> {
    let n = unit_normal(g)?;
    let (m, n_max) = max_parts(g, n);
    let q = g[0] / m;
    let d = if q.is_finite() { -q * n_max } else { -(g[0] * n_max) / m };
    d.is_finite().then_some((n, d))
}

pub(crate) fn slope(g: &[f64; 4]) -> f64 {
    match unit_normal(g) {
        Some(n) => {
            let (m, n_max) = max_parts(g, n);
            m / n_max
        }
        None => v3::norm([g[1], g[2], g[3]]),
    }
}

pub(crate) fn plane_occupancy(g: &[f64; 4], s: f64) -> f64 {
    crate::query::occupancy(unit_plane(g).map(plane_of).as_ref().unwrap_or(g), [s; 3])
}

pub(crate) fn plane_of((n, d): (V3, f64)) -> [f64; 4] {
    [-d, n[0], n[1], n[2]]
}

pub(super) fn unit(g: &[f64; 4]) -> V3 {
    v3::unit([g[1], g[2], g[3]])
}

pub(super) fn back_to_back(planes: &[[f64; 4]]) -> bool {
    planes.iter().enumerate().any(|(j, a)| planes[..j].iter().any(|b| v3::dot(unit(a), unit(b)) < -0.995))
}

fn nearest_zero(read: &[[f64; 4]], qs: impl Iterator<Item = usize>) -> Option<usize> {
    let depth = |q: usize| unit_plane(&read[q]).map_or(f64::INFINITY, |(_, d)| d.abs());
    qs.min_by(|&a, &b| depth(a).total_cmp(&depth(b)))
}

pub(super) fn centred(c: V3) -> [f64; 6] {
    [c[0] * c[0], c[1] * c[1], c[2] * c[2], c[0] * c[1], c[1] * c[2], c[0] * c[2]]
}

pub(super) fn share_at(v: f64, c: V3) -> (f64, V3) {
    (v, if v > 0.0 && v < 1.0 { c } else { [0.0; 3] })
}

/// Gradient magnitude stored linearly for slopes in `1e-100..=1e100` to avoid
/// `ln()` / `exp()` on every comparison, falling back to `ln(slope)` at extreme scales.
#[derive(Clone, Copy, Debug)]
pub(super) enum Slope {
    Linear(f64),
    Log(f64),
}

impl Slope {
    #[inline]
    fn as_ln(self) -> f64 {
        match self {
            Slope::Linear(v) => v.ln(),
            Slope::Log(l) => l,
        }
    }

    #[inline]
    fn max(self, other: Slope) -> Slope {
        match (self, other) {
            (Slope::Linear(a), Slope::Linear(b)) => Slope::Linear(a.max(b)),
            _ => {
                if self.as_ln() >= other.as_ln() {
                    self
                } else {
                    other
                }
            }
        }
    }

    #[inline]
    fn ratio(self, ref_s: Slope) -> f64 {
        match (self, ref_s) {
            (Slope::Linear(a), Slope::Linear(b)) => {
                if a == b {
                    1.0
                } else {
                    a / b
                }
            }
            _ => (self.as_ln() - ref_s.as_ln()).exp(),
        }
    }

    #[inline]
    fn eq_exact(self, other: Slope) -> bool {
        match (self, other) {
            (Slope::Linear(a), Slope::Linear(b)) => a == b,
            (Slope::Log(a), Slope::Log(b)) => a == b,
            _ => false,
        }
    }
}

#[inline]
pub(super) fn slope_from_unit(g: &[f64; 4], n: V3) -> Option<Slope> {
    let (m, n_max) = max_parts(g, n);
    if m == n_max {
        return Some(Slope::Linear(1.0));
    }
    let ratio = m / n_max;
    if (1e-100..=1e100).contains(&ratio) {
        return Some(Slope::Linear(ratio));
    }
    let ls = if ratio.is_finite() && ratio > 0.0 { ratio.ln() } else { m.ln() - n_max.ln() };
    ls.is_finite().then_some(Slope::Log(ls))
}

fn slope_of(g: &[f64; 4]) -> Option<Slope> {
    slope_from_unit(g, unit_normal(g)?)
}

pub(super) fn ln_slope_from_unit(g: &[f64; 4], n: V3) -> Option<f64> {
    let (m, n_max) = max_parts(g, n);
    if m == n_max {
        return Some(0.0);
    }
    let ratio = m / n_max;
    let ls = if ratio.is_finite() && ratio > 0.0 { ratio.ln() } else { m.ln() - n_max.ln() };
    ls.is_finite().then_some(ls)
}

fn ln_slope(g: &[f64; 4]) -> Option<f64> {
    ln_slope_from_unit(g, unit_normal(g)?)
}

pub(super) fn matching_slope(g: &[f64; 4], read: &[[f64; 4]]) -> Option<Slope> {
    let gn = unit_normal(g)?;
    read.iter().filter_map(|r| unit_normal(r).and_then(|rn| slope_from_unit(r, rn).map(|s| (v3::dot(rn, gn), s)))).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, s)| s)
}

/// Plane `p` at `d`, rescaled from `scale` to `ref_scale` without overflow; rounding residue reads 0.
#[inline]
pub(super) fn scaled_plane_at(p: &[f64; 4], d: V3, scale: Slope, ref_scale: Slope) -> f64 {
    let v = plane_at(p, d);
    let mag = p[0].abs() + d[0].abs() + d[1].abs() + d[2].abs();
    if v.abs() <= 64.0 * f64::EPSILON * mag {
        return 0.0;
    }
    if scale.eq_exact(ref_scale) {
        return v;
    }
    let ratio = scale.ratio(ref_scale);
    if ratio.is_infinite() { v.signum() * f64::INFINITY } else { v * ratio }
}

/// Fused worst mismatch (mm) of both `all` (max) and `any` (min) plane models against `read`.
/// Evaluates each plane once per read point and stops early once both exceed `limit`.
pub(super) fn model_error_all_any_lazy(
    read: &[[f64; 4]],
    info: &[Option<(V3, f64, f64)>; 16],
    read_slope: &mut [Option<Option<Slope>>; 16],
    offsets: &[V3; 16],
    planes: &[[f64; 4]],
    scales: &[Slope],
    limit: f64,
) -> (f64, f64) {
    let fallback = scales.iter().copied().fold(Slope::Log(f64::NEG_INFINITY), Slope::max);
    let mut worst_all = 0.0f64;
    let mut worst_any = 0.0f64;
    for q in 0..16 {
        let d = offsets[q];
        let (target, ref_s) = match info[q] {
            Some((n, dq, _)) => match *read_slope[q].get_or_insert_with(|| slope_from_unit(&read[q], n)) {
                Some(sq) => (-dq, sq),
                None => return (f64::INFINITY, f64::INFINITY),
            },
            None if read[q][0] == 0.0 => (0.0, fallback),
            None => return (f64::INFINITY, f64::INFINITY),
        };
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for (p, &sc) in planes.iter().zip(scales) {
            let v = scaled_plane_at(p, d, sc, ref_s);
            if v < lo {
                lo = v;
            }
            if v > hi {
                hi = v;
            }
        }
        let err_all = (hi - target).abs();
        let err_any = (lo - target).abs();
        if err_all > worst_all {
            worst_all = err_all;
        }
        if err_any > worst_any {
            worst_any = err_any;
        }
        if worst_all > limit && worst_any > limit {
            return (worst_all, worst_any);
        }
    }
    (worst_all, worst_any)
}

/// Worst mismatch (mm) of `model` against `read`, each point normalized by its own slope so mixed scales never underflow.
/// Stops early once any point exceeds `limit`, computing `slope` lazily only for visited points.
pub(super) fn model_error_lazy(
    read: &[[f64; 4]],
    info: &[Option<(V3, f64, f64)>; 16],
    read_slope: &mut [Option<Option<Slope>>; 16],
    offsets: &[V3; 16],
    scales: &[Slope],
    inside_only: bool,
    limit: f64,
    model: impl Fn(V3, Slope) -> f64,
) -> f64 {
    let fallback = scales.iter().copied().fold(Slope::Log(f64::NEG_INFINITY), Slope::max);
    let mut worst = 0.0f64;
    for q in 0..16 {
        if inside_only && read[q][0] > 0.0 {
            continue;
        }
        let d = offsets[q];
        let err = match info[q] {
            Some((n, dq, _)) => match *read_slope[q].get_or_insert_with(|| slope_from_unit(&read[q], n)) {
                Some(sq) => (model(d, sq) - (-dq)).abs(),
                None => f64::INFINITY,
            },
            None if read[q][0] == 0.0 => model(d, fallback).abs(),
            None => f64::INFINITY,
        };
        if err > worst {
            worst = err;
            if worst > limit {
                return worst;
            }
        }
    }
    worst
}

fn model_error(read: &[[f64; 4]], s: f64, scales: &[Slope], inside_only: bool, model: impl Fn(V3, Slope) -> f64) -> f64 {
    let offsets: [V3; 16] = std::array::from_fn(|q| read_offset(q, s));
    let info: [Option<(V3, f64, f64)>; 16] = std::array::from_fn(|q| unit_plane(&read[q]).map(|(n, dq)| (n, dq, dq + v3::dot(n, offsets[q]))));
    let mut read_slope: [Option<Option<Slope>>; 16] = [None; 16];
    model_error_lazy(read, &info, &mut read_slope, &offsets, scales, inside_only, f64::INFINITY, model)
}

pub(super) fn shifted_unit_plane(r: &[f64; 4], d: V3) -> Option<(V3, f64)> {
    let (n, off) = unit_plane(r)?;
    Some((n, off + v3::dot(n, d)))
}

#[inline]
pub(super) fn plane_at(g: &[f64; 4], d: V3) -> f64 {
    g[0] + g[1] * d[0] + g[2] * d[1] + g[3] * d[2]
}

pub(super) fn faces_model<'a>(planes: &'a [[f64; 4]], scales: &'a [Slope], any: bool) -> impl Fn(V3, Slope) -> f64 + 'a {
    move |d, ref_s| {
        let vals = planes.iter().zip(scales).map(|(l, &sc)| scaled_plane_at(l, d, sc, ref_s));
        if any { vals.fold(f64::INFINITY, f64::min) } else { vals.fold(f64::NEG_INFINITY, f64::max) }
    }
}

pub(crate) const WHOLE: f64 = 1e-9;

pub(super) fn thin_axis_skin(tape: &Tape, ctx: &Ctx, at: V3, s: f64, g: &[f64; 4]) -> Option<(f64, V3, Cov)> {
    let axis = (0..3).find(|&a| g[a + 1] != 0.0)?;
    if (0..3).any(|a| a != axis && g[a + 1] != 0.0) {
        return None;
    }
    let slope = g[axis + 1];
    let half = 0.5 * s;
    let width = half - g[0] / slope.abs();
    let rounding = 16.0 * f64::EPSILON * (at[axis].abs() + s);
    if !(width > rounding && width <= K as f64 * WHOLE * s) {
        return None;
    }
    let inner = -slope.signum();
    let bound = |a: f64, b: f64| {
        let mut region = at.map(|v| interval::I::new(v - half, v + half));
        let point = |d| at[axis] + inner * (half - d);
        let (a, b) = (point(a), point(b));
        region[axis] = interval::I::new(a.min(b), a.max(b));
        eval_interval(tape, ctx, region, None)
    };
    if !(bound(0.0, width - rounding).hi <= 0.0 && bound(width + rounding, s).lo >= 0.0) {
        return None;
    }
    let mut centroid = [0.0; 3];
    centroid[axis] = inner * (half - 0.5 * width);
    let mut cov = all(s).2;
    cov[axis] = width * width / 12.0;
    Some((width / s, centroid, cov))
}

pub(crate) const BEND_SURE: f64 = 0.125;

pub(crate) const BEND_EVEN: f64 = 0.07;

pub(crate) const BEND_UNASKED: f64 = 0.5;

pub(crate) const BEND_MOST: f64 = 1.0;

pub(crate) const BEND_ROUGH: f64 = 0.25;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Bend {
    pub(super) touch: V3,
    e: [V3; 2],
    pub(super) k: [f64; 3],
    pub(super) ks: f64,
    pub(super) rough: f64,
}

impl Bend {
    pub(super) fn even(&self) -> bool {
        self.ks <= BEND_SURE && self.rough <= self.ks * self.ks + 1e-9 || self.ks <= BEND_UNASKED && self.rough <= BEND_EVEN * self.ks
    }

    pub(super) fn fits(&self) -> bool {
        self.ks <= BEND_MOST && self.rough <= self.ks * self.ks.max(BEND_ROUGH)
    }

    fn add(&self, x: V3, w: f64, sums: &mut (f64, V3, [f64; 6])) {
        let u = v3::sub(x, self.touch);
        let (a, b) = (v3::dot(u, self.e[0]), v3::dot(u, self.e[1]));
        let w = -0.5 * w * (self.k[0] * a * a + 2.0 * self.k[2] * a * b + self.k[1] * b * b);
        sums.0 += w;
        (0..3).for_each(|i| sums.1[i] += w * x[i]);
        for (q, (i, j)) in PAIRS.into_iter().enumerate() {
            sums.2[q] += w * x[i] * x[j];
        }
    }
}

/// With all sixteen samples, centring cancels the common off-grid nudge.
/// The two cubes at ±s/4 and ±s/2 give Σ d dᵀ = 2.5 s² I.
pub(super) fn cell_bend(plane: &[f64; 4], s: f64, normal: impl Fn(usize) -> Option<V3>) -> Option<Bend> {
    let (n0, d0) = unit_plane(plane)?;
    let mut uns = [[0.0; 3]; 16];
    let mut nm = [0.0; 3];
    let mut b = [[0.0; 3]; 3];
    for q in 0..16 {
        let un = normal(q)?;
        uns[q] = un;
        nm[0] += un[0];
        nm[1] += un[1];
        nm[2] += un[2];
        let r = if q < 8 { 0.25 * s } else { 0.5 * s };
        let sx = if q & 1 == 1 { r } else { -r };
        let sy = if q & 2 == 2 { r } else { -r };
        let sz = if q & 4 == 4 { r } else { -r };
        for i in 0..3 {
            let ui = un[i];
            b[i][0] += ui * sx;
            b[i][1] += ui * sy;
            b[i][2] += ui * sz;
        }
    }
    let inv_a = 1.0 / (2.5 * s * s);
    if !inv_a.is_finite() {
        return None;
    }
    let turn: [[f64; 3]; 3] = std::array::from_fn(|i| [b[i][0] * inv_a, b[i][1] * inv_a, b[i][2] * inv_a]);
    let nm = [nm[0] * 0.0625, nm[1] * 0.0625, nm[2] * 0.0625];
    let mut rough_sq = 0.0f64;
    for q in 0..16 {
        let r = if q < 8 { 0.25 * s } else { 0.5 * s };
        let dx = if q & 1 == 1 { r } else { -r };
        let dy = if q & 2 == 2 { r } else { -r };
        let dz = if q & 4 == 4 { r } else { -r };
        let e0 = (uns[q][0] - nm[0]) - (turn[0][0] * dx + turn[0][1] * dy + turn[0][2] * dz);
        let e1 = (uns[q][1] - nm[1]) - (turn[1][0] * dx + turn[1][1] * dy + turn[1][2] * dz);
        let e2 = (uns[q][2] - nm[2]) - (turn[2][0] * dx + turn[2][1] * dy + turn[2][2] * dz);
        let sq = e0 * e0 + e1 * e1 + e2 * e2;
        if sq > rough_sq {
            rough_sq = sq;
        }
    }
    bend_from_turn(n0, d0, [0.0; 3], -d0, turn, rough_sq.sqrt(), s)
}

/// A face's bend from the normals' least-squares turn over the `members` points; the face's own curvature,
/// a distance t nearer, is k / (1 - t k) (parallel level sets share centres of curvature).
pub(super) fn bend(plane: &[f64; 4], from: V3, t: f64, read: &[[f64; 4]], members: u16, s: f64) -> Option<Bend> {
    let (n0, d0) = unit_plane(plane)?;
    if !t.is_finite() {
        return None;
    }
    let mut at = [([0.0; 3], [0.0; 3]); 16];
    let mut m = 0;
    let (mut dm, mut nm) = ([0.0; 3], [0.0; 3]);
    for (q, r) in read.iter().enumerate().filter(|(q, _)| members >> q & 1 == 1) {
        at[m] = (read_offset(q, s), unit_normal(r)?);
        dm = v3::add(dm, at[m].0);
        nm = v3::add(nm, at[m].1);
        m += 1;
    }
    bend_fit(n0, d0, from, t, &mut at[..m], dm, nm, s)
}

fn bend_fit(n0: V3, d0: f64, from: V3, t: f64, at: &mut [(V3, V3)], dm: V3, nm: V3, s: f64) -> Option<Bend> {
    let m = at.len();
    let (dm, nm) = (dm.map(|v| v / m as f64), nm.map(|v| v / m as f64));
    let (mut a, mut b) = ([[0.0; 3]; 3], [[0.0; 3]; 3]);
    for (d, n) in at.iter_mut() {
        (*d, *n) = (v3::sub(*d, dm), v3::sub(*n, nm));
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += d[i] * d[j];
                b[i][j] += n[i] * d[j];
            }
        }
    }
    let co = |i: usize, j: usize| a[(i + 1) % 3][(j + 1) % 3] * a[(i + 2) % 3][(j + 2) % 3] - a[(i + 1) % 3][(j + 2) % 3] * a[(i + 2) % 3][(j + 1) % 3];
    let det = a[0][0] * co(0, 0) + a[0][1] * co(0, 1) + a[0][2] * co(0, 2);
    let mean = (a[0][0] + a[1][1] + a[2][2]) / 3.0;
    if !(det > 1e-3 * mean * mean * mean) {
        return None;
    }
    let turn: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| b[i][k] * co(j, k)).sum::<f64>() / det));
    let turned = |d: V3| -> V3 { std::array::from_fn(|i| turn[i][0] * d[0] + turn[i][1] * d[1] + turn[i][2] * d[2]) };
    let rough = at.iter().map(|(d, n)| v3::norm(v3::sub(*n, turned(*d)))).fold(0.0, f64::max);
    bend_from_turn(n0, d0, from, t, turn, rough, s)
}

#[inline]
fn bend_from_turn(n0: V3, d0: f64, from: V3, t: f64, turn: [[f64; 3]; 3], rough: f64, s: f64) -> Option<Bend> {
    let turned = |d: V3| -> V3 {
        [
            turn[0][0] * d[0] + turn[0][1] * d[1] + turn[0][2] * d[2],
            turn[1][0] * d[0] + turn[1][1] * d[1] + turn[1][2] * d[2],
            turn[2][0] * d[0] + turn[2][1] * d[1] + turn[2][2] * d[2],
        ]
    };
    let least = (0..3).min_by(|&i, &j| n0[i].abs().total_cmp(&n0[j].abs())).unwrap_or(0);
    let mut other = [0.0; 3];
    other[least] = 1.0;
    let e1 = v3::direction(v3::cross(n0, other))?;
    let e2 = v3::cross(n0, e1);
    let (p, r, q) = (v3::dot(e1, turned(e1)), v3::dot(e2, turned(e2)), 0.5 * (v3::dot(e1, turned(e2)) + v3::dot(e2, turned(e1))));
    let at_face = (1.0 - t * p) * (1.0 - t * r) - t * t * q * q;
    if !(at_face > 0.25) {
        return None;
    }
    let k = [(p * (1.0 - t * r) + t * q * q) / at_face, (r * (1.0 - t * p) + t * q * q) / at_face, q / at_face];
    let (mid, half) = (0.5 * (k[0] + k[1]), (0.25 * (k[0] - k[1]).powi(2) + k[2] * k[2]).sqrt());
    let value = v3::dot(n0, from) - d0;
    let touch = v3::sub(from, v3::scale(n0, value));
    Some(Bend { touch, e: [e1, e2], k, ks: s * (mid + half).abs().max((mid - half).abs()), rough })
}

pub(super) fn part_from(v: f64, m1: V3, m2: [f64; 6], s: f64) -> (f64, V3, Cov) {
    let cube = s * s * s;
    if !(v > 1e-12 * cube) {
        return NONE;
    }
    let c = m1.map(|x| x / v);
    let cc = centred(c);
    (v / cube, c, std::array::from_fn(|k| m2[k] / v - cc[k]))
}

pub(super) fn bent_from(flat: (f64, V3, [f64; 6]), bent: (f64, V3, [f64; 6]), s: f64) -> (f64, V3, Cov) {
    let (cube, whole) = (s * s * s, s * s / 12.0);
    let v = flat.0 + bent.0;
    if !(v > 1e-12 * cube) {
        return NONE;
    }
    if v >= cube {
        return all(s);
    }
    let part = part_from(v, v3::add(flat.1, bent.1), std::array::from_fn(|k| flat.2[k] + bent.2[k]), s);
    let [xx, yy, zz, xy, yz, xz] = part.2;
    let psd = xx >= 0.0
        && yy >= 0.0
        && zz >= 0.0
        && xx <= 3.0 * whole
        && yy <= 3.0 * whole
        && zz <= 3.0 * whole
        && xy * xy <= xx * yy
        && yz * yz <= yy * zz
        && xz * xz <= xx * zz
        && xx * (yy * zz - yz * yz) - xy * (xy * zz - yz * xz) + xz * (xy * yz - yy * xz) >= -1e-12 * whole * whole * whole;
    if part.1.iter().all(|c| c.abs() <= 0.5 * s) && psd {
        return part;
    }
    // A flat part that counts as nothing (`WHOLE`) has no middle to lend: the material lies where the bend puts it.
    if flat.0 <= WHOLE * cube {
        return (v / cube, part.1.map(|c| c.clamp(-0.5 * s, 0.5 * s)), [0.0; 6]);
    }
    let plain = part_from(flat.0, flat.1, flat.2, s);
    (v / cube, plain.1, plain.2)
}

pub(super) fn plane_part(g: &[f64; 4], bend: Option<&Bend>, s: f64) -> (f64, V3, Cov) {
    let half = 0.5 * s;
    let Some((n, d)) = unit_plane(g) else {
        return if ink_core::sign::inside(g[0]) { all(s) } else { NONE };
    };
    let u = plane_of((n, d));
    let corners: [V3; 8] = std::array::from_fn(|i| [if i & 1 == 1 { half } else { -half }, if i & 2 == 2 { half } else { -half }, if i & 4 == 4 { half } else { -half }]);
    let f: [f64; 8] = std::array::from_fn(|i| plane_at(&u, corners[i]));
    let tie = 1e-9 * s;
    if f.iter().all(|v| *v >= -tie) {
        return NONE;
    }
    if f.iter().all(|v| *v <= tie) {
        return all(s);
    }
    let mut flat = NONE;
    let (mut sides, mut n_sides) = ([[0.0; 3]; 12], 0);
    const RINGS: [[usize; 4]; 6] = [[0, 2, 6, 4], [1, 3, 7, 5], [0, 4, 5, 1], [2, 6, 7, 3], [0, 1, 3, 2], [4, 5, 7, 6]];
    let face_vol = 4.0 * half * half * half / 3.0;
    let face_m1 = 0.75 * half * face_vol;
    let face_m2_ax = 0.6 * half * half * face_vol;
    let face_m2_tr = 0.2 * half * half * face_vol;
    for (ri, ring) in RINGS.into_iter().enumerate() {
        let in0 = f[ring[0]] <= 0.0;
        let in1 = f[ring[1]] <= 0.0;
        let in2 = f[ring[2]] <= 0.0;
        let in3 = f[ring[3]] <= 0.0;
        if !(in0 || in1 || in2 || in3) {
            continue;
        }
        if in0 && in1 && in2 && in3 {
            let ax = ri >> 1;
            let sign = if ri & 1 == 1 { 1.0 } else { -1.0 };
            flat.0 += face_vol;
            flat.1[ax] += sign * face_m1;
            flat.2[0] += if ax == 0 { face_m2_ax } else { face_m2_tr };
            flat.2[1] += if ax == 1 { face_m2_ax } else { face_m2_tr };
            flat.2[2] += if ax == 2 { face_m2_ax } else { face_m2_tr };
            continue;
        }
        let ins = [in0, in1, in2, in3];
        let (mut poly, mut n) = ([[0.0; 3]; 6], 0);
        for k in 0..4 {
            let (p, q) = (ring[k], ring[(k + 1) & 3]);
            let pin = ins[k];
            let qin = ins[(k + 1) & 3];
            if pin {
                poly[n] = corners[p];
                n += 1;
            }
            if pin != qin {
                let (t, cp, cq) = ((f[p] / (f[p] - f[q])).clamp(0.0, 1.0), corners[p], corners[q]);
                poly[n] = [cp[0] + t * (cq[0] - cp[0]), cp[1] + t * (cq[1] - cp[1]), cp[2] + t * (cq[2] - cp[2])];
                sides[n_sides] = poly[n];
                n += 1;
                n_sides += 1;
            }
        }
        for k in 1..n.saturating_sub(1) {
            let (a, b, c) = (poly[0], poly[k], poly[k + 1]);
            hold::add_tetra(&mut flat, a, b, c, v3::dot(a, v3::cross(b, c)).abs() / 6.0);
        }
    }
    let sides = &sides[..n_sides];
    let mid: V3 = std::array::from_fn(|i| sides.iter().map(|p| p[i]).sum::<f64>() / n_sides.max(1) as f64);
    let way = if d > 0.0 { 1.0 } else { -1.0 };
    let mut bent = NONE;
    for side in sides.as_chunks::<2>().0 {
        hold::add_tetra(&mut flat, mid, side[0], side[1], way * v3::dot(mid, v3::cross(side[0], side[1])).abs() / 6.0);
        if let Some(bend) = bend {
            // Edge midpoints integrate the quadratic volume correction exactly, but only approximate its moments.
            let area = 0.5 * v3::norm(v3::cross(v3::sub(side[0], mid), v3::sub(side[1], mid)));
            for (p, q) in [(mid, side[0]), (side[0], side[1]), (side[1], mid)] {
                bend.add(v3::scale(v3::add(p, q), 0.5), area / 3.0, &mut bent);
            }
        }
    }
    if bend.is_none() {
        return part_from(flat.0, flat.1, flat.2, s);
    }
    bent_from(flat, bent, s)
}

pub(super) fn rim_faces(g: &[f64; 4], flats: &[(usize, u16)], read: &[[f64; 4]], s: f64) -> Option<Faces> {
    if flats.is_empty() {
        return None;
    }
    let plane_and_scale = |q: usize| Some((plane_of(shifted_unit_plane(&read[q], read_offset(q, s))?), slope_of(&read[q])?));
    let (mut planes, mut scales): (Vec<[f64; 4]>, Vec<Slope>) = flats.iter().map(|f| plane_and_scale(f.0)).collect::<Option<Vec<_>>>()?.into_iter().unzip();
    let on_flat = flats.iter().fold(0u16, |m, f| m | f.1);
    let other = (0..16).filter(|&q| on_flat >> q & 1 == 0 && (read[q][0] <= 0.0 || planes.iter().all(|l| plane_at(l, read_offset(q, s)) < 0.0))).fold(0u16, |m, q| m | 1 << q);
    if other.count_ones() < 2 || !a_distance(&[(0, other)], read) {
        return None;
    }
    let at = nearest_zero(read, (0..16).filter(|q| other >> q & 1 == 1))?;
    let (p_at, sc_at) = plane_and_scale(at)?;
    planes.push(p_at);
    scales.push(sc_at);
    let g_unit = plane_of(unit_plane(g)?);
    let g_sc = matching_slope(g, read)?;
    let all = model_error(read, s, &scales, true, faces_model(&planes, &scales, false));
    let one = model_error(read, s, &scales, true, |d, sc_q| scaled_plane_at(&g_unit, d, g_sc, sc_q));
    (all < one).then(|| Faces { planes, any: false, read: flats.iter().copied().chain([(at, other)]).collect() })
}

pub(super) fn a_distance(faces: &[(usize, u16)], read: &[[f64; 4]]) -> bool {
    faces.iter().all(|&(_, members)| {
        if members.count_ones() < 2 {
            return true;
        }
        let (mut least, mut most) = (f64::INFINITY, f64::NEG_INFINITY);
        for q in (0..16).filter(|q| members >> q & 1 == 1) {
            let Some(ls) = ln_slope(&read[q]) else { return false };
            least = least.min(ls);
            most = most.max(ls);
        }
        1.0 - (least - most).exp() <= 0.01
    })
}

pub(super) fn faces_fit(f: &Faces, read: &[[f64; 4]], s: f64) -> bool {
    if f.read.len() != f.planes.len() || f.planes.is_empty() {
        return false;
    }
    let Some(scales): Option<Vec<Slope>> = f.read.iter().map(|&(q, _)| slope_of(&read[q])).collect() else {
        return false;
    };
    model_error(read, s, &scales, false, faces_model(&f.planes, &scales, f.any)) <= 0.2 * s
}

pub(super) fn faces_part(f: &Faces, read: &[[f64; 4]], s: f64) -> (f64, V3, Cov) {
    if f.any || f.read.len() != f.planes.len() {
        return sets_part(None, &[f.set(true)], s);
    }
    let flat = hold::within(&f.planes, s);
    let mut bent = NONE;
    for (j, (plane, &(q, members))) in f.planes.iter().zip(&f.read).enumerate() {
        // Fewer than six points: least squares fits any turn to four.
        if members.count_ones() < 6 {
            continue;
        }
        let t = (0..16).filter(|m| members >> m & 1 == 1).map(|m| unit_plane(&read[m]).map_or(f64::NAN, |(_, d)| -d)).sum::<f64>() / f64::from(members.count_ones());
        let Some(b) = bend(plane, read_offset(q, s), t, read, members, s).filter(Bend::fits) else { continue };
        let others: Vec<[f64; 4]> = f.planes.iter().enumerate().filter(|(o, _)| *o != j).map(|(_, o)| *o).collect();
        for (x, w) in hold::polygon_points(&hold::plane_piece(plane, s, &others, &|_, _| true)) {
            b.add(x, w, &mut bent);
        }
    }
    bent_from(flat, bent, s)
}
