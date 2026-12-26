use crate::mesh::analysis::{Mesh, find};
use ink_core::V3;
use ink_core::hash::MixHash;
use ink_core::v3::{cross, dot, norm, normal, sub};
use std::collections::HashMap;

pub(super) struct Solid {
    pub(super) shells: Option<super::PrintShells>,
    pub(super) pts: Vec<V3>,
    pub(super) tris: Vec<[u32; 3]>,
}

pub(super) fn key(a: u32, b: u32) -> u64 {
    ((a.min(b) as u64) << 32) | a.max(b) as u64
}

pub(super) fn weld(m: &Mesh) -> Solid {
    let (mut ids, mut pts) = (HashMap::<_, _, MixHash>::with_capacity_and_hasher(m.verts.len(), MixHash::default()), vec![]);
    let map: Vec<Option<u32>> = m
        .verts
        .iter()
        .map(|p| {
            p.iter().all(|c| c.is_finite()).then(|| {
                *ids.entry(p.map(|c| (c + 0.0).to_bits())).or_insert_with(|| {
                    pts.push(*p);
                    pts.len() as u32 - 1
                })
            })
        })
        .collect();
    let tris: Vec<[u32; 3]> = m
        .tris
        .iter()
        .filter_map(|t| {
            let t = [0, 1, 2].map(|k| map.get(t[k] as usize).copied().flatten());
            let [Some(a), Some(b), Some(c)] = t else { return None };
            (a != b && b != c && c != a).then_some([a, b, c])
        })
        .collect();
    let mut s = Solid { pts, tris, shells: None };
    let flat: Vec<bool> = s.tris.iter().map(|t| s.degenerate(t)).collect();
    let mut shell: Vec<u32> = (0..s.tris.len() as u32).collect();
    let mut edges: HashMap<u64, (i32, u32, Option<u32>), MixHash> = HashMap::with_capacity_and_hasher(s.tris.len() * 2, MixHash::default());
    for (i, t) in s.tris.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            let (n, count, by) = edges.entry(key(a, b)).or_default();
            *count += 1;
            *n += if a < b { 1 } else { -1 };
            if flat[i] {
                continue;
            }
            match *by {
                Some(j) => {
                    let (r, q) = (find(&mut shell, i as u32), find(&mut shell, j));
                    shell[r as usize] = q;
                }
                None => *by = Some(i as u32),
            }
        }
    }
    let mut closed = vec![true; s.tris.len()];
    let mut manifold = true;
    for &(n, count, by) in edges.values() {
        if by.is_some() && (n != 0 || count != 2) {
            manifold = false;
        }
        if let (true, Some(j)) = (n != 0, by) {
            closed[find(&mut shell, j) as usize] = false;
        }
    }
    let mut volume = vec![0.0; s.tris.len()];
    for (i, t) in s.tris.iter().enumerate().filter(|&(i, _)| !flat[i]) {
        let r = find(&mut shell, i as u32) as usize;
        let o = s.p(s.tris[r][0]);
        let [a, b, c] = t.map(|v| sub(s.p(v), o));
        volume[r] += dot(a, cross(b, c));
    }
    let total: f64 = (0..s.tris.len()).filter(|&r| shell[r] == r as u32 && closed[r]).map(|r| volume[r]).sum();
    // Edge connectivity and winding come from the exact welded coordinates.
    // Count outward boundaries only. A cavity contributes the opposite sign.
    if manifold && total.is_finite() && total != 0.0 {
        let mut roots: Vec<_> = (0..volume.len()).filter(|&i| shell[i] == i as u32 && !flat[i]).collect();
        if roots.iter().all(|&i| volume[i] != 0.0) {
            let count = roots.len();
            roots.retain(|&i| volume[i].signum() == total.signum());
            roots.sort_by(|&i, &j| volume[j].abs().total_cmp(&volume[i].abs()));
            let example = roots.get(1).map(|&i| s.p(s.tris[i][0]));
            s.shells = Some(super::PrintShells { outward: roots.len(), inward: count - roots.len(), example });
        }
    }
    if total < 0.0 {
        for i in 0..s.tris.len() {
            if !flat[i] && closed[find(&mut shell, i as u32) as usize] {
                s.tris[i].swap(1, 2);
            }
        }
    }
    s
}

impl Solid {
    pub(super) fn p(&self, i: u32) -> V3 {
        self.pts[i as usize]
    }
    pub(super) fn normal(&self, t: &[u32; 3]) -> V3 {
        normal(t.map(|i| self.p(i)))
    }
    pub(super) fn area(&self, t: &[u32; 3]) -> f64 {
        0.5 * norm(self.normal(t))
    }
    fn degenerate(&self, t: &[u32; 3]) -> bool {
        let p = t.map(|i| self.p(i));
        let d = [sub(p[1], p[0]), sub(p[2], p[0]), sub(p[2], p[1])];
        let m = d.iter().flatten().fold(0.0f64, |m, x| m.max(x.abs()));
        if m == 0.0 || !m.is_finite() {
            return m == 0.0;
        }
        let d = d.map(|v| v.map(|x| x / m));
        norm(cross(d[0], d[1])) <= 1e-12 * d.iter().map(|&v| dot(v, v)).fold(0.0, f64::max)
    }
    pub(super) fn area_below(&self, t: &[u32; 3], z: f64) -> f64 {
        let p = t.map(|i| self.p(i));
        let (mut poly, mut n) = ([[0.0; 3]; 4], 0);
        for i in 0..3 {
            let (a, b) = (p[i], p[(i + 1) % 3]);
            if a[2] <= z {
                poly[n] = a;
                n += 1;
            }
            if (a[2] <= z) != (b[2] <= z) {
                let s = (z - a[2]) / (b[2] - a[2]);
                poly[n] = std::array::from_fn(|k| a[k] + s * (b[k] - a[k]));
                n += 1;
            }
        }
        (1..n.saturating_sub(1)).map(|i| 0.5 * norm(normal([poly[0], poly[i], poly[i + 1]]))).sum()
    }
    pub(super) fn z_range(&self, t: &[u32; 3]) -> (f64, f64) {
        let z = t.map(|i| self.p(i)[2]);
        (z[0].min(z[1]).min(z[2]), z[0].max(z[1]).max(z[2]))
    }
    pub(super) fn bounds(&self) -> (V3, V3) {
        self.tris.iter().filter(|t| !self.degenerate(t)).flatten().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), &i| {
            let p = self.p(i);
            (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k])))
        })
    }
    pub(super) fn sum_area(&self, ts: &[usize]) -> f64 {
        ts.iter().map(|&i| self.area(&self.tris[i])).sum()
    }
    pub(super) fn centroid(&self, ts: &[usize]) -> V3 {
        let (mut c, mut w) = ([0.0; 3], 0.0);
        for &i in ts {
            let (t, a) = (self.tris[i], self.area(&self.tris[i]));
            for k in 0..3 {
                c[k] += a * (self.p(t[0])[k] + self.p(t[1])[k] + self.p(t[2])[k]) / 3.0;
            }
            w += a;
        }
        c.map(|x| x / w.max(f64::MIN_POSITIVE))
    }
}

pub(super) fn clusters(s: &Solid, ts: &[usize], parent: &mut [u32]) -> Vec<Vec<usize>> {
    for &i in ts {
        s.tris[i].iter().for_each(|&v| parent[v as usize] = v);
    }
    for &i in ts {
        let t = s.tris[i];
        let r0 = find(parent, t[0]);
        for &v in &t[1..] {
            let r = find(parent, v);
            parent[r as usize] = r0;
        }
    }
    let mut groups: HashMap<u32, Vec<usize>> = HashMap::new();
    for &i in ts {
        groups.entry(find(parent, s.tris[i][0])).or_default().push(i);
    }
    groups.into_values().collect()
}
