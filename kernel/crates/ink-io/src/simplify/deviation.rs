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
/// Batched finiteness check for boxes (`boxed(b).is_finite()`).
type Finite<'a> = &'a (dyn Fn(&[[I; 3]]) -> Vec<bool> + Sync);

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Deviation {
    pub max: f64,
    pub at: V3,
    /// Samples with no sign change within `reach` (not in `max`).
    pub beyond: usize,
    pub first_beyond: Option<V3>,
}

impl Deviation {
    /// Whether every number of it is one: only then is it kept (`seen::Viewed::deviation`), since JSON holds no other.
    pub(crate) fn is_finite(&self) -> bool {
        self.max.is_finite() && self.at.iter().chain(self.first_beyond.iter().flatten()).all(|x| x.is_finite())
    }
}

/// Sampled distance (samples `spacing` apart) from a mesh to `field`'s zero
/// set, each bounded by a sign change along the normal, the gradient where
/// the normal finds none within a few steps, or fixed directions where both
/// miss. A sign change counts only where `boxed` bounds the field over its
/// bracket, so a pole is none. Not a bound: the mesh can stray between
/// samples, and missed features far from it are not seen.
pub fn deviation(field: Field, grads: Grads, boxed: Boxed, m: &Mesh, spacing: f64, step: f64, reach: f64) -> Deviation {
    let finite = |boxes: &[[I; 3]]| boxes.par_iter().map(|&b| boxed(b).is_finite()).collect();
    deviation_in(field, grads, boxed, &finite, m, spacing, step, reach)
}

/// `deviation` backed by a `Local` octree, reusing cached per-block finiteness bounds.
pub fn deviation_local(local: &ink_kernel::octree::Local, m: &Mesh, spacing: f64, step: f64, reach: f64) -> Deviation {
    deviation_in(&|p: &[V3]| local.eval(p), &|p: &[V3]| local.grads(p), &|b| local.eval_box(b), &|bs| local.boxes_are_finite(bs), m, spacing, step, reach)
}

fn deviation_in(field: Field, grads: Grads, boxed: Boxed, finite: Finite, m: &Mesh, spacing: f64, step: f64, reach: f64) -> Deviation {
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
        let c = deviation_of_in(field, grads, boxed, finite, &chunk, step, reach, d.max);
        d.beyond += c.beyond;
        d.first_beyond = d.first_beyond.or(c.first_beyond);
        if c.max > d.max {
            (d.max, d.at) = (c.max, c.at);
        }
    }
    d
}

#[cfg(test)]
pub(super) fn deviation_of(field: Field, grads: Grads, boxed: Boxed, samples: &[(V3, V3)], step: f64, reach: f64) -> Deviation {
    let finite = |boxes: &[[I; 3]]| boxes.par_iter().map(|&b| boxed(b).is_finite()).collect();
    deviation_of_in(field, grads, boxed, &finite, samples, step, reach, 0.0)
}

fn deviation_of_in(field: Field, grads: Grads, boxed: Boxed, finite: Finite, samples: &[(V3, V3)], step: f64, reach: f64, mut floor: f64) -> Deviation {
    if !step.is_normal() || step < 0.0 || !reach.is_finite() || reach <= 0.0 {
        return Deviation { max: 0.0, at: [0.0; 3], beyond: samples.len(), first_beyond: samples.first().map(|s| s.0) };
    }
    let f0 = field(&samples.par_iter().map(|s| s.0).collect::<Vec<_>>());
    let mut best: Vec<Option<f64>> = vec![None; samples.len()];
    let mut best_ub: Vec<f64> = vec![f64::INFINITY; samples.len()];
    let mut near_hit: Vec<bool> = vec![false; samples.len()];
    let mut deferred: Vec<Bracket> = Vec::new();

    let mut normals_nz: Vec<(usize, V3)> = Vec::new();
    let mut normals_z: Vec<(usize, V3)> = Vec::new();
    for (i, &f) in f0.iter().enumerate() {
        if f == 0.0 {
            normals_z.push((i, samples[i].1));
        } else if f.is_finite() {
            normals_nz.push((i, samples[i].1));
        }
    }

    // 1. Nonzero samples along their mesh normals. Finite brackets are deferred until we know
    //    the top upper bounds, avoiding millions of unnecessary bisection steps below `d.max`.
    crossings(field, boxed, finite, samples, &f0, &normals_nz, step, reach, &mut best, &mut best_ub, &mut deferred, Some(&mut near_hit), 4.0 * step, false, false);

    // 2. Nonzero samples without a normal hit within 4 * step: search along gradient.
    let far_nz: Vec<usize> = normals_nz.iter().map(|r| r.0).filter(|&i| !near_hit[i] && best[i].is_none_or(|d| d > 4.0 * step) && !(best_ub[i] < floor)).collect();
    if !far_nz.is_empty() {
        let g = grads(&far_nz.iter().map(|&i| samples[i].0).collect::<Vec<_>>());
        let across_nz: Vec<(usize, V3)> = far_nz.iter().zip(&g).filter_map(|(&i, g)| direction([g[1], g[2], g[3]]).map(|u| (i, u))).collect();
        crossings(field, boxed, finite, samples, &f0, &across_nz, step, reach, &mut best, &mut best_ub, &mut deferred, None, f64::INFINITY, false, true);
    }

    // 3. Resolve nonzero deferred brackets top-down so `floor` jumps to the true nonzero maximum
    //    immediately and drops every bracket strictly below it without bisection.
    resolve_deferred(field, boxed, finite, samples, &mut best, &mut best_ub, &mut deferred, reach, &mut floor);

    // Hits at nonzero samples are now final. More directions can only lower a zero's distance,
    // so any hit strictly below `effective_floor` cannot affect `d.max`, `d.at`, or `beyond`.
    let settled = best.iter().zip(&f0).filter_map(|(&hit, &f)| hit.filter(|_| f != 0.0)).fold(0.0, f64::max);
    let effective_floor = floor.max(settled);

    // 4. Exact-zero samples (`f0[i] == 0.0`).
    //    When `first < effective_floor`, if `f(p ± first * n)` have opposite finite signs and
    //    the `[-first, +first]` box is finite, the original local+first search is mathematically
    //    guaranteed to certify a crossing within `first < effective_floor`, retiring the sample
    //    in one batch without `zero_neighbors`, `refine`, `grads`, `across`, or `axes`.
    let first = step.min(reach);
    let remaining_z: Vec<(usize, V3)> = if !normals_z.is_empty() && first < effective_floor {
        let pts: Vec<V3> = normals_z
            .par_iter()
            .flat_map_iter(|&(i, u)| {
                let p = samples[i].0;
                [std::array::from_fn(|c| p[c] + first * u[c]), std::array::from_fn(|c| p[c] - first * u[c])]
            })
            .collect();
        let vals = field(&pts);
        let t_box = I::new(-first, first);
        let opp_boxes: Vec<(usize, usize, [I; 3])> = normals_z
            .par_iter()
            .zip(vals.par_chunks_exact(2))
            .enumerate()
            .filter_map(|(idx, (&(i, u), vp_vm))| {
                let [vp, vm] = [vp_vm[0], vp_vm[1]];
                opposite(vm, vp).then(|| {
                    let p = samples[i].0;
                    (idx, i, std::array::from_fn(|c| add_o(I::point(p[c]), mul_o(t_box, I::point(u[c])))))
                })
            })
            .collect();
        let boxes: Vec<[I; 3]> = opp_boxes.par_iter().map(|x| x.2).collect();
        let ok = finite(&boxes);
        let mut certified = vec![false; normals_z.len()];
        for ((idx, i, _), is_ok) in opp_boxes.into_iter().zip(ok) {
            if is_ok {
                certified[idx] = true;
                best_ub[i] = best_ub[i].min(first);
            }
        }
        normals_z.into_par_iter().enumerate().filter_map(|(idx, r)| (!certified[idx]).then_some(r)).collect()
    } else {
        normals_z
    };

    if !remaining_z.is_empty() {
        crossings(field, boxed, finite, samples, &f0, &remaining_z, step, reach, &mut best, &mut best_ub, &mut deferred, None, f64::INFINITY, true, false);
        let far_z: Vec<usize> = remaining_z.iter().map(|r| r.0).filter(|&i| !(best_ub[i] < effective_floor) && best[i].is_none_or(|d| d >= effective_floor)).collect();
        if !far_z.is_empty() {
            let g = grads(&far_z.iter().map(|&i| samples[i].0).collect::<Vec<_>>());
            let across_z: Vec<(usize, V3)> = far_z.iter().zip(&g).filter_map(|(&i, g)| direction([g[1], g[2], g[3]]).map(|u| (i, u))).collect();
            crossings(field, boxed, finite, samples, &f0, &across_z, step, reach, &mut best, &mut best_ub, &mut deferred, None, f64::INFINITY, true, true);
        }
        let mut z_floor = effective_floor;
        resolve_deferred(field, boxed, finite, samples, &mut best, &mut best_ub, &mut deferred, reach, &mut z_floor);
    }

    // 5. Where both miss (a crease, or a tangent normal at an exact zero), try
    //    fixed directions: the 13 lines from a cube's centre through its faces,
    //    edges and corners, (dx, dy, dz) in {-1, 0, 1} with the first nonzero
    //    positive. Each way, they leave no gap wider than 28 degrees, so an
    //    edge's wedge opening wider than 56 degrees holds one of them.
    let axes: Vec<V3> = (14..27).filter_map(|k: i32| direction([k / 9, k / 3 % 3, k % 3].map(|c| f64::from(c - 1)))).collect();
    let open_rays: Vec<(usize, V3)> = (0..samples.len())
        .filter(|&i| {
            f0[i].is_finite()
                && ((best[i].is_none() && !best_ub[i].is_finite()) || (f0[i] == 0.0 && best[i].is_some_and(|d| d >= effective_floor) && !(best_ub[i] < effective_floor)))
        })
        .flat_map(|i| axes.iter().map(move |&u| (i, u)))
        .collect();
    if !open_rays.is_empty() {
        let has_zero = open_rays.iter().any(|&(i, _)| f0[i] == 0.0);
        crossings(field, boxed, finite, samples, &f0, &open_rays, step, reach, &mut best, &mut best_ub, &mut deferred, None, f64::INFINITY, has_zero, false);
        let mut a_floor = effective_floor;
        resolve_deferred(field, boxed, finite, samples, &mut best, &mut best_ub, &mut deferred, reach, &mut a_floor);
    }

    let mut d = Deviation { max: 0.0, at: [0.0; 3], beyond: 0, first_beyond: None };
    for i in 0..samples.len() {
        if best[i].is_none() && !best_ub[i].is_finite() {
            d.beyond += 1;
            if d.first_beyond.is_none() {
                d.first_beyond = Some(samples[i].0);
            }
        } else if let Some(b) = best[i]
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
    /// Already proven finite over `[a, b]` (monotone under sub-intervals).
    bounded_ok: bool,
}

impl Bracket {
    #[inline]
    fn box_for(&self, samples: &[(V3, V3)], t: I) -> [I; 3] {
        let p = samples[self.i].0;
        std::array::from_fn(|c| add_o(I::point(p[c]), mul_o(t, I::point(self.u[c]))))
    }

    fn range(&self, samples: &[(V3, V3)], boxed: Boxed, t: I) -> I {
        boxed(self.box_for(samples, t))
    }

    fn bounded(&self, samples: &[(V3, V3)], boxed: Boxed) -> bool {
        self.bounded_ok || self.range(samples, boxed, I::new(self.a, self.b)).is_finite()
    }

    #[inline]
    fn upper(&self) -> f64 {
        self.a.abs().max(self.b.abs())
    }

    #[inline]
    fn lower(&self) -> f64 {
        if self.a * self.b <= 0.0 { 0.0 } else { self.a.abs().min(self.b.abs()) }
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
///
/// Finite brackets whose side of `defer_split` is unambiguous are deferred into
/// `deferred` (recording their upper bound in `best_ub`) so `resolve_deferred`
/// can refine only the highest brackets and skip everything strictly below `d.max`.
#[allow(clippy::too_many_arguments)]
fn crossings(
    field: Field,
    boxed: Boxed,
    finite: Finite,
    samples: &[(V3, V3)],
    f0: &[f64],
    rays: &[(usize, V3)],
    step: f64,
    reach: f64,
    best: &mut [Option<f64>],
    best_ub: &mut [f64],
    deferred: &mut Vec<Bracket>,
    mut near_hit: Option<&mut [bool]>,
    defer_split: f64,
    run_local: bool,
    stop_at_best: bool,
) {
    if rays.is_empty() {
        return;
    }
    let at = |ray: usize, t: f64| -> V3 {
        let (i, u) = rays[ray];
        std::array::from_fn(|c| samples[i].0[c] + t * u[c])
    };
    let mut active: Vec<(usize, [(f64, f64); 2])> = rays.par_iter().enumerate().map(|(r, &(i, _))| (r, [(0.0, f0[i]); 2])).collect();
    let mut done = vec![false; samples.len()];
    let first = step.min(reach);
    // At a zero, establish the signs close to the sample before a full step
    // can skip over another root. Keep both signs even when they agree.
    let steps = std::iter::successors(Some(first), |&s| larger_offset(s, reach));
    let iter = run_local.then_some((true, first)).into_iter().chain(steps.map(|s| (false, s)));
    for (local, dist) in iter {
        active.retain(|&(r, last_r)| {
            let i = rays[r].0;
            if done[i] {
                return false;
            }
            if !local && stop_at_best && f0[i] != 0.0 && best_ub[i].is_finite() && last_r[0].0.abs().min(last_r[1].0.abs()) >= best_ub[i] {
                return false;
            }
            true
        });
        if active.is_empty() {
            break;
        }
        let mut found = Vec::new();
        let mut zeros = Vec::new();
        if local {
            let live: Vec<(usize, f64)> = active.iter().enumerate().filter_map(|(ai, &(r, _))| (f0[rays[r].0] == 0.0).then_some((ai, 0.0))).collect();
            if live.is_empty() {
                continue;
            }
            let live_rays: Vec<(usize, f64)> = live.iter().map(|&(ai, c)| (active[ai].0, c)).collect();
            let probes = zero_neighbors(field, rays, at, &live_rays, first);
            for ((ai, _), pair) in live.into_iter().zip(probes) {
                let (r, ref mut last_r) = active[ai];
                let (i, u) = rays[r];
                let bracket = |a, b, fa| Bracket { i, u, a, b, fa, k: 0, q: 0, bounded_ok: false };
                let first_sign = last_r.iter().any(|&(_, f)| f == 0.0);
                for (side, (t, w)) in pair.into_iter().enumerate() {
                    let (l, fl) = last_r[side];
                    if opposite(w, fl) {
                        found.push(if side == 0 { bracket(l, t, fl) } else { bracket(t, l, w) });
                    }
                    if w != 0.0 {
                        last_r[side] = (t, w);
                    }
                }
                let [(p, fp), (m, fm)] = *last_r;
                if first_sign && opposite(fm, fp) {
                    found.push(bracket(m, p, fm));
                }
            }
        } else {
            let pts: Vec<V3> = active.par_iter().flat_map_iter(|&(r, _)| [at(r, dist), at(r, -dist)]).collect();
            let values = field(&pts);
            let chunks: Vec<(Vec<Bracket>, Vec<(usize, f64)>)> = active
                .par_chunks_mut(4096)
                .zip(values.par_chunks_exact(8192))
                .map(|(a_chunk, v_chunk)| {
                    let mut f_loc = Vec::new();
                    let mut z_loc = Vec::new();
                    for (&mut (r, ref mut last_r), vp) in a_chunk.iter_mut().zip(v_chunk.as_chunks::<2>().0) {
                        let [pos, neg] = *vp;
                        let (i, u) = rays[r];
                        let bracket = |a, b, fa| Bracket { i, u, a, b, fa, k: 0, q: 0, bounded_ok: false };
                        let first_sign = last_r.iter().any(|&(_, f)| f == 0.0);
                        for (side, (t, w)) in [(dist, pos), (-dist, neg)].into_iter().enumerate() {
                            let (l, fl) = last_r[side];
                            if opposite(w, fl) {
                                f_loc.push(if side == 0 { bracket(l, t, fl) } else { bracket(t, l, w) });
                            }
                            if w != 0.0 {
                                last_r[side] = (t, w);
                            } else {
                                z_loc.push((r, t));
                            }
                        }
                        let [(p, fp), (m, fm)] = *last_r;
                        if first_sign && opposite(fm, fp) {
                            f_loc.push(bracket(m, p, fm));
                        }
                    }
                    (f_loc, z_loc)
                })
                .collect();
            // Handle trailing partial chunk (if `active.len()` is not a multiple of 4096).
            let done_n = (active.len() / 4096) * 4096;
            for (f_loc, z_loc) in chunks {
                found.extend(f_loc);
                zeros.extend(z_loc);
            }
            for (&mut (r, ref mut last_r), vp) in active[done_n..].iter_mut().zip(values[2 * done_n..].as_chunks::<2>().0) {
                let [pos, neg] = *vp;
                let (i, u) = rays[r];
                let bracket = |a, b, fa| Bracket { i, u, a, b, fa, k: 0, q: 0, bounded_ok: false };
                let first_sign = last_r.iter().any(|&(_, f)| f == 0.0);
                for (side, (t, w)) in [(dist, pos), (-dist, neg)].into_iter().enumerate() {
                    let (l, fl) = last_r[side];
                    if opposite(w, fl) {
                        found.push(if side == 0 { bracket(l, t, fl) } else { bracket(t, l, w) });
                    }
                    if w != 0.0 {
                        last_r[side] = (t, w);
                    } else {
                        zeros.push((r, t));
                    }
                }
                let [(p, fp), (m, fm)] = *last_r;
                if first_sign && opposite(fm, fp) {
                    found.push(bracket(m, p, fm));
                }
            }
        }
        if !zeros.is_empty() {
            let neighbors = zero_neighbors(field, rays, at, &zeros, first);
            for ((r, t), [(b, fb), (a, fa)]) in zeros.into_iter().zip(neighbors) {
                let (i, u) = rays[r];
                if !opposite(fa, fb) {
                    continue;
                }
                let bracket = Bracket { i, u, a, b, fa, k: 0, q: 0, bounded_ok: false };
                let (inner, outer, f_outer) = if t > 0.0 { (a, b, fb) } else { (b, a, fa) };
                let range = bracket.range(samples, boxed, I::new(t.min(outer), t.max(outer)));
                let on_outer_side = if f_outer > 0.0 { range.lo >= 0.0 } else { range.hi <= 0.0 };
                // Repeated variables can widen the outward range even at a simple
                // crossing. If the first outward probe witnesses the sign, the
                // singleton range at t can certify the zero without that widening.
                let first_outer = t.abs().next_up().max(t.abs() + spatial_step(at(r, t), u));
                let at_zero = on_outer_side || (outer.abs() <= first_outer && bracket.range(samples, boxed, I::point(t)) == I::point(0.0));
                if inner.abs() <= t.abs() && at_zero && bracket.bounded(samples, boxed) {
                    let d = t.abs();
                    best[i] = Some(best[i].map_or(d, |x| x.min(d)));
                    best_ub[i] = best_ub[i].min(d);
                    done[i] = true;
                } else {
                    found.push(bracket);
                }
            }
        }
        if found.is_empty() {
            continue;
        }
        // Check finiteness once up front in a single batch (O(1) per block on `Local`).
        // By interval inclusion isotonicity, any sub-bracket of a finite bracket stays finite.
        let boxes: Vec<[I; 3]> = found.par_iter().map(|b| b.box_for(samples, I::new(b.a, b.b))).collect();
        let ok = finite(&boxes);
        let mut immediate = Vec::new();
        for (mut b, is_ok) in found.into_iter().zip(ok) {
            b.bounded_ok = is_ok;
            if local && b.bounded_ok {
                let distance = b.upper();
                if distance <= reach {
                    best[b.i] = Some(best[b.i].map_or(distance, |x| x.min(distance)));
                    best_ub[b.i] = best_ub[b.i].min(distance);
                    done[b.i] = true;
                }
                continue;
            }
            let upper = b.upper();
            let ambiguous_split = b.lower() < defer_split && upper > defer_split;
            if !local && b.bounded_ok && upper <= reach && !ambiguous_split {
                if let Some(nh) = near_hit.as_deref_mut()
                    && upper <= defer_split
                {
                    nh[b.i] = true;
                }
                best_ub[b.i] = best_ub[b.i].min(upper);
                done[b.i] = true;
                deferred.push(b);
            } else {
                immediate.push(b);
            }
        }
        if !immediate.is_empty() {
            for b in refine(field, boxed, finite, samples, immediate) {
                let distance = b.upper();
                if distance <= reach {
                    best[b.i] = Some(best[b.i].map_or(distance, |x| x.min(distance)));
                    best_ub[b.i] = best_ub[b.i].min(distance);
                    done[b.i] = true;
                }
            }
        }
    }
}

/// Resolve deferred finite brackets top-down by per-sample upper bound.
/// Once a top octave is refined, `*floor` jumps to the true maximum and all
/// remaining brackets with `best_ub[i] < *floor` are discarded without bisection.
#[allow(clippy::too_many_arguments)]
fn resolve_deferred(
    field: Field,
    boxed: Boxed,
    finite: Finite,
    samples: &[(V3, V3)],
    best: &mut [Option<f64>],
    best_ub: &mut [f64],
    deferred: &mut Vec<Bracket>,
    reach: f64,
    floor: &mut f64,
) {
    loop {
        let mut max_ub = -1.0_f64;
        for b in deferred.iter() {
            let ub = best_ub[b.i];
            if ub >= *floor && ub > max_ub {
                max_ub = ub;
            }
        }
        if max_ub < *floor {
            deferred.clear();
            return;
        }
        let cut = if max_ub > 0.0 { (max_ub * 0.5).max(*floor) } else { 0.0 };
        let mut batch = Vec::new();
        let mut rest = Vec::new();
        for b in deferred.drain(..) {
            let ub = best_ub[b.i];
            if ub < *floor {
                continue;
            }
            if ub >= cut {
                batch.push(b);
            } else {
                rest.push(b);
            }
        }
        *deferred = rest;
        let mut touched = Vec::with_capacity(batch.len());
        for b in &batch {
            touched.push(b.i);
        }
        for b in refine(field, boxed, finite, samples, batch) {
            let distance = b.upper();
            if distance <= reach {
                best[b.i] = Some(best[b.i].map_or(distance, |x| x.min(distance)));
            }
        }
        for i in touched {
            match best[i] {
                Some(d) => {
                    best_ub[i] = d;
                    if d > *floor {
                        *floor = d;
                    }
                }
                None => {
                    best_ub[i] = f64::INFINITY;
                }
            }
        }
        if cut == 0.0 {
            deferred.clear();
            return;
        }
    }
}

/// Normally eight splits suffice. If the box still includes a possible pole,
/// continue shrinking the ray bracket. Only a finite range certifies a hit.
fn refine(field: Field, boxed: Boxed, finite: Finite, samples: &[(V3, V3)], mut br: Vec<Bracket>) -> Vec<Bracket> {
    if br.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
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
        let v = field(&br.par_iter().zip(&mid).map(|(b, &m)| std::array::from_fn(|c| samples[b.i].0[c] + m * b.u[c])).collect::<Vec<_>>());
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
            if b.k >= ROUNDS {
                if b.bounded_ok {
                    out.push(b);
                } else {
                    check.push(b);
                }
            } else {
                next.push(b);
            }
        }
        if !check.is_empty() {
            let cboxes: Vec<[I; 3]> = check.par_iter().map(|b| b.box_for(samples, I::new(b.a, b.b))).collect();
            let cok = finite(&cboxes);
            for (mut b, is_ok) in check.into_iter().zip(cok) {
                if is_ok {
                    b.bounded_ok = true;
                    out.push(b);
                } else {
                    next.push(b);
                }
            }
        }
        br = next;
    }
    out
}
