use ink_core::V3;
use ink_core::hash::MixHash;
use ink_core::v3::{cross, dot, norm, normal, sub};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

pub(super) struct Solid {
    s: f64,
    squares: HashMap<[i64; 2], Vec<u32>, MixHash>,
    cubes: HashMap<[i64; 3], Vec<u32>, MixHash>,
}

impl Solid {
    /// Build a `Solid` spatial index containing only triangles that overlap the query points'
    /// ray-casting squares `[y, z]` or `near` 3×3×3 cubes: mathematically identical answers for
    /// every query in `queries`, without indexing hundreds of thousands of untouched triangles.
    pub(super) fn new_for_queries(verts: &[V3], tris: &[[u32; 3]], s: f64, queries: &[V3], r: f64) -> Option<Solid> {
        let mut need_sq: HashSet<[i64; 2], MixHash> = HashSet::default();
        let mut need_cu: HashSet<[i64; 3], MixHash> = HashSet::default();
        let use_near = r.min(s) > 0.0;
        let inv_s = 1.0 / s;
        for &p in queries {
            let cy = (p[1] * inv_s).floor() as i64;
            let cz = (p[2] * inv_s).floor() as i64;
            need_sq.insert([cy, cz]);
            if use_near {
                let cx = (p[0] * inv_s).floor() as i64;
                for dz in -1..=1 {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            need_cu.insert([cx + dx, cy + dy, cz + dz]);
                        }
                    }
                }
            }
        }
        Self::build(verts, tris, s, Some((need_sq, need_cu)))
    }

    fn build(verts: &[V3], tris: &[[u32; 3]], s: f64, filter: Option<(HashSet<[i64; 2], MixHash>, HashSet<[i64; 3], MixHash>)>) -> Option<Solid> {
        if tris.is_empty() {
            return None;
        }
        let mut edges: Vec<u64> = tris
            .par_iter()
            .flat_map_iter(|t| {
                (0..3).map(|e| {
                    let (a, b) = (t[e], t[(e + 1) % 3]);
                    ((a.min(b) as u64) << 32) | a.max(b) as u64
                })
            })
            .collect();
        edges.par_sort_unstable();
        if !edges.len().is_multiple_of(2) || (0..edges.len()).into_par_iter().step_by(2).any(|i| edges[i] != edges[i + 1] || (i > 0 && edges[i] == edges[i - 1])) {
            return None;
        }
        let mut squares: HashMap<[i64; 2], Vec<u32>, MixHash> = HashMap::default();
        let mut cubes: HashMap<[i64; 3], Vec<u32>, MixHash> = HashMap::default();
        let inv_s = 1.0 / s;
        if let Some((need_sq, need_cu)) = filter {
            let has_cu = !need_cu.is_empty();
            let hits: Vec<(Vec<([i64; 2], u32)>, Vec<([i64; 3], u32)>)> = tris
                .par_chunks(8192)
                .enumerate()
                .map(|(ci, chunk)| {
                    let base = ci * 8192;
                    let mut sq = Vec::new();
                    let mut cu = Vec::new();
                    for (off, t) in chunk.iter().enumerate() {
                        let k = (base + off) as u32;
                        let p = t.map(|i| verts[i as usize]);
                        let y0 = (p[0][1].min(p[1][1]).min(p[2][1]) * inv_s).floor() as i64;
                        let y1 = (p[0][1].max(p[1][1]).max(p[2][1]) * inv_s).floor() as i64;
                        let z0 = (p[0][2].min(p[1][2]).min(p[2][2]) * inv_s).floor() as i64;
                        let z1 = (p[0][2].max(p[1][2]).max(p[2][2]) * inv_s).floor() as i64;
                        let mut x_span = None;
                        for y in y0..=y1 {
                            for z in z0..=z1 {
                                if need_sq.contains(&[y, z]) {
                                    sq.push(([y, z], k));
                                }
                                if has_cu {
                                    let (x0, x1) = *x_span.get_or_insert_with(|| {
                                        ((p[0][0].min(p[1][0]).min(p[2][0]) * inv_s).floor() as i64, (p[0][0].max(p[1][0]).max(p[2][0]) * inv_s).floor() as i64)
                                    });
                                    for x in x0..=x1 {
                                        if need_cu.contains(&[x, y, z]) {
                                            cu.push(([x, y, z], k));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    (sq, cu)
                })
                .collect();
            for (sq, cu) in hits {
                for (key, k) in sq {
                    squares.entry(key).or_default().push(k);
                }
                for (key, k) in cu {
                    cubes.entry(key).or_default().push(k);
                }
            }
        } else {
            for (k, t) in tris.iter().enumerate() {
                let p = t.map(|i| verts[i as usize]);
                let span = |a: usize| {
                    let (lo, hi) = (p.iter().map(|v| v[a]).fold(f64::INFINITY, f64::min), p.iter().map(|v| v[a]).fold(f64::NEG_INFINITY, f64::max));
                    ((lo * inv_s).floor() as i64)..=((hi * inv_s).floor() as i64)
                };
                for y in span(1) {
                    for z in span(2) {
                        squares.entry([y, z]).or_default().push(k as u32);
                        for x in span(0) {
                            cubes.entry([x, y, z]).or_default().push(k as u32);
                        }
                    }
                }
            }
        }
        Some(Solid { s, squares, cubes })
    }

    /// Odd crossings of a ray along +x; None where it meets an edge or vertex, as rounding can tell.
    pub(super) fn inside(&self, verts: &[V3], tris: &[[u32; 3]], p: V3) -> Option<bool> {
        let key = [(p[1] / self.s).floor() as i64, (p[2] / self.s).floor() as i64];
        let mut odd = false;
        for &k in self.squares.get(&key).map_or(&[][..], Vec::as_slice) {
            let [a, b, c] = tris[k as usize].map(|i| verts[i as usize]);
            // Twice the signed areas, across y and z, of p with each edge.
            let side = |u: V3, v: V3| (u[1] - p[1]) * (v[2] - p[2]) - (u[2] - p[2]) * (v[1] - p[1]);
            let (d0, d1, d2) = (side(b, c), side(c, a), side(a, b));
            let scale = [a, b, c].iter().flat_map(|v| [(v[1] - p[1]).abs(), (v[2] - p[2]).abs()]).fold(0.0f64, f64::max);
            let eps = 1e-9 * scale * scale;
            let all = d0 + d1 + d2;
            if (d0 > eps && d1 > eps && d2 > eps) || (d0 < -eps && d1 < -eps && d2 < -eps) {
                let x = (d0 * a[0] + d1 * b[0] + d2 * c[0]) / all;
                if (x - p[0]).abs() <= 1e-9 * (x.abs() + p[0].abs() + self.s) {
                    return None;
                }
                odd ^= x > p[0];
            } else if !(d0 < -eps || d1 < -eps || d2 < -eps) || !(d0 > eps || d1 > eps || d2 > eps) {
                return None;
            }
        }
        Some(odd)
    }

    pub(super) fn near(&self, verts: &[V3], tris: &[[u32; 3]], p: V3, r: f64) -> bool {
        let r = r.min(self.s);
        if r <= 0.0 {
            return false;
        }
        let c = p.map(|x| (x / self.s).floor() as i64);
        (0..27).any(|q| {
            let key = [c[0] + q % 3 - 1, c[1] + q / 3 % 3 - 1, c[2] + q / 9 - 1];
            self.cubes.get(&key).is_some_and(|ks| ks.iter().any(|&k| norm(sub(closest_on_triangle(p, tris[k as usize].map(|i| verts[i as usize])), p)) <= r))
        })
    }
}

fn cubes_of(p: [V3; 3], n: V3, s: f64, mut f: impl FnMut([i64; 3])) {
    let inv_s = 1.0 / s;
    let at = |x: f64| (x * inv_s).floor() as i64;
    let lo: V3 = [p[0][0].min(p[1][0]).min(p[2][0]), p[0][1].min(p[1][1]).min(p[2][1]), p[0][2].min(p[1][2]).min(p[2][2])];
    let hi: V3 = [p[0][0].max(p[1][0]).max(p[2][0]), p[0][1].max(p[1][1]).max(p[2][1]), p[0][2].max(p[1][2]).max(p[2][2])];
    let alo = [at(lo[0]), at(lo[1]), at(lo[2])];
    let ahi = [at(hi[0]), at(hi[1]), at(hi[2])];
    if alo == ahi {
        f(alo);
        return;
    }
    let w = (0..3).max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).unwrap();
    let (u, v) = ((w + 1) % 3, (w + 2) % 3);
    let cell = |iu: i64, iv: i64, iw: i64| {
        let mut c = [0; 3];
        (c[u], c[v], c[w]) = (iu, iv, iw);
        c
    };
    if !(n[w].abs() > 0.0) {
        for iu in alo[u]..=ahi[u] {
            for iv in alo[v]..=ahi[v] {
                (alo[w]..=ahi[w]).for_each(|iw| f(cell(iu, iv, iw)));
            }
        }
        return;
    }
    let height = |x: f64, y: f64| p[0][w] - (n[u] * (x - p[0][u]) + n[v] * (y - p[0][v])) / n[w];
    for iu in alo[u]..=ahi[u] {
        let (a, b) = (iu as f64 * s, (iu + 1) as f64 * s);
        let (mut v0, mut v1) = (f64::INFINITY, f64::NEG_INFINITY);
        for k in 0..3 {
            let (q, r) = (p[k], p[(k + 1) % 3]);
            if (a..=b).contains(&q[u]) {
                (v0, v1) = (v0.min(q[v]), v1.max(q[v]));
            }
            for side in [a, b] {
                if (q[u] - side) * (r[u] - side) < 0.0 {
                    let y = q[v] + (r[v] - q[v]) * (side - q[u]) / (r[u] - q[u]);
                    (v0, v1) = (v0.min(y), v1.max(y));
                }
            }
        }
        if v0 > v1 {
            continue;
        }
        for iv in at(v0)..=at(v1) {
            let (c, d) = (iv as f64 * s, (iv + 1) as f64 * s);
            let hs = [height(a, c), height(a, d), height(b, c), height(b, d)];
            let (h0, h1) = (hs.iter().fold(f64::INFINITY, |m, &x| m.min(x)).max(lo[w]), hs.iter().fold(f64::NEG_INFINITY, |m, &x| m.max(x)).min(hi[w]));
            (at(h0)..=at(h1)).for_each(|iw| f(cell(iu, iv, iw)));
        }
    }
}

/// Ericson, Real-Time Collision Detection, 5.1.5.
fn closest_on_triangle(p: V3, t: [V3; 3]) -> V3 {
    let [a, b, c] = t;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let at = |u: f64, v: f64| -> V3 { std::array::from_fn(|k| a[k] + u * ab[k] + v * ac[k]) };
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return at(d1 / (d1 - d3), 0.0);
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return at(0.0, d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return std::array::from_fn(|k| b[k] + w * (c[k] - b[k]));
    }
    let denom = 1.0 / (va + vb + vc);
    at(vb * denom, vc * denom)
}

pub(super) fn untangle(verts: &mut [V3], safe: &[V3], tris: &[[u32; 3]], h: f64) {
    let s = 1.25 * h;
    let mut moved_verts: Vec<u32> = Vec::new();
    for iter in 0..4 {
        let mut bad = if iter == 0 { crossing(verts, tris, s) } else { crossing_near(verts, tris, s, &moved_verts) };
        let folds = super::fold::folded_triangles(verts, tris, super::fold::Coordinates::Binary);
        if !folds.is_empty() {
            bad.extend(folds);
            bad.sort_unstable();
            bad.dedup();
        }
        moved_verts.clear();
        for t in bad {
            for v in tris[t as usize] {
                let vi = v as usize;
                if vi < safe.len() && verts[vi] != safe[vi] {
                    verts[vi] = safe[vi];
                    moved_verts.push(v);
                }
            }
        }
        if moved_verts.is_empty() {
            return;
        }
    }
}

#[inline]
fn lo_f32(x: f64) -> f32 {
    let f = x as f32;
    if (f as f64) > x { f.next_down() } else { f }
}

#[inline]
fn hi_f32(x: f64) -> f32 {
    let f = x as f32;
    if (f as f64) < x { f.next_up() } else { f }
}

#[inline]
fn through_n(p: V3, q: V3, t: [V3; 3], n: V3) -> bool {
    let (s1, s2) = (dot(sub(p, t[0]), n), dot(sub(q, t[0]), n));
    if s1 * s2 >= 0.0 {
        return false;
    }
    let f = s1 / (s1 - s2);
    let x: V3 = [p[0] + (q[0] - p[0]) * f, p[1] + (q[1] - p[1]) * f, p[2] + (q[2] - p[2]) * f];
    let side = |a: V3, b: V3| dot(cross(sub(b, a), sub(x, a)), n);
    let (u, v, w) = (side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0]));
    (u > 0.0 && v > 0.0 && w > 0.0) || (u < 0.0 && v < 0.0 && w < 0.0)
}

#[inline]
fn pair_crosses_lazy(verts: &[V3], ta: [u32; 3], tb: [u32; 3], pa_cache: &mut Option<([V3; 3], V3)>) -> bool {
    let [a0, a1, a2] = ta;
    let [b0, b1, b2] = tb;
    let m0 = a0 == b0 || a0 == b1 || a0 == b2;
    let m1 = a1 == b0 || a1 == b1 || a1 == b2;
    let m2 = a2 == b0 || a2 == b1 || a2 == b2;
    let shared = m0 as u8 + m1 as u8 + m2 as u8;
    if shared >= 2 {
        return false;
    }
    let (pa, na) = *pa_cache.get_or_insert_with(|| {
        let p = ta.map(|i| verts[i as usize]);
        (p, normal(p))
    });
    let pb = tb.map(|i| verts[i as usize]);
    let nb = normal(pb);
    if shared == 1 {
        let [i, j] = if m0 {
            [1, 2]
        } else if m1 {
            [2, 0]
        } else {
            [0, 1]
        };
        let [k, l] = if b0 == a0 || b0 == a1 || b0 == a2 {
            [1, 2]
        } else if b1 == a0 || b1 == a1 || b1 == a2 {
            [2, 0]
        } else {
            [0, 1]
        };
        return through_n(pa[i], pa[j], pb, nb) || through_n(pb[k], pb[l], pa, na);
    }
    (0..3).any(|k| through_n(pa[k], pa[(k + 1) % 3], pb, nb)) || (0..3).any(|k| through_n(pb[k], pb[(k + 1) % 3], pa, na))
}

#[inline]
fn pair_crosses(verts: &[V3], ta: [u32; 3], na: V3, tb: [u32; 3], nb: V3, pa_cache: &mut Option<[V3; 3]>) -> bool {
    let [a0, a1, a2] = ta;
    let [b0, b1, b2] = tb;
    let m0 = a0 == b0 || a0 == b1 || a0 == b2;
    let m1 = a1 == b0 || a1 == b1 || a1 == b2;
    let m2 = a2 == b0 || a2 == b1 || a2 == b2;
    let shared = m0 as u8 + m1 as u8 + m2 as u8;
    if shared >= 2 {
        return false;
    }
    let pa = *pa_cache.get_or_insert_with(|| ta.map(|i| verts[i as usize]));
    let pb = tb.map(|i| verts[i as usize]);
    if shared == 1 {
        let [i, j] = if m0 {
            [1, 2]
        } else if m1 {
            [2, 0]
        } else {
            [0, 1]
        };
        let [k, l] = if b0 == a0 || b0 == a1 || b0 == a2 {
            [1, 2]
        } else if b1 == a0 || b1 == a1 || b1 == a2 {
            [2, 0]
        } else {
            [0, 1]
        };
        return through_n(pa[i], pa[j], pb, nb) || through_n(pb[k], pb[l], pa, na);
    }
    (0..3).any(|k| through_n(pa[k], pa[(k + 1) % 3], pb, nb)) || (0..3).any(|k| through_n(pb[k], pb[(k + 1) % 3], pa, na))
}

#[inline]
fn pack_cell(c: [i64; 3]) -> u64 {
    const BIAS: i64 = 1 << 20;
    (((c[0] + BIAS) as u64) << 42) | (((c[1] + BIAS) as u64) << 21) | ((c[2] + BIAS) as u64)
}

fn crossing_cells<K: Ord + Copy + Send + Sync>(verts: &[V3], tris: &[[u32; 3]], aabbs: &[([f32; 3], [f32; 3])], placed: &[(K, u32)]) -> Vec<u32> {
    let cells: Vec<&[(K, u32)]> = placed.chunk_by(|a, b| a.0 == b.0).filter(|r| r.len() > 1).collect();
    let mut out: Vec<u32> = cells
        .par_chunks(256)
        .flat_map_iter(|batch| {
            let mut found = Vec::new();
            for ks in batch {
                for (x, &(_, a)) in ks.iter().enumerate() {
                    let ta = tris[a as usize];
                    let (la, ha) = aabbs[a as usize];
                    let mut pa: Option<([V3; 3], V3)> = None;
                    for &(_, b) in &ks[x + 1..] {
                        let (lb, hb) = aabbs[b as usize];
                        if ha[0] < lb[0] || hb[0] < la[0] || ha[1] < lb[1] || hb[1] < la[1] || ha[2] < lb[2] || hb[2] < la[2] {
                            continue;
                        }
                        if pair_crosses_lazy(verts, ta, tris[b as usize], &mut pa) {
                            found.extend([a, b]);
                        }
                    }
                }
            }
            found
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Incremental crossing check for `untangle` iterations > 0: only pairs where at least one
/// triangle contains a vertex in `moved_verts` can produce new vertex moves.
fn crossing_near(verts: &[V3], tris: &[[u32; 3]], s: f64, moved_verts: &[u32]) -> Vec<u32> {
    let mut is_moved = vec![false; verts.len()];
    for &v in moved_verts {
        is_moved[v as usize] = true;
    }
    let moved_tris: Vec<u32> =
        tris.par_iter().enumerate().filter_map(|(k, t)| (is_moved[t[0] as usize] || is_moved[t[1] as usize] || is_moved[t[2] as usize]).then_some(k as u32)).collect();
    if moved_tris.is_empty() {
        return Vec::new();
    }
    let mut moved_meta: Vec<(u32, V3, V3, V3)> = Vec::with_capacity(moved_tris.len());
    let (mut glo, mut ghi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for &k in &moved_tris {
        let p = tris[k as usize].map(|i| verts[i as usize]);
        let lo: V3 = [p[0][0].min(p[1][0]).min(p[2][0]), p[0][1].min(p[1][1]).min(p[2][1]), p[0][2].min(p[1][2]).min(p[2][2])];
        let hi: V3 = [p[0][0].max(p[1][0]).max(p[2][0]), p[0][1].max(p[1][1]).max(p[2][1]), p[0][2].max(p[1][2]).max(p[2][2])];
        for a in 0..3 {
            glo[a] = glo[a].min(lo[a]);
            ghi[a] = ghi[a].max(hi[a]);
        }
        moved_meta.push((k, lo, hi, normal(p)));
    }
    let mut moved_cells: HashMap<[i64; 3], Vec<usize>, ink_core::hash::MixHash> = HashMap::default();
    for (mi, &(k, _, _, n)) in moved_meta.iter().enumerate() {
        cubes_of(tris[k as usize].map(|i| verts[i as usize]), n, s, |c| moved_cells.entry(c).or_default().push(mi));
    }
    let mut out: Vec<u32> = tris
        .par_chunks(4096)
        .enumerate()
        .flat_map_iter(|(ci, chunk)| {
            let base = ci * 4096;
            let mut found = Vec::new();
            let mut seen = Vec::new();
            for (off, &tb) in chunk.iter().enumerate() {
                let b = (base + off) as u32;
                let pb = tb.map(|i| verts[i as usize]);
                let lb: V3 = [pb[0][0].min(pb[1][0]).min(pb[2][0]), pb[0][1].min(pb[1][1]).min(pb[2][1]), pb[0][2].min(pb[1][2]).min(pb[2][2])];
                let hb: V3 = [pb[0][0].max(pb[1][0]).max(pb[2][0]), pb[0][1].max(pb[1][1]).max(pb[2][1]), pb[0][2].max(pb[1][2]).max(pb[2][2])];
                if hb[0] < glo[0] || ghi[0] < lb[0] || hb[1] < glo[1] || ghi[1] < lb[1] || hb[2] < glo[2] || ghi[2] < lb[2] {
                    continue;
                }
                let nb = normal(pb);
                seen.clear();
                cubes_of(pb, nb, s, |c| {
                    if let Some(ms) = moved_cells.get(&c) {
                        for &mi in ms {
                            let (a, la, ha, na) = moved_meta[mi];
                            if a == b || ha[0] < lb[0] || hb[0] < la[0] || ha[1] < lb[1] || hb[1] < la[1] || ha[2] < lb[2] || hb[2] < la[2] {
                                continue;
                            }
                            if seen.contains(&a) {
                                continue;
                            }
                            seen.push(a);
                            let mut pa = None;
                            if pair_crosses(verts, tris[a as usize], na, tb, nb, &mut pa) {
                                found.extend([a, b]);
                            }
                        }
                    }
                });
            }
            found
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

pub fn crossing(verts: &[V3], tris: &[[u32; 3]], s: f64) -> Vec<u32> {
    if tris.len() < 2 {
        return Vec::new();
    }
    const LIMIT: f64 = 1_000_000.0;
    let inv_s = 1.0 / s;
    let pack_ok = s > 0.0 && s.is_finite();
    let packable = std::sync::atomic::AtomicBool::new(pack_ok);
    let aabbs: Vec<([f32; 3], [f32; 3])> = tris
        .par_iter()
        .map(|t| {
            let p = t.map(|i| verts[i as usize]);
            let lo: V3 = [p[0][0].min(p[1][0]).min(p[2][0]), p[0][1].min(p[1][1]).min(p[2][1]), p[0][2].min(p[1][2]).min(p[2][2])];
            let hi: V3 = [p[0][0].max(p[1][0]).max(p[2][0]), p[0][1].max(p[1][1]).max(p[2][1]), p[0][2].max(p[1][2]).max(p[2][2])];
            if packable.load(std::sync::atomic::Ordering::Relaxed)
                && !((lo[0] * inv_s).abs() < LIMIT
                    && (hi[0] * inv_s).abs() < LIMIT
                    && (lo[1] * inv_s).abs() < LIMIT
                    && (hi[1] * inv_s).abs() < LIMIT
                    && (lo[2] * inv_s).abs() < LIMIT
                    && (hi[2] * inv_s).abs() < LIMIT)
            {
                packable.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            ([lo_f32(lo[0]), lo_f32(lo[1]), lo_f32(lo[2])], [hi_f32(hi[0]), hi_f32(hi[1]), hi_f32(hi[2])])
        })
        .collect();
    if packable.load(std::sync::atomic::Ordering::Relaxed) {
        let chunks: Vec<Vec<(u64, u32)>> = tris
            .par_chunks(4096)
            .enumerate()
            .map(|(ci, chunk)| {
                let base = ci * 4096;
                let mut v = Vec::with_capacity(chunk.len() * 2);
                for (off, t) in chunk.iter().enumerate() {
                    let k = base + off;
                    let p = t.map(|i| verts[i as usize]);
                    let lo_c = [
                        (p[0][0].min(p[1][0]).min(p[2][0]) * inv_s).floor() as i64,
                        (p[0][1].min(p[1][1]).min(p[2][1]) * inv_s).floor() as i64,
                        (p[0][2].min(p[1][2]).min(p[2][2]) * inv_s).floor() as i64,
                    ];
                    let hi_c = [
                        (p[0][0].max(p[1][0]).max(p[2][0]) * inv_s).floor() as i64,
                        (p[0][1].max(p[1][1]).max(p[2][1]) * inv_s).floor() as i64,
                        (p[0][2].max(p[1][2]).max(p[2][2]) * inv_s).floor() as i64,
                    ];
                    if lo_c == hi_c {
                        v.push((pack_cell(lo_c), k as u32));
                    } else {
                        cubes_of(p, normal(p), s, |c| v.push((pack_cell(c), k as u32)));
                    }
                }
                v
            })
            .collect();
        let total: usize = chunks.iter().map(Vec::len).sum();
        let mut placed = Vec::with_capacity(total);
        for c in chunks {
            placed.extend_from_slice(&c);
        }
        placed.par_sort_unstable();
        crossing_cells(verts, tris, &aabbs, &placed)
    } else {
        let chunks: Vec<Vec<([i64; 3], u32)>> = tris
            .par_chunks(4096)
            .enumerate()
            .map(|(ci, chunk)| {
                let base = ci * 4096;
                let mut v = Vec::with_capacity(chunk.len() * 2);
                for (off, t) in chunk.iter().enumerate() {
                    let k = base + off;
                    let p = t.map(|i| verts[i as usize]);
                    cubes_of(p, normal(p), s, |c| v.push((c, k as u32)));
                }
                v
            })
            .collect();
        let total: usize = chunks.iter().map(Vec::len).sum();
        let mut placed = Vec::with_capacity(total);
        for c in chunks {
            placed.extend_from_slice(&c);
        }
        placed.par_sort_unstable();
        crossing_cells(verts, tris, &aabbs, &placed)
    }
}
