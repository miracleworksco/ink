//! Sampled mesh-to-field distance.

use super::{Field, has_area};
use ink_core::V3;
use ink_core::interval::{I, add_o, mul_o};
use ink_core::v3::{direction, dot, norm, normal, sub};
use ink_kernel::mesh::Mesh;
use rayon::prelude::*;

/// The field's value and gradient at each point.
type Grads<'a> = &'a (dyn Fn(&[V3]) -> Vec<[f64; 4]> + Sync);
/// The field's range over a box.
type Boxed<'a> = &'a (dyn Fn([I; 3]) -> I + Sync);

#[derive(Clone, Copy, Debug)]
pub struct Deviation {
    pub max: f64,
    pub at: V3,
    /// Samples with no sign change within `reach` (not in `max`).
    pub beyond: usize,
    pub first_beyond: Option<V3>,
}

/// Sampled distance (samples `spacing` apart) from a mesh to `field`'s zero
/// set, each bounded by a sign change along the normal, the gradient where
/// the normal finds none within a few steps, or fixed directions where both
/// miss. A sign change counts only where `boxed` bounds the field over its
/// bracket, so a pole is none. Not a bound: the mesh can stray between
/// samples, and missed features far from it are not seen.
pub fn deviation(field: Field, grads: Grads, boxed: Boxed, m: &Mesh, spacing: f64, step: f64, reach: f64) -> Deviation {
    let area: Vec<V3> = m.tris.par_iter().map(|t| normal(t.map(|i| m.verts[i as usize]))).collect();
    // Angle-weighted vertex normals lean to neither large nor small triangles.
    let mut vn = vec![[0.0; 3]; m.verts.len()];
    for (t, n) in m.tris.iter().zip(&area) {
        let l = norm(*n);
        if l == 0.0 {
            continue;
        }
        for k in 0..3 {
            let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]].map(|i| m.verts[i as usize]);
            let (u, v) = (sub(b, a), sub(c, a));
            let cos = dot(u, v) / (dot(u, u) * dot(v, v)).sqrt();
            let w = libm::acos(cos.clamp(-1.0, 1.0)) / l;
            if w.is_finite() {
                vn[t[k] as usize] = std::array::from_fn(|j| vn[t[k] as usize][j] + w * n[j]);
            }
        }
    }
    let mix = |a: V3, b: V3, t: f64| -> V3 { std::array::from_fn(|c| a[c] + t * (b[c] - a[c])) };
    let len = |a: V3, b: V3| norm(sub(a, b));
    let parts = |l: f64| ((l / spacing).ceil() as usize).clamp(1, 1 << 16);
    // Each edge is sampled once, by the triangle holding it in increasing order.
    let sample = |k: usize, out: &mut Vec<(V3, V3)>| {
        if k < m.verts.len() {
            out.push((m.verts[k], vn[k]));
            return;
        }
        let t = m.tris[k - m.verts.len()];
        let p = t.map(|i| m.verts[i as usize]);
        for e in 0..3 {
            let (i, j) = (t[e] as usize, t[(e + 1) % 3] as usize);
            if i < j {
                let n = 2 * parts(len(m.verts[i], m.verts[j]));
                for s in 1..n {
                    let f = s as f64 / n as f64;
                    out.push((mix(m.verts[i], m.verts[j], f), mix(vn[i], vn[j], f)));
                }
            }
        }
        let e = (0..3).max_by(|&x, &y| len(p[x], p[(x + 1) % 3]).total_cmp(&len(p[y], p[(y + 1) % 3]))).unwrap();
        let (a, b, c) = (p[e], p[(e + 1) % 3], p[(e + 2) % 3]);
        let n = area[k - m.verts.len()];
        let corners = [vn[t[e] as usize], vn[t[(e + 1) % 3] as usize], vn[t[(e + 2) % 3] as usize]];
        let flat = has_area(p, n);
        let foot = {
            let ab = len(a, b);
            let u = ((c[0] - a[0]) * (b[0] - a[0]) + (c[1] - a[1]) * (b[1] - a[1]) + (c[2] - a[2]) * (b[2] - a[2])) / (ab * ab).max(f64::MIN_POSITIVE);
            mix(a, b, u)
        };
        let rows = parts(len(foot, c));
        for r in 0..rows {
            let h = (r as f64 + 0.5) / rows as f64;
            let (l, rr) = (mix(a, c, h), mix(b, c, h));
            let cols = parts(len(l, rr));
            for q in 0..cols {
                let w = (q as f64 + 0.5) / cols as f64;
                let x = mix(l, rr, w);
                let d = if flat { n } else { mix(mix(corners[0], corners[2], h), mix(corners[1], corners[2], h), w) };
                out.push((x, d));
            }
        }
    };
    let mut d = Deviation { max: 0.0, at: [0.0; 3], beyond: 0, first_beyond: None };
    let total = m.verts.len() + m.tris.len();
    for lo in (0..total).step_by(1 << 18) {
        let chunk: Vec<(V3, V3)> = (lo..(lo + (1 << 18)).min(total))
            .into_par_iter()
            .flat_map_iter(|k| {
                let mut v = Vec::new();
                sample(k, &mut v);
                v.into_iter().filter_map(|(p, n)| {
                    let l = norm(n);
                    (l > 0.0).then(|| (p, n.map(|c| c / l)))
                })
            })
            .collect();
        let c = deviation_of(field, grads, boxed, &chunk, step, reach);
        d.beyond += c.beyond;
        d.first_beyond = d.first_beyond.or(c.first_beyond);
        if c.max > d.max {
            (d.max, d.at) = (c.max, c.at);
        }
    }
    d
}

pub(super) fn deviation_of(field: Field, grads: Grads, boxed: Boxed, samples: &[(V3, V3)], step: f64, reach: f64) -> Deviation {
    if !step.is_normal() || step < 0.0 || !reach.is_finite() || reach <= 0.0 {
        return Deviation { max: 0.0, at: [0.0; 3], beyond: samples.len(), first_beyond: samples.first().map(|s| s.0) };
    }
    let f0 = field(&samples.par_iter().map(|s| s.0).collect::<Vec<_>>());
    let mut best: Vec<Option<f64>> = vec![None; samples.len()];
    let normals: Vec<(usize, V3)> = (0..samples.len()).filter(|&i| f0[i].is_finite()).map(|i| (i, samples[i].1)).collect();
    let search = |rays: &[(usize, V3)], best: &mut [Option<f64>]| crossings(field, boxed, samples, &f0, rays, step, reach, best);
    search(&normals, &mut best);
    // The normal can run along a face the sample lies just off, or, from an
    // exact zero, along a tangent to a crossing elsewhere. A normal hit off
    // the zero says nothing of a crossing through it.
    let far: Vec<usize> = normals.iter().map(|r| r.0).filter(|&i| f0[i] == 0.0 || best[i].is_none_or(|d| d > 4.0 * step)).collect();
    let g = grads(&far.iter().map(|&i| samples[i].0).collect::<Vec<_>>());
    let across: Vec<(usize, V3)> = far.iter().zip(&g).filter_map(|(&i, g)| direction([g[1], g[2], g[3]]).map(|u| (i, u))).collect();
    search(&across, &mut best);
    // Hits at nonzero samples are now final. More directions can only lower
    // a zero's distance, so a hit strictly below their maximum cannot affect
    // the result. Keep ties (the first maximum wins) and every miss.
    let settled = best.iter().zip(&f0).filter_map(|(&hit, &f)| hit.filter(|_| f != 0.0)).fold(0.0, f64::max);
    // Where both miss (a crease, or a tangent normal at an exact zero), try
    // fixed directions: the 13 lines from a cube's centre through its faces,
    // edges and corners, (dx, dy, dz) in {-1, 0, 1} with the first nonzero
    // positive. Each way, they leave no gap wider than 28 degrees, so an
    // edge's wedge opening wider than 56 degrees holds one of them.
    let axes: Vec<V3> = (14..27).filter_map(|k: i32| direction([k / 9, k / 3 % 3, k % 3].map(|c| f64::from(c - 1)))).collect();
    let open: Vec<(usize, V3)> = far.iter().filter(|&&i| best[i].is_none_or(|d| f0[i] == 0.0 && d >= settled)).flat_map(|&i| axes.iter().map(move |&u| (i, u))).collect();
    search(&open, &mut best);
    let open: Vec<usize> = (0..samples.len()).filter(|&i| best[i].is_none()).collect();
    let mut d = Deviation { max: 0.0, at: [0.0; 3], beyond: open.len(), first_beyond: open.first().map(|&i| samples[i].0) };
    for (i, b) in best.iter().enumerate() {
        if let Some(b) = *b
            && b > d.max
        {
            (d.max, d.at) = (b, samples[i].0);
        }
    }
    d
}

/// A sign change of the field on `p + t u` for `t` in `[a, b]`.
#[derive(Clone, Copy)]
struct Bracket {
    i: usize,
    u: V3,
    a: f64,
    b: f64,
    fa: f64,
    /// Successful splits and retries since the last successful split.
    k: usize,
    q: usize,
}

impl Bracket {
    fn range(&self, samples: &[(V3, V3)], boxed: Boxed, t: I) -> I {
        let p = samples[self.i].0;
        boxed(std::array::from_fn(|c| add_o(I::point(p[c]), mul_o(t, I::point(self.u[c])))))
    }

    fn bounded(&self, samples: &[(V3, V3)], boxed: Boxed) -> bool {
        self.range(samples, boxed, I::new(self.a, self.b)).is_finite()
    }
}

const ROUNDS: usize = 8;

fn opposite(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && ((a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0))
}

/// The shortest movement along the ray that changes a spatial coordinate by
/// an ulp. A step in the ray parameter alone can round back to the same point.
fn spatial_step(p: V3, u: V3) -> f64 {
    (0..3).filter(|&c| u[c] != 0.0).map(|c| (p[c].abs().next_up() - p[c].abs()) / u[c].abs()).fold(f64::INFINITY, f64::min)
}

fn larger_offset(offset: f64, limit: f64) -> Option<f64> {
    let next = (2.0 * offset).min(limit);
    (next > offset).then_some(next)
}

fn zero_neighbors(field: Field, rays: &[(usize, V3)], at: impl Fn(usize, f64) -> V3, zeros: &[(usize, f64)], limit: f64) -> Vec<[(f64, f64); 2]> {
    let mut result: Vec<_> = zeros.iter().map(|&(_, center)| [(center, 0.0); 2]).collect();
    let mut pending = Vec::new();
    let probe = |index: usize, side: usize, mut offset: f64| {
        let (ray, center) = zeros[index];
        loop {
            let t = center + if side == 0 { offset } else { -offset };
            if !t.is_finite() {
                return None;
            }
            if center == 0.0 || at(ray, t) != at(ray, center) {
                return Some((index, side, offset, t));
            }
            offset *= 2.0;
        }
    };
    for (index, &(ray, center)) in zeros.iter().enumerate() {
        let spatial = spatial_step(at(ray, center), rays[ray].1);
        for (side, neighbor) in [center.next_up(), center.next_down()].into_iter().enumerate() {
            let ulp = (neighbor - center).abs();
            // At the origin these probes seed the first search step. Elsewhere
            // they witness a zero, even if one spatial ulp exceeds that step.
            let offset = ulp.max(spatial);
            let offset = if center == 0.0 { offset.max(limit * f64::EPSILON).min(limit) } else { offset };
            pending.extend(probe(index, side, offset));
        }
    }
    while !pending.is_empty() {
        let points: Vec<_> = pending.iter().map(|&(index, _, _, t)| at(zeros[index].0, t)).collect();
        let values = field(&points);
        let mut retry = Vec::new();
        for ((index, side, offset, t), value) in pending.into_iter().zip(values) {
            result[index][side] = (t, value);
            if value == 0.0
                && let Some(next) = larger_offset(offset, limit)
            {
                retry.extend(probe(index, side, next));
            }
        }
        pending = retry;
    }
    result
}

/// Search both sides independently, refining every sign change in the first
/// successful step before choosing the closest. A non-finite probe breaks
/// that side's bracket; a rejected bracket does not stop the ray.
fn crossings(field: Field, boxed: Boxed, samples: &[(V3, V3)], f0: &[f64], rays: &[(usize, V3)], step: f64, reach: f64, best: &mut [Option<f64>]) {
    let at = |ray: usize, t: f64| -> V3 {
        let (i, u) = rays[ray];
        std::array::from_fn(|c| samples[i].0[c] + t * u[c])
    };
    let mut last: Vec<[(f64, f64); 2]> = rays.iter().map(|&(i, _)| [(0.0, f0[i]); 2]).collect();
    let mut done = vec![false; samples.len()];
    let first = step.min(reach);
    // At a zero, establish the signs close to the sample before a full step
    // can skip over another root. Keep both signs even when they agree.
    let steps = std::iter::successors(Some(first), |&s| larger_offset(s, reach));
    for (local, dist) in std::iter::once((true, first)).chain(steps.map(|s| (false, s))) {
        let center = if local { 0.0 } else { dist };
        let live: Vec<_> = rays.iter().enumerate().filter_map(|(r, &(i, _))| (!done[i] && (!local || f0[i] == 0.0)).then_some((r, center))).collect();
        if live.is_empty() {
            if local { continue } else { break }
        }
        let probes = if local {
            zero_neighbors(field, rays, at, &live, first)
        } else {
            let values = field(&live.par_iter().flat_map_iter(|&(r, s)| [at(r, s), at(r, -s)]).collect::<Vec<_>>());
            values.as_chunks::<2>().0.iter().map(|&[pos, neg]| [(dist, pos), (-dist, neg)]).collect()
        };
        let mut found = Vec::new();
        let mut zeros = Vec::new();
        for ((r, _), pair) in live.into_iter().zip(probes) {
            let (i, u) = rays[r];
            let bracket = |a, b, fa| Bracket { i, u, a, b, fa, k: 0, q: 0 };
            let first_sign = last[r].iter().any(|&(_, f)| f == 0.0);
            for (side, (t, w)) in pair.into_iter().enumerate() {
                let (l, fl) = last[r][side];
                if opposite(w, fl) {
                    found.push(if side == 0 { bracket(l, t, fl) } else { bracket(t, l, w) });
                }
                if w != 0.0 {
                    last[r][side] = (t, w);
                } else if !local {
                    zeros.push((r, t));
                }
            }
            let [(p, fp), (m, fm)] = last[r];
            if first_sign && opposite(fm, fp) {
                found.push(bracket(m, p, fm));
            }
        }
        let mut hit = |i: usize, d: f64| {
            best[i] = Some(best[i].map_or(d, |x| x.min(d)));
            done[i] = true;
        };
        if !zeros.is_empty() {
            let neighbors = zero_neighbors(field, rays, at, &zeros, first);
            for ((r, t), [(b, fb), (a, fa)]) in zeros.into_iter().zip(neighbors) {
                let (i, u) = rays[r];
                if !opposite(fa, fb) {
                    continue;
                }
                let bracket = Bracket { i, u, a, b, fa, k: 0, q: 0 };
                let (inner, outer, f_outer) = if t > 0.0 { (a, b, fb) } else { (b, a, fa) };
                let range = bracket.range(samples, boxed, I::new(t.min(outer), t.max(outer)));
                let on_outer_side = if f_outer > 0.0 { range.lo >= 0.0 } else { range.hi <= 0.0 };
                // Repeated variables can widen the outward range even at a simple
                // crossing. If the first outward probe witnesses the sign, the
                // singleton range at t can certify the zero without that widening.
                let first_outer = t.abs().next_up().max(t.abs() + spatial_step(at(r, t), u));
                let at_zero = on_outer_side || (outer.abs() <= first_outer && bracket.range(samples, boxed, I::point(t)) == I::point(0.0));
                if inner.abs() <= t.abs() && at_zero && bracket.bounded(samples, boxed) {
                    hit(i, t.abs());
                } else {
                    found.push(bracket);
                }
            }
        }
        for b in refine(field, boxed, samples, found, local) {
            let distance = b.a.abs().max(b.b.abs());
            if distance <= reach {
                hit(b.i, distance);
            }
        }
    }
}

/// Normally eight splits suffice. If the box still includes a possible pole,
/// continue shrinking the ray bracket. Only a finite range certifies a hit.
fn refine(field: Field, boxed: Boxed, samples: &[(V3, V3)], mut br: Vec<Bracket>, local: bool) -> Vec<Bracket> {
    // The probes beside an exact zero are already at floating-point precision:
    // splitting can map every interior point back onto the zero.
    let mut out = Vec::new();
    if local {
        (out, br) = br.into_par_iter().partition(|b| b.bounded(samples, boxed));
    }
    for _ in 0..2 * ROUNDS + f64::MANTISSA_DIGITS as usize {
        if br.is_empty() {
            break;
        }
        let mid: Vec<f64> = br
            .iter()
            .map(|b| {
                if b.q == 0 {
                    b.a.midpoint(b.b)
                } else {
                    // Retry exact-zero splits at distinct golden-ratio fractions.
                    let f = (0.5 + b.q as f64 * 0.618_033_988_749_894_8).fract();
                    b.a * (1.0 - f) + b.b * f
                }
            })
            .collect();
        let v = field(&br.iter().zip(&mid).map(|(b, &m)| std::array::from_fn(|c| samples[b.i].0[c] + m * b.u[c])).collect::<Vec<_>>());
        let mut next = Vec::new();
        let mut check = Vec::new();
        for (mut b, (m, v)) in br.into_iter().zip(mid.into_iter().zip(v)) {
            if !(b.a < m && m < b.b) {
                if b.bounded(samples, boxed) {
                    out.push(b);
                }
                continue;
            }
            if !v.is_finite() {
                continue;
            }
            if v == 0.0 {
                b.q += 1;
                if b.q <= ROUNDS {
                    next.push(b);
                }
                continue;
            }
            if (v < 0.0) == (b.fa < 0.0) {
                (b.a, b.fa) = (m, v);
            } else {
                b.b = m;
            }
            (b.k, b.q) = (b.k + 1, 0);
            if b.k >= ROUNDS { check.push(b) } else { next.push(b) }
        }
        if !check.is_empty() {
            let (hits, retry): (Vec<_>, Vec<_>) = check.into_par_iter().partition(|b| b.bounded(samples, boxed));
            out.extend(hits);
            next.extend(retry);
        }
        br = next;
    }
    out
}
